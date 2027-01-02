#![forbid(unsafe_code)]

//! Dekker Region IR (`DIR`) lowering, schema flattening (`columns`/`include`),
//! `enum`/`struct`/`interface`/`implement` indexing, `[ModulePolicy]` capability
//! enforcement, Section 11.2 anti-abuse verification, interprocedural fixed-point
//! column-effect propagation, `parallel` conflict checking (`DK-E501`), Kahn's
//! topological-sort `pipeline` wave scheduling, and `dekker context` skeleton emission.

pub mod affine;
pub mod autodiff_tensor;
pub mod bck_check;
pub mod check;
pub mod comptime;
pub mod crdt_perf;
pub mod dmeta;
pub mod doc;
pub mod fmt;
pub mod fusion_query;
pub mod manifest;
pub mod mono;
pub mod outline;
pub mod par_reduce_chan;
pub mod poly_effects;
pub mod protocol;
pub mod proven_ops;
pub mod refinement;
pub(crate) mod scan;
pub mod sha256;
pub mod silicon;
pub mod span_escape;
pub mod view;
pub mod visibility;
pub mod wire;

pub use autodiff_tensor::{AutoDiffFnPlan, EinsumPlan};

/// Default static element capacity for Clean (`.bck`) `Columnar`, `SpscRing`,
/// and `topology`/`pool` containers when no explicit capacity argument is given.
/// Shared by `dekker-c23` (codegen) and `dekker-smt` (WCMC `MaxMemoryBytes`).
pub const DEFAULT_BCK_POOL_CAP: usize = 256;
pub use fusion_query::MultiRegionQueryPlan;

pub const AGENT_POLICY_KEYS: &[(&str, &str)] = &[
    ("Environment", "selects the execution environment"),
    ("Deterministic", "requires deterministic behavior"),
    ("ConstantTime", "requires constant-time behavior"),
    ("NoDynamicGrowth", "forbids dynamically growing storage"),
    ("MaxStackBytes", "sets the maximum stack budget"),
    (
        "MaxMemoryBytes",
        "sets the maximum total static + region + scratch + stack memory budget",
    ),
    (
        "MaxSolverMs",
        "sets the per-obligation SMT solver time limit in milliseconds",
    ),
    ("ForbidCapabilities", "denies listed ambient capabilities"),
];

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_front::ast::{
    AssignOp, AstArena, Attr, BckTypeMeta, BinaryOp, ColumnDecl, ContractKind, EffectKind,
    ExecProfile, Expr, ExprId, FnBody, FnDecl, InterpPart, LambdaBody, LatticeColSpec,
    MigrateClause, Module, OwnershipCap, ParamMode, PipelineDecl, RegionMember, Stmt, StmtId,
    StructDecl, SwitchPattern, SyntaxStyle, TypeAliasDecl, TypeRef, UnaryOp,
};
use dekker_front::diag::{DiagnosticBag, Span};

#[derive(Debug, Clone)]
pub struct DirPolicy {
    pub environment: String,
    pub deterministic: bool,
    pub constant_time: bool,
    pub no_dynamic_growth: bool,
    pub max_stack_bytes: Option<u32>,
    pub max_memory_bytes: Option<u64>,
    pub max_solver_ms: Option<u32>,
    pub forbid_capabilities: BTreeSet<String>,
}

impl Default for DirPolicy {
    fn default() -> Self {
        Self {
            environment: "Std.Env.Sys".to_string(),
            deterministic: false,
            constant_time: false,
            no_dynamic_growth: false,
            max_stack_bytes: None,
            max_memory_bytes: None,
            max_solver_ms: None,
            forbid_capabilities: BTreeSet::new(),
        }
    }
}

/// M16 in-RAM columnar compression mode (`[Compressed]` / `[Compressed(FoR)]` / `[Compressed(Delta)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CompressMode {
    Auto,
    FoR,
    Delta,
}

/// M23 guard-page layout policy (`[HardenedGuard]` vs `[DeterministicAddr]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum GuardMode {
    #[default]
    Default,
    Hardened,
    Deterministic,
}

/// M24 static sub-word bitfield slot inside a fused 64-bit physical word column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FusedBitSlot {
    pub group: String,
    pub word_phys_idx: usize,
    pub bit_offset: u8,
    pub bit_width: u8,
}

/// M24 fused 64-bit word column group descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FusedWordGroup {
    pub name: String,
    pub phys_col_idx: usize,
    pub total_bits: u8,
    pub members: Vec<String>,
}

/// M8 SMT-verified pipeline physical page overlay group for dead-after-wave `[Scratch]` columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayAliasGroup {
    pub group_id: usize,
    /// `(region_name, col_name, first_wave, last_wave, byte_size)` members sharing physical pages.
    pub members: Vec<(String, String, usize, usize, u64)>,
    pub shared_bytes: u64,
    pub saved_bytes: u64,
}

/// F17 verified live schema evolution descriptor (`migrate region Old -> New`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirMigration {
    pub from_region: String,
    pub to_region: String,
    pub ast_index: usize,
}

/// `F2`/`U3` polyhedral pipeline wave fusion group descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FusedWaveGroup {
    pub start_wave: usize,
    pub end_wave: usize,
    pub pipeline_region_param: String,
    pub stage_calls: Vec<ExprId>,
}

#[derive(Debug, Clone)]
pub struct DirColumn {
    pub name: String,
    pub ty: TypeRef,
    pub is_tmr: bool,
    pub align: u32,
    pub from_schema: Option<String>,
    /// Physical SoA column index (`0..physical_col_count`), or `None` for zero-storage `derived` columns (`M15`).
    pub physical_index: Option<usize>,
    /// `[CascadeFrom(Parent)]` foreign-key parent region name (`M3`).
    pub cascade_from: Option<String>,
    /// Algebraic expression for `derived` virtual columns (`M15`).
    pub derived_expr: Option<ExprId>,
    /// Transitive set of physical column names read by `derived_expr` (`M15`).
    pub derived_deps: BTreeSet<String>,
    /// M21 cold-column lazy demand residency (`[Cold]`).
    pub is_cold: bool,
    /// M9 1-bit packed `bool` bitset column (`[BitPacked]`).
    pub is_bitpacked: bool,
    /// M9/M24 narrow integer bit width (`[PackedBits(W)]`, `1..=64`).
    pub packed_bits: Option<u8>,
    /// M16 in-RAM columnar compression mode (`[Compressed]`).
    pub compress_mode: Option<CompressMode>,
    /// M24 fused sub-word bitfield slot inside a shared 64-bit word (`[FuseBits(Group)]`).
    pub fuse_group: Option<FusedBitSlot>,
    /// M9 AoSoA tile width (e.g. `16` for `[AoSoA(16)]`).
    pub aosoa_tile: Option<u32>,
    /// M8 pipeline-overlayable transient scratch column (`[Scratch]`).
    pub is_scratch: bool,
    /// M20 hardware L2 cache pinning hint (`[PinL2]`).
    pub is_pin_l2: bool,
    /// M20 hardware TCM / SRAM scratchpad placement (`[Tcm]`).
    pub is_tcm: bool,
    /// M7 Intel MPK / PKU protection domain flag (`[Mpk]`).
    pub is_mpk_protected: bool,
    /// `F14` differentiable float column flag (`[Diff]`).
    pub is_diff: bool,
    /// `F14` synthesized shadow adjoint column name (e.g. `"__dk_grad_<Col>"`).
    pub diff_grad_col: Option<String>,
    /// `F14` marks a synthesized shadow adjoint `DirColumn` back to its primal column name.
    pub is_synthesized_grad_for: Option<String>,
    /// `F22` CRDT semilattice column merge specifier (`lattice(Kind, ...)`).
    pub lattice_spec: Option<LatticeColSpec>,
    /// `R046` zero-runtime-cost verification-only `ghost` column (`physical_index == None`).
    pub is_ghost: bool,
}

impl DirColumn {
    /// Returns `true` if this column has zero physical storage (`derived` or `ghost`).
    pub fn is_virtual(&self) -> bool {
        self.derived_expr.is_some() || self.is_ghost
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StackPromotionKind {
    /// Non-escaping local monotonic/frame micro-region (<= 64 slots) never passed to callees:
    /// lowered to a plain C stack struct with direct column arrays (register/scalar-replaceable).
    StackArrays,
    /// Non-escaping local micro-region (<= 64 slots) with `Destroy` or passed to non-escaping
    /// callees: lowered to `DkRegion` backed by a 64-byte aligned stack buffer (zero `mmap`/`VirtualAlloc`).
    StackDkRegion,
}

#[derive(Debug, Clone)]
pub struct DirRegion {
    pub name: String,
    pub is_variant: bool,
    pub variant_cases: Vec<String>,
    pub capacity: u32,
    pub is_static: bool,
    pub is_monotonic: bool,
    pub is_explicit_monotonic: bool,
    pub is_inferred_monotonic: bool,
    pub is_frame: bool,
    pub is_strict_epoch: bool,
    pub is_page_flip: bool,
    pub is_owned_island: bool,
    pub is_snapshot: bool,
    pub is_interned: bool,
    pub is_append_delta: bool,
    pub delta_capacity: Option<u32>,
    pub has_cascade_cols: bool,
    /// M6 temporal phase binding (`region R[Cap] in Phase.Stage`).
    pub phase_decl: Option<String>,
    pub phase_stage: Option<String>,
    pub phase_order: Option<u32>,
    /// M10 / M22 persistent & shared-memory region flags + deterministic schema hash.
    pub is_persistent: bool,
    pub is_shared_mem: bool,
    pub is_shared_cap: bool,
    pub schema_hash_u64: u64,
    /// M23 guard-page layout policy (`[HardenedGuard]` / `[DeterministicAddr]`).
    pub guard_mode: GuardMode,
    /// M7 hardware-fused capability memory flags (`[Mpk]` / `[Mte]`).
    pub is_mpk: bool,
    pub is_mte: bool,
    /// M20 / U7 cache-set coloring, L2/TCM pinning, huge pages, and AoSoA-16 tile width.
    pub is_cache_colored: bool,
    pub cache_color_stride: u32,
    pub is_pin_l2: bool,
    pub is_tcm: bool,
    pub is_huge_pages: bool,
    pub aosoa_tile_width: Option<u32>,
    /// M24 fused 64-bit word groups on this region.
    pub fused_word_groups: Vec<FusedWordGroup>,
    pub is_resizable: bool,
    pub resizable_max_capacity: Option<u32>,
    pub is_tmr: bool,
    pub is_gpu: bool,
    pub is_scrambled: bool,
    pub scrub_period: Option<String>,
    /// `F22` CRDT replicated region flag (`[Replicated]`).
    pub is_replicated: bool,
    /// `F19` static tensor shape dimensions (`[Shape(D0, D1, ...)]`).
    pub tensor_shape: Option<Vec<u32>>,
    pub included_schemas: BTreeSet<String>,
    pub columns: Vec<DirColumn>,
}

impl DirRegion {
    pub fn has_schema(&self, schema: &str) -> bool {
        self.included_schemas.contains(schema)
    }

    pub fn column_index(&self, col_name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == col_name)
    }

    pub fn physical_col_index(&self, col_name: &str) -> Option<usize> {
        self.columns
            .iter()
            .find(|c| c.name == col_name)
            .and_then(|c| c.physical_index)
    }

    pub fn physical_col_count(&self) -> usize {
        self.columns
            .iter()
            .filter_map(|c| c.physical_index)
            .collect::<BTreeSet<_>>()
            .len()
    }

    pub fn physical_columns(&self) -> impl Iterator<Item = &DirColumn> {
        self.columns.iter().filter(|c| c.physical_index.is_some())
    }

    pub fn is_derived_column(&self, col_name: &str) -> bool {
        self.columns
            .iter()
            .any(|c| c.name == col_name && c.derived_expr.is_some())
    }
}

/// Resolves a top-level foreign-key column type (`Id<R>`, `Id<R>?`, `ProvenId<R>`,
/// `OwnedId<R, ...>`, or an alias thereof) to its concrete target region name `R`.
/// Returns `None` for non-handle types and for `Result` (`T ! E`) types, whose
/// runtime layout is not a bare 4-byte `DkId`.
pub fn fk_target_region_of_type(ty: &TypeRef, type_aliases: &[TypeAliasDecl]) -> Option<String> {
    let mut cur = ty.clone();
    let mut visited = BTreeSet::new();
    while cur.unit.is_none() && cur.error_ty.is_none() {
        let Some(alias) = type_aliases.iter().find(|a| a.name == cur.name) else {
            break;
        };
        if !visited.insert(cur.name.clone()) {
            return None;
        }
        cur = alias.base_ty.clone();
    }
    if cur.error_ty.is_some() {
        return None;
    }
    if !matches!(cur.name.as_str(), "Id" | "ProvenId" | "OwnedId") {
        return None;
    }
    let raw_unit = cur.unit.as_deref()?.trim();
    let region_part = if cur.name == "OwnedId" {
        raw_unit.split_once(',').map_or(raw_unit, |(r, _)| r).trim()
    } else {
        raw_unit
    };
    if region_part.is_empty() {
        return None;
    }
    let mut reg_name = region_part.to_string();
    let mut reg_seen = BTreeSet::new();
    while let Some(alias) = type_aliases.iter().find(|a| a.name == reg_name) {
        if !reg_seen.insert(reg_name.clone()) {
            break;
        }
        if alias.base_ty.unit.is_none() && alias.base_ty.error_ty.is_none() {
            reg_name = alias.base_ty.name.clone();
        } else {
            break;
        }
    }
    Some(reg_name)
}

/// Returns the deterministic list of logical column indices in `region.columns` whose type is
/// a direct physical foreign-key handle (`Id<target>`, `Id<target>?`, etc.) targeting `target_region`.
pub fn region_fk_col_indices(
    region: &DirRegion,
    target_region: &str,
    type_aliases: &[TypeAliasDecl],
) -> Vec<usize> {
    region
        .columns
        .iter()
        .enumerate()
        .filter_map(|(idx, col)| {
            (col.physical_index.is_some()
                && fk_target_region_of_type(&col.ty, type_aliases).as_deref()
                    == Some(target_region))
            .then_some(idx)
        })
        .collect()
}

/// Returns the deterministic list of **physical** SoA column indices (`DkColMapping` index)
/// in `region` whose type is a direct foreign-key handle targeting `target_region`.
pub fn region_fk_physical_col_indices(
    region: &DirRegion,
    target_region: &str,
    type_aliases: &[TypeAliasDecl],
) -> Vec<usize> {
    region
        .columns
        .iter()
        .filter_map(|col| {
            let phys = col.physical_index?;
            (fk_target_region_of_type(&col.ty, type_aliases).as_deref() == Some(target_region))
                .then_some(phys)
        })
        .collect()
}

fn type_ref_mentions_fk(
    ty: &TypeRef,
    target_region: &str,
    structs: &[StructDecl],
    type_aliases: &[TypeAliasDecl],
    visited_structs: &mut BTreeSet<String>,
    visited_aliases: &mut BTreeSet<String>,
) -> bool {
    if let Some(err_ty) = &ty.error_ty {
        let mut ok_part = ty.clone();
        ok_part.error_ty = None;
        return type_ref_mentions_fk(
            &ok_part,
            target_region,
            structs,
            type_aliases,
            visited_structs,
            visited_aliases,
        ) || type_ref_mentions_fk(
            err_ty,
            target_region,
            structs,
            type_aliases,
            visited_structs,
            visited_aliases,
        );
    }
    if fk_target_region_of_type(ty, type_aliases).as_deref() == Some(target_region) {
        return true;
    }
    if ty.unit.is_none() {
        if let Some(alias) = type_aliases.iter().find(|a| a.name == ty.name) {
            if visited_aliases.insert(ty.name.clone()) {
                let hit = type_ref_mentions_fk(
                    &alias.base_ty,
                    target_region,
                    structs,
                    type_aliases,
                    visited_structs,
                    visited_aliases,
                );
                visited_aliases.remove(&ty.name);
                return hit;
            }
            return false;
        }
        if let Some(st) = structs.iter().find(|s| s.name == ty.name) {
            if visited_structs.insert(st.name.clone()) {
                let hit = st.fields.iter().any(|f| {
                    type_ref_mentions_fk(
                        &f.ty,
                        target_region,
                        structs,
                        type_aliases,
                        visited_structs,
                        visited_aliases,
                    )
                });
                visited_structs.remove(&st.name);
                return hit;
            }
        }
    }
    false
}

/// Returns `true` if `ty` embeds a handle to `target_region` inside a `struct` or `Result`
/// (which cannot be remapped as a flat `DkFkColRef` column during quiescent compaction).
pub fn type_contains_nested_fk(
    ty: &TypeRef,
    target_region: &str,
    structs: &[StructDecl],
    type_aliases: &[TypeAliasDecl],
) -> bool {
    if fk_target_region_of_type(ty, type_aliases).as_deref() == Some(target_region) {
        return false;
    }
    let mut visited_structs = BTreeSet::new();
    let mut visited_aliases = BTreeSet::new();
    type_ref_mentions_fk(
        ty,
        target_region,
        structs,
        type_aliases,
        &mut visited_structs,
        &mut visited_aliases,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColumnAccess {
    Read,
    Write,
    Spawn,
    Destroy,
}

impl ColumnAccess {
    pub fn is_structural(self) -> bool {
        matches!(self, Self::Spawn | Self::Destroy)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ColumnEffect {
    pub region: String,
    pub column: String,
    pub access: ColumnAccess,
}

impl ColumnEffect {
    /// Returns true if `self` and `other` cannot safely execute concurrently.
    pub fn conflicts_with(&self, other: &Self) -> bool {
        if self.region != other.region {
            return false;
        }
        if self.access.is_structural() || other.access.is_structural() {
            return true;
        }
        if self.column != other.column && self.column != "*" && other.column != "*" {
            return false;
        }
        matches!(self.access, ColumnAccess::Write) || matches!(other.access, ColumnAccess::Write)
    }
}

#[derive(Debug, Clone)]
pub struct CallEdge {
    pub callee: String,
    /// Maps callee region/schema names (e.g., `Kinematics1D`) to caller concrete region (`Drones`).
    pub region_remap: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct DirFn {
    pub name: String,
    pub is_vectorize: bool,
    pub is_hot: bool,
    pub is_seal_logic: bool,
    pub is_todo: bool,
    /// `F14` reverse-mode differentiable function flag (`[Diff]`).
    pub is_diff_fn: bool,
    /// `R046` zero-runtime-cost verification-only `ghost` function flag.
    pub is_ghost: bool,
    pub capabilities: BTreeSet<String>,
    pub inferred_effects: BTreeSet<ColumnEffect>,
    /// U1 write-only streaming columns (`WriteMask \ ReadMask`) per dense `foreach` `StmtId`.
    pub stream_write_cols: BTreeMap<StmtId, BTreeSet<(String, String)>>,
    /// `R031` loops proven safe for SIMD `#pragma` emission.
    pub vectorizable_loops: BTreeSet<StmtId>,
    pub ast_index: usize,
}

impl DirFn {
    /// Returns `true` if neither this function nor any transitive callee performs
    /// structural mutations (`Spawn` / `Destroy`) on `region_name`.
    pub fn is_structurally_frozen(&self, region_name: &str) -> bool {
        !self
            .inferred_effects
            .iter()
            .any(|e| e.region == region_name && e.access.is_structural())
    }

    /// Returns `true` if neither this function nor any transitive callee performs
    /// `Destroy` (`S-(R)`) on `region_name`.
    pub fn is_destroy_free(&self, region_name: &str) -> bool {
        !self
            .inferred_effects
            .iter()
            .any(|e| e.region == region_name && e.access == ColumnAccess::Destroy)
    }
}

#[derive(Debug, Clone)]
pub struct DirPipeline {
    pub name: String,
    /// Parallel execution waves computed by Kahn's topological sort over step footprints.
    pub waves: Vec<Vec<usize>>,
    pub step_labels: Vec<String>,
    pub step_effects: Vec<BTreeSet<ColumnEffect>>,
    /// Automatic post-wave `[CascadeFrom]` orphan sweeps (`M3`):
    /// `wave_idx -> Vec<(child_param_name, fk_physical_col_idx, parent_param_name)>`.
    pub post_wave_cascades: BTreeMap<usize, Vec<(String, usize, String)>>,
    /// M8 SMT-verified pipeline physical page overlay groups for dead-after-wave `[Scratch]` columns.
    pub overlay_groups: Vec<OverlayAliasGroup>,
    /// `F2`/`U3` polyhedral fused single-pass pipeline wave groups.
    pub fused_wave_groups: Vec<FusedWaveGroup>,
    pub ast_index: usize,
}

#[derive(Debug, Clone)]
pub struct DirModule {
    pub namespace: String,
    pub policy: DirPolicy,
    pub enum_index: BTreeMap<String, usize>,
    pub variant_tag_enums: BTreeMap<String, Vec<String>>,
    pub type_aliases: BTreeMap<String, refinement::ResolvedTypeAlias>,
    pub protocols: BTreeMap<String, protocol::ProtocolInfo>,
    /// M6 declared temporal phases: `PhaseName -> ordered Stage names`.
    pub phases: BTreeMap<String, Vec<String>>,
    pub struct_index: BTreeMap<String, usize>,
    pub wire_layouts: BTreeMap<String, wire::WireLayout>,
    pub interface_index: BTreeMap<String, usize>,
    pub regions: Vec<DirRegion>,
    pub region_index: BTreeMap<String, usize>,
    pub functions: Vec<DirFn>,
    pub fn_index: BTreeMap<String, usize>,
    pub impl_method_effects: BTreeMap<String, BTreeSet<ColumnEffect>>,
    pub pipelines: Vec<DirPipeline>,
    pub pipeline_index: BTreeMap<String, usize>,
    /// F17 validated `migrate region Old -> New` schema evolutions.
    pub migrations: Vec<DirMigration>,
    /// `F7` multi-region & extended `query |>` execution plans keyed by `ExprId`.
    pub multi_query_plans: BTreeMap<ExprId, MultiRegionQueryPlan>,
    /// `F19` statically verified `einsum` contraction plans keyed by `ExprId`.
    pub einsum_plans: BTreeMap<ExprId, EinsumPlan>,
    /// `F14` reverse-mode autodiff function plans keyed by function name.
    pub autodiff_fn_plans: BTreeMap<String, AutoDiffFnPlan>,
    pub const_values: BTreeMap<String, comptime::ConstValue>,
    pub comptime_branches: BTreeMap<StmtId, bool>,
    pub local_const_values: BTreeMap<StmtId, (comptime::ConstValue, TypeRef)>,
    pub expr_types: BTreeMap<ExprId, TypeRef>,
    pub resolved_struct_lits: BTreeMap<ExprId, String>,
    pub stack_promoted_locals: BTreeMap<StmtId, StackPromotionKind>,
    /// Computed M4 `WriteMask` (bit per physical column index) for each `Stmt::Snapshot`.
    pub snapshot_write_masks: BTreeMap<StmtId, u64>,
    pub mono_module: Option<Module>,
    pub bck_holes: Vec<bck_check::BckHoleInfo>,
    pub ast_sha256: String,
}

fn lower_clean_bck_to_dir(module: &Module, diags: &mut DiagnosticBag) -> DirModule {
    let bck_out = bck_check::check_bck_module_full(module, diags);
    validate_module_policy(module, diags);
    let mut policy = parse_policy(module);
    match module.profile {
        Some(ExecProfile::Freestanding) => {
            policy.environment = "Std.Env.Freestanding".to_string();
            policy.no_dynamic_growth = true;
        }
        Some(ExecProfile::Systems) => {
            policy.environment = "Std.Env.Sys".to_string();
        }
        Some(ExecProfile::App) => {
            policy.environment = "Std.Env.App".to_string();
        }
        Some(ExecProfile::Script) => {
            policy.environment = "Std.Env.Script".to_string();
        }
        None => {
            if module.namespace.is_empty() {
                policy.environment = "Std.Env.Script".to_string();
            }
        }
    }

    let mut alias_diags = DiagnosticBag::new();
    let type_aliases = refinement::resolve_type_aliases(module, &mut alias_diags);

    let mut enum_index = BTreeMap::new();
    for (idx, en) in module.enums.iter().enumerate() {
        enum_index.entry(en.name.clone()).or_insert(idx);
    }

    let mut struct_index = BTreeMap::new();
    for (idx, st) in module.structs.iter().enumerate() {
        struct_index.entry(st.name.clone()).or_insert(idx);
    }

    let mut interface_index = BTreeMap::new();
    for (idx, iface) in module.interfaces.iter().enumerate() {
        interface_index.entry(iface.name.clone()).or_insert(idx);
    }

    let mut functions = Vec::with_capacity(module.functions.len());
    let mut fn_index = BTreeMap::new();
    for (ast_index, func) in module.functions.iter().enumerate() {
        let is_vectorize = has_attr(&func.attrs, "Vectorize") || has_attr(&func.attrs, "vectorize");
        let is_hot = has_attr(&func.attrs, "Hot") || has_attr(&func.attrs, "hot");
        let is_seal_logic = has_attr(&func.attrs, "SealLogic");
        let is_diff_fn = has_attr(&func.attrs, "Diff");
        let is_todo = matches!(func.body, FnBody::Todo);
        let mut capabilities = extract_capabilities(&func.attrs);
        if let Some(fmeta) = module.arena.bck_fn_meta.get(&func.name) {
            for cap in &fmeta.using_caps {
                capabilities.insert(cap.clone());
            }
        }
        let f_idx = functions.len();
        fn_index.entry(func.name.clone()).or_insert(f_idx);
        functions.push(DirFn {
            name: func.name.clone(),
            is_vectorize,
            is_hot,
            is_seal_logic,
            is_todo,
            is_diff_fn,
            is_ghost: func.is_ghost,
            capabilities,
            inferred_effects: BTreeSet::new(),
            stream_write_cols: BTreeMap::new(),
            vectorizable_loops: BTreeSet::new(),
            ast_index,
        });
    }

    let regions = Vec::new();
    let pipelines = Vec::new();
    let ast_sha256 =
        compute_canonical_ast_sha256(module, &policy, &regions, &functions, &pipelines);

    DirModule {
        namespace: module.namespace.clone(),
        policy,
        enum_index,
        variant_tag_enums: BTreeMap::new(),
        type_aliases,
        protocols: BTreeMap::new(),
        phases: BTreeMap::new(),
        struct_index,
        wire_layouts: BTreeMap::new(),
        interface_index,
        regions,
        region_index: BTreeMap::new(),
        functions,
        fn_index,
        impl_method_effects: BTreeMap::new(),
        pipelines,
        pipeline_index: BTreeMap::new(),
        migrations: Vec::new(),
        multi_query_plans: BTreeMap::new(),
        einsum_plans: BTreeMap::new(),
        autodiff_fn_plans: BTreeMap::new(),
        const_values: bck_out.const_values,
        comptime_branches: BTreeMap::new(),
        local_const_values: BTreeMap::new(),
        expr_types: bck_out.expr_types,
        resolved_struct_lits: bck_out.resolved_struct_lits,
        stack_promoted_locals: BTreeMap::new(),
        snapshot_write_masks: BTreeMap::new(),
        mono_module: None,
        bck_holes: bck_out.holes,
        ast_sha256,
    }
}

fn module_has_bck_origin_decls(module: &Module) -> bool {
    !module.states.is_empty()
        || !module.variants.is_empty()
        || !module.effects.is_empty()
        || !module.verifies.is_empty()
        || !module.exports.is_empty()
        || module.profile.is_some()
        || !module.arena.bck_schema_meta.is_empty()
        || !module.arena.bck_fn_meta.is_empty()
        || !module.arena.bck_ret_meta.is_empty()
        || module
            .structs
            .iter()
            .any(|s| has_attr(&s.attrs, "__bck_origin_ns"))
        || module
            .functions
            .iter()
            .any(|f| has_attr(&f.attrs, "__bck_origin_ns"))
}

/// Lowers a parsed `Module` into `DirModule`, performing type indexing, schema
/// flattening, policy/capability verification, anti-abuse checks, interprocedural
/// column-effect propagation, `parallel` race verification, and `pipeline` wave scheduling.
pub fn lower_to_dir(module: &Module, diags: &mut DiagnosticBag) -> DirModule {
    if module.syntax_style == SyntaxStyle::Clean {
        return lower_clean_bck_to_dir(module, diags);
    }
    let mixed_bck_holes = if module_has_bck_origin_decls(module) {
        bck_check::check_bck_module(module, diags)
    } else {
        Vec::new()
    };
    let resolved_single = visibility::resolve_single_module_qualifiers(module, diags);
    let pre_mono = resolved_single.as_ref().unwrap_or(module);
    let mono_module = mono::monomorphize_module(pre_mono, diags).or(resolved_single);
    let module = mono_module.as_ref().unwrap_or(module);
    let mut alias_diags = DiagnosticBag::new();
    let type_aliases = refinement::resolve_type_aliases(module, &mut alias_diags);
    let protocols = protocol::validate_protocols(module, diags);
    let mut comptime = check::typecheck_module(module, diags);
    protocol::verify_protocol_usage(
        module,
        &protocols,
        &type_aliases,
        &comptime.branches,
        &comptime.expr_types,
        diags,
    );
    affine::verify_affine_usage(
        module,
        &type_aliases,
        &comptime.branches,
        &comptime.expr_types,
        diags,
    );
    span_escape::verify_span_escape(
        module,
        &type_aliases,
        &comptime.branches,
        &comptime.expr_types,
        diags,
    );
    let comptime_branches_owned = comptime.branches.clone();
    let comptime_branches = &comptime_branches_owned;
    validate_module_policy(module, diags);
    let policy = parse_policy(module);

    let mut enum_index = BTreeMap::new();
    for (idx, en) in module.enums.iter().enumerate() {
        if enum_index.insert(en.name.clone(), idx).is_some() {
            diags.error(
                "DK-E211",
                "type",
                format!("duplicate `enum` declaration `{}`", en.name),
                en.span,
            );
        }
    }

    let mut struct_index = BTreeMap::new();
    for (idx, st) in module.structs.iter().enumerate() {
        if struct_index.insert(st.name.clone(), idx).is_some() {
            diags.error(
                "DK-E211",
                "type",
                format!("duplicate `struct` declaration `{}`", st.name),
                st.span,
            );
        }
    }
    let wire_layouts = wire::validate_wire_structs(module, diags);

    let mut interface_index = BTreeMap::new();
    for (idx, iface) in module.interfaces.iter().enumerate() {
        if interface_index.insert(iface.name.clone(), idx).is_some() {
            diags.error(
                "DK-E211",
                "type",
                format!("duplicate `interface` declaration `{}`", iface.name),
                iface.span,
            );
        }
    }

    // Index declared `columns` schemas for flattening
    let mut schema_map: BTreeMap<&str, &[ColumnDecl]> = BTreeMap::new();
    for schema in &module.columns {
        if schema_map
            .insert(schema.name.as_str(), schema.columns.as_slice())
            .is_some()
        {
            diags.error(
                "DK-E212",
                "schema",
                format!("duplicate `columns` schema `{}`", schema.name),
                schema.span,
            );
        }
    }

    let phases = silicon::collect_phases(module, diags);

    // Flatten `include` directives and `variant region` cases into concrete SoA `DirRegion`s
    let mut regions = Vec::new();
    let mut region_index = BTreeMap::new();
    let mut variant_tag_enums: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for p in &module.regions {
        let is_static = has_attr(&p.attrs, "Static");
        let is_explicit_monotonic = has_attr(&p.attrs, "Monotonic");
        let is_frame = has_attr(&p.attrs, "Frame");
        let is_snapshot = has_attr(&p.attrs, "Snapshot");
        let is_interned = has_attr(&p.attrs, "Interned");
        let is_append_delta = has_attr(&p.attrs, "AppendDelta");
        let delta_capacity = parse_append_delta_capacity(&p.attrs, &comptime.const_values);
        let is_tmr = has_attr(&p.attrs, "Tmr");
        let is_strict_epoch = has_attr(&p.attrs, "StrictEpoch");
        let is_page_flip = has_attr(&p.attrs, "PageFlip");
        let is_owned_island = has_attr(&p.attrs, "OwnedIsland");
        let has_resizable_attr = has_attr(&p.attrs, "Resizable");
        let resizable_max_capacity = parse_resizable_max_capacity(&p.attrs, &comptime.const_values);
        let is_resizable = has_resizable_attr
            || (policy.environment == "Std.Env.App"
                && !policy.no_dynamic_growth
                && !is_static
                && !is_frame
                && !is_page_flip
                && !is_snapshot
                && !is_interned
                && !is_append_delta);
        let is_gpu = has_attr(&p.attrs, "Gpu");
        let is_scrambled = has_attr(&p.attrs, "Scrambled");
        let is_replicated = has_attr(&p.attrs, "Replicated");
        let scrub_period = attr_first_value(&p.attrs, "Scrub");

        let mut flat_cols = Vec::new();
        let mut col_types: BTreeMap<String, String> = BTreeMap::new();
        let mut included_schemas: BTreeSet<String> = BTreeSet::new();
        let mut variant_cases = Vec::new();
        let mut next_phys_idx: usize = 0;

        if p.is_variant {
            if p.cases.is_empty() {
                diags.error(
                    "DK-E216",
                    "variant",
                    format!(
                        "`variant region {}` must declare at least one `case` block",
                        p.name
                    ),
                    p.span,
                );
            }
            let tag_enum_name = format!("{}Tag", p.name);
            col_types.insert("Tag".to_string(), tag_enum_name.clone());
            flat_cols.push(DirColumn {
                name: "Tag".to_string(),
                ty: TypeRef {
                    name: tag_enum_name,
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: p.span,
                },
                is_tmr,
                align: 64,
                from_schema: None,
                physical_index: Some(next_phys_idx),
                cascade_from: None,
                derived_expr: None,
                derived_deps: BTreeSet::new(),
                is_cold: false,
                is_bitpacked: false,
                packed_bits: None,
                compress_mode: None,
                fuse_group: None,
                aosoa_tile: None,
                is_scratch: false,
                is_pin_l2: false,
                is_tcm: false,
                is_mpk_protected: false,
                is_diff: false,
                diff_grad_col: None,
                is_synthesized_grad_for: None,
                lattice_spec: None,
                is_ghost: false,
            });
            next_phys_idx += 1;
        }

        for member in &p.members {
            match member {
                RegionMember::Include { schema, span } => {
                    if let Some(cols) = schema_map.get(schema.as_str()) {
                        included_schemas.insert(schema.clone());
                        for c in *cols {
                            if col_types.contains_key(&c.name) {
                                diags.error(
                                    "DK-E214",
                                    "schema",
                                    format!(
                                        "duplicate column `{}` in region `{}` via `include {}` (zero silent shadowing)",
                                        c.name, p.name, schema
                                    ),
                                    *span,
                                );
                                continue;
                            }
                            col_types.insert(c.name.clone(), c.ty.format_dekker());
                            let phys = if c.derived_expr.is_some() || c.is_ghost {
                                None
                            } else {
                                let i = next_phys_idx;
                                next_phys_idx += 1;
                                Some(i)
                            };
                            flat_cols.push(DirColumn {
                                name: c.name.clone(),
                                ty: c.ty.clone(),
                                is_tmr: c.derived_expr.is_none()
                                    && !c.is_ghost
                                    && (is_tmr || has_attr(&c.attrs, "Tmr")),
                                align: parse_align_attr(&c.attrs).unwrap_or(64),
                                from_schema: Some(schema.clone()),
                                physical_index: phys,
                                cascade_from: attr_first_value(&c.attrs, "CascadeFrom"),
                                derived_expr: c.derived_expr,
                                derived_deps: BTreeSet::new(),
                                is_cold: false,
                                is_bitpacked: false,
                                packed_bits: None,
                                compress_mode: None,
                                fuse_group: None,
                                aosoa_tile: None,
                                is_scratch: false,
                                is_pin_l2: false,
                                is_tcm: false,
                                is_mpk_protected: false,
                                is_diff: has_attr(&c.attrs, "Diff"),
                                diff_grad_col: None,
                                is_synthesized_grad_for: None,
                                lattice_spec: c.lattice_spec.clone(),
                                is_ghost: c.is_ghost,
                            });
                        }
                    } else {
                        diags.error(
                            "DK-E213",
                            "schema",
                            format!(
                                "unknown `columns` schema `{}` included in region `{}`",
                                schema, p.name
                            ),
                            *span,
                        );
                    }
                }
                RegionMember::Column(c) => {
                    if col_types.contains_key(&c.name) {
                        diags.error(
                            "DK-E214",
                            "schema",
                            format!("duplicate column `{}` in region `{}`", c.name, p.name),
                            c.span,
                        );
                        continue;
                    }
                    col_types.insert(c.name.clone(), c.ty.format_dekker());
                    let phys = if c.derived_expr.is_some() || c.is_ghost {
                        None
                    } else {
                        let i = next_phys_idx;
                        next_phys_idx += 1;
                        Some(i)
                    };
                    flat_cols.push(DirColumn {
                        name: c.name.clone(),
                        ty: c.ty.clone(),
                        is_tmr: c.derived_expr.is_none()
                            && !c.is_ghost
                            && (is_tmr || has_attr(&c.attrs, "Tmr")),
                        align: parse_align_attr(&c.attrs).unwrap_or(64),
                        from_schema: None,
                        physical_index: phys,
                        cascade_from: attr_first_value(&c.attrs, "CascadeFrom"),
                        derived_expr: c.derived_expr,
                        derived_deps: BTreeSet::new(),
                        is_cold: false,
                        is_bitpacked: false,
                        packed_bits: None,
                        compress_mode: None,
                        fuse_group: None,
                        aosoa_tile: None,
                        is_scratch: false,
                        is_pin_l2: false,
                        is_tcm: false,
                        is_mpk_protected: false,
                        is_diff: has_attr(&c.attrs, "Diff"),
                        diff_grad_col: None,
                        is_synthesized_grad_for: None,
                        lattice_spec: c.lattice_spec.clone(),
                        is_ghost: c.is_ghost,
                    });
                }
            }
        }

        if p.is_variant {
            let mut seen_cases: BTreeSet<String> = BTreeSet::new();
            for case_decl in &p.cases {
                if !seen_cases.insert(case_decl.name.clone()) {
                    diags.error(
                        "DK-E217",
                        "variant",
                        format!(
                            "duplicate variant case `{}` in `variant region {}`",
                            case_decl.name, p.name
                        ),
                        case_decl.span,
                    );
                    continue;
                }
                variant_cases.push(case_decl.name.clone());
                for member in &case_decl.members {
                    match member {
                        RegionMember::Include { schema, span } => {
                            if let Some(cols) = schema_map.get(schema.as_str()) {
                                included_schemas.insert(schema.clone());
                                for c in *cols {
                                    let ty_fmt = c.ty.format_dekker();
                                    if let Some(existing_ty) = col_types.get(&c.name) {
                                        if existing_ty != &ty_fmt {
                                            diags.error(
                                                "DK-E215",
                                                "variant",
                                                format!(
                                                    "conflicting column type for `{}` in case `{}` of `{}`: expected `{}`, found `{}` (Law 3: Type-Stable Memory)",
                                                    c.name, case_decl.name, p.name, existing_ty, ty_fmt
                                                ),
                                                *span,
                                            );
                                        }
                                        continue;
                                    }
                                    col_types.insert(c.name.clone(), ty_fmt);
                                    let phys = if c.derived_expr.is_some() || c.is_ghost {
                                        None
                                    } else {
                                        let i = next_phys_idx;
                                        next_phys_idx += 1;
                                        Some(i)
                                    };
                                    flat_cols.push(DirColumn {
                                        name: c.name.clone(),
                                        ty: c.ty.clone(),
                                        is_tmr: c.derived_expr.is_none()
                                            && !c.is_ghost
                                            && (is_tmr || has_attr(&c.attrs, "Tmr")),
                                        align: parse_align_attr(&c.attrs).unwrap_or(64),
                                        from_schema: Some(schema.clone()),
                                        physical_index: phys,
                                        cascade_from: attr_first_value(&c.attrs, "CascadeFrom"),
                                        derived_expr: c.derived_expr,
                                        derived_deps: BTreeSet::new(),
                                        is_cold: false,
                                        is_bitpacked: false,
                                        packed_bits: None,
                                        compress_mode: None,
                                        fuse_group: None,
                                        aosoa_tile: None,
                                        is_scratch: false,
                                        is_pin_l2: false,
                                        is_tcm: false,
                                        is_mpk_protected: false,
                                        is_diff: has_attr(&c.attrs, "Diff"),
                                        diff_grad_col: None,
                                        is_synthesized_grad_for: None,
                                        lattice_spec: c.lattice_spec.clone(),
                                        is_ghost: c.is_ghost,
                                    });
                                }
                            } else {
                                diags.error(
                                    "DK-E213",
                                    "schema",
                                    format!(
                                        "unknown `columns` schema `{}` included in case `{}`",
                                        schema, case_decl.name
                                    ),
                                    *span,
                                );
                            }
                        }
                        RegionMember::Column(c) => {
                            let ty_fmt = c.ty.format_dekker();
                            if let Some(existing_ty) = col_types.get(&c.name) {
                                if existing_ty != &ty_fmt {
                                    diags.error(
                                        "DK-E215",
                                        "variant",
                                        format!(
                                            "conflicting column type for `{}` in case `{}` of `{}`: expected `{}`, found `{}` (Law 3: Type-Stable Memory)",
                                            c.name, case_decl.name, p.name, existing_ty, ty_fmt
                                        ),
                                        c.span,
                                    );
                                }
                                continue;
                            }
                            col_types.insert(c.name.clone(), ty_fmt);
                            let phys = if c.derived_expr.is_some() || c.is_ghost {
                                None
                            } else {
                                let i = next_phys_idx;
                                next_phys_idx += 1;
                                Some(i)
                            };
                            flat_cols.push(DirColumn {
                                name: c.name.clone(),
                                ty: c.ty.clone(),
                                is_tmr: c.derived_expr.is_none()
                                    && !c.is_ghost
                                    && (is_tmr || has_attr(&c.attrs, "Tmr")),
                                align: parse_align_attr(&c.attrs).unwrap_or(64),
                                from_schema: None,
                                physical_index: phys,
                                cascade_from: attr_first_value(&c.attrs, "CascadeFrom"),
                                derived_expr: c.derived_expr,
                                derived_deps: BTreeSet::new(),
                                is_cold: false,
                                is_bitpacked: false,
                                packed_bits: None,
                                compress_mode: None,
                                fuse_group: None,
                                aosoa_tile: None,
                                is_scratch: false,
                                is_pin_l2: false,
                                is_tcm: false,
                                is_mpk_protected: false,
                                is_diff: has_attr(&c.attrs, "Diff"),
                                diff_grad_col: None,
                                is_synthesized_grad_for: None,
                                lattice_spec: c.lattice_spec.clone(),
                                is_ghost: c.is_ghost,
                            });
                        }
                    }
                }
            }
            variant_tag_enums.insert(format!("{}Tag", p.name), variant_cases.clone());
        }

        populate_derived_col_deps(&mut flat_cols, &module.arena);
        let has_cascade_cols = flat_cols.iter().any(|c| c.cascade_from.is_some());

        let idx = regions.len();
        if region_index.insert(p.name.clone(), idx).is_some() {
            diags.error(
                "DK-E211",
                "type",
                format!("duplicate `region` declaration `{}`", p.name),
                p.span,
            );
        }
        regions.push(DirRegion {
            name: p.name.clone(),
            is_variant: p.is_variant,
            variant_cases,
            capacity: if let Some(name) = &p.capacity_const {
                match comptime.const_values.get(name) {
                    Some(comptime::ConstValue::Int(value)) => match u32::try_from(*value) {
                        Ok(value) if value > 0 => value,
                        _ => {
                            diags.error(
                                "DK-E303",
                                "type",
                                format!(
                                    "region capacity constant `{name}` must fit a positive u32 value"
                                ),
                                p.span,
                            );
                            0
                        }
                    },
                    Some(comptime::ConstValue::Bool(_)) => {
                        diags.error(
                            "DK-E303",
                            "type",
                            format!("region capacity `{name}` must be an integer constant"),
                            p.span,
                        );
                        0
                    }
                    None => {
                        diags.error(
                            "DK-E303",
                            "type",
                            format!("unknown or invalid region capacity constant `{name}`"),
                            p.span,
                        );
                        0
                    }
                }
            } else {
                p.capacity
            },
            is_static,
            is_monotonic: is_explicit_monotonic || is_interned,
            is_explicit_monotonic,
            is_inferred_monotonic: false,
            is_frame,
            is_strict_epoch,
            is_page_flip,
            is_owned_island,
            is_snapshot,
            is_interned,
            is_append_delta,
            delta_capacity,
            has_cascade_cols,
            phase_decl: None,
            phase_stage: None,
            phase_order: None,
            is_persistent: false,
            is_shared_mem: false,
            is_shared_cap: false,
            schema_hash_u64: 0,
            guard_mode: GuardMode::Default,
            is_mpk: false,
            is_mte: false,
            is_cache_colored: true,
            cache_color_stride: 3,
            is_pin_l2: false,
            is_tcm: false,
            is_huge_pages: false,
            aosoa_tile_width: None,
            fused_word_groups: Vec::new(),
            is_resizable,
            resizable_max_capacity,
            is_tmr,
            is_gpu,
            is_scrambled,
            scrub_period,
            is_replicated,
            tensor_shape: None,
            included_schemas,
            columns: flat_cols,
        });
    }

    silicon::apply_region_silicon_attributes(
        module,
        &policy,
        &phases,
        &comptime.const_values,
        &region_index,
        &struct_index,
        &enum_index,
        &variant_tag_enums,
        &type_aliases,
        &mut regions,
        diags,
    );
    autodiff_tensor::apply_region_diff_and_shape_attrs(
        module,
        &comptime.const_values,
        &mut regions,
        diags,
    );
    silicon::validate_cross_phase_fks(module, &regions, &region_index, diags);
    let migrations =
        silicon::validate_migrations(module, &regions, &region_index, &type_aliases, diags);

    // Verify `implement Interface for Type` references declared interfaces
    for imp in &module.implements {
        if !interface_index.contains_key(&imp.interface_name) {
            diags.error(
                "DK-E220",
                "interface",
                format!(
                    "unknown interface `{}` in `implement` block",
                    imp.interface_name
                ),
                imp.span,
            );
        }
    }

    // Pass 0: Enforce canonical `camelCase` naming on parameters & locals (DK-E012)
    for iface in &module.interfaces {
        for m in &iface.methods {
            check_params_camel_case(&m.params, diags);
        }
    }
    for imp in &module.implements {
        for m in &imp.methods {
            check_params_camel_case(&m.params, diags);
            if let FnBody::Block(stmts) = &m.body {
                check_stmts_camel_case(stmts, &module.arena, comptime_branches, diags);
            }
        }
    }
    for func in &module.functions {
        if !module.arena.bck_fn_meta.contains_key(&func.name)
            && !has_attr(&func.attrs, "__bck_origin_ns")
        {
            check_params_camel_case(&func.params, diags);
            if let FnBody::Block(stmts) = &func.body {
                check_stmts_camel_case(stmts, &module.arena, comptime_branches, diags);
            }
        }
    }
    for lat in &module.lattices {
        check_params_camel_case(&lat.params, diags);
        if let FnBody::Block(stmts) = &lat.body {
            check_stmts_camel_case(stmts, &module.arena, comptime_branches, diags);
        }
    }
    if !module.visibility_resolved {
        for decl in &module.consts {
            if !is_canonical_pascal_case(&decl.name) {
                diags.error(
                    "DK-E012",
                    "naming",
                    format!(
                        "module constant `{}` must use canonical `PascalCase`",
                        decl.name
                    ),
                    decl.span,
                );
            }
        }
    }
    for pipe in &module.pipelines {
        check_params_camel_case(&pipe.params, diags);
    }

    // Pass 1: Direct intra-procedural effects, capability gates, anti-abuse checks & call graph
    let mut functions = Vec::new();
    let mut fn_index = BTreeMap::new();
    let mut fn_call_edges: Vec<Vec<CallEdge>> = Vec::new();
    let mut fn_param_regions: Vec<BTreeMap<String, String>> = Vec::new();

    for (ast_index, func) in module.functions.iter().enumerate() {
        let is_vectorize = has_attr(&func.attrs, "Vectorize");
        let is_hot = has_attr(&func.attrs, "Hot");
        let is_seal_logic = has_attr(&func.attrs, "SealLogic");
        let is_diff_fn = has_attr(&func.attrs, "Diff");
        let is_todo = matches!(func.body, FnBody::Todo);
        let capabilities = extract_capabilities(&func.attrs);

        check_callable_policy_and_seal(
            "function",
            &func.name,
            &func.attrs,
            &capabilities,
            &policy,
            func.span,
            diags,
        );

        if let FnBody::Block(stmts) = &func.body {
            check_builtin_capabilities(
                stmts,
                &module.arena,
                comptime_branches,
                &func.name,
                &capabilities,
                diags,
            );
        }

        let (direct_effects, call_edges, param_map) =
            infer_fn_direct_effects(func, module, comptime_branches, &regions);
        let f_idx = functions.len();
        if fn_index.insert(func.name.clone(), f_idx).is_some() {
            diags.error(
                "DK-E211",
                "type",
                format!("duplicate function `{}`", func.name),
                func.span,
            );
        }
        functions.push(DirFn {
            name: func.name.clone(),
            is_vectorize,
            is_hot,
            is_seal_logic,
            is_todo,
            is_diff_fn,
            is_ghost: func.is_ghost,
            capabilities,
            inferred_effects: direct_effects,
            stream_write_cols: BTreeMap::new(),
            vectorizable_loops: BTreeSet::new(),
            ast_index,
        });
        fn_call_edges.push(call_edges);
        fn_param_regions.push(param_map);
    }

    for lat in &module.lattices {
        let capabilities = extract_capabilities(&lat.attrs);
        check_callable_policy_and_seal(
            "lattice",
            &lat.name,
            &lat.attrs,
            &capabilities,
            &policy,
            lat.span,
            diags,
        );
        if let FnBody::Block(stmts) = &lat.body {
            check_builtin_capabilities(
                stmts,
                &module.arena,
                comptime_branches,
                &lat.name,
                &capabilities,
                diags,
            );
        }
    }

    let mut impl_method_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();
    let mut impl_method_calls: BTreeMap<String, Vec<CallEdge>> = BTreeMap::new();
    for imp in &module.implements {
        let imp_caps = extract_capabilities(&imp.attrs);
        check_callable_policy_and_seal(
            "implement",
            &format!("{} for {}", imp.interface_name, imp.target_ty),
            &imp.attrs,
            &imp_caps,
            &policy,
            imp.span,
            diags,
        );
        let target_ty = resolve_region_alias_name(&imp.target_ty, module);
        for method in &imp.methods {
            let capabilities = extract_capabilities(&method.attrs);
            check_callable_policy_and_seal(
                "method",
                &method.name,
                &method.attrs,
                &capabilities,
                &policy,
                method.span,
                diags,
            );
            let mut local_regions = BTreeMap::new();
            if region_index.contains_key(&target_ty) {
                local_regions.insert("self".to_string(), target_ty.clone());
            }
            let mut local_in_params = BTreeSet::new();
            for p in &method.params {
                if matches!(p.mode, dekker_front::ast::ParamMode::In) {
                    local_in_params.insert(p.name.clone());
                }
                let pname = refinement::unwrap_alias_type_ref(&p.ty, &type_aliases).name;
                if region_index.contains_key(&pname) {
                    local_regions.insert(p.name.clone(), pname);
                } else if let Some(wp) = method
                    .where_preds
                    .iter()
                    .find(|w| w.param == p.ty.name && w.is_has)
                {
                    local_regions.insert(p.name.clone(), wp.target.clone());
                }
            }
            let mut direct_effects = BTreeSet::new();
            let mut call_edges = Vec::new();
            if let FnBody::Block(stmts) = &method.body {
                check_builtin_capabilities(
                    stmts,
                    &module.arena,
                    comptime_branches,
                    &method.name,
                    &capabilities,
                    diags,
                );
                let mut cursor_region = BTreeMap::new();
                let ctx = EffectCtx {
                    module,
                    comptime_branches,
                    regions: &regions,
                    in_params: &local_in_params,
                };
                for &stmt_id in stmts {
                    collect_stmt_effects(
                        stmt_id,
                        ctx,
                        &mut local_regions,
                        &mut cursor_region,
                        &mut direct_effects,
                        &mut call_edges,
                    );
                }
            }
            let key = format!("{}.{}", target_ty, method.name);
            impl_method_effects
                .entry(key.clone())
                .or_default()
                .extend(direct_effects);
            impl_method_calls.entry(key).or_default().extend(call_edges);
        }
    }

    // Pass 2: Fixed-point interprocedural column-effect propagation across functions & implement methods
    let mut resolved_fn_effects: BTreeMap<String, BTreeSet<ColumnEffect>> = BTreeMap::new();
    for f in &functions {
        resolved_fn_effects.insert(f.name.clone(), f.inferred_effects.clone());
    }
    for (k, effs) in &impl_method_effects {
        resolved_fn_effects.insert(k.clone(), effs.clone());
    }
    let mut all_call_edges: Vec<(String, Vec<CallEdge>)> = functions
        .iter()
        .enumerate()
        .map(|(idx, f)| (f.name.clone(), fn_call_edges[idx].clone()))
        .collect();
    for (k, edges) in impl_method_calls {
        all_call_edges.push((k, edges));
    }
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
                        expand_mapped_column_effect(
                            &regions,
                            mapped_region,
                            &eff.column,
                            eff.access,
                            &mut expanded,
                        );
                        for propagated in expanded {
                            if caller_effs.is_none_or(|cur| !cur.contains(&propagated)) {
                                additions.push(propagated);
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
    for f in &mut functions {
        if let Some(effs) = resolved_fn_effects.get(&f.name) {
            f.inferred_effects = effs.clone();
        }
    }
    for (k, effs) in &mut impl_method_effects {
        if let Some(resolved) = resolved_fn_effects.get(k) {
            *effs = resolved.clone();
        }
    }

    // Pass 2b: P2.9 Wave 1 submodule hooks — compute AutoDiff/Einsum, Reduce/Channel/SIMD, and
    // CRDT effects (including `implement` methods) BEFORE `poly_effects` validates `DK-E504`
    // declared/interface contracts so `Merge`/`ZeroGrads`/`Grad`/`GradBackward`/`einsum` are exact.
    let (autodiff_fn_plans, einsum_plans) = autodiff_tensor::plan_autodiff_and_einsum_with_impls(
        module,
        &policy,
        &mut regions,
        &region_index,
        &type_aliases,
        &comptime.const_values,
        comptime_branches,
        &mut comptime.expr_types,
        &mut functions,
        &fn_index,
        &mut impl_method_effects,
        diags,
    );
    par_reduce_chan::analyze_reduce_chan_and_simd(
        module,
        &policy,
        &regions,
        &region_index,
        &type_aliases,
        &comptime.const_values,
        comptime_branches,
        &comptime.expr_types,
        &mut functions,
        diags,
    );
    crdt_perf::validate_crdt_regions_and_merges_with_impls(
        module,
        &policy,
        &mut regions,
        &region_index,
        &struct_index,
        &enum_index,
        &type_aliases,
        comptime_branches,
        &comptime.expr_types,
        &mut functions,
        &mut impl_method_effects,
        diags,
    );
    for f in &functions {
        resolved_fn_effects.insert(f.name.clone(), f.inferred_effects.clone());
    }
    for (k, effs) in &impl_method_effects {
        resolved_fn_effects.insert(k.clone(), effs.clone());
    }
    poly_effects::validate_declared_and_poly_effects(
        module,
        &regions,
        &region_index,
        &interface_index,
        &type_aliases,
        comptime_branches,
        &comptime.expr_types,
        &mut functions,
        &mut impl_method_effects,
        &mut resolved_fn_effects,
        diags,
    );
    for f in &functions {
        resolved_fn_effects.insert(f.name.clone(), f.inferred_effects.clone());
    }
    for (k, effs) in &impl_method_effects {
        resolved_fn_effects.insert(k.clone(), effs.clone());
    }

    // Pass 3: Verify every `parallel { S1; S2; ... }` block is column-disjoint (DK-E501)
    for (f_idx, dfn) in functions.iter().enumerate() {
        let func = &module.functions[dfn.ast_index];
        if let FnBody::Block(stmts) = &func.body {
            let in_params: BTreeSet<String> = func
                .params
                .iter()
                .filter(|p| matches!(p.mode, dekker_front::ast::ParamMode::In))
                .map(|p| p.name.clone())
                .collect();
            check_parallel_blocks(
                stmts,
                module,
                comptime_branches,
                &regions,
                &fn_param_regions[f_idx],
                &in_params,
                &resolved_fn_effects,
                diags,
            );
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if let FnBody::Block(stmts) = &method.body {
                let mut param_region = BTreeMap::new();
                let mut in_params = BTreeSet::new();
                param_region.insert("self".to_string(), imp.target_ty.clone());
                for p in &method.params {
                    if matches!(p.mode, dekker_front::ast::ParamMode::In) {
                        in_params.insert(p.name.clone());
                    }
                    let pname = refinement::unwrap_alias_type_ref(&p.ty, &type_aliases).name;
                    if regions.iter().any(|r| r.name == pname) {
                        param_region.insert(p.name.clone(), pname);
                    }
                }
                check_parallel_blocks(
                    stmts,
                    module,
                    comptime_branches,
                    &regions,
                    &param_region,
                    &in_params,
                    &resolved_fn_effects,
                    diags,
                );
            }
        }
    }

    // Pass 3b: Verify `switch` exhaustiveness over `enum` and synthesized `variant region` tags (DK-E320)
    let mut all_enum_variants: BTreeMap<String, Vec<String>> = variant_tag_enums.clone();
    for en in &module.enums {
        all_enum_variants.insert(
            en.name.clone(),
            en.variants.iter().map(|v| v.name.clone()).collect(),
        );
    }
    for func in &module.functions {
        if let FnBody::Block(stmts) = &func.body {
            check_switch_exhaustiveness(
                stmts,
                &module.arena,
                comptime_branches,
                &all_enum_variants,
                diags,
            );
        }
    }
    for lat in &module.lattices {
        if let FnBody::Block(stmts) = &lat.body {
            check_switch_exhaustiveness(
                stmts,
                &module.arena,
                comptime_branches,
                &all_enum_variants,
                diags,
            );
        }
    }
    for imp in &module.implements {
        for m in &imp.methods {
            if let FnBody::Block(stmts) = &m.body {
                check_switch_exhaustiveness(
                    stmts,
                    &module.arena,
                    comptime_branches,
                    &all_enum_variants,
                    diags,
                );
            }
        }
    }

    // Pass 4: Compute static dependency DAG & Kahn's topological waves for every `pipeline`
    let mut pipelines = Vec::new();
    let mut pipeline_index = BTreeMap::new();
    for (ast_index, pipe) in module.pipelines.iter().enumerate() {
        let pipe_caps = extract_capabilities(&pipe.attrs);
        check_callable_policy_and_seal(
            "pipeline",
            &pipe.name,
            &pipe.attrs,
            &pipe_caps,
            &policy,
            pipe.span,
            diags,
        );
        check_builtin_capabilities(
            &pipe.steps,
            &module.arena,
            comptime_branches,
            &pipe.name,
            &pipe_caps,
            diags,
        );
        let dir_pipe = schedule_pipeline(
            pipe,
            ast_index,
            module,
            comptime_branches,
            &regions,
            &resolved_fn_effects,
        );
        let p_idx = pipelines.len();
        if pipeline_index.insert(pipe.name.clone(), p_idx).is_some() {
            diags.error(
                "DK-E211",
                "type",
                format!("duplicate pipeline `{}`", pipe.name),
                pipe.span,
            );
        }
        pipelines.push(dir_pipe);
    }
    silicon::compute_pipeline_overlays(
        module,
        &regions,
        &region_index,
        &struct_index,
        &enum_index,
        &type_aliases,
        &mut pipelines,
    );
    let multi_query_plans = fusion_query::plan_pipeline_fusion_and_multi_queries(
        module,
        &policy,
        &regions,
        &region_index,
        &functions,
        &fn_index,
        &type_aliases,
        comptime_branches,
        &mut comptime.expr_types,
        &mut pipelines,
        diags,
    );

    // Pass 5: Automatic `[Monotonic]` inference for destroy-free non-`[Frame]` regions
    let mut destroyed_regions: BTreeSet<String> = BTreeSet::new();
    for effs in resolved_fn_effects.values() {
        for eff in effs {
            if eff.access == ColumnAccess::Destroy {
                destroyed_regions.insert(eff.region.clone());
            }
        }
    }
    for pipe in &pipelines {
        for step_effs in &pipe.step_effects {
            for eff in step_effs {
                if eff.access == ColumnAccess::Destroy {
                    destroyed_regions.insert(eff.region.clone());
                }
            }
        }
    }
    let has_unknown_destroy = destroyed_regions.contains("<unknown>");
    for r in &mut regions {
        if !r.is_frame
            && !r.is_explicit_monotonic
            && !r.is_strict_epoch
            && !r.is_page_flip
            && !r.is_owned_island
            && !r.is_snapshot
            && !r.is_interned
            && !r.is_append_delta
            && !r.has_cascade_cols
        {
            let is_destroyed = has_unknown_destroy
                || destroyed_regions.contains(&r.name)
                || r.included_schemas
                    .iter()
                    .any(|s| destroyed_regions.contains(s));
            if !is_destroyed {
                r.is_inferred_monotonic = true;
                r.is_monotonic = true;
            }
        }
    }

    // Pass 5b: Compute M4 `WriteMask` (bit per physical column) for every `Stmt::Snapshot`
    let mut snapshot_write_masks: BTreeMap<StmtId, u64> = BTreeMap::new();
    for (f_idx, dfn) in functions.iter().enumerate() {
        let func = &module.functions[dfn.ast_index];
        if let FnBody::Block(stmts) = &func.body {
            let in_params: BTreeSet<String> = func
                .params
                .iter()
                .filter(|p| matches!(p.mode, dekker_front::ast::ParamMode::In))
                .map(|p| p.name.clone())
                .collect();
            let mut local_regions = fn_param_regions[f_idx].clone();
            let mut cursor_regions = BTreeMap::new();
            collect_snapshot_write_masks(
                stmts,
                module,
                comptime_branches,
                &regions,
                &mut local_regions,
                &mut cursor_regions,
                &in_params,
                &resolved_fn_effects,
                &mut snapshot_write_masks,
            );
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if let FnBody::Block(stmts) = &method.body {
                let mut local_regions = BTreeMap::new();
                let mut cursor_regions = BTreeMap::new();
                let mut in_params = BTreeSet::new();
                local_regions.insert("self".to_string(), imp.target_ty.clone());
                for p in &method.params {
                    if matches!(p.mode, dekker_front::ast::ParamMode::In) {
                        in_params.insert(p.name.clone());
                    }
                    let pname = refinement::unwrap_alias_type_ref(&p.ty, &type_aliases).name;
                    if regions.iter().any(|r| r.name == pname) {
                        local_regions.insert(p.name.clone(), pname);
                    }
                }
                collect_snapshot_write_masks(
                    stmts,
                    module,
                    comptime_branches,
                    &regions,
                    &mut local_regions,
                    &mut cursor_regions,
                    &in_params,
                    &resolved_fn_effects,
                    &mut snapshot_write_masks,
                );
            }
        }
    }

    // Pass 5c: U1 write-only streaming columns for dense `foreach` loops
    silicon::compute_stream_write_cols(
        module,
        comptime_branches,
        &regions,
        &mut functions,
        &resolved_fn_effects,
        &type_aliases,
    );

    // Pass 6: Static Escape-to-Stack Analysis (M13)
    let stack_promo_ctx = StackPromoCtx {
        module,
        policy: &policy,
        regions: &regions,
        region_index: &region_index,
        struct_index: &struct_index,
        enum_index: &enum_index,
        type_aliases: &type_aliases,
        functions: &functions,
        fn_index: &fn_index,
        comptime_branches,
    };
    let stack_promoted_locals = analyze_stack_promoted_locals(&stack_promo_ctx);

    let ast_sha256 =
        compute_canonical_ast_sha256(module, &policy, &regions, &functions, &pipelines);

    DirModule {
        namespace: module.namespace.clone(),
        policy,
        enum_index,
        variant_tag_enums,
        type_aliases,
        protocols,
        phases,
        struct_index,
        wire_layouts,
        interface_index,
        regions,
        region_index,
        functions,
        fn_index,
        impl_method_effects,
        pipelines,
        pipeline_index,
        migrations,
        multi_query_plans,
        einsum_plans,
        autodiff_fn_plans,
        const_values: comptime.const_values,
        comptime_branches: comptime.branches,
        local_const_values: comptime.local_const_values,
        expr_types: comptime.expr_types,
        resolved_struct_lits: comptime.resolved_struct_lits,
        stack_promoted_locals,
        snapshot_write_masks,
        mono_module,
        bck_holes: mixed_bck_holes,
        ast_sha256,
    }
}

/// Emits a token-compressed `dekker context` Semantic Skeleton (Spec Section 10.4):
/// strips function bodies while preserving policy, enums, structs, interfaces, flattened
/// Region layouts, transitive `reads`/`writes`/`mutates_layout` footprints, Kahn pipeline
/// wave schedules, contracts, and `claim` blocks.
pub fn emit_context_skeleton(module: &Module, dir: &DirModule) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// dekker context skeleton (v0.2.0)");
    let _ = writeln!(out, "// ast_sha256: {}", dir.ast_sha256);
    if !module.policy.is_empty() {
        out.push_str("[ModulePolicy(");
        for (i, arg) in module.policy.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            if let Some(k) = &arg.key {
                let _ = write!(out, "{} = {}", k, arg.value);
            } else {
                out.push_str(&arg.value);
            }
        }
        out.push_str(")]\n");
    }
    let _ = writeln!(out, "namespace {};\n", dir.namespace);

    for en in &module.enums {
        let backing = en
            .backing_ty
            .as_ref()
            .map(|b| format!(" : {}", b))
            .unwrap_or_default();
        let vars: Vec<String> = en
            .variants
            .iter()
            .map(|v| match v.value {
                Some(n) => format!("{} = {}", v.name, n),
                None => v.name.clone(),
            })
            .collect();
        let _ = writeln!(out, "enum {}{} {{ {} }}", en.name, backing, vars.join(", "));
    }

    for st in &module.structs {
        let wire = if st.is_wire { "wire " } else { "" };
        let _ = writeln!(out, "{}struct {} {{", wire, st.name);
        for f in &st.fields {
            let _ = writeln!(out, "    {} {};", f.ty.format_dekker(), f.name);
        }
        out.push_str("}\n");
    }

    for iface in &module.interfaces {
        let _ = writeln!(out, "interface {} {{", iface.name);
        for m in &iface.methods {
            let mut line = format!("    {} {}(", m.ret_ty.format_dekker(), m.name);
            for (i, p) in m.params.iter().enumerate() {
                if i > 0 {
                    line.push_str(", ");
                }
                let _ = write!(
                    line,
                    "{}{} {}",
                    p.mode.as_prefix(),
                    p.ty.format_dekker(),
                    p.name
                );
            }
            line.push(')');
            for eff in &m.effects {
                let kw = match eff.kind {
                    EffectKind::Reads => "reads",
                    EffectKind::Writes => "writes",
                    EffectKind::MutatesLayout => "mutates_layout",
                };
                let _ = write!(line, " {}({})", kw, eff.targets.join(", "));
            }
            for c in &m.contracts {
                let _ = write!(line, " {}({})", c.kind.as_str(), c.expr_text);
            }
            line.push(';');
            let _ = writeln!(out, "{}", line);
        }
        out.push_str("}\n");
    }

    for proto in &module.protocols {
        let _ = writeln!(out, "protocol {} {{", proto.name);
        for st in &proto.states {
            if st.transitions.is_empty() {
                let _ = writeln!(out, "    state {};", st.name);
            } else {
                let edges: Vec<String> = st
                    .transitions
                    .iter()
                    .map(|t| format!("on {} -> {};", t.event, t.target))
                    .collect();
                let _ = writeln!(out, "    state {} {{ {} }}", st.name, edges.join(" "));
            }
        }
        out.push_str("}\n");
    }

    for ph in &module.phases {
        let _ = writeln!(out, "phase {} {{ {}; }}", ph.name, ph.stages.join(" -> "));
    }

    for schema in &module.columns {
        let _ = writeln!(out, "columns {} {{", schema.name);
        for c in &schema.columns {
            let mut pfx = String::new();
            if c.is_ghost {
                pfx.push_str("ghost ");
            }
            if let Some(lat) = &c.lattice_spec {
                pfx.push_str(&format!("lattice({}) ", lat.kind));
            }
            let _ = writeln!(out, "    {}{} {};", pfx, c.ty.format_dekker(), c.name);
        }
        out.push_str("}\n");
    }

    for p in &dir.regions {
        let mut tags = Vec::new();
        if p.is_static {
            tags.push("Static".to_string());
        }
        if p.is_explicit_monotonic {
            tags.push("Monotonic".to_string());
        }
        if p.is_frame {
            tags.push("Frame".to_string());
        }
        if p.is_strict_epoch {
            tags.push("StrictEpoch".to_string());
        }
        if p.is_page_flip {
            tags.push("PageFlip".to_string());
        }
        if p.is_snapshot {
            tags.push("Snapshot".to_string());
        }
        if p.is_interned {
            tags.push("Interned".to_string());
        }
        if p.is_append_delta {
            if let Some(dcap) = p.delta_capacity {
                tags.push(format!("AppendDelta({})", dcap));
            } else {
                tags.push("AppendDelta".to_string());
            }
        }
        if p.is_resizable {
            if let Some(max_cap) = p.resizable_max_capacity {
                tags.push(format!("Resizable({})", max_cap));
            } else {
                tags.push("Resizable".to_string());
            }
        }
        if p.is_tmr {
            tags.push("Tmr".to_string());
        }
        if p.is_gpu {
            tags.push("Gpu".to_string());
        }
        if p.is_scrambled {
            tags.push("Scrambled".to_string());
        }
        if let Some(sc) = &p.scrub_period {
            tags.push(format!("Scrub({})", sc));
        }
        if p.is_persistent {
            tags.push("Persistent".to_string());
        }
        if p.is_shared_cap {
            tags.push("SharedCap".to_string());
        } else if p.is_shared_mem {
            tags.push("SharedMem".to_string());
        }
        match p.guard_mode {
            GuardMode::Default => {}
            GuardMode::Hardened => tags.push("HardenedGuard".to_string()),
            GuardMode::Deterministic => tags.push("DeterministicAddr".to_string()),
        }
        if p.is_mpk {
            tags.push("Mpk".to_string());
        }
        if p.is_mte {
            tags.push("Mte".to_string());
        }
        if p.is_pin_l2 {
            tags.push("PinL2".to_string());
        }
        if p.is_tcm {
            tags.push("Tcm".to_string());
        }
        if p.is_huge_pages {
            tags.push("HugePages".to_string());
        }
        if let Some(w) = p.aosoa_tile_width {
            tags.push(format!("AoSoA({})", w));
        }
        if p.is_replicated {
            tags.push("Replicated".to_string());
        }
        if let Some(shape) = &p.tensor_shape {
            let dims: Vec<String> = shape.iter().map(u32::to_string).collect();
            tags.push(format!("Shape({})", dims.join(", ")));
        }
        if !tags.is_empty() {
            let _ = writeln!(out, "[{}]", tags.join(", "));
        }
        if p.is_inferred_monotonic {
            let _ = writeln!(out, "// inferred [Monotonic] (zero S- in module)");
        }
        let r_kw = if p.is_variant {
            "variant region"
        } else {
            "region"
        };
        let phase_suffix = match (&p.phase_decl, &p.phase_stage) {
            (Some(ph), Some(st)) => format!(" in {}.{}", ph, st),
            _ => String::new(),
        };
        let _ = writeln!(
            out,
            "{} {}[{}]{} {{",
            r_kw, p.name, p.capacity, phase_suffix
        );
        if p.is_variant {
            let _ = writeln!(
                out,
                "    // variant cases: {} (tag enum: {}Tag)",
                p.variant_cases.join(", "),
                p.name
            );
        }
        for c in &p.columns {
            let mut ctags = Vec::new();
            if c.is_cold {
                ctags.push("Cold".to_string());
            }
            if c.is_bitpacked {
                ctags.push("BitPacked".to_string());
            }
            if let Some(w) = c.packed_bits {
                ctags.push(format!("PackedBits({})", w));
            }
            if let Some(cm) = c.compress_mode {
                match cm {
                    CompressMode::Auto => ctags.push("Compressed".to_string()),
                    CompressMode::FoR => ctags.push("Compressed(FoR)".to_string()),
                    CompressMode::Delta => ctags.push("Compressed(Delta)".to_string()),
                }
            }
            if let Some(fg) = &c.fuse_group {
                ctags.push(format!("FuseBits({})", fg.group));
            }
            if c.is_scratch {
                ctags.push("Scratch".to_string());
            }
            if c.is_pin_l2 {
                ctags.push("PinL2".to_string());
            }
            if c.is_tcm {
                ctags.push("Tcm".to_string());
            }
            if c.is_mpk_protected {
                ctags.push("Mpk".to_string());
            }
            if c.is_diff {
                ctags.push("Diff".to_string());
            }
            let mut cprefix = if ctags.is_empty() {
                String::new()
            } else {
                format!("[{}] ", ctags.join(", "))
            };
            if c.is_ghost {
                cprefix.push_str("ghost ");
            }
            if let Some(lat) = &c.lattice_spec {
                cprefix.push_str(&format!("lattice({}) ", lat.kind));
            }
            let origin = match &c.from_schema {
                Some(s) => format!(" // from include {}", s),
                None => String::new(),
            };
            let _ = writeln!(
                out,
                "    {}{} {};{}",
                cprefix,
                c.ty.format_dekker(),
                c.name,
                origin
            );
        }
        out.push_str("}\n");
    }

    for imp in &module.implements {
        let _ = writeln!(
            out,
            "implement {} for {} {{ /* {} static method(s) */ }}",
            imp.interface_name,
            imp.target_ty,
            imp.methods.len()
        );
    }

    for dfn in &dir.functions {
        let f = &module.functions[dfn.ast_index];
        let ghost_pfx = if f.is_ghost || dfn.is_ghost {
            "ghost "
        } else {
            ""
        };
        let mut sig = format!("{}{} {}", ghost_pfx, f.ret_ty.format_dekker(), f.name);
        if !f.type_params.is_empty() {
            let _ = write!(sig, "<{}>", f.type_params.join(", "));
        }
        sig.push('(');
        for (i, param) in f.params.iter().enumerate() {
            if i > 0 {
                sig.push_str(", ");
            }
            let _ = write!(
                sig,
                "{}{} {}",
                param.mode.as_prefix(),
                param.ty.format_dekker(),
                param.name
            );
        }
        sig.push(')');
        if !f.where_preds.is_empty() {
            sig.push_str(" where ");
            for (i, wp) in f.where_preds.iter().enumerate() {
                if i > 0 {
                    sig.push_str(", ");
                }
                if wp.is_has {
                    let _ = write!(sig, "{} : has {}", wp.param, wp.target);
                } else {
                    let _ = write!(sig, "{} : {}", wp.param, wp.target);
                }
            }
        }
        let _ = writeln!(out, "{}", sig);

        let reads: Vec<String> = dfn
            .inferred_effects
            .iter()
            .filter(|e| e.access == ColumnAccess::Read)
            .map(|e| format!("{}.{}", e.region, e.column))
            .collect();
        let writes: Vec<String> = dfn
            .inferred_effects
            .iter()
            .filter(|e| e.access == ColumnAccess::Write)
            .map(|e| format!("{}.{}", e.region, e.column))
            .collect();
        let mut layouts: Vec<String> = dfn
            .inferred_effects
            .iter()
            .filter(|e| e.access.is_structural())
            .map(|e| e.region.clone())
            .collect();
        layouts.dedup();
        if !reads.is_empty() {
            let _ = writeln!(out, "    reads({})", reads.join(", "));
        }
        if !writes.is_empty() {
            let _ = writeln!(out, "    writes({})", writes.join(", "));
        }
        if !layouts.is_empty() {
            let _ = writeln!(out, "    mutates_layout({})", layouts.join(", "));
        }
        let frozen: Vec<String> = f
            .params
            .iter()
            .filter_map(|p| {
                let rname = refinement::unwrap_alias_type_ref(&p.ty, &dir.type_aliases).name;
                (dir.region_index.contains_key(&rname) && dfn.is_structurally_frozen(&rname))
                    .then_some(rname)
            })
            .collect();
        if !frozen.is_empty() {
            let _ = writeln!(
                out,
                "    // frozen_regions({}) -> zero-S(R) epoch elision eligible",
                frozen.join(", ")
            );
        }
        for c in &f.contracts {
            let _ = writeln!(out, "    {}({})", c.kind.as_str(), c.expr_text);
        }
        if dfn.is_todo {
            out.push_str("    todo;\n");
        } else {
            out.push_str("    { /* body elided */ }\n");
        }
    }

    for pipe in &dir.pipelines {
        let p_ast = &module.pipelines[pipe.ast_index];
        let mut sig = format!("pipeline {}(", pipe.name);
        for (i, param) in p_ast.params.iter().enumerate() {
            if i > 0 {
                sig.push_str(", ");
            }
            let _ = write!(
                sig,
                "{}{} {}",
                param.mode.as_prefix(),
                param.ty.format_dekker(),
                param.name
            );
        }
        sig.push(')');
        let _ = writeln!(out, "{} {{", sig);
        for (wave_idx, wave) in pipe.waves.iter().enumerate() {
            let names: Vec<&str> = wave.iter().map(|&s| pipe.step_labels[s].as_str()).collect();
            let _ = writeln!(
                out,
                "    // Wave {} (lock-free): {}",
                wave_idx,
                names.join(", ")
            );
        }
        for ov in &pipe.overlay_groups {
            let cols: Vec<String> = ov
                .members
                .iter()
                .map(|(r, c, fw, lw, _)| format!("{}.{}[{}..{}]", r, c, fw, lw))
                .collect();
            let _ = writeln!(
                out,
                "    // Overlay #{}: {} (shared {} B, saved {} B)",
                ov.group_id,
                cols.join(", "),
                ov.shared_bytes,
                ov.saved_bytes
            );
        }
        out.push_str("}\n");
    }

    for mig in &module.migrations {
        let _ = writeln!(
            out,
            "migrate region {} -> {} {{ /* {} clause(s) */ }}",
            mig.from_region,
            mig.to_region,
            mig.clauses.len()
        );
    }

    for lat in &module.lattices {
        let params_s: Vec<String> = lat
            .params
            .iter()
            .map(|p| format!("{}{} {}", p.mode.as_prefix(), p.ty.format_dekker(), p.name))
            .collect();
        let _ = writeln!(
            out,
            "lattice {} {}({}) {{ /* body elided */ }}",
            lat.ret_ty.format_dekker(),
            lat.name,
            params_s.join(", ")
        );
    }

    for cl in &module.claims {
        let _ = writeln!(out, "\nclaim \"{}\" {{", cl.description);
        for v in &cl.verifies {
            let _ = writeln!(out, "    verify {}({});", v.kind, v.args);
        }
        out.push_str("}\n");
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn check_parallel_blocks(
    stmts: &[StmtId],
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    regions: &[DirRegion],
    param_region: &BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    diags: &mut DiagnosticBag,
) {
    let arena = &module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::Parallel(branches) => {
                let mut branch_effects: Vec<BTreeSet<ColumnEffect>> = Vec::new();
                for &b in branches {
                    branch_effects.push(compute_stmt_full_effects(
                        b,
                        module,
                        comptime_branches,
                        regions,
                        param_region,
                        in_params,
                        fn_effects,
                    ));
                }
                for i in 0..branches.len() {
                    for j in (i + 1)..branches.len() {
                        if let Some((e1, e2)) =
                            find_first_conflict(&branch_effects[i], &branch_effects[j])
                        {
                            diags.error(
                                "DK-E501",
                                "concurrency",
                                format!(
                                    "data race in `parallel` block: branch {} ({:?} on `{}.{}`) conflicts with branch {} ({:?} on `{}.{}`)",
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
                        check_parallel_blocks(
                            &[b],
                            module,
                            comptime_branches,
                            regions,
                            param_region,
                            in_params,
                            fn_effects,
                            diags,
                        );
                    } else if let Stmt::If {
                        then_body,
                        else_body,
                        ..
                    } = arena.stmt(b)
                    {
                        let bodies = if arena.comptime_if_stmts.contains(&b) {
                            let selected = comptime_branches.get(&b).copied().unwrap_or(false);
                            if selected {
                                [Some(then_body.as_slice()), None]
                            } else {
                                [Some(else_body.as_slice()), None]
                            }
                        } else {
                            [Some(then_body.as_slice()), Some(else_body.as_slice())]
                        };
                        for body in bodies.into_iter().flatten() {
                            check_parallel_blocks(
                                body,
                                module,
                                comptime_branches,
                                regions,
                                param_region,
                                in_params,
                                fn_effects,
                                diags,
                            );
                        }
                    } else if let Stmt::With {
                        body, else_body, ..
                    } = arena.stmt(b)
                    {
                        check_parallel_blocks(
                            body,
                            module,
                            comptime_branches,
                            regions,
                            param_region,
                            in_params,
                            fn_effects,
                            diags,
                        );
                        check_parallel_blocks(
                            else_body,
                            module,
                            comptime_branches,
                            regions,
                            param_region,
                            in_params,
                            fn_effects,
                            diags,
                        );
                    }
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                check_parallel_blocks(
                    body,
                    module,
                    comptime_branches,
                    regions,
                    param_region,
                    in_params,
                    fn_effects,
                    diags,
                );
                check_parallel_blocks(
                    else_body,
                    module,
                    comptime_branches,
                    regions,
                    param_region,
                    in_params,
                    fn_effects,
                    diags,
                );
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                let bodies = if arena.comptime_if_stmts.contains(&sid) {
                    let selected = comptime_branches.get(&sid).copied().unwrap_or(false);
                    vec![if selected { then_body } else { else_body }]
                } else {
                    vec![then_body, else_body]
                };
                for body in bodies {
                    check_parallel_blocks(
                        body,
                        module,
                        comptime_branches,
                        regions,
                        param_region,
                        in_params,
                        fn_effects,
                        diags,
                    );
                }
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    check_parallel_blocks(
                        &arm.body,
                        module,
                        comptime_branches,
                        regions,
                        param_region,
                        in_params,
                        fn_effects,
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
                check_parallel_blocks(
                    body,
                    module,
                    comptime_branches,
                    regions,
                    param_region,
                    in_params,
                    fn_effects,
                    diags,
                );
            }
            Stmt::VarDecl { .. }
            | Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Return(_) => {}
        }
    }
}

fn schedule_pipeline(
    pipe: &PipelineDecl,
    ast_index: usize,
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    regions: &[DirRegion],
    fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
) -> DirPipeline {
    let mut param_region: BTreeMap<String, String> = BTreeMap::new();
    let mut in_params: BTreeSet<String> = BTreeSet::new();
    for p in &pipe.params {
        if matches!(p.mode, dekker_front::ast::ParamMode::In) {
            in_params.insert(p.name.clone());
        }
        let pname = resolve_region_alias_name(&p.ty.name, module);
        if regions.iter().any(|pl| pl.name == pname) {
            param_region.insert(p.name.clone(), pname);
        }
    }

    let n = pipe.steps.len();
    let mut step_labels = Vec::with_capacity(n);
    let mut step_effects = Vec::with_capacity(n);
    for &step_id in &pipe.steps {
        step_labels.push(describe_step(step_id, &module.arena));
        step_effects.push(compute_stmt_full_effects(
            step_id,
            module,
            comptime_branches,
            regions,
            &param_region,
            &in_params,
            fn_effects,
        ));
    }

    // Pre-compute mutable `[CascadeFrom(Parent)]` pairs among this pipeline's parameters
    // so wave ordering accounts for automatic post-wave orphan sweeps (M3).
    // Only auto-schedule when the pipeline has a UNIQUE parameter of type `Parent`,
    // avoiding cross-sweeping children against an unrelated second parent parameter.
    let mut region_param_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for p in &pipe.params {
        if let Some(rname) = param_region.get(&p.name) {
            *region_param_counts.entry(rname.as_str()).or_insert(0) += 1;
        }
    }
    let mut cascade_edges: Vec<(String, String, usize, String)> = Vec::new();
    for cp in &pipe.params {
        if matches!(cp.mode, dekker_front::ast::ParamMode::In) {
            continue;
        }
        let Some(child_rname) = param_region.get(&cp.name) else {
            continue;
        };
        let Some(child_reg) = regions.iter().find(|r| &r.name == child_rname) else {
            continue;
        };
        for col in &child_reg.columns {
            let (Some(parent_rname), Some(phys_idx)) = (&col.cascade_from, col.physical_index)
            else {
                continue;
            };
            if region_param_counts
                .get(parent_rname.as_str())
                .copied()
                .unwrap_or(0)
                != 1
            {
                continue;
            }
            for pp in &pipe.params {
                if pp.name != cp.name
                    && param_region.get(&pp.name).map(String::as_str) == Some(parent_rname.as_str())
                {
                    cascade_edges.push((
                        parent_rname.clone(),
                        cp.name.clone(),
                        phys_idx,
                        pp.name.clone(),
                    ));
                }
            }
        }
    }

    // Build deterministic sequential-preserving dependency DAG (edge i -> j for i < j on conflict),
    // also ordering any step `j` that accesses a cascaded child after step `i` that destroys its parent.
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_degree: Vec<usize> = vec![0; n];
    for i in 0..n {
        let mut destroyed_parents: BTreeSet<&str> = BTreeSet::new();
        for eff in &step_effects[i] {
            if eff.access == ColumnAccess::Destroy {
                destroyed_parents.insert(eff.region.as_str());
            }
        }
        // Transitively expand destroyed parents along `cascade_edges`
        let mut expanded = true;
        while expanded {
            expanded = false;
            for (parent_r, child_param, _, _) in &cascade_edges {
                if destroyed_parents.contains(parent_r.as_str()) {
                    if let Some(child_r) = param_region.get(child_param) {
                        if destroyed_parents.insert(child_r.as_str()) {
                            expanded = true;
                        }
                    }
                }
            }
        }
        for j in (i + 1)..n {
            let direct_conflict = find_first_conflict(&step_effects[i], &step_effects[j]).is_some();
            let cascade_conflict = !destroyed_parents.is_empty()
                && cascade_edges.iter().any(|(parent_r, child_param, _, _)| {
                    destroyed_parents.contains(parent_r.as_str())
                        && param_region.get(child_param).is_some_and(|child_r| {
                            step_effects[j].iter().any(|e| &e.region == child_r)
                        })
                });
            if direct_conflict || cascade_conflict {
                adj[i].push(j);
                in_degree[j] += 1;
            }
        }
    }

    // Kahn's topological sort grouped into level-synchronous parallel waves
    let mut waves: Vec<Vec<usize>> = Vec::new();
    let mut ready: Vec<usize> = (0..n).filter(|&i| in_degree[i] == 0).collect();

    while !ready.is_empty() {
        ready.sort_unstable();
        let current_wave = ready.clone();
        let mut next_ready = Vec::new();
        for &u in &current_wave {
            for &v in &adj[u] {
                in_degree[v] -= 1;
                if in_degree[v] == 0 {
                    next_ready.push(v);
                }
            }
        }
        waves.push(current_wave);
        ready = next_ready;
    }

    // Populate automatic post-wave `[CascadeFrom]` sweeps in topological parent->child order
    let mut post_wave_cascades: BTreeMap<usize, Vec<(String, usize, String)>> = BTreeMap::new();
    if !cascade_edges.is_empty() {
        for (wave_idx, wave) in waves.iter().enumerate() {
            let mut destroyed: BTreeSet<String> = BTreeSet::new();
            for &step_i in wave {
                for eff in &step_effects[step_i] {
                    if eff.access == ColumnAccess::Destroy {
                        destroyed.insert(eff.region.clone());
                    }
                }
            }
            if destroyed.is_empty() {
                continue;
            }
            let mut sweeps: Vec<(String, usize, String)> = Vec::new();
            let mut seen: BTreeSet<(String, usize, String)> = BTreeSet::new();
            let mut changed = true;
            while changed {
                changed = false;
                for (parent_r, child_param, phys_idx, parent_param) in &cascade_edges {
                    if destroyed.contains(parent_r) {
                        let entry = (child_param.clone(), *phys_idx, parent_param.clone());
                        if seen.insert(entry.clone()) {
                            sweeps.push(entry);
                            if let Some(child_r) = param_region.get(child_param) {
                                destroyed.insert(child_r.clone());
                            }
                            changed = true;
                        }
                    }
                }
            }
            if !sweeps.is_empty() {
                post_wave_cascades.insert(wave_idx, sweeps);
            }
        }
    }

    DirPipeline {
        name: pipe.name.clone(),
        waves,
        step_labels,
        step_effects,
        post_wave_cascades,
        overlay_groups: Vec::new(),
        fused_wave_groups: Vec::new(),
        ast_index,
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_stmt_full_effects(
    stmt_id: StmtId,
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    regions: &[DirRegion],
    param_region: &BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
) -> BTreeSet<ColumnEffect> {
    let mut effects = BTreeSet::new();
    let mut calls = Vec::new();
    let mut local_regions = param_region.clone();
    let mut cursor_region = BTreeMap::new();
    let ctx = EffectCtx {
        module,
        comptime_branches,
        regions,
        in_params,
    };
    collect_stmt_effects(
        stmt_id,
        ctx,
        &mut local_regions,
        &mut cursor_region,
        &mut effects,
        &mut calls,
    );
    for edge in calls {
        if let Some(callee_effs) = fn_effects.get(&edge.callee) {
            for eff in callee_effs {
                let mapped_region = edge
                    .region_remap
                    .get(&eff.region)
                    .cloned()
                    .unwrap_or_else(|| eff.region.clone());
                expand_mapped_column_effect(
                    regions,
                    mapped_region,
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

fn describe_step(stmt_id: StmtId, arena: &AstArena) -> String {
    if let Stmt::ExprStmt(expr_id) = arena.stmt(stmt_id) {
        if let Expr::Call { callee, .. } = arena.expr(*expr_id) {
            if let Expr::Ident(sym) = arena.expr(*callee) {
                return format!("{}(...)", arena.text.resolve(*sym));
            }
        }
    }
    "step".to_string()
}

fn is_canonical_camel_case(name: &str) -> bool {
    if name == "_" {
        return true;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    !name.contains('_')
}

pub(crate) fn is_canonical_pascal_case(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_uppercase() && !name.contains('_')
}

fn suggest_camel_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper_next = false;
    for ch in name.chars() {
        if ch == '_' {
            if !out.is_empty() {
                upper_next = true;
            }
            continue;
        }
        if out.is_empty() {
            out.push(ch.to_ascii_lowercase());
            upper_next = false;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "_".to_string()
    } else {
        out
    }
}

fn emit_camel_case_diag(
    diags: &mut DiagnosticBag,
    kind: &str,
    name: &str,
    span: dekker_front::diag::Span,
) {
    let suggested = suggest_camel_case(name);
    diags.error_with_repair(
        "DK-E012",
        "naming",
        format!(
            "{} `{}` must use canonical `camelCase` (rename to `{}`)",
            kind, name, suggested
        ),
        span,
        "rename the local or parameter to camelCase",
        suggested,
    );
}

fn check_params_camel_case(params: &[dekker_front::ast::ParamDecl], diags: &mut DiagnosticBag) {
    for p in params {
        if !is_canonical_camel_case(&p.name) {
            emit_camel_case_diag(diags, "parameter", &p.name, p.span);
        }
    }
}

fn check_stmts_camel_case(
    stmts: &[StmtId],
    arena: &AstArena,
    comptime_branches: &BTreeMap<StmtId, bool>,
    diags: &mut DiagnosticBag,
) {
    for &sid in stmts {
        let span = arena.stmt_span(sid);
        match arena.stmt(sid) {
            Stmt::GhostBlock(body) => {
                check_stmts_camel_case(body, arena, comptime_branches, diags);
            }
            Stmt::VarDecl { name, init, .. } => {
                let vname = arena.text.resolve(*name);
                let is_constant = arena.const_stmts.contains(&sid);
                if !is_canonical_camel_case(vname) {
                    emit_camel_case_diag(
                        diags,
                        if is_constant {
                            "local constant"
                        } else {
                            "local variable"
                        },
                        vname,
                        span,
                    );
                }
                check_expr_bindings_camel_case(*init, arena, diags);
            }
            Stmt::Assign { value, .. } => {
                check_expr_bindings_camel_case(*value, arena, diags);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                check_expr_bindings_camel_case(*e, arena, diags);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                check_expr_bindings_camel_case(*cond, arena, diags);
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = comptime_branches.get(&sid).copied().unwrap_or(false);
                    check_stmts_camel_case(
                        if selected { then_body } else { else_body },
                        arena,
                        comptime_branches,
                        diags,
                    );
                } else {
                    check_stmts_camel_case(then_body, arena, comptime_branches, diags);
                    check_stmts_camel_case(else_body, arena, comptime_branches, diags);
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let vname = arena.text.resolve(*var);
                if !is_canonical_camel_case(vname) {
                    emit_camel_case_diag(diags, "with binding", vname, span);
                }
                check_expr_bindings_camel_case(*init, arena, diags);
                check_stmts_camel_case(body, arena, comptime_branches, diags);
                check_stmts_camel_case(else_body, arena, comptime_branches, diags);
            }
            Stmt::Switch { scrutinee, arms } => {
                check_expr_bindings_camel_case(*scrutinee, arena, diags);
                for arm in arms {
                    check_switch_pattern_camel_case(&arm.pattern, arm.span, arena, diags);
                    check_stmts_camel_case(&arm.body, arena, comptime_branches, diags);
                }
            }
            Stmt::While { cond, body } => {
                check_expr_bindings_camel_case(*cond, arena, diags);
                check_stmts_camel_case(body, arena, comptime_branches, diags);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    check_stmts_camel_case(&[*i], arena, comptime_branches, diags);
                }
                if let Some(c) = cond {
                    check_expr_bindings_camel_case(*c, arena, diags);
                }
                if let Some(s) = step {
                    check_stmts_camel_case(&[*s], arena, comptime_branches, diags);
                }
                check_stmts_camel_case(body, arena, comptime_branches, diags);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let vname = arena.text.resolve(*var);
                if !is_canonical_camel_case(vname) {
                    emit_camel_case_diag(diags, "loop variable", vname, span);
                }
                check_expr_bindings_camel_case(*start, arena, diags);
                check_expr_bindings_camel_case(*end, arena, diags);
                check_stmts_camel_case(body, arena, comptime_branches, diags);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                check_stmts_camel_case(body, arena, comptime_branches, diags);
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                let vname = arena.text.resolve(*var);
                if !is_canonical_camel_case(vname) {
                    emit_camel_case_diag(diags, "loop variable", vname, span);
                }
                check_expr_bindings_camel_case(*region_expr, arena, diags);
                check_stmts_camel_case(body, arena, comptime_branches, diags);
            }
            Stmt::Snapshot { region_expr, body } => {
                check_expr_bindings_camel_case(*region_expr, arena, diags);
                check_stmts_camel_case(body, arena, comptime_branches, diags);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn check_expr_bindings_camel_case(expr_id: ExprId, arena: &AstArena, diags: &mut DiagnosticBag) {
    let span = arena.expr_span(expr_id);
    match arena.expr(expr_id) {
        Expr::OutVar(sym) => {
            let vname = arena.text.resolve(*sym);
            if !is_canonical_camel_case(vname) {
                emit_camel_case_diag(diags, "`out var` binding", vname, span);
            }
        }
        Expr::IsPattern {
            scrutinee, binding, ..
        } => {
            check_expr_bindings_camel_case(*scrutinee, arena, diags);
            if let Some(bsym) = binding {
                let vname = arena.text.resolve(*bsym);
                if !is_canonical_camel_case(vname) {
                    emit_camel_case_diag(diags, "pattern binding", vname, span);
                }
            }
        }
        Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner) => {
            check_expr_bindings_camel_case(*inner, arena, diags);
        }
        Expr::Binary { lhs, rhs, .. } => {
            check_expr_bindings_camel_case(*lhs, arena, diags);
            check_expr_bindings_camel_case(*rhs, arena, diags);
        }
        Expr::Call { callee, args } => {
            check_expr_bindings_camel_case(*callee, arena, diags);
            for &a in args {
                check_expr_bindings_camel_case(a, arena, diags);
            }
        }
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            check_expr_bindings_camel_case(*base, arena, diags);
        }
        Expr::NumericConversion { receiver, .. } => {
            check_expr_bindings_camel_case(*receiver, arena, diags);
        }
        Expr::BitIndex { base, bit } => {
            check_expr_bindings_camel_case(*base, arena, diags);
            check_expr_bindings_camel_case(*bit, arena, diags);
        }
        Expr::BitSlice { base, hi, lo } => {
            check_expr_bindings_camel_case(*base, arena, diags);
            check_expr_bindings_camel_case(*hi, arena, diags);
            check_expr_bindings_camel_case(*lo, arena, diags);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                check_expr_bindings_camel_case(v, arena, diags);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    check_expr_bindings_camel_case(*e, arena, diags);
                }
            }
        }
        Expr::Lambda { params, body } => {
            for p in params {
                let pname = arena.text.resolve(p.name);
                if !is_canonical_camel_case(pname) {
                    emit_camel_case_diag(diags, "lambda parameter", pname, p.span);
                }
            }
            match body {
                LambdaBody::Expr(e) => check_expr_bindings_camel_case(*e, arena, diags),
                LambdaBody::Block(stmts) => {
                    check_stmts_camel_case(stmts, arena, &BTreeMap::new(), diags);
                }
            }
        }
        Expr::Switch { scrutinee, arms } => {
            check_expr_bindings_camel_case(*scrutinee, arena, diags);
            for arm in arms {
                check_switch_pattern_camel_case(&arm.pattern, arm.span, arena, diags);
                check_expr_bindings_camel_case(arm.value, arena, diags);
            }
        }
        Expr::Query { source, stages } => {
            check_expr_bindings_camel_case(*source, arena, diags);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    check_expr_bindings_camel_case(rhs, arena, diags);
                }
                let vname = arena.text.resolve(st.lambda_param);
                if !is_canonical_camel_case(vname) {
                    emit_camel_case_diag(diags, "query lambda parameter", vname, st.span);
                }
                if let Some(sp) = st.second_param {
                    let sp_name = arena.text.resolve(sp);
                    if !is_canonical_camel_case(sp_name) {
                        emit_camel_case_diag(diags, "query lambda parameter", sp_name, st.span);
                    }
                }
                check_expr_bindings_camel_case(st.lambda_body, arena, diags);
            }
        }
        Expr::IntLit(_)
        | Expr::CharLit(_, _)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OkVal(None) => {}
    }
}

fn check_switch_pattern_camel_case(
    pattern: &SwitchPattern,
    span: Span,
    arena: &AstArena,
    diags: &mut DiagnosticBag,
) {
    match pattern {
        SwitchPattern::Expr(pat) => check_expr_bindings_camel_case(*pat, arena, diags),
        SwitchPattern::Ok(Some(sym))
        | SwitchPattern::Err(Some(sym))
        | SwitchPattern::Some(Some(sym)) => {
            let vname = arena.text.resolve(*sym);
            if !is_canonical_camel_case(vname) {
                emit_camel_case_diag(diags, "pattern binding", vname, span);
            }
        }
        SwitchPattern::Ok(None)
        | SwitchPattern::Err(None)
        | SwitchPattern::Some(None)
        | SwitchPattern::None
        | SwitchPattern::Default => {}
    }
}

fn check_builtin_capabilities(
    stmts: &[StmtId],
    arena: &AstArena,
    comptime_branches: &BTreeMap<StmtId, bool>,
    fn_name: &str,
    declared_caps: &BTreeSet<String>,
    diags: &mut DiagnosticBag,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::GhostBlock(body) => {
                check_builtin_capabilities(
                    body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
            Stmt::VarDecl { init, .. } => {
                check_expr_builtin_caps(*init, arena, fn_name, declared_caps, diags);
            }
            Stmt::Assign { target, value, .. } => {
                check_expr_builtin_caps(*target, arena, fn_name, declared_caps, diags);
                check_expr_builtin_caps(*value, arena, fn_name, declared_caps, diags);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                check_expr_builtin_caps(*e, arena, fn_name, declared_caps, diags);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = comptime_branches.get(&sid).copied().unwrap_or(false);
                    check_builtin_capabilities(
                        if selected { then_body } else { else_body },
                        arena,
                        comptime_branches,
                        fn_name,
                        declared_caps,
                        diags,
                    );
                } else {
                    check_expr_builtin_caps(*cond, arena, fn_name, declared_caps, diags);
                    check_builtin_capabilities(
                        then_body,
                        arena,
                        comptime_branches,
                        fn_name,
                        declared_caps,
                        diags,
                    );
                    check_builtin_capabilities(
                        else_body,
                        arena,
                        comptime_branches,
                        fn_name,
                        declared_caps,
                        diags,
                    );
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                check_expr_builtin_caps(*init, arena, fn_name, declared_caps, diags);
                check_builtin_capabilities(
                    body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
                check_builtin_capabilities(
                    else_body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                check_expr_builtin_caps(*scrutinee, arena, fn_name, declared_caps, diags);
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        check_expr_builtin_caps(pat, arena, fn_name, declared_caps, diags);
                    }
                    check_builtin_capabilities(
                        &arm.body,
                        arena,
                        comptime_branches,
                        fn_name,
                        declared_caps,
                        diags,
                    );
                }
            }
            Stmt::While { cond, body } => {
                check_expr_builtin_caps(*cond, arena, fn_name, declared_caps, diags);
                check_builtin_capabilities(
                    body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    check_builtin_capabilities(
                        &[*i],
                        arena,
                        comptime_branches,
                        fn_name,
                        declared_caps,
                        diags,
                    );
                }
                if let Some(c) = cond {
                    check_expr_builtin_caps(*c, arena, fn_name, declared_caps, diags);
                }
                if let Some(s) = step {
                    check_builtin_capabilities(
                        &[*s],
                        arena,
                        comptime_branches,
                        fn_name,
                        declared_caps,
                        diags,
                    );
                }
                check_builtin_capabilities(
                    body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                check_expr_builtin_caps(*start, arena, fn_name, declared_caps, diags);
                check_expr_builtin_caps(*end, arena, fn_name, declared_caps, diags);
                check_builtin_capabilities(
                    body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                check_builtin_capabilities(
                    body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                check_expr_builtin_caps(*region_expr, arena, fn_name, declared_caps, diags);
                check_builtin_capabilities(
                    body,
                    arena,
                    comptime_branches,
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn check_callable_policy_and_seal(
    kind: &str,
    name: &str,
    attrs: &[Attr],
    capabilities: &BTreeSet<String>,
    policy: &DirPolicy,
    span: Span,
    diags: &mut DiagnosticBag,
) {
    let is_vectorize = has_attr(attrs, "Vectorize");
    let is_hot = has_attr(attrs, "Hot");
    let is_seal_logic = has_attr(attrs, "SealLogic");

    for cap in capabilities {
        if policy.forbid_capabilities.contains(cap) {
            diags.error(
                "DK-E701",
                "policy",
                format!(
                    "{} `{}` requests capability `{}` forbidden by [ModulePolicy]",
                    kind, name, cap
                ),
                span,
            );
        }
    }

    if is_seal_logic {
        for cap in capabilities {
            if matches!(cap.as_str(), "Fs" | "Net" | "Io" | "Process" | "Ffi") {
                diags.error(
                    "DK-E910",
                    "anti_abuse",
                    format!(
                        "[SealLogic] is strictly forbidden on {} `{}` holding `Capability.{}` (Spec 11.2)",
                        kind, name, cap
                    ),
                    span,
                );
            }
        }
        if is_hot || is_vectorize {
            diags.error(
                "DK-E911",
                "ip_protection",
                format!(
                    "[SealLogic] cannot be applied to [Hot]/[Vectorize] {} `{}` (zero FPS loss rule)",
                    kind, name
                ),
                span,
            );
        }
    }
}

pub(crate) fn builtin_required_capability(name: &str) -> Option<&'static str> {
    match name {
        "FsReadFile" | "FsWriteFile" | "FsWriteArena" => Some("Fs"),
        _ => None,
    }
}

pub(crate) fn collect_stmt_builtin_capabilities(
    stmts: &[StmtId],
    arena: &AstArena,
    caps: &mut BTreeSet<String>,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::GhostBlock(body) => {
                collect_stmt_builtin_capabilities(body, arena, caps);
            }
            Stmt::VarDecl { init, .. } => {
                collect_expr_builtin_capabilities(*init, arena, caps);
            }
            Stmt::Assign { target, value, .. } => {
                collect_expr_builtin_capabilities(*target, arena, caps);
                collect_expr_builtin_capabilities(*value, arena, caps);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_expr_builtin_capabilities(*e, arena, caps);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_expr_builtin_capabilities(*cond, arena, caps);
                collect_stmt_builtin_capabilities(then_body, arena, caps);
                collect_stmt_builtin_capabilities(else_body, arena, caps);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_expr_builtin_capabilities(*init, arena, caps);
                collect_stmt_builtin_capabilities(body, arena, caps);
                collect_stmt_builtin_capabilities(else_body, arena, caps);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_expr_builtin_capabilities(*scrutinee, arena, caps);
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        collect_expr_builtin_capabilities(pat, arena, caps);
                    }
                    collect_stmt_builtin_capabilities(&arm.body, arena, caps);
                }
            }
            Stmt::While { cond, body } => {
                collect_expr_builtin_capabilities(*cond, arena, caps);
                collect_stmt_builtin_capabilities(body, arena, caps);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_stmt_builtin_capabilities(&[*i], arena, caps);
                }
                if let Some(c) = cond {
                    collect_expr_builtin_capabilities(*c, arena, caps);
                }
                if let Some(s) = step {
                    collect_stmt_builtin_capabilities(&[*s], arena, caps);
                }
                collect_stmt_builtin_capabilities(body, arena, caps);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_expr_builtin_capabilities(*start, arena, caps);
                collect_expr_builtin_capabilities(*end, arena, caps);
                collect_stmt_builtin_capabilities(body, arena, caps);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                collect_stmt_builtin_capabilities(body, arena, caps);
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                collect_expr_builtin_capabilities(*region_expr, arena, caps);
                collect_stmt_builtin_capabilities(body, arena, caps);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_expr_builtin_capabilities(
    expr_id: ExprId,
    arena: &AstArena,
    caps: &mut BTreeSet<String>,
) {
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            if let Expr::Ident(sym) = arena.expr(*callee) {
                let cname = arena.text.resolve(*sym);
                if let Some(req_cap) = builtin_required_capability(cname) {
                    caps.insert(req_cap.to_string());
                }
            } else if let Expr::Field { field, .. } = arena.expr(*callee) {
                if matches!(arena.text.resolve(*field), "OpenPersistent" | "OpenShared") {
                    caps.insert("Fs".to_string());
                }
            }
            collect_expr_builtin_capabilities(*callee, arena, caps);
            for &a in args {
                collect_expr_builtin_capabilities(a, arena, caps);
            }
        }
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            collect_expr_builtin_capabilities(*base, arena, caps);
        }
        Expr::NumericConversion { receiver, .. } => {
            collect_expr_builtin_capabilities(*receiver, arena, caps);
        }
        Expr::BitIndex { base, bit } => {
            collect_expr_builtin_capabilities(*base, arena, caps);
            collect_expr_builtin_capabilities(*bit, arena, caps);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_builtin_capabilities(*base, arena, caps);
            collect_expr_builtin_capabilities(*hi, arena, caps);
            collect_expr_builtin_capabilities(*lo, arena, caps);
        }
        Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => {
            collect_expr_builtin_capabilities(*inner, arena, caps);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_expr_builtin_capabilities(*lhs, arena, caps);
            collect_expr_builtin_capabilities(*rhs, arena, caps);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                collect_expr_builtin_capabilities(v, arena, caps);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_builtin_capabilities(*scrutinee, arena, caps);
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    collect_expr_builtin_capabilities(pat, arena, caps);
                }
                collect_expr_builtin_capabilities(arm.value, arena, caps);
            }
        }
        Expr::Query { source, stages } => {
            collect_expr_builtin_capabilities(*source, arena, caps);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    collect_expr_builtin_capabilities(rhs, arena, caps);
                }
                collect_expr_builtin_capabilities(st.lambda_body, arena, caps);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    collect_expr_builtin_capabilities(*e, arena, caps);
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => collect_expr_builtin_capabilities(*e, arena, caps),
            LambdaBody::Block(stmts) => collect_stmt_builtin_capabilities(stmts, arena, caps),
        },
        Expr::IntLit(_)
        | Expr::CharLit(_, _)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

fn check_expr_builtin_caps(
    expr_id: ExprId,
    arena: &AstArena,
    fn_name: &str,
    declared_caps: &BTreeSet<String>,
    diags: &mut DiagnosticBag,
) {
    let span = arena.expr_span(expr_id);
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            if let Expr::Ident(sym) = arena.expr(*callee) {
                let cname = arena.text.resolve(*sym);
                if let Some(req_cap) = builtin_required_capability(cname) {
                    if !declared_caps.contains(req_cap) {
                        diags.error(
                            "DK-E706",
                            "capability",
                            format!(
                                "ambient authority violation: call to `{}` requires `[Capability({})]` on function `{}` (Law 7)",
                                cname, req_cap, fn_name
                            ),
                            span,
                        );
                    }
                }
            }
            check_expr_builtin_caps(*callee, arena, fn_name, declared_caps, diags);
            for &a in args {
                check_expr_builtin_caps(a, arena, fn_name, declared_caps, diags);
            }
        }
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            check_expr_builtin_caps(*base, arena, fn_name, declared_caps, diags);
        }
        Expr::NumericConversion { receiver, .. } => {
            check_expr_builtin_caps(*receiver, arena, fn_name, declared_caps, diags);
        }
        Expr::BitIndex { base, bit } => {
            check_expr_builtin_caps(*base, arena, fn_name, declared_caps, diags);
            check_expr_builtin_caps(*bit, arena, fn_name, declared_caps, diags);
        }
        Expr::BitSlice { base, hi, lo } => {
            check_expr_builtin_caps(*base, arena, fn_name, declared_caps, diags);
            check_expr_builtin_caps(*hi, arena, fn_name, declared_caps, diags);
            check_expr_builtin_caps(*lo, arena, fn_name, declared_caps, diags);
        }
        Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => {
            check_expr_builtin_caps(*inner, arena, fn_name, declared_caps, diags);
        }
        Expr::Binary { lhs, rhs, .. } => {
            check_expr_builtin_caps(*lhs, arena, fn_name, declared_caps, diags);
            check_expr_builtin_caps(*rhs, arena, fn_name, declared_caps, diags);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                check_expr_builtin_caps(v, arena, fn_name, declared_caps, diags);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            check_expr_builtin_caps(*scrutinee, arena, fn_name, declared_caps, diags);
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    check_expr_builtin_caps(pat, arena, fn_name, declared_caps, diags);
                }
                check_expr_builtin_caps(arm.value, arena, fn_name, declared_caps, diags);
            }
        }
        Expr::Query { source, stages } => {
            check_expr_builtin_caps(*source, arena, fn_name, declared_caps, diags);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    check_expr_builtin_caps(rhs, arena, fn_name, declared_caps, diags);
                }
                check_expr_builtin_caps(st.lambda_body, arena, fn_name, declared_caps, diags);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    check_expr_builtin_caps(*e, arena, fn_name, declared_caps, diags);
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => {
                check_expr_builtin_caps(*e, arena, fn_name, declared_caps, diags);
            }
            LambdaBody::Block(stmts) => {
                check_builtin_capabilities(
                    stmts,
                    arena,
                    &BTreeMap::new(),
                    fn_name,
                    declared_caps,
                    diags,
                );
            }
        },
        Expr::IntLit(_)
        | Expr::CharLit(_, _)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

fn check_enum_patterns_exhaustive<'a>(
    patterns: impl Iterator<Item = &'a SwitchPattern>,
    span: Span,
    arena: &AstArena,
    enum_variants: &BTreeMap<String, Vec<String>>,
    diags: &mut DiagnosticBag,
) {
    let mut has_default = false;
    let mut target_enum: Option<String> = None;
    let mut covered: BTreeSet<String> = BTreeSet::new();
    for pat in patterns {
        match pat {
            SwitchPattern::Default => has_default = true,
            SwitchPattern::Expr(pat_id) => {
                if let Expr::Field { base, field } = arena.expr(*pat_id) {
                    if let Expr::Ident(base_sym) = arena.expr(*base) {
                        let ename = arena.text.resolve(*base_sym);
                        if enum_variants.contains_key(ename) {
                            target_enum = Some(ename.to_string());
                            covered.insert(arena.text.resolve(*field).to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if !has_default {
        if let Some(ename) = target_enum {
            if let Some(all_vars) = enum_variants.get(&ename) {
                let missing: Vec<&str> = all_vars
                    .iter()
                    .filter(|v| !covered.contains(v.as_str()))
                    .map(String::as_str)
                    .collect();
                if !missing.is_empty() {
                    diags.error(
                        "DK-E320",
                        "exhaustiveness",
                        format!(
                            "non-exhaustive `switch` over `{}`: missing case(s): {}",
                            ename,
                            missing.join(", ")
                        ),
                        span,
                    );
                }
            }
        }
    }
}

fn check_expr_switch_exhaustiveness(
    expr_id: ExprId,
    arena: &AstArena,
    enum_variants: &BTreeMap<String, Vec<String>>,
    diags: &mut DiagnosticBag,
) {
    let span = arena.expr_span(expr_id);
    match arena.expr(expr_id) {
        Expr::Switch { scrutinee, arms } => {
            check_expr_switch_exhaustiveness(*scrutinee, arena, enum_variants, diags);
            check_enum_patterns_exhaustive(
                arms.iter().map(|a| &a.pattern),
                span,
                arena,
                enum_variants,
                diags,
            );
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    check_expr_switch_exhaustiveness(pat, arena, enum_variants, diags);
                }
                check_expr_switch_exhaustiveness(arm.value, arena, enum_variants, diags);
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
        } => check_expr_switch_exhaustiveness(*base, arena, enum_variants, diags),
        Expr::BitIndex { base, bit } => {
            check_expr_switch_exhaustiveness(*base, arena, enum_variants, diags);
            check_expr_switch_exhaustiveness(*bit, arena, enum_variants, diags);
        }
        Expr::BitSlice { base, hi, lo } => {
            check_expr_switch_exhaustiveness(*base, arena, enum_variants, diags);
            check_expr_switch_exhaustiveness(*hi, arena, enum_variants, diags);
            check_expr_switch_exhaustiveness(*lo, arena, enum_variants, diags);
        }
        Expr::Binary { lhs, rhs, .. } => {
            check_expr_switch_exhaustiveness(*lhs, arena, enum_variants, diags);
            check_expr_switch_exhaustiveness(*rhs, arena, enum_variants, diags);
        }
        Expr::Call { callee, args } => {
            check_expr_switch_exhaustiveness(*callee, arena, enum_variants, diags);
            for &a in args {
                check_expr_switch_exhaustiveness(a, arena, enum_variants, diags);
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                check_expr_switch_exhaustiveness(v, arena, enum_variants, diags);
            }
        }
        Expr::Query { source, stages } => {
            check_expr_switch_exhaustiveness(*source, arena, enum_variants, diags);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    check_expr_switch_exhaustiveness(rhs, arena, enum_variants, diags);
                }
                check_expr_switch_exhaustiveness(st.lambda_body, arena, enum_variants, diags);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    check_expr_switch_exhaustiveness(*e, arena, enum_variants, diags);
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => {
                check_expr_switch_exhaustiveness(*e, arena, enum_variants, diags);
            }
            LambdaBody::Block(stmts) => {
                check_switch_exhaustiveness(stmts, arena, &BTreeMap::new(), enum_variants, diags);
            }
        },
        Expr::IntLit(_)
        | Expr::CharLit(_, _)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

fn check_switch_exhaustiveness(
    stmts: &[StmtId],
    arena: &AstArena,
    comptime_branches: &BTreeMap<StmtId, bool>,
    enum_variants: &BTreeMap<String, Vec<String>>,
    diags: &mut DiagnosticBag,
) {
    for &sid in stmts {
        let span = arena.stmt_span(sid);
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => {
                check_expr_switch_exhaustiveness(*init, arena, enum_variants, diags);
            }
            Stmt::Assign { target, value, .. } => {
                check_expr_switch_exhaustiveness(*target, arena, enum_variants, diags);
                check_expr_switch_exhaustiveness(*value, arena, enum_variants, diags);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                check_expr_switch_exhaustiveness(*e, arena, enum_variants, diags);
            }
            Stmt::Switch { scrutinee, arms } => {
                check_expr_switch_exhaustiveness(*scrutinee, arena, enum_variants, diags);
                check_enum_patterns_exhaustive(
                    arms.iter().map(|a| &a.pattern),
                    span,
                    arena,
                    enum_variants,
                    diags,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        check_expr_switch_exhaustiveness(pat, arena, enum_variants, diags);
                    }
                    check_switch_exhaustiveness(
                        &arm.body,
                        arena,
                        comptime_branches,
                        enum_variants,
                        diags,
                    );
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                check_expr_switch_exhaustiveness(*cond, arena, enum_variants, diags);
                let bodies = if arena.comptime_if_stmts.contains(&sid) {
                    let selected = comptime_branches.get(&sid).copied().unwrap_or(false);
                    vec![if selected { then_body } else { else_body }]
                } else {
                    vec![then_body, else_body]
                };
                for body in bodies {
                    check_switch_exhaustiveness(
                        body,
                        arena,
                        comptime_branches,
                        enum_variants,
                        diags,
                    );
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                check_expr_switch_exhaustiveness(*init, arena, enum_variants, diags);
                check_switch_exhaustiveness(body, arena, comptime_branches, enum_variants, diags);
                check_switch_exhaustiveness(
                    else_body,
                    arena,
                    comptime_branches,
                    enum_variants,
                    diags,
                );
            }
            Stmt::While { cond, body } => {
                check_expr_switch_exhaustiveness(*cond, arena, enum_variants, diags);
                check_switch_exhaustiveness(body, arena, comptime_branches, enum_variants, diags);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    check_switch_exhaustiveness(
                        &[*i],
                        arena,
                        comptime_branches,
                        enum_variants,
                        diags,
                    );
                }
                if let Some(c) = cond {
                    check_expr_switch_exhaustiveness(*c, arena, enum_variants, diags);
                }
                if let Some(s) = step {
                    check_switch_exhaustiveness(
                        &[*s],
                        arena,
                        comptime_branches,
                        enum_variants,
                        diags,
                    );
                }
                check_switch_exhaustiveness(body, arena, comptime_branches, enum_variants, diags);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                check_expr_switch_exhaustiveness(*start, arena, enum_variants, diags);
                check_expr_switch_exhaustiveness(*end, arena, enum_variants, diags);
                check_switch_exhaustiveness(body, arena, comptime_branches, enum_variants, diags);
            }
            Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. } => {
                check_switch_exhaustiveness(body, arena, comptime_branches, enum_variants, diags);
            }
            _ => {}
        }
    }
}

fn validate_module_policy(module: &Module, diags: &mut DiagnosticBag) {
    let span = module.policy_span.unwrap_or_default();
    for arg in &module.policy {
        if arg.key.as_deref() == Some("MaxSolverMs")
            && arg.value.replace('_', "").parse::<u32>().is_err()
        {
            diags.error(
                "DK-E709",
                "policy",
                format!(
                    "invalid integer value `{}` for `[ModulePolicy].MaxSolverMs`",
                    arg.value
                ),
                span,
            );
        }
        if arg.key.as_deref() == Some("MaxMemoryBytes")
            && arg.value.replace('_', "").parse::<u64>().is_err()
        {
            diags.error(
                "DK-E709",
                "policy",
                format!(
                    "invalid integer value `{}` for `[ModulePolicy].MaxMemoryBytes`",
                    arg.value
                ),
                span,
            );
        }
    }
}

fn parse_policy(module: &Module) -> DirPolicy {
    let mut policy = DirPolicy::default();
    for arg in &module.policy {
        let Some(key) = &arg.key else {
            continue;
        };
        if !AGENT_POLICY_KEYS
            .iter()
            .any(|(known_key, _)| *known_key == key.as_str())
        {
            continue;
        }
        match key.as_str() {
            "Environment" => policy.environment = arg.value.clone(),
            "Deterministic" => policy.deterministic = arg.value == "true",
            "ConstantTime" => policy.constant_time = arg.value == "true",
            "NoDynamicGrowth" => policy.no_dynamic_growth = arg.value == "true",
            "MaxStackBytes" => {
                policy.max_stack_bytes = arg.value.replace('_', "").parse::<u32>().ok();
            }
            "MaxMemoryBytes" => {
                policy.max_memory_bytes = arg.value.replace('_', "").parse::<u64>().ok();
            }
            "MaxSolverMs" => {
                policy.max_solver_ms = arg.value.replace('_', "").parse::<u32>().ok();
            }
            "ForbidCapabilities" => {
                let trimmed = arg
                    .value
                    .trim()
                    .trim_start_matches('[')
                    .trim_end_matches(']');
                for item in trimmed.split(',') {
                    let clean = item.trim();
                    if clean.is_empty() {
                        continue;
                    }
                    let cap = clean.strip_prefix("Capability.").unwrap_or(clean);
                    policy.forbid_capabilities.insert(cap.to_string());
                }
            }
            _ => {}
        }
    }
    policy
}

pub(crate) fn has_attr(attrs: &[Attr], name: &str) -> bool {
    attrs.iter().any(|a| a.name == name)
}

fn attr_first_value(attrs: &[Attr], name: &str) -> Option<String> {
    attrs
        .iter()
        .find(|a| a.name == name)
        .and_then(|a| a.args.first())
        .map(|arg| arg.value.clone())
}

fn parse_align_attr(attrs: &[Attr]) -> Option<u32> {
    attr_first_value(attrs, "Align").and_then(|v| v.replace('_', "").parse::<u32>().ok())
}

pub(crate) fn parse_u32_attr_value(
    raw: &str,
    const_values: &BTreeMap<String, comptime::ConstValue>,
) -> Option<u32> {
    let trimmed = raw.trim();
    if let Some(comptime::ConstValue::Int(val)) = const_values.get(trimmed) {
        return u32::try_from(*val).ok().filter(|&v| v > 0);
    }
    let clean = trimmed.replace('_', "");
    let parsed = if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        u32::from_str_radix(bin, 2).ok()
    } else {
        clean.parse::<u32>().ok()
    };
    parsed.filter(|&v| v > 0)
}

fn parse_resizable_max_capacity(
    attrs: &[Attr],
    const_values: &BTreeMap<String, comptime::ConstValue>,
) -> Option<u32> {
    let attr = attrs.iter().find(|a| a.name == "Resizable")?;
    if attr.args.len() != 1 {
        return None;
    }
    let arg = &attr.args[0];
    if let Some(key) = &arg.key {
        if key != "Max" {
            return None;
        }
    }
    parse_u32_attr_value(&arg.value, const_values)
}

fn parse_append_delta_capacity(
    attrs: &[Attr],
    const_values: &BTreeMap<String, comptime::ConstValue>,
) -> Option<u32> {
    let attr = attrs.iter().find(|a| a.name == "AppendDelta")?;
    if attr.args.len() != 1 {
        return None;
    }
    let arg = &attr.args[0];
    if let Some(key) = &arg.key {
        if key != "Capacity" && key != "Max" {
            return None;
        }
    }
    parse_u32_attr_value(&arg.value, const_values)
}

fn collect_expr_ident_names(expr_id: ExprId, arena: &AstArena, out: &mut BTreeSet<String>) {
    match arena.expr(expr_id) {
        Expr::Ident(sym) => {
            out.insert(arena.text.resolve(*sym).to_string());
        }
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            collect_expr_ident_names(*base, arena, out);
        }
        Expr::BitIndex { base, bit } => {
            collect_expr_ident_names(*base, arena, out);
            collect_expr_ident_names(*bit, arena, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_ident_names(*base, arena, out);
            collect_expr_ident_names(*hi, arena, out);
            collect_expr_ident_names(*lo, arena, out);
        }
        Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::NumericConversion {
            receiver: inner, ..
        } => {
            collect_expr_ident_names(*inner, arena, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_expr_ident_names(*lhs, arena, out);
            collect_expr_ident_names(*rhs, arena, out);
        }
        Expr::Call { callee, args } => {
            collect_expr_ident_names(*callee, arena, out);
            for &a in args {
                collect_expr_ident_names(a, arena, out);
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_, v) in fields {
                collect_expr_ident_names(*v, arena, out);
            }
        }
        Expr::IsPattern { scrutinee, .. } => {
            collect_expr_ident_names(*scrutinee, arena, out);
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_ident_names(*scrutinee, arena, out);
            for arm in arms {
                if let SwitchPattern::Expr(p) = arm.pattern {
                    collect_expr_ident_names(p, arena, out);
                }
                collect_expr_ident_names(arm.value, arena, out);
            }
        }
        _ => {}
    }
}

fn populate_derived_col_deps(cols: &mut [DirColumn], arena: &AstArena) {
    let mut direct: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let col_names: BTreeSet<String> = cols.iter().map(|c| c.name.clone()).collect();
    let physical_names: BTreeSet<String> = cols
        .iter()
        .filter(|c| c.physical_index.is_some())
        .map(|c| c.name.clone())
        .collect();
    for col in cols.iter() {
        if let Some(expr_id) = col.derived_expr {
            let mut idents = BTreeSet::new();
            collect_expr_ident_names(expr_id, arena, &mut idents);
            idents.retain(|n| col_names.contains(n));
            direct.insert(col.name.clone(), idents);
        }
    }
    for col in cols.iter_mut() {
        if col.derived_expr.is_none() {
            continue;
        }
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut work: Vec<String> = direct
            .get(&col.name)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        while let Some(cur) = work.pop() {
            if !visited.insert(cur.clone()) {
                continue;
            }
            if physical_names.contains(&cur) {
                col.derived_deps.insert(cur);
            } else if let Some(nexts) = direct.get(&cur) {
                for n in nexts {
                    if !visited.contains(n) {
                        work.push(n.clone());
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_snapshot_write_masks(
    stmts: &[StmtId],
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    regions: &[DirRegion],
    local_regions: &mut BTreeMap<String, String>,
    cursor_regions: &mut BTreeMap<String, String>,
    in_params: &BTreeSet<String>,
    fn_effects: &BTreeMap<String, BTreeSet<ColumnEffect>>,
    out: &mut BTreeMap<StmtId, u64>,
) {
    let arena = &module.arena;
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                if let Some(pl_name) = extract_region_ctor_name(*init, arena) {
                    let resolved = resolve_region_alias_name(pl_name, module);
                    if regions.iter().any(|pl| pl.name == resolved) {
                        local_regions.insert(arena.text.resolve(*name).to_string(), resolved);
                    }
                }
            }
            Stmt::Snapshot { region_expr, body } => {
                let target_region = resolve_region_name(*region_expr, arena, local_regions);
                let mut mask: u64 = 0;
                if let Some(reg) = regions.iter().find(|r| r.name == target_region) {
                    let phys_slots = reg
                        .columns
                        .iter()
                        .filter_map(|c| c.physical_index)
                        .max()
                        .map_or(0, |m| m + 1);
                    let all_mask = if phys_slots >= 64 {
                        u64::MAX
                    } else {
                        (1u64 << phys_slots) - 1
                    };
                    let mut body_effects = BTreeSet::new();
                    let mut body_calls = Vec::new();
                    let mut body_regions = local_regions.clone();
                    let mut body_cursors = cursor_regions.clone();
                    let eff_ctx = EffectCtx {
                        module,
                        comptime_branches,
                        regions,
                        in_params,
                    };
                    for &b in body {
                        collect_stmt_effects(
                            b,
                            eff_ctx,
                            &mut body_regions,
                            &mut body_cursors,
                            &mut body_effects,
                            &mut body_calls,
                        );
                    }
                    for edge in body_calls {
                        if let Some(callee_effs) = fn_effects.get(&edge.callee) {
                            for eff in callee_effs {
                                let mapped_region = edge
                                    .region_remap
                                    .get(&eff.region)
                                    .cloned()
                                    .unwrap_or_else(|| eff.region.clone());
                                expand_mapped_column_effect(
                                    regions,
                                    mapped_region,
                                    &eff.column,
                                    eff.access,
                                    &mut body_effects,
                                );
                            }
                        }
                    }
                    for eff in body_effects {
                        if eff.region == target_region && eff.access == ColumnAccess::Write {
                            if eff.column == "*" {
                                mask = all_mask;
                            } else if let Some(group_name) = eff.column.strip_prefix("@fuse:") {
                                if let Some(grp) =
                                    reg.fused_word_groups.iter().find(|g| g.name == group_name)
                                {
                                    if grp.phys_col_idx < 64 {
                                        mask |= 1u64 << grp.phys_col_idx;
                                    }
                                }
                            } else if let Some(col) =
                                reg.columns.iter().find(|c| c.name == eff.column)
                            {
                                let phys_idx = col
                                    .fuse_group
                                    .as_ref()
                                    .map(|fg| fg.word_phys_idx)
                                    .or(col.physical_index);
                                if let Some(idx) = phys_idx {
                                    if idx < 64 {
                                        mask |= 1u64 << idx;
                                    }
                                }
                            }
                        } else if eff.region == "<unknown>" && eff.access == ColumnAccess::Write {
                            mask = all_mask;
                        }
                    }
                }
                out.insert(sid, mask);
                let mut inner_regions = local_regions.clone();
                let mut inner_cursors = cursor_regions.clone();
                collect_snapshot_write_masks(
                    body,
                    module,
                    comptime_branches,
                    regions,
                    &mut inner_regions,
                    &mut inner_cursors,
                    in_params,
                    fn_effects,
                    out,
                );
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if let Some((cursor_var, pl_name, negated)) =
                    extract_try_get_cursor(*cond, arena, local_regions)
                {
                    if negated {
                        let mut then_regions = local_regions.clone();
                        let mut then_cursors = cursor_regions.clone();
                        collect_snapshot_write_masks(
                            then_body,
                            module,
                            comptime_branches,
                            regions,
                            &mut then_regions,
                            &mut then_cursors,
                            in_params,
                            fn_effects,
                            out,
                        );
                        cursor_regions.insert(cursor_var, pl_name);
                        let mut else_regions = local_regions.clone();
                        let mut else_cursors = cursor_regions.clone();
                        collect_snapshot_write_masks(
                            else_body,
                            module,
                            comptime_branches,
                            regions,
                            &mut else_regions,
                            &mut else_cursors,
                            in_params,
                            fn_effects,
                            out,
                        );
                    } else {
                        let mut then_regions = local_regions.clone();
                        let mut then_cursors = cursor_regions.clone();
                        then_cursors.insert(cursor_var, pl_name);
                        collect_snapshot_write_masks(
                            then_body,
                            module,
                            comptime_branches,
                            regions,
                            &mut then_regions,
                            &mut then_cursors,
                            in_params,
                            fn_effects,
                            out,
                        );
                        let mut else_regions = local_regions.clone();
                        let mut else_cursors = cursor_regions.clone();
                        collect_snapshot_write_masks(
                            else_body,
                            module,
                            comptime_branches,
                            regions,
                            &mut else_regions,
                            &mut else_cursors,
                            in_params,
                            fn_effects,
                            out,
                        );
                    }
                } else {
                    let mut then_regions = local_regions.clone();
                    let mut then_cursors = cursor_regions.clone();
                    collect_snapshot_write_masks(
                        then_body,
                        module,
                        comptime_branches,
                        regions,
                        &mut then_regions,
                        &mut then_cursors,
                        in_params,
                        fn_effects,
                        out,
                    );
                    let mut else_regions = local_regions.clone();
                    let mut else_cursors = cursor_regions.clone();
                    collect_snapshot_write_masks(
                        else_body,
                        module,
                        comptime_branches,
                        regions,
                        &mut else_regions,
                        &mut else_cursors,
                        in_params,
                        fn_effects,
                        out,
                    );
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let mut body_regions = local_regions.clone();
                let mut body_cursors = cursor_regions.clone();
                let var_name = arena.text.resolve(*var).to_string();
                if let Some(pl) = extract_region_get_call(*init, arena, local_regions) {
                    body_cursors.insert(var_name, pl);
                } else {
                    body_cursors.remove(&var_name);
                }
                collect_snapshot_write_masks(
                    body,
                    module,
                    comptime_branches,
                    regions,
                    &mut body_regions,
                    &mut body_cursors,
                    in_params,
                    fn_effects,
                    out,
                );
                let mut else_regions = local_regions.clone();
                let mut else_cursors = cursor_regions.clone();
                collect_snapshot_write_masks(
                    else_body,
                    module,
                    comptime_branches,
                    regions,
                    &mut else_regions,
                    &mut else_cursors,
                    in_params,
                    fn_effects,
                    out,
                );
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                let mut body_regions = local_regions.clone();
                let mut body_cursors = cursor_regions.clone();
                let target = resolve_region_name(*region_expr, arena, local_regions);
                body_cursors.insert(arena.text.resolve(*var).to_string(), target);
                collect_snapshot_write_masks(
                    body,
                    module,
                    comptime_branches,
                    regions,
                    &mut body_regions,
                    &mut body_cursors,
                    in_params,
                    fn_effects,
                    out,
                );
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    let mut arm_regions = local_regions.clone();
                    let mut arm_cursors = cursor_regions.clone();
                    collect_snapshot_write_masks(
                        &arm.body,
                        module,
                        comptime_branches,
                        regions,
                        &mut arm_regions,
                        &mut arm_cursors,
                        in_params,
                        fn_effects,
                        out,
                    );
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body) => {
                let mut body_regions = local_regions.clone();
                let mut body_cursors = cursor_regions.clone();
                collect_snapshot_write_masks(
                    body,
                    module,
                    comptime_branches,
                    regions,
                    &mut body_regions,
                    &mut body_cursors,
                    in_params,
                    fn_effects,
                    out,
                );
            }
            _ => {}
        }
    }
}

fn emit_fuse_group_effect(
    regions: &[DirRegion],
    region_name: &str,
    col_name: &str,
    access: ColumnAccess,
    effects: &mut BTreeSet<ColumnEffect>,
) {
    if !matches!(access, ColumnAccess::Read | ColumnAccess::Write) {
        return;
    }
    if let Some(reg) = regions.iter().find(|r| r.name == region_name) {
        if let Some(col) = reg.columns.iter().find(|c| c.name == col_name) {
            if let Some(fg) = &col.fuse_group {
                effects.insert(ColumnEffect {
                    region: region_name.to_string(),
                    column: format!("@fuse:{}", fg.group),
                    access,
                });
            }
        }
    }
}

fn expand_mapped_column_effect(
    regions: &[DirRegion],
    mapped_region: String,
    col_name: &str,
    access: ColumnAccess,
    out: &mut BTreeSet<ColumnEffect>,
) {
    emit_fuse_group_effect(regions, &mapped_region, col_name, access, out);
    out.insert(ColumnEffect {
        region: mapped_region,
        column: col_name.to_string(),
        access,
    });
}

fn record_column_read_effect(
    regions: &[DirRegion],
    region_name: &str,
    col_name: &str,
    effects: &mut BTreeSet<ColumnEffect>,
) {
    if let Some(reg) = regions.iter().find(|r| r.name == region_name) {
        if let Some(col) = reg.columns.iter().find(|c| c.name == col_name) {
            if col.derived_expr.is_some() {
                for dep in &col.derived_deps {
                    effects.insert(ColumnEffect {
                        region: region_name.to_string(),
                        column: dep.clone(),
                        access: ColumnAccess::Read,
                    });
                    emit_fuse_group_effect(regions, region_name, dep, ColumnAccess::Read, effects);
                }
                return;
            }
            if let Some(fg) = &col.fuse_group {
                effects.insert(ColumnEffect {
                    region: region_name.to_string(),
                    column: format!("@fuse:{}", fg.group),
                    access: ColumnAccess::Read,
                });
            }
        }
    }
    effects.insert(ColumnEffect {
        region: region_name.to_string(),
        column: col_name.to_string(),
        access: ColumnAccess::Read,
    });
}

fn record_column_write_effect(
    regions: &[DirRegion],
    region_name: &str,
    col_name: &str,
    effects: &mut BTreeSet<ColumnEffect>,
) {
    emit_fuse_group_effect(regions, region_name, col_name, ColumnAccess::Write, effects);
    effects.insert(ColumnEffect {
        region: region_name.to_string(),
        column: col_name.to_string(),
        access: ColumnAccess::Write,
    });
}

fn extract_capabilities(attrs: &[Attr]) -> BTreeSet<String> {
    let mut caps = BTreeSet::new();
    for attr in attrs {
        if attr.name == "Capability" {
            for arg in &attr.args {
                let raw = arg.value.trim();
                let cap = raw.strip_prefix("Capability.").unwrap_or(raw);
                if !cap.is_empty() {
                    caps.insert(cap.to_string());
                }
            }
        }
    }
    caps
}

fn infer_fn_direct_effects(
    func: &FnDecl,
    module: &Module,
    comptime_branches: &BTreeMap<StmtId, bool>,
    regions: &[DirRegion],
) -> (
    BTreeSet<ColumnEffect>,
    Vec<CallEdge>,
    BTreeMap<String, String>,
) {
    let mut effects = BTreeSet::new();
    let mut calls = Vec::new();

    let mut param_region: BTreeMap<String, String> = BTreeMap::new();
    let mut in_params: BTreeSet<String> = BTreeSet::new();
    for p in &func.params {
        if matches!(p.mode, dekker_front::ast::ParamMode::In) {
            in_params.insert(p.name.clone());
        }
        let pname = resolve_region_alias_name(&p.ty.name, module);
        if regions.iter().any(|pl| pl.name == pname) {
            param_region.insert(p.name.clone(), pname);
        } else if let Some(wp) = func
            .where_preds
            .iter()
            .find(|w| w.param == p.ty.name && w.is_has)
        {
            param_region.insert(p.name.clone(), wp.target.clone());
        }
    }

    match &func.body {
        FnBody::Block(stmts) => {
            let mut cursor_region: BTreeMap<String, String> = BTreeMap::new();
            let ctx = EffectCtx {
                module,
                comptime_branches,
                regions,
                in_params: &in_params,
            };
            for &stmt_id in stmts {
                collect_stmt_effects(
                    stmt_id,
                    ctx,
                    &mut param_region,
                    &mut cursor_region,
                    &mut effects,
                    &mut calls,
                );
            }
        }
        FnBody::Todo => {
            // Unimplemented / extern functions may read/write any mutable region argument passed to them.
            for (pname, rname) in &param_region {
                effects.insert(ColumnEffect {
                    region: rname.clone(),
                    column: "*".to_string(),
                    access: ColumnAccess::Read,
                });
                if !in_params.contains(pname) {
                    effects.insert(ColumnEffect {
                        region: rname.clone(),
                        column: "*".to_string(),
                        access: ColumnAccess::Write,
                    });
                }
            }
        }
    }
    (effects, calls, param_region)
}

fn extract_try_get_cursor(
    expr_id: ExprId,
    arena: &AstArena,
    param_region: &BTreeMap<String, String>,
) -> Option<(String, String, bool)> {
    let (inner, negated) = match arena.expr(expr_id) {
        Expr::Unary {
            op: UnaryOp::Not,
            rhs,
        } => (*rhs, true),
        _ => (expr_id, false),
    };
    if let Expr::Call { callee, args } = arena.expr(inner) {
        if let Expr::Field { base, field } = arena.expr(*callee) {
            if matches!(arena.text.resolve(*field), "TryGet" | "TryGetAt") && args.len() == 2 {
                if let Expr::OutVar(out_sym) = arena.expr(args[1]) {
                    let region_name = resolve_region_name(*base, arena, param_region);
                    let var_name = arena.text.resolve(*out_sym).to_string();
                    return Some((var_name, region_name, negated));
                }
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
pub(crate) struct EffectCtx<'a> {
    pub(crate) module: &'a Module,
    pub(crate) comptime_branches: &'a BTreeMap<StmtId, bool>,
    pub(crate) regions: &'a [DirRegion],
    pub(crate) in_params: &'a BTreeSet<String>,
}

pub(crate) fn collect_stmt_effects(
    stmt_id: StmtId,
    ctx: EffectCtx<'_>,
    param_region: &mut BTreeMap<String, String>,
    cursor_region: &mut BTreeMap<String, String>,
    effects: &mut BTreeSet<ColumnEffect>,
    calls: &mut Vec<CallEdge>,
) {
    let module = ctx.module;
    let comptime_branches = ctx.comptime_branches;
    let regions = ctx.regions;
    let arena = &module.arena;
    if arena.ghost_stmts.contains(&stmt_id) {
        return;
    }
    match arena.stmt(stmt_id) {
        Stmt::GhostBlock(_) => {}
        Stmt::Parallel(branches) => {
            for &s in branches {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Foreach {
            var,
            region_expr,
            body,
            ..
        } => {
            let target_region = resolve_region_name(*region_expr, arena, param_region);
            let var_name = arena.text.resolve(*var).to_string();
            let prev = cursor_region.insert(var_name.clone(), target_region);
            for &s in body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
            if let Some(old) = prev {
                cursor_region.insert(var_name, old);
            } else {
                cursor_region.remove(&var_name);
            }
        }
        Stmt::Assign { target, op, value } => {
            if let Some((pl, col)) = resolve_field_access(*target, arena, cursor_region) {
                if !matches!(op, dekker_front::ast::AssignOp::Assign) {
                    record_column_read_effect(regions, &pl, &col, effects);
                }
                record_column_write_effect(regions, &pl, &col, effects);
            } else if let Some((pl, col, id_expr)) =
                resolve_indexed_field_access(*target, arena, param_region)
            {
                if !matches!(op, dekker_front::ast::AssignOp::Assign) {
                    record_column_read_effect(regions, &pl, &col, effects);
                }
                record_column_write_effect(regions, &pl, &col, effects);
                collect_expr_reads(id_expr, ctx, param_region, cursor_region, effects, calls);
            }
            collect_expr_reads(*value, ctx, param_region, cursor_region, effects, calls);
        }
        Stmt::VarDecl { name, init, .. } => {
            if let Some(pl_name) = extract_region_init_name(*init, arena) {
                let resolved = resolve_region_alias_name(pl_name, module);
                if regions.iter().any(|pl| pl.name == resolved) {
                    param_region.insert(arena.text.resolve(*name).to_string(), resolved);
                }
            }
            collect_expr_reads(*init, ctx, param_region, cursor_region, effects, calls);
        }
        Stmt::ExprStmt(e) => {
            collect_expr_reads(*e, ctx, param_region, cursor_region, effects, calls);
        }
        Stmt::Return(Some(e)) => {
            collect_expr_reads(*e, ctx, param_region, cursor_region, effects, calls);
        }
        Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            if arena.comptime_if_stmts.contains(&stmt_id) {
                let selected = comptime_branches.get(&stmt_id).copied().unwrap_or(false);
                for &s in if selected { then_body } else { else_body } {
                    collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
                }
                return;
            }
            collect_expr_reads(*cond, ctx, param_region, cursor_region, effects, calls);
            if let Some((cursor_var, pl_name, negated)) =
                extract_try_get_cursor(*cond, arena, param_region)
            {
                if negated {
                    for &s in then_body {
                        collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
                    }
                    cursor_region.insert(cursor_var, pl_name);
                    for &s in else_body {
                        collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
                    }
                } else {
                    let prev = cursor_region.insert(cursor_var.clone(), pl_name);
                    for &s in then_body {
                        collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
                    }
                    if let Some(old) = prev {
                        cursor_region.insert(cursor_var, old);
                    } else {
                        cursor_region.remove(&cursor_var);
                    }
                    for &s in else_body {
                        collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
                    }
                }
                return;
            }
            for &s in then_body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
            for &s in else_body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            collect_expr_reads(*init, ctx, param_region, cursor_region, effects, calls);
            let var_name = arena.text.resolve(*var).to_string();
            let prev = if let Some(pl) = extract_region_get_call(*init, arena, param_region) {
                Some(cursor_region.insert(var_name.clone(), pl))
            } else {
                cursor_region.remove(&var_name).map(Some)
            };
            for &s in body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
            match prev {
                Some(Some(old)) => {
                    cursor_region.insert(var_name, old);
                }
                Some(None) => {
                    cursor_region.remove(&var_name);
                }
                None => {}
            }
            for &s in else_body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Switch { scrutinee, arms } => {
            collect_expr_reads(*scrutinee, ctx, param_region, cursor_region, effects, calls);
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    collect_expr_reads(pat, ctx, param_region, cursor_region, effects, calls);
                }
                for &s in &arm.body {
                    collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
                }
            }
        }
        Stmt::While { cond, body } => {
            collect_expr_reads(*cond, ctx, param_region, cursor_region, effects, calls);
            for &s in body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            if let Some(i) = init {
                collect_stmt_effects(*i, ctx, param_region, cursor_region, effects, calls);
            }
            if let Some(c) = cond {
                collect_expr_reads(*c, ctx, param_region, cursor_region, effects, calls);
            }
            if let Some(st) = step {
                collect_stmt_effects(*st, ctx, param_region, cursor_region, effects, calls);
            }
            for &s in body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::ForRange {
            start, end, body, ..
        } => {
            collect_expr_reads(*start, ctx, param_region, cursor_region, effects, calls);
            collect_expr_reads(*end, ctx, param_region, cursor_region, effects, calls);
            for &s in body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Defer { body } => {
            for &s in body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Stmt::Snapshot { region_expr, body } => {
            collect_expr_reads(
                *region_expr,
                ctx,
                param_region,
                cursor_region,
                effects,
                calls,
            );
            let target = resolve_region_name(*region_expr, arena, param_region);
            effects.insert(ColumnEffect {
                region: target,
                column: "*".to_string(),
                access: ColumnAccess::Destroy,
            });
            for &s in body {
                collect_stmt_effects(s, ctx, param_region, cursor_region, effects, calls);
            }
        }
    }
}

fn collect_expr_reads(
    expr_id: ExprId,
    ctx: EffectCtx<'_>,
    param_region: &BTreeMap<String, String>,
    cursor_region: &mut BTreeMap<String, String>,
    effects: &mut BTreeSet<ColumnEffect>,
    calls: &mut Vec<CallEdge>,
) {
    let module = ctx.module;
    let arena = &module.arena;
    match arena.expr(expr_id) {
        Expr::Field { base, field } => {
            let mut b = *base;
            while let Expr::Grouped(inner) = arena.expr(b) {
                b = *inner;
            }
            if let Expr::Ident(base_sym) = arena.expr(b) {
                let base_name = arena.text.resolve(*base_sym);
                if let Some(pl) = cursor_region.get(base_name) {
                    record_column_read_effect(ctx.regions, pl, arena.text.resolve(*field), effects);
                    return;
                }
            } else if let Expr::BitIndex {
                base: reg_expr,
                bit: id_expr,
            } = arena.expr(b)
            {
                if let Some(pl) = resolve_known_region_var(*reg_expr, arena, param_region) {
                    record_column_read_effect(
                        ctx.regions,
                        &pl,
                        arena.text.resolve(*field),
                        effects,
                    );
                    collect_expr_reads(*id_expr, ctx, param_region, cursor_region, effects, calls);
                    return;
                }
            }
            collect_expr_reads(*base, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::OptionalField { base, field } => {
            if let Some(pl) = extract_region_get_call(*base, arena, param_region) {
                record_column_read_effect(ctx.regions, &pl, arena.text.resolve(*field), effects);
            }
            collect_expr_reads(*base, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::NumericConversion { receiver, .. } => {
            collect_expr_reads(*receiver, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::BitIndex { base, bit } => {
            collect_expr_reads(*base, ctx, param_region, cursor_region, effects, calls);
            collect_expr_reads(*bit, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_reads(*base, ctx, param_region, cursor_region, effects, calls);
            collect_expr_reads(*hi, ctx, param_region, cursor_region, effects, calls);
            collect_expr_reads(*lo, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::Ref(rhs) => {
            if let Some((pl, col)) = resolve_field_access(*rhs, arena, cursor_region) {
                record_column_read_effect(ctx.regions, &pl, &col, effects);
                record_column_write_effect(ctx.regions, &pl, &col, effects);
            } else if let Some((pl, col, id_expr)) =
                resolve_indexed_field_access(*rhs, arena, param_region)
            {
                record_column_read_effect(ctx.regions, &pl, &col, effects);
                record_column_write_effect(ctx.regions, &pl, &col, effects);
                collect_expr_reads(id_expr, ctx, param_region, cursor_region, effects, calls);
            } else {
                collect_expr_reads(*rhs, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Expr::Grouped(rhs) | Expr::Move(rhs) | Expr::Unary { rhs, .. } | Expr::Try(rhs) => {
            collect_expr_reads(*rhs, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_expr_reads(*lhs, ctx, param_region, cursor_region, effects, calls);
            collect_expr_reads(*rhs, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::Call { callee, args } => {
            let mut cu = *callee;
            while let Expr::Grouped(inner) = arena.expr(cu) {
                cu = *inner;
            }
            if let Expr::Field { base, field } = arena.expr(cu) {
                let method = arena.text.resolve(*field);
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
                    let pl = resolve_region_name(*base, arena, param_region);
                    effects.insert(ColumnEffect {
                        region: pl.clone(),
                        column: "*".to_string(),
                        access: ColumnAccess::Spawn,
                    });
                    if matches!(method, "SpawnDefault" | "TrySpawnDefault") {
                        // `*Default` zeroes every physical column on the allocated/reused slot.
                        effects.insert(ColumnEffect {
                            region: pl,
                            column: "*".to_string(),
                            access: ColumnAccess::Write,
                        });
                    }
                } else if matches!(
                    method,
                    "Destroy"
                        | "FlipFrame"
                        | "Release"
                        | "Drop"
                        | "PageFlip"
                        | "PageFlipSwap"
                        | "SweepOrphans"
                        | "Rollback"
                        | "Freeze"
                        | "AdvancePhase"
                        | "Reclaim"
                ) {
                    let pl = resolve_region_name(*base, arena, param_region);
                    effects.insert(ColumnEffect {
                        region: pl,
                        column: "*".to_string(),
                        access: ColumnAccess::Destroy,
                    });
                    if method == "SweepOrphans" {
                        for &arg_id in args {
                            let mut au = arg_id;
                            while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
                                arena.expr(au)
                            {
                                au = *inner;
                            }
                            let parent_pl = resolve_region_name(au, arena, param_region);
                            effects.insert(ColumnEffect {
                                region: parent_pl,
                                column: "*".to_string(),
                                access: ColumnAccess::Read,
                            });
                        }
                    } else if matches!(method, "PageFlip" | "PageFlipSwap") {
                        for &arg_id in args {
                            let mut au = arg_id;
                            while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
                                arena.expr(au)
                            {
                                au = *inner;
                            }
                            let src_pl = resolve_region_name(au, arena, param_region);
                            effects.insert(ColumnEffect {
                                region: src_pl,
                                column: "*".to_string(),
                                access: ColumnAccess::Destroy,
                            });
                        }
                    }
                } else if method == "Find" {
                    let pl = resolve_region_name(*base, arena, param_region);
                    if ctx.regions.iter().any(|r| r.name == pl) {
                        effects.insert(ColumnEffect {
                            region: pl,
                            column: "*".to_string(),
                            access: ColumnAccess::Read,
                        });
                    }
                } else if matches!(
                    method,
                    "FreezeBase" | "FlushDeltas" | "DiscardDeltas" | "Sync" | "Commit"
                ) {
                    let pl = resolve_region_name(*base, arena, param_region);
                    effects.insert(ColumnEffect {
                        region: pl,
                        column: "*".to_string(),
                        access: ColumnAccess::Write,
                    });
                } else if method == "DelegateCap" {
                    let pl = resolve_region_name(*base, arena, param_region);
                    effects.insert(ColumnEffect {
                        region: pl,
                        column: "*".to_string(),
                        access: ColumnAccess::Read,
                    });
                } else if method == "AdviseCold" && args.len() == 1 {
                    let pl = resolve_region_name(*base, arena, param_region);
                    if let Expr::Ident(col_sym) = arena.expr(args[0]) {
                        record_column_read_effect(
                            ctx.regions,
                            &pl,
                            arena.text.resolve(*col_sym),
                            effects,
                        );
                    }
                } else if method == "MigrateTo" && args.len() == 1 {
                    let src_pl = resolve_region_name(*base, arena, param_region);
                    effects.insert(ColumnEffect {
                        region: src_pl,
                        column: "*".to_string(),
                        access: ColumnAccess::Read,
                    });
                    let mut au = args[0];
                    while let Expr::Grouped(inner) | Expr::Ref(inner) = arena.expr(au) {
                        au = *inner;
                    }
                    let dst_pl = resolve_region_name(au, arena, param_region);
                    effects.insert(ColumnEffect {
                        region: dst_pl.clone(),
                        column: "*".to_string(),
                        access: ColumnAccess::Spawn,
                    });
                    effects.insert(ColumnEffect {
                        region: dst_pl,
                        column: "*".to_string(),
                        access: ColumnAccess::Write,
                    });
                } else if method == "Compact" {
                    let mut bu = *base;
                    while let Expr::Grouped(inner) | Expr::Ref(inner) = arena.expr(bu) {
                        bu = *inner;
                    }
                    let pl = resolve_region_name(bu, arena, param_region);
                    effects.insert(ColumnEffect {
                        region: pl.clone(),
                        column: "*".to_string(),
                        access: ColumnAccess::Destroy,
                    });
                    for &arg_id in args {
                        let mut au = arg_id;
                        while let Expr::Grouped(inner) | Expr::Ref(inner) = arena.expr(au) {
                            au = *inner;
                        }
                        let dep_pl = resolve_region_name(au, arena, param_region);
                        if let Some(dep_reg) = ctx.regions.iter().find(|r| r.name == dep_pl) {
                            for col_idx in
                                region_fk_col_indices(dep_reg, &pl, &ctx.module.type_aliases)
                            {
                                effects.insert(ColumnEffect {
                                    region: dep_pl.clone(),
                                    column: dep_reg.columns[col_idx].name.clone(),
                                    access: ColumnAccess::Write,
                                });
                            }
                        } else {
                            effects.insert(ColumnEffect {
                                region: dep_pl,
                                column: "*".to_string(),
                                access: ColumnAccess::Write,
                            });
                        }
                    }
                } else if method == "ColumnSpan" && args.len() == 1 {
                    let mut bu = *base;
                    while let Expr::Grouped(inner) = arena.expr(bu) {
                        bu = *inner;
                    }
                    let is_in_param = matches!(
                        arena.expr(bu),
                        Expr::Ident(sym) if ctx.in_params.contains(arena.text.resolve(*sym))
                    );
                    let pl = resolve_region_name(bu, arena, param_region);
                    let col_name = match arena.expr(args[0]) {
                        Expr::Ident(col_sym) => arena.text.resolve(*col_sym).to_string(),
                        _ => "*".to_string(),
                    };
                    record_column_read_effect(ctx.regions, &pl, &col_name, effects);
                    if !is_in_param {
                        record_column_write_effect(ctx.regions, &pl, &col_name, effects);
                    }
                } else if method == "Sum" && args.len() == 1 {
                    let mut bu = *base;
                    while let Expr::Grouped(inner) = arena.expr(bu) {
                        bu = *inner;
                    }
                    let pl = resolve_region_name(bu, arena, param_region);
                    if let Expr::Ident(col_sym) = arena.expr(args[0]) {
                        record_column_read_effect(
                            ctx.regions,
                            &pl,
                            arena.text.resolve(*col_sym),
                            effects,
                        );
                    }
                } else if !matches!(
                    method,
                    "Init"
                        | "OpenPersistent"
                        | "OpenShared"
                        | "Get"
                        | "TryGet"
                        | "TryGetAt"
                        | "Reserve"
                        | "Sum"
                ) {
                    let mut b = *base;
                    while let Expr::Grouped(inner) = arena.expr(b) {
                        b = *inner;
                    }
                    let recv_ty = match arena.expr(b) {
                        Expr::Ident(sym) => {
                            let bname = arena.text.resolve(*sym);
                            if let Some(pl) = param_region.get(bname) {
                                Some(pl.clone())
                            } else {
                                let resolved = resolve_region_alias_name(bname, module);
                                if module.implements.iter().any(|imp| {
                                    resolve_region_alias_name(&imp.target_ty, module) == resolved
                                }) {
                                    Some(resolved)
                                } else {
                                    None
                                }
                            }
                        }
                        _ => None,
                    };
                    for imp in &module.implements {
                        let imp_ty = resolve_region_alias_name(&imp.target_ty, module);
                        if let Some(ref rt) = recv_ty {
                            if &imp_ty != rt {
                                continue;
                            }
                        }
                        if let Some(callee_meth) = imp.methods.iter().find(|m| m.name == method) {
                            let mut region_remap = BTreeMap::new();
                            for (idx, param) in callee_meth.params.iter().enumerate() {
                                if let Some(&arg_id) = args.get(idx) {
                                    if let Expr::Ident(arg_sym) = arena.expr(arg_id) {
                                        let arg_name = arena.text.resolve(*arg_sym);
                                        if let Some(caller_pl) = param_region.get(arg_name) {
                                            if let Some(wp) = callee_meth
                                                .where_preds
                                                .iter()
                                                .find(|w| w.param == param.ty.name && w.is_has)
                                            {
                                                region_remap
                                                    .insert(wp.target.clone(), caller_pl.clone());
                                            }
                                        }
                                    }
                                }
                            }
                            calls.push(CallEdge {
                                callee: format!("{}.{}", imp_ty, method),
                                region_remap,
                            });
                        }
                    }
                }
            } else if let Expr::Ident(fn_sym) = arena.expr(cu) {
                let callee_name = arena.text.resolve(*fn_sym);
                if let Some(callee_fn) = module.functions.iter().find(|f| f.name == callee_name) {
                    let mut region_remap = BTreeMap::new();
                    for (idx, param) in callee_fn.params.iter().enumerate() {
                        if let Some(&arg_id) = args.get(idx) {
                            if let Expr::Ident(arg_sym) = arena.expr(arg_id) {
                                let arg_name = arena.text.resolve(*arg_sym);
                                if let Some(caller_pl) = param_region.get(arg_name) {
                                    if let Some(wp) = callee_fn
                                        .where_preds
                                        .iter()
                                        .find(|w| w.param == param.ty.name && w.is_has)
                                    {
                                        region_remap.insert(wp.target.clone(), caller_pl.clone());
                                    }
                                }
                            }
                        }
                    }
                    calls.push(CallEdge {
                        callee: callee_name.to_string(),
                        region_remap,
                    });
                } else if let Some(callee_pipe) =
                    module.pipelines.iter().find(|p| p.name == callee_name)
                {
                    for (idx, param) in callee_pipe.params.iter().enumerate() {
                        if let Some(&arg_id) = args.get(idx) {
                            let mut au = arg_id;
                            while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
                                arena.expr(au)
                            {
                                au = *inner;
                            }
                            if let Expr::Ident(arg_sym) = arena.expr(au) {
                                let arg_name = arena.text.resolve(*arg_sym);
                                if let Some(caller_pl) = param_region.get(arg_name) {
                                    effects.insert(ColumnEffect {
                                        region: caller_pl.clone(),
                                        column: "*".to_string(),
                                        access: ColumnAccess::Read,
                                    });
                                    if !matches!(param.mode, dekker_front::ast::ParamMode::In) {
                                        effects.insert(ColumnEffect {
                                            region: caller_pl.clone(),
                                            column: "*".to_string(),
                                            access: ColumnAccess::Write,
                                        });
                                    }
                                }
                            }
                        }
                    }
                } else if !is_known_builtin_fn(callee_name)
                    && !module.lattices.iter().any(|l| l.name == callee_name)
                {
                    // Opaque closure call: fail closed by assuming `Write` on mutable regions and
                    // `Destroy` (`S-`) on every non-`[Monotonic]` region in scope.
                    for (pname, reg_name) in param_region.iter() {
                        if !ctx.in_params.contains(pname) {
                            effects.insert(ColumnEffect {
                                region: reg_name.clone(),
                                column: "*".to_string(),
                                access: ColumnAccess::Write,
                            });
                        }
                        let is_mono = module
                            .regions
                            .iter()
                            .find(|r| r.name == *reg_name)
                            .is_some_and(|r| has_attr(&r.attrs, "Monotonic"));
                        if !is_mono {
                            effects.insert(ColumnEffect {
                                region: reg_name.clone(),
                                column: "*".to_string(),
                                access: ColumnAccess::Destroy,
                            });
                        }
                    }
                }
            }
            collect_expr_reads(*callee, ctx, param_region, cursor_region, effects, calls);
            for &arg in args {
                collect_expr_reads(arg, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                collect_expr_reads(val, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_reads(*scrutinee, ctx, param_region, cursor_region, effects, calls);
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    collect_expr_reads(pat, ctx, param_region, cursor_region, effects, calls);
                }
                collect_expr_reads(arm.value, ctx, param_region, cursor_region, effects, calls);
            }
        }
        Expr::IsPattern { scrutinee, .. } => {
            collect_expr_reads(*scrutinee, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::Query { source, stages } => {
            collect_expr_reads(*source, ctx, param_region, cursor_region, effects, calls);
            let target_region = resolve_region_name(*source, arena, param_region);
            let mut joined_region: Option<String> = None;
            for stage in stages {
                let stage_rhs = if let Some(rhs) = stage.rhs_region {
                    collect_expr_reads(rhs, ctx, param_region, cursor_region, effects, calls);
                    let rname = resolve_region_name(rhs, arena, param_region);
                    if stage.op == "join" {
                        joined_region = Some(rname.clone());
                    }
                    Some(rname)
                } else {
                    None
                };
                let var_name = arena.text.resolve(stage.lambda_param).to_string();
                let prev = cursor_region.insert(var_name.clone(), target_region.clone());
                let second_region = if stage.op == "semi_join" {
                    stage_rhs.as_ref()
                } else {
                    joined_region.as_ref()
                };
                let prev2 = match (stage.second_param, second_region) {
                    (Some(sp), Some(jr)) => {
                        let sp_name = arena.text.resolve(sp).to_string();
                        let old = cursor_region.insert(sp_name.clone(), jr.clone());
                        Some((sp_name, old))
                    }
                    _ => None,
                };
                collect_expr_reads(
                    stage.lambda_body,
                    ctx,
                    param_region,
                    cursor_region,
                    effects,
                    calls,
                );
                if let Some(old) = prev {
                    cursor_region.insert(var_name, old);
                } else {
                    cursor_region.remove(&var_name);
                }
                if let Some((sp_name, old2)) = prev2 {
                    if let Some(o) = old2 {
                        cursor_region.insert(sp_name, o);
                    } else {
                        cursor_region.remove(&sp_name);
                    }
                }
            }
        }
        Expr::OkVal(Some(e)) | Expr::ErrVal(e) => {
            collect_expr_reads(*e, ctx, param_region, cursor_region, effects, calls);
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    collect_expr_reads(*e, ctx, param_region, cursor_region, effects, calls);
                }
            }
        }
        Expr::Lambda { params, body } => {
            let mut inner_param_region = param_region.clone();
            let mut inner_cursor_region = cursor_region.clone();
            for p in params {
                let pname = arena.text.resolve(p.name).to_string();
                inner_cursor_region.remove(&pname);
                if let Some(ty) = &p.ty {
                    let resolved = resolve_region_alias_name(&ty.name, module);
                    if ctx.regions.iter().any(|pl| pl.name == resolved) {
                        inner_param_region.insert(pname, resolved);
                    } else {
                        inner_param_region.remove(&pname);
                    }
                } else {
                    inner_param_region.remove(&pname);
                }
            }
            match body {
                LambdaBody::Expr(e) => {
                    collect_expr_reads(
                        *e,
                        ctx,
                        &inner_param_region,
                        &mut inner_cursor_region,
                        effects,
                        calls,
                    );
                }
                LambdaBody::Block(stmts) => {
                    for &s in stmts {
                        collect_stmt_effects(
                            s,
                            ctx,
                            &mut inner_param_region,
                            &mut inner_cursor_region,
                            effects,
                            calls,
                        );
                    }
                }
            }
        }
        Expr::IntLit(_)
        | Expr::CharLit(_, _)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

fn is_known_builtin_fn(name: &str) -> bool {
    name == "PrintLn" || check::AGENT_BUILTINS.iter().any(|(b, _, _)| *b == name)
}

pub(crate) fn resolve_region_name(
    expr_id: ExprId,
    arena: &AstArena,
    param_region: &BTreeMap<String, String>,
) -> String {
    if let Expr::Ident(sym) = arena.expr(expr_id) {
        let name = arena.text.resolve(*sym);
        if let Some(pl) = param_region.get(name) {
            return pl.clone();
        }
        return name.to_string();
    }
    "<unknown>".to_string()
}

fn resolve_known_region_var(
    mut expr_id: ExprId,
    arena: &AstArena,
    param_region: &BTreeMap<String, String>,
) -> Option<String> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    if let Expr::Ident(sym) = arena.expr(expr_id) {
        let name = arena.text.resolve(*sym);
        if let Some(pl) = param_region.get(name) {
            return Some(pl.clone());
        }
    }
    None
}

fn extract_region_get_call(
    mut expr_id: ExprId,
    arena: &AstArena,
    param_region: &BTreeMap<String, String>,
) -> Option<String> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    if let Expr::Call { callee, .. } = arena.expr(expr_id) {
        let mut cu = *callee;
        while let Expr::Grouped(inner) = arena.expr(cu) {
            cu = *inner;
        }
        if let Expr::Field { base, field } = arena.expr(cu) {
            if arena.text.resolve(*field) == "Get" {
                return resolve_known_region_var(*base, arena, param_region);
            }
        }
    }
    None
}

fn resolve_indexed_field_access(
    mut expr_id: ExprId,
    arena: &AstArena,
    param_region: &BTreeMap<String, String>,
) -> Option<(String, String, ExprId)> {
    loop {
        match arena.expr(expr_id) {
            Expr::Grouped(inner) => expr_id = *inner,
            Expr::BitIndex { base, .. } | Expr::BitSlice { base, .. } => {
                if matches!(arena.expr(*base), Expr::Field { .. }) {
                    expr_id = *base;
                } else {
                    return None;
                }
            }
            Expr::Field { base, field } => {
                let mut b = *base;
                while let Expr::Grouped(inner) = arena.expr(b) {
                    b = *inner;
                }
                if let Expr::BitIndex { base: reg, bit: id } = arena.expr(b) {
                    if let Some(pl) = resolve_known_region_var(*reg, arena, param_region) {
                        return Some((pl, arena.text.resolve(*field).to_string(), *id));
                    }
                }
                return None;
            }
            _ => return None,
        }
    }
}

fn resolve_field_access(
    expr_id: ExprId,
    arena: &AstArena,
    cursor_region: &BTreeMap<String, String>,
) -> Option<(String, String)> {
    match arena.expr(expr_id) {
        Expr::Field { base, field } => {
            if let Expr::Ident(sym) = arena.expr(*base) {
                let base_name = arena.text.resolve(*sym);
                if let Some(pl) = cursor_region.get(base_name) {
                    return Some((pl.clone(), arena.text.resolve(*field).to_string()));
                }
            }
            None
        }
        Expr::Grouped(inner) => resolve_field_access(*inner, arena, cursor_region),
        Expr::BitIndex { base, .. } | Expr::BitSlice { base, .. } => {
            resolve_field_access(*base, arena, cursor_region)
        }
        _ => None,
    }
}

fn push_len_str(out: &mut String, s: &str) {
    let _ = write!(out, "{}:{};", s.len(), s);
}

fn push_opt_str(out: &mut String, opt: Option<&str>) {
    match opt {
        Some(s) => {
            out.push_str("1:");
            push_len_str(out, s);
        }
        None => out.push_str("0;"),
    }
}

pub(crate) fn resolve_region_alias_name(name: &str, module: &Module) -> String {
    let mut cur = name;
    for _ in 0..32 {
        if let Some(ta) = module.type_aliases.iter().find(|t| t.name == cur) {
            cur = ta.base_ty.name.as_str();
        } else {
            break;
        }
    }
    cur.to_string()
}

/// If `expr_id` is `<Reg>.Init()`, `<Reg>.OpenPersistent(_)`, or `<Reg>.OpenShared(_)`
/// (ignoring grouping parentheses), returns `Reg`.
pub(crate) fn extract_region_ctor_name(mut expr_id: ExprId, arena: &AstArena) -> Option<&str> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    let Expr::Call { callee, args } = arena.expr(expr_id) else {
        return None;
    };
    let mut cu = *callee;
    while let Expr::Grouped(inner) = arena.expr(cu) {
        cu = *inner;
    }
    let Expr::Field { base, field } = arena.expr(cu) else {
        return None;
    };
    let method = arena.text.resolve(*field);
    let ok = (method == "Init" && args.is_empty())
        || (matches!(method, "OpenPersistent" | "OpenShared") && args.len() == 1);
    if !ok {
        return None;
    }
    let mut bu = *base;
    while let Expr::Grouped(inner) = arena.expr(bu) {
        bu = *inner;
    }
    if let Expr::Ident(sym) = arena.expr(bu) {
        Some(arena.text.resolve(*sym))
    } else {
        None
    }
}

/// If `expr_id` is `<Reg>.Init()` (ignoring grouping parentheses), returns `Reg`.
pub fn extract_region_init_name(mut expr_id: ExprId, arena: &AstArena) -> Option<&str> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    let Expr::Call { callee, args } = arena.expr(expr_id) else {
        return None;
    };
    if !args.is_empty() {
        return None;
    }
    let mut cu = *callee;
    while let Expr::Grouped(inner) = arena.expr(cu) {
        cu = *inner;
    }
    let Expr::Field { base, field } = arena.expr(cu) else {
        return None;
    };
    if arena.text.resolve(*field) != "Init" {
        return None;
    }
    let mut bu = *base;
    while let Expr::Grouped(inner) = arena.expr(bu) {
        bu = *inner;
    }
    if let Expr::Ident(sym) = arena.expr(bu) {
        Some(arena.text.resolve(*sym))
    } else {
        None
    }
}

pub(crate) struct TypeSizeCtx<'a> {
    pub(crate) module: &'a Module,
    pub(crate) region_index: &'a BTreeMap<String, usize>,
    pub(crate) struct_index: &'a BTreeMap<String, usize>,
    pub(crate) enum_index: &'a BTreeMap<String, usize>,
    pub(crate) type_aliases: &'a BTreeMap<String, refinement::ResolvedTypeAlias>,
}

pub(crate) fn align_up_u64(value: u64, alignment: u64) -> u64 {
    if alignment <= 1 {
        return value;
    }
    value.div_ceil(alignment).saturating_mul(alignment)
}

pub(crate) fn estimate_type_size_bytes(
    ty: &TypeRef,
    ctx: &TypeSizeCtx<'_>,
    visiting: &mut BTreeSet<String>,
) -> u64 {
    let ty = refinement::unwrap_alias_type_ref(ty, ctx.type_aliases);
    let base = match ty.name.as_str() {
        "void" => 0,
        "bool" | "i8" | "u8" | "byte" => 1,
        "i16" | "u16" => 2,
        "i32" | "u32" | "f32" | "Id" | "ProvenId" | "OwnedId" | "TextId" => 4,
        "i64" | "u64" | "f64" | "SliceRange" => 8,
        "str" => 16,
        "Region" | "Arena" | "Text" => 32,
        name if ctx.region_index.contains_key(name) => 32,
        name if ctx.struct_index.contains_key(name) && visiting.insert(name.to_string()) => {
            let size = ctx.module.structs[ctx.struct_index[name]]
                .fields
                .iter()
                .fold(0u64, |sum, field| {
                    sum.saturating_add(estimate_type_size_bytes(&field.ty, ctx, visiting))
                });
            visiting.remove(name);
            align_up_u64(size, 8)
        }
        name if ctx.enum_index.contains_key(name) => {
            match ctx.module.enums[ctx.enum_index[name]].backing_ty.as_deref() {
                Some("i8" | "u8") => 1,
                Some("i16" | "u16") => 2,
                Some("i64" | "u64") => 8,
                _ => 4,
            }
        }
        _ => 32,
    };
    let optional = if ty.optional { 8 } else { 0 };
    let error = ty.error_ty.as_ref().map_or(0, |err| {
        estimate_type_size_bytes(err, ctx, visiting).saturating_add(8)
    });
    base.saturating_add(optional).saturating_add(error)
}

/// Conservative 64-bit size of `DkRegion` (`256` B aligned header + `64 * 56` B `cols[64]`).
pub const DK_REGION_STRUCT_BYTES: u64 = 3840;

fn estimate_stack_promoted_region_bytes(
    ctx: &TypeSizeCtx<'_>,
    reg: &DirRegion,
    kind: StackPromotionKind,
) -> u64 {
    let cap = u64::from(reg.capacity);
    match kind {
        StackPromotionKind::StackArrays => {
            let cols_bytes = reg.columns.iter().fold(0u64, |sum, col| {
                let sz = estimate_type_size_bytes(&col.ty, ctx, &mut BTreeSet::new());
                sum.saturating_add(align_up_u64(cap.saturating_mul(sz), 8))
            });
            align_up_u64(8u64.saturating_add(cols_bytes), 64)
        }
        StackPromotionKind::StackDkRegion => {
            let linear = reg.is_monotonic || reg.is_frame;
            let slots = if linear { cap } else { 64 };
            let meta_bytes = if linear { 0u64 } else { 384 };
            let cols_bytes = reg.columns.iter().fold(0u64, |sum, col| {
                let sz = estimate_type_size_bytes(&col.ty, ctx, &mut BTreeSet::new());
                let banks = if col.is_tmr { 3u64 } else { 1u64 };
                sum.saturating_add(align_up_u64(slots.saturating_mul(sz), 64).saturating_mul(banks))
            });
            let buf_bytes = if linear && reg.columns.is_empty() {
                64
            } else {
                meta_bytes.saturating_add(cols_bytes)
            };
            DK_REGION_STRUCT_BYTES.saturating_add(buf_bytes)
        }
    }
}

/// Computes the deterministic stack byte footprint for an M13 stack-promoted local region.
pub fn stack_promoted_region_bytes(
    module: &Module,
    dir: &DirModule,
    reg: &DirRegion,
    kind: StackPromotionKind,
) -> u64 {
    let ctx = TypeSizeCtx {
        module,
        region_index: &dir.region_index,
        struct_index: &dir.struct_index,
        enum_index: &dir.enum_index,
        type_aliases: &dir.type_aliases,
    };
    estimate_stack_promoted_region_bytes(&ctx, reg, kind)
}

struct StackPromoCtx<'a> {
    module: &'a Module,
    policy: &'a DirPolicy,
    regions: &'a [DirRegion],
    region_index: &'a BTreeMap<String, usize>,
    struct_index: &'a BTreeMap<String, usize>,
    enum_index: &'a BTreeMap<String, usize>,
    type_aliases: &'a BTreeMap<String, refinement::ResolvedTypeAlias>,
    functions: &'a [DirFn],
    fn_index: &'a BTreeMap<String, usize>,
    comptime_branches: &'a BTreeMap<StmtId, bool>,
}

#[derive(Debug, Default)]
struct LocalUseSummary {
    escaped: bool,
    passed_to_declared_callee: bool,
    used_non_array_op: bool,
}

#[derive(Clone, Copy)]
struct LocalInspectEnv<'a> {
    var_name: &'a str,
    reg_name: &'a str,
    in_parallel: bool,
    in_lambda: bool,
    ctx: &'a StackPromoCtx<'a>,
}

fn analyze_stack_promoted_locals(ctx: &StackPromoCtx<'_>) -> BTreeMap<StmtId, StackPromotionKind> {
    let mut promoted = BTreeMap::new();
    for func in &ctx.module.functions {
        if let FnBody::Block(stmts) = &func.body {
            let mut fn_promoted_bytes = 0u64;
            scan_block_for_stack_promotions(
                stmts,
                false,
                ctx,
                &mut fn_promoted_bytes,
                &mut promoted,
            );
        }
    }
    for imp in &ctx.module.implements {
        for method in &imp.methods {
            if let FnBody::Block(stmts) = &method.body {
                let mut fn_promoted_bytes = 0u64;
                scan_block_for_stack_promotions(
                    stmts,
                    false,
                    ctx,
                    &mut fn_promoted_bytes,
                    &mut promoted,
                );
            }
        }
    }
    promoted
}

fn scan_block_for_stack_promotions(
    stmts: &[StmtId],
    in_parallel: bool,
    ctx: &StackPromoCtx<'_>,
    fn_promoted_bytes: &mut u64,
    promoted: &mut BTreeMap<StmtId, StackPromotionKind>,
) {
    let arena = &ctx.module.arena;
    let size_ctx = TypeSizeCtx {
        module: ctx.module,
        region_index: ctx.region_index,
        struct_index: ctx.struct_index,
        enum_index: ctx.enum_index,
        type_aliases: ctx.type_aliases,
    };
    for (idx, &sid) in stmts.iter().enumerate() {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { name, init, .. } => {
                if !in_parallel {
                    if let Some(reg_name) = extract_region_init_name(*init, arena) {
                        if let Some(&r_idx) = ctx.region_index.get(reg_name) {
                            let reg = &ctx.regions[r_idx];
                            if reg.capacity > 0
                                && reg.capacity <= 64
                                && !reg.is_resizable
                                && !reg.is_gpu
                                && !reg.is_scrambled
                                && !reg.is_tmr
                                && !reg.is_static
                                && !reg.is_page_flip
                                && !reg.is_owned_island
                                && !reg.is_snapshot
                                && !reg.is_interned
                                && !reg.is_append_delta
                                && !reg.has_cascade_cols
                                && !reg.is_persistent
                                && !reg.is_shared_mem
                                && !reg.is_shared_cap
                                && !reg.is_mpk
                                && reg.phase_decl.is_none()
                                && reg.guard_mode != GuardMode::Hardened
                            {
                                let var_name = arena.text.resolve(*name);
                                let env = LocalInspectEnv {
                                    var_name,
                                    reg_name: &reg.name,
                                    in_parallel: false,
                                    in_lambda: false,
                                    ctx,
                                };
                                let mut summary = LocalUseSummary::default();
                                inspect_stmts_for_local_region(
                                    &stmts[idx + 1..],
                                    env,
                                    &mut summary,
                                );
                                if !summary.escaped {
                                    let wants_stack_arrays = !summary.passed_to_declared_callee
                                        && !summary.used_non_array_op
                                        && (reg.is_monotonic || reg.is_frame)
                                        && !reg.is_variant;
                                    let kind = if wants_stack_arrays {
                                        StackPromotionKind::StackArrays
                                    } else {
                                        StackPromotionKind::StackDkRegion
                                    };
                                    let footprint =
                                        estimate_stack_promoted_region_bytes(&size_ctx, reg, kind);
                                    let hard_cap = match kind {
                                        StackPromotionKind::StackArrays => 4096,
                                        StackPromotionKind::StackDkRegion => 8192,
                                    };
                                    let within_hard_cap = footprint <= hard_cap;
                                    let within_policy_cap = match ctx.policy.max_stack_bytes {
                                        Some(max_bytes) if max_bytes > 0 => {
                                            fn_promoted_bytes.saturating_add(footprint)
                                                <= u64::from(max_bytes) / 2
                                        }
                                        _ => true,
                                    };
                                    if within_hard_cap && within_policy_cap {
                                        *fn_promoted_bytes =
                                            fn_promoted_bytes.saturating_add(footprint);
                                        promoted.insert(sid, kind);
                                    }
                                }
                            }
                        }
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
                    scan_block_for_stack_promotions(
                        if selected { then_body } else { else_body },
                        in_parallel,
                        ctx,
                        fn_promoted_bytes,
                        promoted,
                    );
                } else {
                    scan_block_for_stack_promotions(
                        then_body,
                        in_parallel,
                        ctx,
                        fn_promoted_bytes,
                        promoted,
                    );
                    scan_block_for_stack_promotions(
                        else_body,
                        in_parallel,
                        ctx,
                        fn_promoted_bytes,
                        promoted,
                    );
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                scan_block_for_stack_promotions(
                    body,
                    in_parallel,
                    ctx,
                    fn_promoted_bytes,
                    promoted,
                );
                scan_block_for_stack_promotions(
                    else_body,
                    in_parallel,
                    ctx,
                    fn_promoted_bytes,
                    promoted,
                );
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    scan_block_for_stack_promotions(
                        &arm.body,
                        in_parallel,
                        ctx,
                        fn_promoted_bytes,
                        promoted,
                    );
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Snapshot { body, .. } => {
                scan_block_for_stack_promotions(
                    body,
                    in_parallel,
                    ctx,
                    fn_promoted_bytes,
                    promoted,
                );
            }
            Stmt::Foreach { parallel, body, .. } => {
                scan_block_for_stack_promotions(
                    body,
                    in_parallel || *parallel,
                    ctx,
                    fn_promoted_bytes,
                    promoted,
                );
            }
            Stmt::Parallel(body) => {
                scan_block_for_stack_promotions(body, true, ctx, fn_promoted_bytes, promoted);
            }
            Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Return(_)
            | Stmt::Break
            | Stmt::Continue => {}
        }
    }
}

fn expr_is_ident(mut expr_id: ExprId, var_name: &str, arena: &AstArena) -> bool {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    matches!(arena.expr(expr_id), Expr::Ident(sym) if arena.text.resolve(*sym) == var_name)
}

fn match_local_indexed_column_access(
    mut expr_id: ExprId,
    var_name: &str,
    arena: &AstArena,
) -> Option<ExprId> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    if let Expr::Field { base, .. } = arena.expr(expr_id) {
        let mut b = *base;
        while let Expr::Grouped(inner) = arena.expr(b) {
            b = *inner;
        }
        if let Expr::BitIndex {
            base: reg_e,
            bit: id_e,
        } = arena.expr(b)
        {
            if expr_is_ident(*reg_e, var_name, arena) {
                return Some(*id_e);
            }
        }
    }
    None
}

fn match_direct_try_get_call<'a>(
    mut expr_id: ExprId,
    var_name: &str,
    arena: &'a AstArena,
) -> Option<&'a [ExprId]> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    if let Expr::Unary {
        op: UnaryOp::Not,
        rhs,
    } = arena.expr(expr_id)
    {
        expr_id = *rhs;
        while let Expr::Grouped(inner) = arena.expr(expr_id) {
            expr_id = *inner;
        }
    }
    let Expr::Call { callee, args } = arena.expr(expr_id) else {
        return None;
    };
    let mut cu = *callee;
    while let Expr::Grouped(inner) = arena.expr(cu) {
        cu = *inner;
    }
    if let Expr::Field { base, field } = arena.expr(cu) {
        if expr_is_ident(*base, var_name, arena) && arena.text.resolve(*field) == "TryGet" {
            return Some(args.as_slice());
        }
    }
    None
}

fn match_direct_get_call<'a>(
    mut expr_id: ExprId,
    var_name: &str,
    arena: &'a AstArena,
) -> Option<&'a [ExprId]> {
    while let Expr::Grouped(inner) = arena.expr(expr_id) {
        expr_id = *inner;
    }
    let Expr::Call { callee, args } = arena.expr(expr_id) else {
        return None;
    };
    let mut cu = *callee;
    while let Expr::Grouped(inner) = arena.expr(cu) {
        cu = *inner;
    }
    if let Expr::Field { base, field } = arena.expr(cu) {
        if expr_is_ident(*base, var_name, arena) && arena.text.resolve(*field) == "Get" {
            return Some(args.as_slice());
        }
    }
    None
}

fn callee_may_escape_region_arg(
    callee_fn: &FnDecl,
    parent_attrs: Option<&[Attr]>,
    arg_idx: Option<usize>,
    ctx: &StackPromoCtx<'_>,
) -> bool {
    if matches!(callee_fn.body, FnBody::Todo) {
        return true;
    }
    if has_attr(&callee_fn.attrs, "Extern")
        || parent_attrs.is_some_and(|attrs| has_attr(attrs, "Extern"))
        || extract_capabilities(&callee_fn.attrs).contains("Ffi")
        || parent_attrs.is_some_and(|attrs| extract_capabilities(attrs).contains("Ffi"))
    {
        return true;
    }
    let ret_name = refinement::unwrap_alias_type_ref(&callee_fn.ret_ty, ctx.type_aliases).name;
    if ctx.region_index.contains_key(&ret_name) {
        return true;
    }
    if let Some(idx) = arg_idx {
        if callee_fn
            .params
            .get(idx)
            .is_some_and(|p| matches!(p.mode, ParamMode::Out | ParamMode::Ref))
        {
            return true;
        }
    }
    false
}

fn inspect_stmts_for_local_region(
    stmts: &[StmtId],
    env: LocalInspectEnv<'_>,
    summary: &mut LocalUseSummary,
) {
    let arena = &env.ctx.module.arena;
    for &sid in stmts {
        if summary.escaped {
            return;
        }
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { name, init, .. } => {
                inspect_expr_for_local_region(*init, env, summary);
                if arena.text.resolve(*name) == env.var_name {
                    return;
                }
            }
            Stmt::Assign { target, value, .. } => {
                inspect_expr_for_local_region(*value, env, summary);
                if expr_is_ident(*target, env.var_name, arena) {
                    summary.escaped = true;
                } else {
                    inspect_expr_for_local_region(*target, env, summary);
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                inspect_expr_for_local_region(*e, env, summary);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = env
                        .ctx
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(false);
                    inspect_stmts_for_local_region(
                        if selected { then_body } else { else_body },
                        env,
                        summary,
                    );
                } else {
                    if let Some(args) = match_direct_try_get_call(*cond, env.var_name, arena) {
                        if env.in_parallel || env.in_lambda {
                            summary.escaped = true;
                        } else {
                            for &arg in args {
                                inspect_expr_for_local_region(arg, env, summary);
                            }
                        }
                    } else {
                        inspect_expr_for_local_region(*cond, env, summary);
                    }
                    inspect_stmts_for_local_region(then_body, env, summary);
                    inspect_stmts_for_local_region(else_body, env, summary);
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                if let Some(args) = match_direct_get_call(*init, env.var_name, arena) {
                    if env.in_parallel || env.in_lambda {
                        summary.escaped = true;
                    } else {
                        for &arg in args {
                            inspect_expr_for_local_region(arg, env, summary);
                        }
                    }
                } else {
                    inspect_expr_for_local_region(*init, env, summary);
                }
                if arena.text.resolve(*var) != env.var_name {
                    inspect_stmts_for_local_region(body, env, summary);
                }
                inspect_stmts_for_local_region(else_body, env, summary);
            }
            Stmt::Switch { scrutinee, arms } => {
                inspect_expr_for_local_region(*scrutinee, env, summary);
                for arm in arms {
                    if let SwitchPattern::Expr(pat) = arm.pattern {
                        inspect_expr_for_local_region(pat, env, summary);
                    }
                    if arm
                        .pattern
                        .binding()
                        .is_none_or(|b| arena.text.resolve(b) != env.var_name)
                    {
                        inspect_stmts_for_local_region(&arm.body, env, summary);
                    }
                }
            }
            Stmt::While { cond, body } => {
                inspect_expr_for_local_region(*cond, env, summary);
                inspect_stmts_for_local_region(body, env, summary);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut shadowed = false;
                if let Some(i) = init {
                    inspect_stmts_for_local_region(&[*i], env, summary);
                    if let Stmt::VarDecl { name, .. } = arena.stmt(*i) {
                        if arena.text.resolve(*name) == env.var_name {
                            shadowed = true;
                        }
                    }
                }
                if !shadowed {
                    if let Some(c) = cond {
                        inspect_expr_for_local_region(*c, env, summary);
                    }
                    if let Some(s) = step {
                        inspect_stmts_for_local_region(&[*s], env, summary);
                    }
                    inspect_stmts_for_local_region(body, env, summary);
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                inspect_expr_for_local_region(*start, env, summary);
                inspect_expr_for_local_region(*end, env, summary);
                if arena.text.resolve(*var) != env.var_name {
                    inspect_stmts_for_local_region(body, env, summary);
                }
            }
            Stmt::Defer { body } => {
                inspect_stmts_for_local_region(body, env, summary);
            }
            Stmt::Parallel(body) => {
                let par_env = LocalInspectEnv {
                    in_parallel: true,
                    ..env
                };
                inspect_stmts_for_local_region(body, par_env, summary);
            }
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions: _,
                body,
            } => {
                let loop_env = LocalInspectEnv {
                    in_parallel: env.in_parallel || *parallel,
                    ..env
                };
                if expr_is_ident(*region_expr, env.var_name, arena) {
                    if loop_env.in_parallel || loop_env.in_lambda {
                        summary.escaped = true;
                    }
                } else {
                    inspect_expr_for_local_region(*region_expr, loop_env, summary);
                }
                if arena.text.resolve(*var) != env.var_name {
                    inspect_stmts_for_local_region(body, loop_env, summary);
                }
            }
            Stmt::Snapshot { region_expr, body } => {
                if expr_is_ident(*region_expr, env.var_name, arena) {
                    summary.escaped = true;
                } else {
                    inspect_expr_for_local_region(*region_expr, env, summary);
                }
                inspect_stmts_for_local_region(body, env, summary);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn inspect_expr_for_local_region(
    expr_id: ExprId,
    env: LocalInspectEnv<'_>,
    summary: &mut LocalUseSummary,
) {
    if summary.escaped {
        return;
    }
    let arena = &env.ctx.module.arena;
    match arena.expr(expr_id) {
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            inspect_expr_for_local_region(*inner, env, summary);
        }
        Expr::Ident(sym) | Expr::OutVar(sym) => {
            if arena.text.resolve(*sym) == env.var_name {
                summary.escaped = true;
            }
        }
        Expr::Field { base, field } => {
            if let Some(id_expr) = match_local_indexed_column_access(expr_id, env.var_name, arena) {
                if env.in_parallel || env.in_lambda {
                    summary.escaped = true;
                } else {
                    inspect_expr_for_local_region(id_expr, env, summary);
                }
                return;
            }
            if expr_is_ident(*base, env.var_name, arena) {
                if env.in_parallel || env.in_lambda {
                    summary.escaped = true;
                    return;
                }
                match arena.text.resolve(*field) {
                    "LiveCount" | "RetiredCount" => {}
                    "Capacity" => summary.used_non_array_op = true,
                    _ => summary.escaped = true,
                }
                return;
            }
            inspect_expr_for_local_region(*base, env, summary);
        }
        Expr::Call { callee, args } => {
            let mut cu = *callee;
            while let Expr::Grouped(inner) = arena.expr(cu) {
                cu = *inner;
            }
            match arena.expr(cu) {
                Expr::Field { base, field } if expr_is_ident(*base, env.var_name, arena) => {
                    if env.in_parallel || env.in_lambda {
                        summary.escaped = true;
                        return;
                    }
                    let method = arena.text.resolve(*field);
                    for &arg in args {
                        if method == "Compact" {
                            let mut au = arg;
                            while let Expr::Grouped(inner) | Expr::Ref(inner) = arena.expr(au) {
                                au = *inner;
                            }
                            if matches!(arena.expr(au), Expr::Ident(sym) if arena.text.resolve(*sym) == env.var_name)
                            {
                                summary.used_non_array_op = true;
                                continue;
                            }
                        }
                        inspect_expr_for_local_region(arg, env, summary);
                    }
                    match method {
                        "Spawn" | "SpawnDefault" | "TrySpawn" | "TrySpawnDefault" | "FlipFrame" => {
                        }
                        "Get" | "TryGet" | "Destroy" | "TryGetAt" | "Sum" | "Compact" => {
                            summary.used_non_array_op = true;
                        }
                        mname => {
                            let matching: Vec<(&[Attr], &FnDecl)> = env
                                .ctx
                                .module
                                .implements
                                .iter()
                                .filter(|imp| {
                                    resolve_region_alias_name(&imp.target_ty, env.ctx.module)
                                        == env.reg_name
                                })
                                .flat_map(|imp| {
                                    imp.methods
                                        .iter()
                                        .filter(|m| m.name == mname)
                                        .map(move |m| (imp.attrs.as_slice(), m))
                                })
                                .collect();
                            if matching.is_empty()
                                || matching.iter().any(|(imp_attrs, m)| {
                                    callee_may_escape_region_arg(m, Some(imp_attrs), None, env.ctx)
                                })
                            {
                                summary.escaped = true;
                            } else {
                                summary.passed_to_declared_callee = true;
                            }
                        }
                    }
                    return;
                }
                Expr::Ident(fn_sym) => {
                    let cname = arena.text.resolve(*fn_sym);
                    if let Some(&f_idx) = env.ctx.fn_index.get(cname) {
                        let callee_fn =
                            &env.ctx.module.functions[env.ctx.functions[f_idx].ast_index];
                        for (arg_idx, &arg_id) in args.iter().enumerate() {
                            if expr_is_ident(arg_id, env.var_name, arena) {
                                if env.in_parallel
                                    || env.in_lambda
                                    || callee_may_escape_region_arg(
                                        callee_fn,
                                        None,
                                        Some(arg_idx),
                                        env.ctx,
                                    )
                                {
                                    summary.escaped = true;
                                } else {
                                    summary.passed_to_declared_callee = true;
                                }
                            } else {
                                inspect_expr_for_local_region(arg_id, env, summary);
                            }
                        }
                        return;
                    }
                }
                Expr::Field { base, field } => {
                    inspect_expr_for_local_region(*base, env, summary);
                    let mname = arena.text.resolve(*field);
                    if mname == "Compact" {
                        for &arg_id in args {
                            let mut au = arg_id;
                            while let Expr::Grouped(inner) | Expr::Ref(inner) = arena.expr(au) {
                                au = *inner;
                            }
                            if matches!(arena.expr(au), Expr::Ident(sym) if arena.text.resolve(*sym) == env.var_name)
                            {
                                if env.in_parallel || env.in_lambda {
                                    summary.escaped = true;
                                } else {
                                    summary.used_non_array_op = true;
                                }
                            } else {
                                inspect_expr_for_local_region(arg_id, env, summary);
                            }
                        }
                        return;
                    }
                    let matching: Vec<(&[Attr], &FnDecl)> = env
                        .ctx
                        .module
                        .implements
                        .iter()
                        .flat_map(|imp| {
                            imp.methods
                                .iter()
                                .filter(|m| m.name == mname && m.params.len() == args.len())
                                .map(move |m| (imp.attrs.as_slice(), m))
                        })
                        .collect();
                    if !matching.is_empty() {
                        for (arg_idx, &arg_id) in args.iter().enumerate() {
                            if expr_is_ident(arg_id, env.var_name, arena) {
                                if env.in_parallel
                                    || env.in_lambda
                                    || matching.iter().any(|(imp_attrs, m)| {
                                        callee_may_escape_region_arg(
                                            m,
                                            Some(imp_attrs),
                                            Some(arg_idx),
                                            env.ctx,
                                        )
                                    })
                                {
                                    summary.escaped = true;
                                } else {
                                    summary.passed_to_declared_callee = true;
                                }
                            } else {
                                inspect_expr_for_local_region(arg_id, env, summary);
                            }
                        }
                        return;
                    }
                }
                _ => {}
            }
            inspect_expr_for_local_region(*callee, env, summary);
            for &arg in args {
                inspect_expr_for_local_region(arg, env, summary);
            }
        }
        Expr::OptionalField { base, .. } => {
            if let Some(args) = match_direct_get_call(*base, env.var_name, arena) {
                if env.in_parallel || env.in_lambda {
                    summary.escaped = true;
                } else {
                    for &arg in args {
                        inspect_expr_for_local_region(arg, env, summary);
                    }
                }
            } else {
                inspect_expr_for_local_region(*base, env, summary);
            }
        }
        Expr::NumericConversion { receiver: base, .. }
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => {
            inspect_expr_for_local_region(*base, env, summary);
        }
        Expr::BitIndex { base, bit } => {
            inspect_expr_for_local_region(*base, env, summary);
            inspect_expr_for_local_region(*bit, env, summary);
        }
        Expr::BitSlice { base, hi, lo } => {
            inspect_expr_for_local_region(*base, env, summary);
            inspect_expr_for_local_region(*hi, env, summary);
            inspect_expr_for_local_region(*lo, env, summary);
        }
        Expr::Binary { lhs, rhs, .. } => {
            inspect_expr_for_local_region(*lhs, env, summary);
            inspect_expr_for_local_region(*rhs, env, summary);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                inspect_expr_for_local_region(v, env, summary);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            inspect_expr_for_local_region(*scrutinee, env, summary);
            for arm in arms {
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    inspect_expr_for_local_region(pat, env, summary);
                }
                if arm
                    .pattern
                    .binding()
                    .is_none_or(|b| arena.text.resolve(b) != env.var_name)
                {
                    inspect_expr_for_local_region(arm.value, env, summary);
                }
            }
        }
        Expr::Query { source, stages } => {
            if expr_is_ident(*source, env.var_name, arena) {
                if env.in_parallel || env.in_lambda {
                    summary.escaped = true;
                } else {
                    summary.used_non_array_op = true;
                }
            } else {
                inspect_expr_for_local_region(*source, env, summary);
            }
            let lam_env = LocalInspectEnv {
                in_lambda: true,
                ..env
            };
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    if expr_is_ident(rhs, env.var_name, arena) {
                        if env.in_parallel || env.in_lambda {
                            summary.escaped = true;
                        } else {
                            summary.used_non_array_op = true;
                        }
                    } else {
                        inspect_expr_for_local_region(rhs, env, summary);
                    }
                }
                let shadowed = arena.text.resolve(st.lambda_param) == env.var_name
                    || st
                        .second_param
                        .is_some_and(|sp| arena.text.resolve(sp) == env.var_name);
                if !shadowed {
                    inspect_expr_for_local_region(st.lambda_body, lam_env, summary);
                }
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    inspect_expr_for_local_region(*e, env, summary);
                }
            }
        }
        Expr::Lambda { params, body } => {
            if !params
                .iter()
                .any(|p| arena.text.resolve(p.name) == env.var_name)
            {
                let lam_env = LocalInspectEnv {
                    in_lambda: true,
                    ..env
                };
                match body {
                    LambdaBody::Expr(e) => inspect_expr_for_local_region(*e, lam_env, summary),
                    LambdaBody::Block(stmts) => {
                        inspect_stmts_for_local_region(stmts, lam_env, summary);
                    }
                }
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

fn push_type_ref(out: &mut String, ty: &TypeRef) {
    out.push_str("ty(");
    push_len_str(out, &ty.name);
    push_opt_str(out, ty.unit.as_deref());
    let _ = write!(out, "opt={};", u8::from(ty.optional));
    push_opt_str(out, ty.refinement.as_deref());
    match &ty.error_ty {
        Some(err_ty) => {
            out.push_str("err=1:");
            push_type_ref(out, err_ty);
        }
        None => out.push_str("err=0;"),
    }
    out.push(')');
}

fn push_attrs(out: &mut String, attrs: &[Attr]) {
    let _ = write!(out, "attrs[{}](", attrs.len());
    for attr in attrs {
        push_len_str(out, &attr.name);
        let _ = write!(out, "args[{}](", attr.args.len());
        for arg in &attr.args {
            push_opt_str(out, arg.key.as_deref());
            push_len_str(out, &arg.value);
        }
        out.push(')');
    }
    out.push(')');
}

fn push_params(out: &mut String, params: &[dekker_front::ast::ParamDecl]) {
    let _ = write!(out, "params[{}](", params.len());
    for param in params {
        let _ = write!(out, "{:?}:", param.mode);
        push_type_ref(out, &param.ty);
        push_len_str(out, &param.name);
    }
    out.push(')');
}

fn push_contracts(
    out: &mut String,
    arena: &AstArena,
    contracts: &[dekker_front::ast::ContractClause],
) {
    let _ = write!(out, "contracts[{}](", contracts.len());
    for clause in contracts {
        let _ = write!(out, "{}:", clause.kind.as_str());
        if let Some(eid) = clause.expr {
            out.push_str("ast:");
            push_expr(out, arena, eid);
            for &extra in &clause.extra_exprs {
                out.push(',');
                push_expr(out, arena, extra);
            }
        } else {
            push_len_str(out, &clause.expr_text);
        }
    }
    out.push(')');
}

fn push_lattice_spec(out: &mut String, spec: &Option<LatticeColSpec>) {
    match spec {
        Some(lat) => {
            out.push_str("lat=1:");
            push_len_str(out, &lat.kind);
            let _ = write!(out, "args[{}](", lat.args.len());
            for arg in &lat.args {
                push_opt_str(out, arg.key.as_deref());
                push_len_str(out, &arg.value);
            }
            out.push(')');
        }
        None => out.push_str("lat=0;"),
    }
}

fn push_effects(out: &mut String, effects: &[dekker_front::ast::EffectClause]) {
    let _ = write!(out, "effs[{}](", effects.len());
    for eff in effects {
        let _ = write!(out, "{:?}[{}](", eff.kind, eff.targets.len());
        for t in &eff.targets {
            push_len_str(out, t);
        }
        out.push(')');
    }
    out.push(')');
}

fn push_region_members(out: &mut String, members: &[RegionMember]) {
    let _ = write!(out, "members[{}](", members.len());
    for member in members {
        match member {
            RegionMember::Include { schema, .. } => {
                out.push_str("inc:");
                push_len_str(out, schema);
            }
            RegionMember::Column(col) => {
                out.push_str("col:");
                let _ = write!(
                    out,
                    "ghost={}:der={}:",
                    u8::from(col.is_ghost),
                    u8::from(col.derived_expr.is_some())
                );
                push_attrs(out, &col.attrs);
                push_lattice_spec(out, &col.lattice_spec);
                push_type_ref(out, &col.ty);
                push_len_str(out, &col.name);
            }
        }
    }
    out.push(')');
}

fn push_expr(out: &mut String, arena: &AstArena, expr_id: ExprId) {
    match arena.expr(expr_id) {
        Expr::IntLit(val) => {
            out.push_str("int:");
            push_len_str(out, val);
        }
        Expr::FloatLit(val) => {
            out.push_str("flt:");
            push_len_str(out, val);
        }
        Expr::StrLit(val) => {
            out.push_str("str:");
            push_len_str(out, val);
        }
        Expr::InterpStr(parts) => {
            let _ = write!(out, "istr[{}](", parts.len());
            for part in parts {
                match part {
                    InterpPart::Literal(s) => {
                        out.push_str("lit:");
                        push_len_str(out, s);
                    }
                    InterpPart::Expr(e) => {
                        out.push_str("e:");
                        push_expr(out, arena, *e);
                    }
                }
            }
            out.push(')');
        }
        Expr::CharLit(byte, raw) => {
            let _ = write!(out, "chr:{}:", byte);
            push_len_str(out, raw);
        }
        Expr::BoolLit(b) => {
            let _ = write!(out, "bool:{};", u8::from(*b));
        }
        Expr::NoneLit => {
            out.push_str("none;");
        }
        Expr::Ident(sym) => {
            out.push_str("id:");
            push_len_str(out, arena.text.resolve(*sym));
        }
        Expr::GenericInst { name, type_args } => {
            let _ = write!(out, "ginst[{}](", type_args.len());
            push_len_str(out, arena.text.resolve(*name));
            for arg in type_args {
                push_len_str(out, arg);
            }
            out.push(')');
        }
        Expr::Field { base, field } => {
            out.push_str("fld(");
            push_expr(out, arena, *base);
            push_len_str(out, arena.text.resolve(*field));
            out.push(')');
        }
        Expr::OptionalField { base, field } => {
            out.push_str("ofld(");
            push_expr(out, arena, *base);
            push_len_str(out, arena.text.resolve(*field));
            out.push(')');
        }
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => {
            out.push_str("numconv(");
            push_expr(out, arena, *receiver);
            push_len_str(out, arena.text.resolve(*method));
            push_len_str(out, arena.text.resolve(*target));
            out.push(')');
        }
        Expr::BitIndex { base, bit } => {
            out.push_str("bitidx(");
            push_expr(out, arena, *base);
            push_expr(out, arena, *bit);
            out.push(')');
        }
        Expr::BitSlice { base, hi, lo } => {
            out.push_str("bitslice(");
            push_expr(out, arena, *base);
            push_expr(out, arena, *hi);
            push_expr(out, arena, *lo);
            out.push(')');
        }
        Expr::Grouped(inner) => {
            out.push_str("grp(");
            push_expr(out, arena, *inner);
            out.push(')');
        }
        Expr::Unary { op, rhs } => {
            let _ = write!(out, "un({:?}:", op);
            push_expr(out, arena, *rhs);
            out.push(')');
        }
        Expr::Binary { op, lhs, rhs } => {
            let _ = write!(out, "bin({:?}:", op);
            push_expr(out, arena, *lhs);
            push_expr(out, arena, *rhs);
            out.push(')');
        }
        Expr::Call { callee, args } => {
            let _ = write!(out, "call[{}](", args.len());
            push_expr(out, arena, *callee);
            for &arg in args {
                push_expr(out, arena, arg);
            }
            out.push(')');
        }
        Expr::StructLit {
            ty_name,
            type_args,
            fields,
            has_default_rest,
        } => {
            let _ = write!(
                out,
                "slit[{}:ta={}:d={}](",
                fields.len(),
                type_args.len(),
                u8::from(*has_default_rest)
            );
            push_opt_str(out, ty_name.map(|s| arena.text.resolve(s)));
            for arg in type_args {
                push_len_str(out, arg);
            }
            for &(fname, val) in fields {
                push_len_str(out, arena.text.resolve(fname));
                push_expr(out, arena, val);
            }
            out.push(')');
        }
        Expr::Switch { scrutinee, arms } => {
            let _ = write!(out, "swe[{}](", arms.len());
            push_expr(out, arena, *scrutinee);
            for arm in arms {
                push_switch_pattern(out, arena, &arm.pattern);
                push_expr(out, arena, arm.value);
                out.push(')');
            }
            out.push(')');
        }
        Expr::Try(inner) => {
            out.push_str("try(");
            push_expr(out, arena, *inner);
            out.push(')');
        }
        Expr::OutVar(sym) => {
            out.push_str("out:");
            push_len_str(out, arena.text.resolve(*sym));
        }
        Expr::Ref(inner) => {
            out.push_str("ref:");
            push_expr(out, arena, *inner);
        }
        Expr::Move(inner) => {
            out.push_str("move:");
            push_expr(out, arena, *inner);
        }
        Expr::IsPattern {
            scrutinee,
            kind,
            binding,
        } => {
            let _ = write!(out, "is({:?}:", kind);
            push_expr(out, arena, *scrutinee);
            push_opt_str(out, binding.map(|sym| arena.text.resolve(sym)));
            out.push(')');
        }
        Expr::Query { source, stages } => {
            let _ = write!(out, "qry[{}](", stages.len());
            push_expr(out, arena, *source);
            for stage in stages {
                push_len_str(out, &stage.op);
                match stage.rhs_region {
                    Some(rhs) => {
                        out.push_str("rhs=1:");
                        push_expr(out, arena, rhs);
                    }
                    None => out.push_str("rhs=0;"),
                }
                push_len_str(out, arena.text.resolve(stage.lambda_param));
                push_opt_str(out, stage.second_param.map(|sp| arena.text.resolve(sp)));
                push_expr(out, arena, stage.lambda_body);
            }
            out.push(')');
        }
        Expr::Lambda { params, body } => {
            let _ = write!(out, "lam[{}](", params.len());
            for p in params {
                match &p.ty {
                    Some(ty) => {
                        out.push_str("1:");
                        push_type_ref(out, ty);
                    }
                    None => out.push_str("0;"),
                }
                push_len_str(out, arena.text.resolve(p.name));
            }
            match body {
                LambdaBody::Expr(e) => {
                    out.push_str("e:");
                    push_expr(out, arena, *e);
                }
                LambdaBody::Block(stmts) => {
                    out.push_str("b:");
                    push_stmts(out, arena, stmts);
                }
            }
            out.push(')');
        }
        Expr::OkVal(opt) => match opt {
            Some(inner) => {
                out.push_str("ok(1:");
                push_expr(out, arena, *inner);
                out.push(')');
            }
            None => out.push_str("ok(0)"),
        },
        Expr::ErrVal(inner) => {
            out.push_str("err(");
            push_expr(out, arena, *inner);
            out.push(')');
        }
    }
}

fn push_switch_pattern(out: &mut String, arena: &AstArena, pattern: &SwitchPattern) {
    match pattern {
        SwitchPattern::Expr(pat) => {
            out.push_str("case(");
            push_expr(out, arena, *pat);
        }
        SwitchPattern::Ok(bind) => {
            out.push_str("case_ok(");
            push_opt_str(out, bind.map(|s| arena.text.resolve(s)));
        }
        SwitchPattern::Err(bind) => {
            out.push_str("case_err(");
            push_opt_str(out, bind.map(|s| arena.text.resolve(s)));
        }
        SwitchPattern::Some(bind) => {
            out.push_str("case_some(");
            push_opt_str(out, bind.map(|s| arena.text.resolve(s)));
        }
        SwitchPattern::None => out.push_str("case_none("),
        SwitchPattern::Default => out.push_str("default("),
    }
}

fn push_stmts(out: &mut String, arena: &AstArena, stmts: &[StmtId]) {
    let _ = write!(out, "stmts[{}](", stmts.len());
    for &stmt_id in stmts {
        push_stmt(out, arena, stmt_id);
    }
    out.push(')');
}

fn push_stmt(out: &mut String, arena: &AstArena, stmt_id: StmtId) {
    if arena.ghost_stmts.contains(&stmt_id) {
        out.push_str("ghost:");
    }
    if let Some(lcontracts) = arena.loop_contracts.get(&stmt_id) {
        push_contracts(out, arena, lcontracts);
    }
    match arena.stmt(stmt_id) {
        Stmt::VarDecl {
            is_using,
            ty,
            name,
            init,
        } => {
            let is_const = arena.const_stmts.contains(&stmt_id);
            let _ = write!(
                out,
                "var(u={},c={}:",
                u8::from(*is_using),
                u8::from(is_const)
            );
            match ty {
                Some(t) => {
                    out.push_str("1:");
                    push_type_ref(out, t);
                }
                None => out.push_str("0;"),
            }
            push_len_str(out, arena.text.resolve(*name));
            push_expr(out, arena, *init);
            out.push(')');
        }
        Stmt::Assign { target, op, value } => {
            let _ = write!(out, "asgn({:?}:", op);
            push_expr(out, arena, *target);
            push_expr(out, arena, *value);
            out.push(')');
        }
        Stmt::ExprStmt(expr) => {
            out.push_str("es(");
            push_expr(out, arena, *expr);
            out.push(')');
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            let is_comptime = arena.comptime_if_stmts.contains(&stmt_id);
            let _ = write!(out, "if(ct={}:", u8::from(is_comptime));
            push_expr(out, arena, *cond);
            push_stmts(out, arena, then_body);
            push_stmts(out, arena, else_body);
            out.push(')');
        }
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            out.push_str("with(");
            push_len_str(out, arena.text.resolve(*var));
            push_expr(out, arena, *init);
            push_stmts(out, arena, body);
            push_stmts(out, arena, else_body);
            out.push(')');
        }
        Stmt::Switch { scrutinee, arms } => {
            let _ = write!(out, "sw[{}](", arms.len());
            push_expr(out, arena, *scrutinee);
            for arm in arms {
                push_switch_pattern(out, arena, &arm.pattern);
                push_stmts(out, arena, &arm.body);
                out.push(')');
            }
            out.push(')');
        }
        Stmt::While { cond, body } => {
            out.push_str("whl(");
            push_expr(out, arena, *cond);
            push_stmts(out, arena, body);
            out.push(')');
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            out.push_str("for(");
            match init {
                Some(i) => {
                    out.push_str("1:");
                    push_stmt(out, arena, *i);
                }
                None => out.push_str("0;"),
            }
            match cond {
                Some(c) => {
                    out.push_str("1:");
                    push_expr(out, arena, *c);
                }
                None => out.push_str("0;"),
            }
            match step {
                Some(s) => {
                    out.push_str("1:");
                    push_stmt(out, arena, *s);
                }
                None => out.push_str("0;"),
            }
            push_stmts(out, arena, body);
            out.push(')');
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => {
            out.push_str("forr(");
            push_len_str(out, arena.text.resolve(*var));
            push_expr(out, arena, *start);
            push_expr(out, arena, *end);
            push_stmts(out, arena, body);
            out.push(')');
        }
        Stmt::Defer { body } => {
            out.push_str("def(");
            push_stmts(out, arena, body);
            out.push(')');
        }
        Stmt::Break => out.push_str("brk;"),
        Stmt::Continue => out.push_str("cnt;"),
        Stmt::Parallel(stmts) => {
            out.push_str("par(");
            push_stmts(out, arena, stmts);
            out.push(')');
        }
        Stmt::Foreach {
            parallel,
            var,
            region_expr,
            reductions,
            body,
        } => {
            let _ = write!(out, "fe(p={}:", u8::from(*parallel));
            push_len_str(out, arena.text.resolve(*var));
            push_expr(out, arena, *region_expr);
            let _ = write!(out, "red[{}](", reductions.len());
            for r in reductions {
                push_len_str(out, arena.text.resolve(r.acc));
                push_len_str(out, r.op.as_str());
            }
            out.push(')');
            push_stmts(out, arena, body);
            out.push(')');
        }
        Stmt::Snapshot { region_expr, body } => {
            out.push_str("snap(");
            push_expr(out, arena, *region_expr);
            push_stmts(out, arena, body);
            out.push(')');
        }
        Stmt::GhostBlock(body) => {
            out.push_str("ghostblk(");
            push_stmts(out, arena, body);
            out.push(')');
        }
        Stmt::Return(opt) => match opt {
            Some(expr) => {
                out.push_str("ret(1:");
                push_expr(out, arena, *expr);
                out.push(')');
            }
            None => out.push_str("ret(0)"),
        },
    }
}

fn push_fn_decl(out: &mut String, arena: &AstArena, f: &FnDecl) {
    let _ = write!(
        out,
        "fndecl(pub={}:ghost={}:dmeta_ext={}:",
        u8::from(f.is_pub),
        u8::from(f.is_ghost),
        u8::from(crate::dmeta::is_dmeta_verified_extern(f)),
    );
    push_attrs(out, &f.attrs);
    push_type_ref(out, &f.ret_ty);
    push_len_str(out, &f.name);
    let _ = write!(out, "tparams[{}](", f.type_params.len());
    for tp in &f.type_params {
        push_len_str(out, tp);
    }
    out.push(')');
    push_params(out, &f.params);
    let _ = write!(out, "where[{}](", f.where_preds.len());
    for wp in &f.where_preds {
        push_len_str(out, &wp.param);
        let _ = write!(out, "has={}:", u8::from(wp.is_has));
        push_len_str(out, &wp.target);
    }
    out.push(')');
    let _ = write!(out, "effs[{}](", f.effects.len());
    for eff in &f.effects {
        let _ = write!(out, "{:?}[{}](", eff.kind, eff.targets.len());
        for t in &eff.targets {
            push_len_str(out, t);
        }
        out.push(')');
    }
    out.push(')');
    push_contracts(out, arena, &f.contracts);
    match &f.body {
        FnBody::Todo => out.push_str("body:todo"),
        FnBody::Block(stmts) => {
            out.push_str("body:");
            push_stmts(out, arena, stmts);
        }
    }
    out.push(')');
}

fn compute_canonical_ast_sha256(
    module: &Module,
    policy: &DirPolicy,
    regions: &[DirRegion],
    functions: &[DirFn],
    pipelines: &[DirPipeline],
) -> String {
    let mut canonical = String::new();
    canonical.push_str("dekker-ast-v2\n");

    canonical.push_str("ns:");
    push_len_str(&mut canonical, &module.namespace);
    canonical.push('\n');

    canonical.push_str("policy:");
    push_len_str(&mut canonical, &policy.environment);
    let _ = write!(
        canonical,
        "det={};ct={};ndg={};",
        u8::from(policy.deterministic),
        u8::from(policy.constant_time),
        u8::from(policy.no_dynamic_growth),
    );
    match policy.max_stack_bytes {
        Some(bytes) => {
            let _ = write!(canonical, "stack=1:{};", bytes);
        }
        None => canonical.push_str("stack=0;"),
    }
    if let Some(bytes) = policy.max_memory_bytes {
        let _ = write!(canonical, "mem=1:{};", bytes);
    }
    match policy.max_solver_ms {
        Some(ms) => {
            let _ = write!(canonical, "solver_ms=1:{};", ms);
        }
        None => canonical.push_str("solver_ms=0;"),
    }
    let _ = write!(canonical, "forbid[{}](", policy.forbid_capabilities.len());
    for cap in &policy.forbid_capabilities {
        push_len_str(&mut canonical, cap);
    }
    canonical.push_str(")\n");

    for (path, alias, _) in &module.usings {
        canonical.push_str("using:");
        push_len_str(&mut canonical, path);
        push_opt_str(&mut canonical, alias.as_deref());
        canonical.push('\n');
    }

    for unit in &module.units {
        let _ = write!(canonical, "unit:pub={}:", u8::from(unit.is_pub));
        push_len_str(&mut canonical, &unit.name);
        push_opt_str(&mut canonical, unit.expr.as_deref());
        canonical.push('\n');
    }

    for ta in &module.type_aliases {
        let _ = write!(canonical, "type:pub={}:", u8::from(ta.is_pub));
        push_attrs(&mut canonical, &ta.attrs);
        push_len_str(&mut canonical, &ta.name);
        push_type_ref(&mut canonical, &ta.base_ty);
        canonical.push('\n');
    }

    for c in &module.consts {
        let _ = write!(canonical, "const:pub={}:", u8::from(c.is_pub));
        push_len_str(&mut canonical, &c.name);
        push_type_ref(&mut canonical, &c.ty);
        push_expr(&mut canonical, &module.arena, c.init);
        canonical.push('\n');
    }

    for en in &module.enums {
        let _ = write!(canonical, "enum:pub={}:", u8::from(en.is_pub));
        push_attrs(&mut canonical, &en.attrs);
        push_len_str(&mut canonical, &en.name);
        push_opt_str(&mut canonical, en.backing_ty.as_deref());
        let _ = write!(canonical, "vars[{}](", en.variants.len());
        for var in &en.variants {
            push_len_str(&mut canonical, &var.name);
            match var.value {
                Some(v) => {
                    let _ = write!(canonical, "1:{};", v);
                }
                None => canonical.push_str("0;"),
            }
        }
        canonical.push_str(")\n");
    }

    for st in &module.structs {
        let _ = write!(canonical, "struct:pub={}:", u8::from(st.is_pub));
        push_attrs(&mut canonical, &st.attrs);
        let _ = write!(canonical, "wire={}:", u8::from(st.is_wire));
        push_len_str(&mut canonical, &st.name);
        let _ = write!(canonical, "fields[{}](", st.fields.len());
        for field in &st.fields {
            push_attrs(&mut canonical, &field.attrs);
            push_type_ref(&mut canonical, &field.ty);
            push_len_str(&mut canonical, &field.name);
        }
        canonical.push_str(")\n");
    }

    for ph in &module.phases {
        let _ = write!(canonical, "phase:pub={}:", u8::from(ph.is_pub));
        push_attrs(&mut canonical, &ph.attrs);
        push_len_str(&mut canonical, &ph.name);
        let _ = write!(canonical, "stages[{}](", ph.stages.len());
        for st in &ph.stages {
            push_len_str(&mut canonical, st);
        }
        canonical.push_str(")\n");
    }

    for schema in &module.columns {
        let _ = write!(canonical, "columns:pub={}:", u8::from(schema.is_pub));
        push_attrs(&mut canonical, &schema.attrs);
        push_len_str(&mut canonical, &schema.name);
        let _ = write!(canonical, "cols[{}](", schema.columns.len());
        for col in &schema.columns {
            let _ = write!(
                canonical,
                "ghost={}:der={}:",
                u8::from(col.is_ghost),
                u8::from(col.derived_expr.is_some())
            );
            push_attrs(&mut canonical, &col.attrs);
            push_lattice_spec(&mut canonical, &col.lattice_spec);
            push_type_ref(&mut canonical, &col.ty);
            push_len_str(&mut canonical, &col.name);
        }
        canonical.push_str(")\n");
    }

    for iface in &module.interfaces {
        let _ = write!(canonical, "interface:pub={}:", u8::from(iface.is_pub));
        push_attrs(&mut canonical, &iface.attrs);
        push_len_str(&mut canonical, &iface.name);
        let _ = write!(canonical, "methods[{}](", iface.methods.len());
        for m in &iface.methods {
            push_attrs(&mut canonical, &m.attrs);
            push_type_ref(&mut canonical, &m.ret_ty);
            push_len_str(&mut canonical, &m.name);
            push_params(&mut canonical, &m.params);
            push_effects(&mut canonical, &m.effects);
            push_contracts(&mut canonical, &module.arena, &m.contracts);
        }
        canonical.push_str(")\n");
    }

    for proto in &module.protocols {
        let _ = write!(canonical, "protocol:pub={}:", u8::from(proto.is_pub));
        push_attrs(&mut canonical, &proto.attrs);
        push_len_str(&mut canonical, &proto.name);
        let _ = write!(canonical, "states[{}](", proto.states.len());
        for st in &proto.states {
            push_attrs(&mut canonical, &st.attrs);
            push_len_str(&mut canonical, &st.name);
            let _ = write!(canonical, "tr[{}](", st.transitions.len());
            for tr in &st.transitions {
                push_len_str(&mut canonical, &tr.event);
                push_len_str(&mut canonical, &tr.target);
            }
            canonical.push(')');
        }
        canonical.push_str(")\n");
    }

    for reg in &module.regions {
        let _ = write!(canonical, "region_ast:pub={}:", u8::from(reg.is_pub));
        push_attrs(&mut canonical, &reg.attrs);
        let _ = write!(
            canonical,
            "var={}:cap={}:",
            u8::from(reg.is_variant),
            reg.capacity
        );
        push_len_str(&mut canonical, &reg.name);
        push_opt_str(&mut canonical, reg.capacity_const.as_deref());
        match &reg.phase {
            Some((ph, st)) => {
                canonical.push_str("phase=1:");
                push_len_str(&mut canonical, ph);
                push_len_str(&mut canonical, st);
            }
            None => canonical.push_str("phase=0;"),
        }
        push_region_members(&mut canonical, &reg.members);
        let _ = write!(canonical, "cases[{}](", reg.cases.len());
        for c in &reg.cases {
            push_len_str(&mut canonical, &c.name);
            push_region_members(&mut canonical, &c.members);
        }
        canonical.push_str(")\n");
    }

    for p in regions {
        let _ = write!(
            canonical,
            "region_dir:var={}:cap={}:st={}:mono={}:emono={}:imono={}:frm={}:se={}:pf={}:oi={}:sn={}:in={}:ad={}:res={}:tmr={}:gpu={}:scr={}:pers={}:shm={}:shc={}:shash={}:gm={:?}:mpk={}:mte={}:cc={}:ccs={}:pl2={}:tcm={}:hp={}:aosoa={:?}:",
            u8::from(p.is_variant),
            p.capacity,
            u8::from(p.is_static),
            u8::from(p.is_monotonic),
            u8::from(p.is_explicit_monotonic),
            u8::from(p.is_inferred_monotonic),
            u8::from(p.is_frame),
            u8::from(p.is_strict_epoch),
            u8::from(p.is_page_flip),
            u8::from(p.is_owned_island),
            u8::from(p.is_snapshot),
            u8::from(p.is_interned),
            u8::from(p.is_append_delta),
            u8::from(p.is_resizable),
            u8::from(p.is_tmr),
            u8::from(p.is_gpu),
            u8::from(p.is_scrambled),
            u8::from(p.is_persistent),
            u8::from(p.is_shared_mem),
            u8::from(p.is_shared_cap),
            p.schema_hash_u64,
            p.guard_mode,
            u8::from(p.is_mpk),
            u8::from(p.is_mte),
            u8::from(p.is_cache_colored),
            p.cache_color_stride,
            u8::from(p.is_pin_l2),
            u8::from(p.is_tcm),
            u8::from(p.is_huge_pages),
            p.aosoa_tile_width,
        );
        push_opt_str(&mut canonical, p.phase_decl.as_deref());
        push_opt_str(&mut canonical, p.phase_stage.as_deref());
        let _ = write!(canonical, "pord={:?};", p.phase_order);
        match p.resizable_max_capacity {
            Some(max_cap) => {
                let _ = write!(canonical, "rmax=1:{};", max_cap);
            }
            None => canonical.push_str("rmax=0;"),
        }
        push_len_str(&mut canonical, &p.name);
        push_opt_str(&mut canonical, p.scrub_period.as_deref());
        let _ = write!(canonical, "cols[{}](", p.columns.len());
        for c in &p.columns {
            push_len_str(&mut canonical, &c.name);
            push_type_ref(&mut canonical, &c.ty);
            let _ = write!(
                canonical,
                "ghost={}:der={}:tmr={}:align={}:cold={}:bp={}:pb={:?}:cm={:?}:aosoa={:?}:scr={}:pl2={}:tcm={}:mpk={}:",
                u8::from(c.is_ghost),
                u8::from(c.derived_expr.is_some()),
                u8::from(c.is_tmr),
                c.align,
                u8::from(c.is_cold),
                u8::from(c.is_bitpacked),
                c.packed_bits,
                c.compress_mode,
                c.aosoa_tile,
                u8::from(c.is_scratch),
                u8::from(c.is_pin_l2),
                u8::from(c.is_tcm),
                u8::from(c.is_mpk_protected),
            );
            if let Some(fg) = &c.fuse_group {
                canonical.push_str("fg=1:");
                push_len_str(&mut canonical, &fg.group);
                let _ = write!(
                    canonical,
                    "{}:{}:{};",
                    fg.word_phys_idx, fg.bit_offset, fg.bit_width
                );
            } else {
                canonical.push_str("fg=0;");
            }
            push_opt_str(&mut canonical, c.from_schema.as_deref());
        }
        canonical.push_str(")\n");
    }

    for imp in &module.implements {
        canonical.push_str("implement:");
        push_attrs(&mut canonical, &imp.attrs);
        push_len_str(&mut canonical, &imp.interface_name);
        push_len_str(&mut canonical, &imp.target_ty);
        let _ = write!(canonical, "methods[{}](", imp.methods.len());
        for m in &imp.methods {
            push_fn_decl(&mut canonical, &module.arena, m);
        }
        canonical.push_str(")\n");
    }

    for f in functions {
        canonical.push_str("fn:");
        push_len_str(&mut canonical, &f.name);
        let _ = write!(
            canonical,
            "vec={}:hot={}:seal={}:todo={}:",
            u8::from(f.is_vectorize),
            u8::from(f.is_hot),
            u8::from(f.is_seal_logic),
            u8::from(f.is_todo),
        );
        let _ = write!(canonical, "caps[{}](", f.capabilities.len());
        for cap in &f.capabilities {
            push_len_str(&mut canonical, cap);
        }
        canonical.push(')');
        let _ = write!(canonical, "inferred[{}](", f.inferred_effects.len());
        for eff in &f.inferred_effects {
            push_len_str(&mut canonical, &eff.region);
            push_len_str(&mut canonical, &eff.column);
            let _ = write!(canonical, "{:?};", eff.access);
        }
        canonical.push(')');
        let _ = write!(canonical, "stream[{}](", f.stream_write_cols.len());
        for (sid, cols) in &f.stream_write_cols {
            let _ = write!(canonical, "{}:[", sid.0);
            for (r, c) in cols {
                push_len_str(&mut canonical, r);
                push_len_str(&mut canonical, c);
            }
            canonical.push(']');
        }
        canonical.push(')');
        if let Some(decl) = module.functions.get(f.ast_index) {
            push_fn_decl(&mut canonical, &module.arena, decl);
        }
        canonical.push('\n');
    }

    for pipe in pipelines {
        canonical.push_str("pipeline:");
        push_len_str(&mut canonical, &pipe.name);
        let _ = write!(
            canonical,
            "waves={:?}:overlays[{}](",
            pipe.waves,
            pipe.overlay_groups.len()
        );
        for ov in &pipe.overlay_groups {
            let _ = write!(
                canonical,
                "g{}:s={}:sv={}:[",
                ov.group_id, ov.shared_bytes, ov.saved_bytes
            );
            for (r, c, fw, lw, bs) in &ov.members {
                push_len_str(&mut canonical, r);
                push_len_str(&mut canonical, c);
                let _ = write!(canonical, "{}:{}:{};", fw, lw, bs);
            }
            canonical.push(']');
        }
        canonical.push(')');
        if let Some(decl) = module.pipelines.get(pipe.ast_index) {
            let _ = write!(canonical, "pub={}:", u8::from(decl.is_pub));
            push_attrs(&mut canonical, &decl.attrs);
            push_params(&mut canonical, &decl.params);
            push_stmts(&mut canonical, &module.arena, &decl.steps);
        }
        canonical.push('\n');
    }

    for mig in &module.migrations {
        let _ = write!(canonical, "migrate:pub={}:", u8::from(mig.is_pub));
        push_attrs(&mut canonical, &mig.attrs);
        push_len_str(&mut canonical, &mig.from_region);
        push_len_str(&mut canonical, &mig.to_region);
        let _ = write!(canonical, "clauses[{}](", mig.clauses.len());
        for cl in &mig.clauses {
            match cl {
                MigrateClause::Keep { col, .. } => {
                    canonical.push_str("keep:");
                    push_len_str(&mut canonical, col);
                }
                MigrateClause::Rename { from, to, .. } => {
                    canonical.push_str("rename:");
                    push_len_str(&mut canonical, from);
                    push_len_str(&mut canonical, to);
                }
                MigrateClause::Drop { col, .. } => {
                    canonical.push_str("drop:");
                    push_len_str(&mut canonical, col);
                }
                MigrateClause::Add { col, expr, .. } => {
                    canonical.push_str("add:");
                    push_len_str(&mut canonical, col);
                    push_expr(&mut canonical, &module.arena, *expr);
                }
                MigrateClause::Transform { from, to, expr, .. } => {
                    canonical.push_str("transform:");
                    push_len_str(&mut canonical, from);
                    push_len_str(&mut canonical, to);
                    push_expr(&mut canonical, &module.arena, *expr);
                }
            }
        }
        canonical.push(')');
        push_contracts(&mut canonical, &module.arena, &mig.contracts);
        canonical.push('\n');
    }

    for lat in &module.lattices {
        canonical.push_str("lattice:");
        push_fn_decl(&mut canonical, &module.arena, lat);
        canonical.push('\n');
    }

    for cl in &module.claims {
        canonical.push_str("claim:");
        push_len_str(&mut canonical, &cl.description);
        let _ = write!(canonical, "verifies[{}](", cl.verifies.len());
        for v in &cl.verifies {
            push_len_str(&mut canonical, &v.kind);
            push_len_str(&mut canonical, &v.args);
        }
        canonical.push_str(")\n");
    }

    if module.syntax_style == SyntaxStyle::Clean {
        canonical.push_str("style:clean\n");
        canonical.push_str("profile:");
        match module.profile {
            Some(ExecProfile::Freestanding) => canonical.push_str("freestanding"),
            Some(ExecProfile::Systems) => canonical.push_str("systems"),
            Some(ExecProfile::App) => canonical.push_str("app"),
            Some(ExecProfile::Script) => canonical.push_str("script"),
            None => canonical.push_str("none"),
        }
        canonical.push('\n');

        let _ = write!(canonical, "exports[{}](", module.exports.len());
        for (exp, _) in &module.exports {
            push_len_str(&mut canonical, exp);
        }
        canonical.push_str(")\n");

        for st in &module.states {
            canonical.push_str("state_set:");
            push_len_str(&mut canonical, &st.name);
            let _ = write!(canonical, "states[{}](", st.states.len());
            for s in &st.states {
                push_len_str(&mut canonical, s);
            }
            canonical.push_str(")\n");
        }

        for var in &module.variants {
            let _ = write!(canonical, "value_variant:pub={}:", u8::from(var.is_pub));
            push_attrs(&mut canonical, &var.attrs);
            push_len_str(&mut canonical, &var.name);
            let _ = write!(canonical, "tparams[{}](", var.type_params.len());
            for tp in &var.type_params {
                push_len_str(&mut canonical, tp);
            }
            canonical.push(')');
            let _ = write!(canonical, "arms[{}](", var.arms.len());
            for arm in &var.arms {
                push_len_str(&mut canonical, &arm.name);
                let _ = write!(canonical, "fields[{}](", arm.fields.len());
                for (fname, fty) in &arm.fields {
                    push_len_str(&mut canonical, fname);
                    push_type_ref(&mut canonical, fty);
                }
                canonical.push(')');
            }
            canonical.push_str(")\n");
        }

        for eff in &module.effects {
            let _ = write!(canonical, "effect_decl:pub={}:", u8::from(eff.is_pub));
            push_attrs(&mut canonical, &eff.attrs);
            push_len_str(&mut canonical, &eff.name);
            let _ = write!(canonical, "tparams[{}](", eff.type_params.len());
            for tp in &eff.type_params {
                push_len_str(&mut canonical, tp);
            }
            canonical.push(')');
            let _ = write!(canonical, "methods[{}](", eff.methods.len());
            for m in &eff.methods {
                push_attrs(&mut canonical, &m.attrs);
                push_type_ref(&mut canonical, &m.ret_ty);
                push_len_str(&mut canonical, &m.name);
                push_params(&mut canonical, &m.params);
                push_effects(&mut canonical, &m.effects);
                push_contracts(&mut canonical, &module.arena, &m.contracts);
            }
            canonical.push_str(")\n");
        }

        for ver in &module.verifies {
            canonical.push_str("verify_block:");
            push_len_str(&mut canonical, &ver.name);
            push_stmts(&mut canonical, &module.arena, &ver.body);
            canonical.push('\n');
        }

        if !module.top_stmts.is_empty() {
            canonical.push_str("top_stmts:");
            push_stmts(&mut canonical, &module.arena, &module.top_stmts);
            canonical.push('\n');
        }

        for (sname, smeta) in &module.arena.bck_schema_meta {
            canonical.push_str("bck_schema_meta:");
            push_len_str(&mut canonical, sname);
            if let Some((base, picks)) = &smeta.pick_source {
                canonical.push_str("pick=1:");
                push_len_str(&mut canonical, base);
                let _ = write!(canonical, "[{}](", picks.len());
                for p in picks {
                    push_len_str(&mut canonical, p);
                }
                canonical.push(')');
            } else {
                canonical.push_str("pick=0;");
            }
            push_contracts(&mut canonical, &module.arena, &smeta.invariants);
            canonical.push('\n');
        }

        for (fname, fmeta) in &module.arena.bck_fn_meta {
            canonical.push_str("bck_fn_meta:");
            push_len_str(&mut canonical, fname);
            let _ = write!(
                canonical,
                "tail={}:isr={:?}:stack={:?}:scratch={:?}:",
                u8::from(fmeta.is_tail),
                fmeta.isr_vector,
                fmeta.isr_max_stack,
                fmeta.max_scratch,
            );
            let _ = write!(canonical, "brands[{}](", fmeta.brands.len());
            for b in &fmeta.brands {
                push_len_str(&mut canonical, b);
            }
            canonical.push(')');
            let _ = write!(canonical, "using[{}](", fmeta.using_caps.len());
            for u in &fmeta.using_caps {
                push_len_str(&mut canonical, u);
            }
            canonical.push_str(")\n");
        }
    }

    sha256::sha256_hex(canonical.as_bytes())
}

/// Canonical SHA-256 of one function declaration, including its body.
pub fn canonical_fn_decl_sha256(module: &Module, func: &FnDecl) -> String {
    let mut canonical = String::new();
    push_fn_decl(&mut canonical, &module.arena, func);
    sha256::sha256_hex(canonical.as_bytes())
}

/// Canonical SHA-256 of proof-relevant module context and callee interfaces.
///
/// Preserves compositional caller proof caching (`C5`) when a contracted
/// (`!contracts.is_empty()` or refined return type) non-ghost, non-float function's
/// internal implementation changes without altering its signature, effects,
/// call-graph structure, or synthesized return refinements, while invalidating on
/// any change to `interface` contracts, `ghost` function bodies, `f32`/`f64`
/// callee bodies, contract-free helper return refinements / called helper bodies,
/// `wire_layouts`, `impl_method_effects`, region/column attributes (`[PackedBits]`,
/// etc.), mutual-recursion call-graph edges, or Phase U1 `.bck` metadata.
pub fn canonical_proof_interface_sha256(module: &Module, dir: &DirModule) -> String {
    let mut canonical = String::new();
    canonical.push_str("dekker-proof-iface-v2\n");

    let _ = writeln!(canonical, "style:{:?}", module.syntax_style);
    canonical.push_str("profile:");
    match module.profile {
        Some(ExecProfile::Freestanding) => canonical.push_str("freestanding"),
        Some(ExecProfile::Systems) => canonical.push_str("systems"),
        Some(ExecProfile::App) => canonical.push_str("app"),
        Some(ExecProfile::Script) => canonical.push_str("script"),
        None => canonical.push_str("none"),
    }
    canonical.push('\n');

    push_len_str(&mut canonical, &module.namespace);
    push_len_str(&mut canonical, &dir.namespace);
    canonical.push('\n');

    let _ = write!(canonical, "exports[{}](", module.exports.len());
    for (exp, _) in &module.exports {
        push_len_str(&mut canonical, exp);
    }
    canonical.push_str(")\n");

    let _ = write!(canonical, "usings[{}](", module.usings.len());
    for (path, alias, _) in &module.usings {
        push_len_str(&mut canonical, path);
        push_opt_str(&mut canonical, alias.as_deref());
    }
    canonical.push_str(")\n");

    push_len_str(&mut canonical, &dir.policy.environment);
    let _ = write!(
        canonical,
        "det={};ct={};ndg={};stack={:?};mem={:?};solver_ms={:?};forbid[{}](",
        u8::from(dir.policy.deterministic),
        u8::from(dir.policy.constant_time),
        u8::from(dir.policy.no_dynamic_growth),
        dir.policy.max_stack_bytes,
        dir.policy.max_memory_bytes,
        dir.policy.max_solver_ms,
        dir.policy.forbid_capabilities.len()
    );
    for cap in &dir.policy.forbid_capabilities {
        push_len_str(&mut canonical, cap);
    }
    canonical.push_str(")\n");

    for unit in &module.units {
        let _ = write!(canonical, "unit:pub={}:", u8::from(unit.is_pub));
        push_len_str(&mut canonical, &unit.name);
        push_opt_str(&mut canonical, unit.expr.as_deref());
        canonical.push('\n');
    }

    for ta in &module.type_aliases {
        let _ = write!(canonical, "type:pub={}:", u8::from(ta.is_pub));
        push_attrs(&mut canonical, &ta.attrs);
        push_len_str(&mut canonical, &ta.name);
        push_type_ref(&mut canonical, &ta.base_ty);
        canonical.push('\n');
    }
    for (alias_name, resolved) in &dir.type_aliases {
        canonical.push_str("dir_alias:");
        push_len_str(&mut canonical, alias_name);
        push_type_ref(&mut canonical, &resolved.base_ty);
        let _ = write!(canonical, "preds[{}](", resolved.predicates.len());
        for pred in &resolved.predicates {
            push_len_str(&mut canonical, pred);
        }
        canonical.push_str(")\n");
    }

    for c in &module.consts {
        let _ = write!(canonical, "const:pub={}:", u8::from(c.is_pub));
        push_len_str(&mut canonical, &c.name);
        push_type_ref(&mut canonical, &c.ty);
        push_expr(&mut canonical, &module.arena, c.init);
        canonical.push('\n');
    }
    for (cname, cval) in &dir.const_values {
        canonical.push_str("const_val:");
        push_len_str(&mut canonical, cname);
        match cval {
            comptime::ConstValue::Int(n) => {
                let _ = writeln!(canonical, "int:{n}");
            }
            comptime::ConstValue::Bool(b) => {
                let _ = writeln!(canonical, "bool:{}", u8::from(*b));
            }
        }
    }

    for en in &module.enums {
        let _ = write!(canonical, "enum:pub={}:", u8::from(en.is_pub));
        push_attrs(&mut canonical, &en.attrs);
        push_len_str(&mut canonical, &en.name);
        push_opt_str(&mut canonical, en.backing_ty.as_deref());
        let _ = write!(canonical, "vars[{}](", en.variants.len());
        for var in &en.variants {
            push_len_str(&mut canonical, &var.name);
            match var.value {
                Some(v) => {
                    let _ = write!(canonical, "1:{v};");
                }
                None => canonical.push_str("0;"),
            }
        }
        canonical.push_str(")\n");
    }

    for st in &module.structs {
        let _ = write!(
            canonical,
            "struct:pub={}:wire={}:",
            u8::from(st.is_pub),
            u8::from(st.is_wire)
        );
        push_attrs(&mut canonical, &st.attrs);
        push_len_str(&mut canonical, &st.name);
        let _ = write!(canonical, "gparams[{}](", st.generic_params.len());
        for gp in &st.generic_params {
            push_len_str(&mut canonical, &gp.format_dekker());
        }
        canonical.push(')');
        let _ = write!(canonical, "fields[{}](", st.fields.len());
        for field in &st.fields {
            push_attrs(&mut canonical, &field.attrs);
            push_len_str(&mut canonical, &field.name);
            push_type_ref(&mut canonical, &field.ty);
        }
        canonical.push_str(")\n");
    }

    for (wname, wlayout) in &dir.wire_layouts {
        push_wire_layout(&mut canonical, wname, wlayout);
    }

    for schema in &module.columns {
        let _ = write!(canonical, "columns:pub={}:", u8::from(schema.is_pub));
        push_attrs(&mut canonical, &schema.attrs);
        push_len_str(&mut canonical, &schema.name);
        let _ = write!(canonical, "cols[{}](", schema.columns.len());
        for col in &schema.columns {
            push_column_decl_full(&mut canonical, &module.arena, col);
        }
        canonical.push_str(")\n");
    }

    for iface in &module.interfaces {
        let _ = write!(canonical, "interface:pub={}:", u8::from(iface.is_pub));
        push_attrs(&mut canonical, &iface.attrs);
        push_len_str(&mut canonical, &iface.name);
        let _ = write!(canonical, "methods[{}](", iface.methods.len());
        for m in &iface.methods {
            push_attrs(&mut canonical, &m.attrs);
            push_type_ref(&mut canonical, &m.ret_ty);
            push_len_str(&mut canonical, &m.name);
            push_params(&mut canonical, &m.params);
            push_effects(&mut canonical, &m.effects);
            push_contracts(&mut canonical, &module.arena, &m.contracts);
        }
        canonical.push_str(")\n");
    }

    for proto in &module.protocols {
        let _ = write!(canonical, "protocol:pub={}:", u8::from(proto.is_pub));
        push_attrs(&mut canonical, &proto.attrs);
        push_len_str(&mut canonical, &proto.name);
        let _ = write!(canonical, "states[{}](", proto.states.len());
        for st in &proto.states {
            push_attrs(&mut canonical, &st.attrs);
            push_len_str(&mut canonical, &st.name);
            let _ = write!(canonical, "tr[{}](", st.transitions.len());
            for tr in &st.transitions {
                push_len_str(&mut canonical, &tr.event);
                push_len_str(&mut canonical, &tr.target);
            }
            canonical.push(')');
        }
        canonical.push_str(")\n");
    }

    for ph in &module.phases {
        let _ = write!(canonical, "phase:pub={}:", u8::from(ph.is_pub));
        push_attrs(&mut canonical, &ph.attrs);
        push_len_str(&mut canonical, &ph.name);
        let _ = write!(canonical, "stages[{}](", ph.stages.len());
        for st in &ph.stages {
            push_len_str(&mut canonical, st);
        }
        canonical.push_str(")\n");
    }

    // Phase U1 `.bck` declarations & arena side-tables (unconditional for `.bck` & mixed packages)
    for st in &module.states {
        canonical.push_str("state_set:");
        push_len_str(&mut canonical, &st.name);
        let _ = write!(canonical, "states[{}](", st.states.len());
        for s in &st.states {
            push_len_str(&mut canonical, s);
        }
        canonical.push_str(")\n");
    }

    for var in &module.variants {
        let _ = write!(canonical, "value_variant:pub={}:", u8::from(var.is_pub));
        push_attrs(&mut canonical, &var.attrs);
        push_len_str(&mut canonical, &var.name);
        let _ = write!(canonical, "tparams[{}](", var.type_params.len());
        for tp in &var.type_params {
            push_len_str(&mut canonical, tp);
        }
        canonical.push(')');
        let _ = write!(canonical, "arms[{}](", var.arms.len());
        for arm in &var.arms {
            push_len_str(&mut canonical, &arm.name);
            let _ = write!(canonical, "fields[{}](", arm.fields.len());
            for (fname, fty) in &arm.fields {
                push_len_str(&mut canonical, fname);
                push_type_ref(&mut canonical, fty);
            }
            canonical.push(')');
        }
        canonical.push_str(")\n");
    }

    for eff in &module.effects {
        let _ = write!(canonical, "effect_decl:pub={}:", u8::from(eff.is_pub));
        push_attrs(&mut canonical, &eff.attrs);
        push_len_str(&mut canonical, &eff.name);
        let _ = write!(canonical, "tparams[{}](", eff.type_params.len());
        for tp in &eff.type_params {
            push_len_str(&mut canonical, tp);
        }
        canonical.push(')');
        let _ = write!(canonical, "methods[{}](", eff.methods.len());
        for m in &eff.methods {
            push_attrs(&mut canonical, &m.attrs);
            push_type_ref(&mut canonical, &m.ret_ty);
            push_len_str(&mut canonical, &m.name);
            push_params(&mut canonical, &m.params);
            push_effects(&mut canonical, &m.effects);
            push_contracts(&mut canonical, &module.arena, &m.contracts);
        }
        canonical.push_str(")\n");
    }

    for (sname, smeta) in &module.arena.bck_schema_meta {
        let _ = write!(
            canonical,
            "bck_schema_meta:schema={}:",
            u8::from(smeta.is_schema)
        );
        push_len_str(&mut canonical, sname);
        if let Some((base, picks)) = &smeta.pick_source {
            canonical.push_str("pick=1:");
            push_len_str(&mut canonical, base);
            let _ = write!(canonical, "[{}](", picks.len());
            for p in picks {
                push_len_str(&mut canonical, p);
            }
            canonical.push(')');
        } else {
            canonical.push_str("pick=0;");
        }
        push_contracts(&mut canonical, &module.arena, &smeta.invariants);
        let _ = write!(canonical, "fmeta[{}](", smeta.field_meta.len());
        for (fname, fmeta) in &smeta.field_meta {
            push_len_str(&mut canonical, fname);
            push_bck_type_meta(&mut canonical, &fmeta.type_meta);
            let _ = write!(canonical, "since={:?};", fmeta.since_version);
            match fmeta.default_init {
                Some(eid) => {
                    canonical.push_str("def=1:");
                    push_expr(&mut canonical, &module.arena, eid);
                }
                None => canonical.push_str("def=0;"),
            }
        }
        canonical.push_str(")\n");
    }

    for (fname, fmeta) in &module.arena.bck_fn_meta {
        canonical.push_str("bck_fn_meta:");
        push_len_str(&mut canonical, fname);
        let _ = write!(
            canonical,
            "tail={}:isr={:?}:stack={:?}:scratch={:?}:tpr[{}](",
            u8::from(fmeta.is_tail),
            fmeta.isr_vector,
            fmeta.isr_max_stack,
            fmeta.max_scratch,
            fmeta.type_params_raw.len(),
        );
        for tp in &fmeta.type_params_raw {
            push_len_str(&mut canonical, tp);
        }
        let _ = write!(canonical, ")brands[{}](", fmeta.brands.len());
        for b in &fmeta.brands {
            push_len_str(&mut canonical, b);
        }
        let _ = write!(canonical, ")using[{}](", fmeta.using_caps.len());
        for u in &fmeta.using_caps {
            push_len_str(&mut canonical, u);
        }
        canonical.push_str(")\n");
    }

    for ((fname, pidx), pmeta) in &module.arena.bck_param_meta {
        canonical.push_str("bck_param_meta:");
        push_len_str(&mut canonical, fname);
        let _ = write!(
            canonical,
            "idx={pidx}:flag={}:",
            u8::from(pmeta.is_named_flag)
        );
        push_bck_type_meta(&mut canonical, &pmeta.type_meta);
        match pmeta.default_init {
            Some(eid) => {
                canonical.push_str("def=1:");
                push_expr(&mut canonical, &module.arena, eid);
            }
            None => canonical.push_str("def=0;"),
        }
        canonical.push('\n');
    }

    for (fname, rmeta) in &module.arena.bck_ret_meta {
        canonical.push_str("bck_ret_meta:");
        push_len_str(&mut canonical, fname);
        push_bck_type_meta(&mut canonical, rmeta);
        canonical.push('\n');
    }

    // Regions: both AST region declarations (including column attrs & derived exprs) and lowered DirRegion layout
    for reg in &module.regions {
        let _ = write!(
            canonical,
            "region_ast:pub={}:var={}:cap={}:",
            u8::from(reg.is_pub),
            u8::from(reg.is_variant),
            reg.capacity
        );
        push_attrs(&mut canonical, &reg.attrs);
        push_len_str(&mut canonical, &reg.name);
        let _ = write!(canonical, "gparams[{}](", reg.generic_params.len());
        for gp in &reg.generic_params {
            push_len_str(&mut canonical, &gp.format_dekker());
        }
        canonical.push(')');
        push_opt_str(&mut canonical, reg.capacity_const.as_deref());
        match &reg.phase {
            Some((ph, st)) => {
                canonical.push_str("phase=1:");
                push_len_str(&mut canonical, ph);
                push_len_str(&mut canonical, st);
            }
            None => canonical.push_str("phase=0;"),
        }
        push_region_members_full(&mut canonical, &module.arena, &reg.members);
        let _ = write!(canonical, "cases[{}](", reg.cases.len());
        for c in &reg.cases {
            push_len_str(&mut canonical, &c.name);
            push_region_members_full(&mut canonical, &module.arena, &c.members);
        }
        canonical.push_str(")\n");
    }

    for region in &dir.regions {
        let _ = write!(
            canonical,
            "region_dir:var={}:cap={}:st={}:mono={}:emono={}:imono={}:frm={}:se={}:pf={}:oi={}:sn={}:in={}:ad={}:dcap={:?}:casc={}:res={}:rmax={:?}:tmr={}:gpu={}:scr={}:pers={}:shm={}:shc={}:shash={}:gm={:?}:mpk={}:mte={}:cc={}:ccs={}:pl2={}:tcm={}:hp={}:aosoa={:?}:rep={}:shape={:?}:pord={:?}:",
            u8::from(region.is_variant),
            region.capacity,
            u8::from(region.is_static),
            u8::from(region.is_monotonic),
            u8::from(region.is_explicit_monotonic),
            u8::from(region.is_inferred_monotonic),
            u8::from(region.is_frame),
            u8::from(region.is_strict_epoch),
            u8::from(region.is_page_flip),
            u8::from(region.is_owned_island),
            u8::from(region.is_snapshot),
            u8::from(region.is_interned),
            u8::from(region.is_append_delta),
            region.delta_capacity,
            u8::from(region.has_cascade_cols),
            u8::from(region.is_resizable),
            region.resizable_max_capacity,
            u8::from(region.is_tmr),
            u8::from(region.is_gpu),
            u8::from(region.is_scrambled),
            u8::from(region.is_persistent),
            u8::from(region.is_shared_mem),
            u8::from(region.is_shared_cap),
            region.schema_hash_u64,
            region.guard_mode,
            u8::from(region.is_mpk),
            u8::from(region.is_mte),
            u8::from(region.is_cache_colored),
            region.cache_color_stride,
            u8::from(region.is_pin_l2),
            u8::from(region.is_tcm),
            u8::from(region.is_huge_pages),
            region.aosoa_tile_width,
            u8::from(region.is_replicated),
            region.tensor_shape,
            region.phase_order,
        );
        push_len_str(&mut canonical, &region.name);
        push_opt_str(&mut canonical, region.phase_decl.as_deref());
        push_opt_str(&mut canonical, region.phase_stage.as_deref());
        push_opt_str(&mut canonical, region.scrub_period.as_deref());
        let _ = write!(canonical, "vcases[{}](", region.variant_cases.len());
        for vc in &region.variant_cases {
            push_len_str(&mut canonical, vc);
        }
        let _ = write!(canonical, ")fwg[{}](", region.fused_word_groups.len());
        for fg in &region.fused_word_groups {
            push_len_str(&mut canonical, &fg.name);
            let _ = write!(
                canonical,
                "{}:{}:[{}](",
                fg.phys_col_idx,
                fg.total_bits,
                fg.members.len()
            );
            for m in &fg.members {
                push_len_str(&mut canonical, m);
            }
            canonical.push(')');
        }
        let _ = write!(canonical, ")cols[{}](", region.columns.len());
        for col in &region.columns {
            push_len_str(&mut canonical, &col.name);
            push_type_ref(&mut canonical, &col.ty);
            let _ = write!(
                canonical,
                "phys={:?}:ghost={}:tmr={}:align={}:cold={}:bp={}:pb={:?}:cm={:?}:aosoa={:?}:scr={}:pl2={}:tcm={}:mpk={}:diff={}:",
                col.physical_index,
                u8::from(col.is_ghost),
                u8::from(col.is_tmr),
                col.align,
                u8::from(col.is_cold),
                u8::from(col.is_bitpacked),
                col.packed_bits,
                col.compress_mode,
                col.aosoa_tile,
                u8::from(col.is_scratch),
                u8::from(col.is_pin_l2),
                u8::from(col.is_tcm),
                u8::from(col.is_mpk_protected),
                u8::from(col.is_diff),
            );
            match col.derived_expr {
                Some(eid) => {
                    canonical.push_str("der=1:");
                    if (eid.0 as usize) < module.arena.exprs.len() {
                        push_expr(&mut canonical, &module.arena, eid);
                    } else {
                        let _ = write!(canonical, "#{};", eid.0);
                    }
                }
                None => canonical.push_str("der=0;"),
            }
            if let Some(fg) = &col.fuse_group {
                canonical.push_str("fg=1:");
                push_len_str(&mut canonical, &fg.group);
                let _ = write!(
                    canonical,
                    "{}:{}:{};",
                    fg.word_phys_idx, fg.bit_offset, fg.bit_width
                );
            } else {
                canonical.push_str("fg=0;");
            }
            push_lattice_spec(&mut canonical, &col.lattice_spec);
            push_opt_str(&mut canonical, col.from_schema.as_deref());
            push_opt_str(&mut canonical, col.cascade_from.as_deref());
            push_opt_str(&mut canonical, col.diff_grad_col.as_deref());
            push_opt_str(&mut canonical, col.is_synthesized_grad_for.as_deref());
        }
        canonical.push_str(")\n");
    }

    for (mkey, effs) in &dir.impl_method_effects {
        canonical.push_str("impl_eff:");
        push_len_str(&mut canonical, mkey);
        let _ = write!(canonical, "[{}](", effs.len());
        for eff in effs {
            push_len_str(&mut canonical, &eff.region);
            push_len_str(&mut canonical, &eff.column);
            let _ = write!(canonical, "{:?};", eff.access);
        }
        canonical.push_str(")\n");
    }

    // Precompute cross-item callee references and `requires`-bearing targets for compositional hashing
    let referenced_by_others = collect_callees_referenced_by_others(module);
    let requires_targets = collect_requires_target_names(module);

    for func in &module.functions {
        push_proof_iface_callable(
            &mut canonical,
            module,
            dir,
            func,
            &func.name,
            false,
            &referenced_by_others,
            &requires_targets,
        );
    }

    for lat in &module.lattices {
        canonical.push_str("lattice:");
        push_proof_iface_callable(
            &mut canonical,
            module,
            dir,
            lat,
            &lat.name,
            true,
            &referenced_by_others,
            &requires_targets,
        );
    }

    for imp in &module.implements {
        canonical.push_str("implement:");
        push_attrs(&mut canonical, &imp.attrs);
        push_len_str(&mut canonical, &imp.interface_name);
        push_len_str(&mut canonical, &imp.target_ty);
        canonical.push('\n');
        for method in &imp.methods {
            let subject = format!("{}.{}", imp.target_ty, method.name);
            push_proof_iface_callable(
                &mut canonical,
                module,
                dir,
                method,
                &subject,
                false,
                &referenced_by_others,
                &requires_targets,
            );
        }
    }

    for pipe in &module.pipelines {
        canonical.push_str("pipeline_calls:");
        push_len_str(&mut canonical, &pipe.name);
        push_callable_call_summary(
            &mut canonical,
            &module.arena,
            &pipe.steps,
            &requires_targets,
        );
        canonical.push('\n');
    }

    for ver in &module.verifies {
        canonical.push_str("verify_calls:");
        push_len_str(&mut canonical, &ver.name);
        push_callable_call_summary(&mut canonical, &module.arena, &ver.body, &requires_targets);
        canonical.push('\n');
    }

    if !module.top_stmts.is_empty() {
        canonical.push_str("top_stmt_calls:");
        push_callable_call_summary(
            &mut canonical,
            &module.arena,
            &module.top_stmts,
            &requires_targets,
        );
        canonical.push('\n');
    }

    sha256::sha256_hex(canonical.as_bytes())
}

#[allow(clippy::too_many_arguments)]
fn push_proof_iface_callable(
    canonical: &mut String,
    module: &Module,
    dir: &DirModule,
    func: &FnDecl,
    subject: &str,
    is_lattice: bool,
    referenced_by_others: &BTreeSet<String>,
    requires_targets: &BTreeSet<String>,
) {
    let base_ret = refinement::unwrap_alias_type_ref(&func.ret_ty, &dir.type_aliases);
    let is_float_ret = matches!(base_ret.name.as_str(), "f32" | "f64");
    let has_explicit_contract = !func.contracts.is_empty()
        || !refinement::effective_refinement_predicates(&func.ret_ty, &dir.type_aliases).is_empty();
    let called_by_other =
        referenced_by_others.contains(subject) || referenced_by_others.contains(&func.name);

    let _ = write!(
        canonical,
        "dmeta_ext={}:",
        u8::from(crate::dmeta::is_dmeta_verified_extern(func))
    );

    if func.is_ghost || is_lattice || is_float_ret || (called_by_other && !has_explicit_contract) {
        push_fn_decl(canonical, &module.arena, func);
    } else {
        push_fn_interface(canonical, &module.arena, func);
        let synth_preds =
            proof_iface_synthesized_return_predicates(func, &module.arena, dir, !called_by_other);
        let _ = write!(canonical, "synth_ret[{}](", synth_preds.len());
        for pred in &synth_preds {
            push_len_str(canonical, pred);
        }
        canonical.push(')');
    }

    if let FnBody::Block(stmts) = &func.body {
        push_callable_call_summary(canonical, &module.arena, stmts, requires_targets);
    }

    if let Some(&idx) = dir.fn_index.get(subject).or_else(|| {
        if subject == func.name {
            dir.fn_index.get(&func.name)
        } else {
            None
        }
    }) {
        let dir_fn = &dir.functions[idx];
        let _ = write!(canonical, "caps[{}](", dir_fn.capabilities.len());
        for cap in &dir_fn.capabilities {
            push_len_str(canonical, cap);
        }
        let _ = write!(canonical, ")effects[{}](", dir_fn.inferred_effects.len());
        for eff in &dir_fn.inferred_effects {
            push_len_str(canonical, &eff.region);
            push_len_str(canonical, &eff.column);
            let _ = write!(canonical, "{:?};", eff.access);
        }
        canonical.push(')');
    } else if let Some(effs) = dir.impl_method_effects.get(subject) {
        let _ = write!(canonical, "effects[{}](", effs.len());
        for eff in effs {
            push_len_str(canonical, &eff.region);
            push_len_str(canonical, &eff.column);
            let _ = write!(canonical, "{:?};", eff.access);
        }
        canonical.push(')');
    }
    canonical.push('\n');
}

fn push_fn_interface(out: &mut String, arena: &AstArena, f: &FnDecl) {
    let _ = write!(
        out,
        "fniface(pub={}:ghost={}:todo={}:",
        u8::from(f.is_pub),
        u8::from(f.is_ghost),
        u8::from(matches!(f.body, FnBody::Todo))
    );
    push_attrs(out, &f.attrs);
    push_type_ref(out, &f.ret_ty);
    push_len_str(out, &f.name);
    let _ = write!(out, "tparams[{}](", f.type_params.len());
    for tp in &f.type_params {
        push_len_str(out, tp);
    }
    let _ = write!(out, ")gparams[{}](", f.generic_params.len());
    for gp in &f.generic_params {
        push_len_str(out, &gp.format_dekker());
    }
    out.push(')');
    push_params(out, &f.params);
    let _ = write!(out, "where[{}](", f.where_preds.len());
    for wp in &f.where_preds {
        push_len_str(out, &wp.param);
        let _ = write!(out, "has={}:", u8::from(wp.is_has));
        push_len_str(out, &wp.target);
    }
    out.push(')');
    push_effects(out, &f.effects);
    push_contracts(out, arena, &f.contracts);
    out.push(')');
}

fn push_bck_type_meta(out: &mut String, meta: &BckTypeMeta) {
    let cap_tag = match meta.cap {
        Some(OwnershipCap::Iso) => "iso",
        Some(OwnershipCap::Mut) => "mut",
        Some(OwnershipCap::Val) => "val",
        None => "none",
    };
    let _ = write!(out, "btm(cap={cap_tag}:sec={}:", u8::from(meta.is_secret));
    push_opt_str(out, meta.brand.as_deref());
    push_opt_str(out, meta.state_tag.as_deref());
    let _ = write!(out, "args[{}](", meta.type_args.len());
    for arg in &meta.type_args {
        push_len_str(out, arg);
    }
    out.push_str("))");
}

fn push_wire_layout(out: &mut String, name: &str, layout: &wire::WireLayout) {
    out.push_str("wire_layout:");
    push_len_str(out, name);
    let endian = match layout.endian {
        wire::WireEndian::Big => "big",
        wire::WireEndian::Little => "little",
    };
    let _ = write!(
        out,
        "end={endian}:packed={}:bytes={}:align={}:fields[{}](",
        u8::from(layout.is_packed),
        layout.total_bytes,
        layout.natural_align,
        layout.fields.len()
    );
    for fld in &layout.fields {
        push_len_str(out, &fld.name);
        let _ = write!(out, "{}:{}:{}:", fld.offset, fld.size, fld.align);
        match &fld.kind {
            wire::WireFieldKind::Bool => out.push_str("bool;"),
            wire::WireFieldKind::Int { signed, bits } => {
                let _ = write!(out, "int:{}:{bits};", u8::from(*signed));
            }
            wire::WireFieldKind::Float { bits } => {
                let _ = write!(out, "flt:{bits};");
            }
            wire::WireFieldKind::Enum {
                name: ename,
                backing_bits,
                signed,
                valid_values,
            } => {
                out.push_str("enum:");
                push_len_str(out, ename);
                let _ = write!(
                    out,
                    "{backing_bits}:{}:vals[{}](",
                    u8::from(*signed),
                    valid_values.len()
                );
                for v in valid_values {
                    let _ = write!(out, "{v};");
                }
                out.push(')');
            }
            wire::WireFieldKind::NestedWire { name: nname } => {
                out.push_str("nested:");
                push_len_str(out, nname);
            }
        }
    }
    out.push_str(")\n");
}

fn push_column_decl_full(out: &mut String, arena: &AstArena, col: &ColumnDecl) {
    let _ = write!(out, "ghost={}:", u8::from(col.is_ghost));
    match col.derived_expr {
        Some(eid) => {
            out.push_str("der=1:");
            push_expr(out, arena, eid);
        }
        None => out.push_str("der=0;"),
    }
    push_attrs(out, &col.attrs);
    push_lattice_spec(out, &col.lattice_spec);
    push_type_ref(out, &col.ty);
    push_len_str(out, &col.name);
}

fn push_region_members_full(out: &mut String, arena: &AstArena, members: &[RegionMember]) {
    let _ = write!(out, "members[{}](", members.len());
    for member in members {
        match member {
            RegionMember::Include { schema, .. } => {
                out.push_str("inc:");
                push_len_str(out, schema);
            }
            RegionMember::Column(col) => {
                out.push_str("col:");
                push_column_decl_full(out, arena, col);
            }
        }
    }
    out.push(')');
}

fn collect_requires_target_names(module: &Module) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for f in module.functions.iter().chain(module.lattices.iter()) {
        if f.contracts.iter().any(|c| c.kind == ContractKind::Requires) {
            out.insert(f.name.clone());
        }
    }
    for iface in &module.interfaces {
        for m in &iface.methods {
            if m.contracts.iter().any(|c| c.kind == ContractKind::Requires) {
                out.insert(m.name.clone());
                out.insert(format!("{}.{}", iface.name, m.name));
            }
        }
    }
    for imp in &module.implements {
        for m in &imp.methods {
            if m.contracts.iter().any(|c| c.kind == ContractKind::Requires) {
                out.insert(m.name.clone());
                out.insert(format!("{}.{}", imp.target_ty, m.name));
            }
        }
    }
    out
}

fn collect_callees_referenced_by_others(module: &Module) -> BTreeSet<String> {
    let mut items: Vec<(String, BTreeSet<String>)> = Vec::new();
    for f in module.functions.iter().chain(module.lattices.iter()) {
        let mut refs = BTreeSet::new();
        for c in &f.contracts {
            if let Some(eid) = c.expr {
                collect_expr_call_targets(eid, &module.arena, &mut refs);
            }
            for &extra in &c.extra_exprs {
                collect_expr_call_targets(extra, &module.arena, &mut refs);
            }
        }
        if let FnBody::Block(stmts) = &f.body {
            collect_stmts_call_targets(stmts, &module.arena, &mut refs);
        }
        items.push((f.name.clone(), refs));
    }
    for imp in &module.implements {
        for m in &imp.methods {
            let subject = format!("{}.{}", imp.target_ty, m.name);
            let mut refs = BTreeSet::new();
            for c in &m.contracts {
                if let Some(eid) = c.expr {
                    collect_expr_call_targets(eid, &module.arena, &mut refs);
                }
                for &extra in &c.extra_exprs {
                    collect_expr_call_targets(extra, &module.arena, &mut refs);
                }
            }
            if let FnBody::Block(stmts) = &m.body {
                collect_stmts_call_targets(stmts, &module.arena, &mut refs);
            }
            items.push((subject, refs));
        }
    }
    let mut extra_refs = BTreeSet::new();
    for pipe in &module.pipelines {
        collect_stmts_call_targets(&pipe.steps, &module.arena, &mut extra_refs);
    }
    for ver in &module.verifies {
        collect_stmts_call_targets(&ver.body, &module.arena, &mut extra_refs);
    }
    if !module.top_stmts.is_empty() {
        collect_stmts_call_targets(&module.top_stmts, &module.arena, &mut extra_refs);
    }
    for mig in &module.migrations {
        for c in &mig.contracts {
            if let Some(eid) = c.expr {
                collect_expr_call_targets(eid, &module.arena, &mut extra_refs);
            }
        }
    }
    let mut referenced = extra_refs;
    for (owner, refs) in &items {
        let short = owner.rsplit('.').next().unwrap_or(owner.as_str());
        for target in refs {
            if target != owner && target != short {
                referenced.insert(target.clone());
            }
        }
    }
    referenced
}

fn push_callable_call_summary(
    out: &mut String,
    arena: &AstArena,
    stmts: &[StmtId],
    requires_targets: &BTreeSet<String>,
) {
    let mut callees = BTreeSet::new();
    let mut req_calls = Vec::new();
    collect_stmts_calls_and_req_sites(stmts, arena, requires_targets, &mut callees, &mut req_calls);
    let _ = write!(out, "cg[{}](", callees.len());
    for c in &callees {
        push_len_str(out, c);
    }
    let _ = write!(out, ")reqcalls[{}](", req_calls.len());
    for &(callee, args) in &req_calls {
        push_expr(out, arena, callee);
        let _ = write!(out, "[{}](", args.len());
        for &arg in args {
            push_expr(out, arena, arg);
        }
        out.push(')');
    }
    out.push(')');
}

fn collect_stmts_call_targets(stmts: &[StmtId], arena: &AstArena, out: &mut BTreeSet<String>) {
    let empty_req = BTreeSet::new();
    let mut unused = Vec::new();
    collect_stmts_calls_and_req_sites(stmts, arena, &empty_req, out, &mut unused);
}

fn collect_expr_call_targets(expr_id: ExprId, arena: &AstArena, out: &mut BTreeSet<String>) {
    let empty_req = BTreeSet::new();
    let mut unused = Vec::new();
    collect_expr_calls_and_req_sites(expr_id, arena, &empty_req, out, &mut unused);
}

fn collect_stmts_calls_and_req_sites<'a>(
    stmts: &[StmtId],
    arena: &'a AstArena,
    requires_targets: &BTreeSet<String>,
    callees: &mut BTreeSet<String>,
    req_calls: &mut Vec<(ExprId, &'a [ExprId])>,
) {
    for &sid in stmts {
        if let Some(lcontracts) = arena.loop_contracts.get(&sid) {
            for c in lcontracts {
                if let Some(eid) = c.expr {
                    collect_expr_calls_and_req_sites(
                        eid,
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
                for &extra in &c.extra_exprs {
                    collect_expr_calls_and_req_sites(
                        extra,
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
            }
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => {
                collect_expr_calls_and_req_sites(
                    *init,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::Assign { target, value, .. } => {
                collect_expr_calls_and_req_sites(
                    *target,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_expr_calls_and_req_sites(
                    *value,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_expr_calls_and_req_sites(*e, arena, requires_targets, callees, req_calls);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_expr_calls_and_req_sites(
                    *cond,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_stmts_calls_and_req_sites(
                    then_body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_stmts_calls_and_req_sites(
                    else_body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_expr_calls_and_req_sites(
                    *init,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_stmts_calls_and_req_sites(
                    body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_stmts_calls_and_req_sites(
                    else_body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_expr_calls_and_req_sites(
                    *scrutinee,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                for arm in arms {
                    if let SwitchPattern::Expr(p) = arm.pattern {
                        collect_expr_calls_and_req_sites(
                            p,
                            arena,
                            requires_targets,
                            callees,
                            req_calls,
                        );
                    }
                    collect_stmts_calls_and_req_sites(
                        &arm.body,
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
            }
            Stmt::While { cond, body } => {
                collect_expr_calls_and_req_sites(
                    *cond,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_stmts_calls_and_req_sites(
                    body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_stmts_calls_and_req_sites(
                        &[*i],
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
                if let Some(c) = cond {
                    collect_expr_calls_and_req_sites(
                        *c,
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
                if let Some(s) = step {
                    collect_stmts_calls_and_req_sites(
                        &[*s],
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
                collect_stmts_calls_and_req_sites(
                    body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_expr_calls_and_req_sites(
                    *start,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_expr_calls_and_req_sites(*end, arena, requires_targets, callees, req_calls);
                collect_stmts_calls_and_req_sites(
                    body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                collect_stmts_calls_and_req_sites(
                    body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                collect_expr_calls_and_req_sites(
                    *region_expr,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
                collect_stmts_calls_and_req_sites(
                    body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_expr_calls_and_req_sites<'a>(
    expr_id: ExprId,
    arena: &'a AstArena,
    requires_targets: &BTreeSet<String>,
    callees: &mut BTreeSet<String>,
    req_calls: &mut Vec<(ExprId, &'a [ExprId])>,
) {
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let target_name = match arena.expr(unwrap_proof_grouped(*callee, arena)) {
                Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
                Expr::GenericInst { name, .. } => Some(arena.text.resolve(*name).to_string()),
                Expr::Field { field, .. } | Expr::OptionalField { field, .. } => {
                    Some(arena.text.resolve(*field).to_string())
                }
                _ => None,
            };
            if let Some(tname) = target_name {
                if requires_targets.contains(&tname) {
                    req_calls.push((*callee, args.as_slice()));
                }
                callees.insert(tname);
            }
            collect_expr_calls_and_req_sites(*callee, arena, requires_targets, callees, req_calls);
            for &arg in args {
                collect_expr_calls_and_req_sites(arg, arena, requires_targets, callees, req_calls);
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
            collect_expr_calls_and_req_sites(*base, arena, requires_targets, callees, req_calls);
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            collect_expr_calls_and_req_sites(*lhs, arena, requires_targets, callees, req_calls);
            collect_expr_calls_and_req_sites(*rhs, arena, requires_targets, callees, req_calls);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_calls_and_req_sites(*base, arena, requires_targets, callees, req_calls);
            collect_expr_calls_and_req_sites(*hi, arena, requires_targets, callees, req_calls);
            collect_expr_calls_and_req_sites(*lo, arena, requires_targets, callees, req_calls);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, val) in fields {
                collect_expr_calls_and_req_sites(val, arena, requires_targets, callees, req_calls);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_calls_and_req_sites(
                *scrutinee,
                arena,
                requires_targets,
                callees,
                req_calls,
            );
            for arm in arms {
                if let SwitchPattern::Expr(p) = arm.pattern {
                    collect_expr_calls_and_req_sites(
                        p,
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
                collect_expr_calls_and_req_sites(
                    arm.value,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
        }
        Expr::Query { source, stages } => {
            collect_expr_calls_and_req_sites(*source, arena, requires_targets, callees, req_calls);
            for stage in stages {
                if let Some(rhs) = stage.rhs_region {
                    collect_expr_calls_and_req_sites(
                        rhs,
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
                collect_expr_calls_and_req_sites(
                    stage.lambda_body,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    collect_expr_calls_and_req_sites(
                        *e,
                        arena,
                        requires_targets,
                        callees,
                        req_calls,
                    );
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => {
                collect_expr_calls_and_req_sites(*e, arena, requires_targets, callees, req_calls);
            }
            LambdaBody::Block(stmts) => {
                collect_stmts_calls_and_req_sites(
                    stmts,
                    arena,
                    requires_targets,
                    callees,
                    req_calls,
                );
            }
        },
        Expr::Ident(sym) => {
            // Also track bare function-value references passed to higher-order parameters.
            callees.insert(arena.text.resolve(*sym).to_string());
        }
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

fn unwrap_proof_grouped(mut id: ExprId, arena: &AstArena) -> ExprId {
    while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) = arena.expr(id) {
        id = *inner;
    }
    id
}

fn proof_scalar_int_range(ty: &str) -> Option<(i128, i128)> {
    match ty {
        "u8" | "byte" => Some((0, u8::MAX.into())),
        "u16" => Some((0, u16::MAX.into())),
        "u32" => Some((0, u32::MAX.into())),
        "u64" | "usize" => Some((0, u64::MAX.into())),
        "i8" => Some((i8::MIN.into(), i8::MAX.into())),
        "i16" => Some((i16::MIN.into(), i16::MAX.into())),
        "i32" => Some((i32::MIN.into(), i32::MAX.into())),
        "i64" | "isize" => Some((i64::MIN.into(), i64::MAX.into())),
        _ => None,
    }
}

fn proof_int_lit(id: ExprId, arena: &AstArena) -> Option<i128> {
    match arena.expr(id) {
        Expr::Grouped(inner) => proof_int_lit(*inner, arena),
        Expr::Unary {
            op: UnaryOp::Neg,
            rhs,
        } => proof_int_lit(*rhs, arena)?.checked_neg(),
        Expr::IntLit(raw) => {
            let clean: String = raw.chars().filter(|&c| c != '_').collect();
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
        _ => None,
    }
}

fn proof_const_int(id: ExprId, arena: &AstArena, dir: &DirModule) -> Option<i128> {
    if let Some(v) = proof_int_lit(id, arena) {
        return Some(v);
    }
    match arena.expr(id) {
        Expr::Ident(sym) => match dir.const_values.get(arena.text.resolve(*sym)) {
            Some(comptime::ConstValue::Int(n)) => Some(*n),
            _ => None,
        },
        Expr::Field { base, field } => {
            if let Expr::Ident(bsym) = arena.expr(*base) {
                let (lo, hi) = proof_scalar_int_range(arena.text.resolve(*bsym))?;
                match arena.text.resolve(*field) {
                    "MinValue" => Some(lo),
                    "MaxValue" => Some(hi),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Computes the `F6` liquid-type return refinement predicates synthesized from
/// `callee_fn`'s body so `canonical_proof_interface_sha256` invalidates callers
/// whenever a callee's synthesized return summary changes.
fn proof_iface_synthesized_return_predicates(
    callee_fn: &FnDecl,
    arena: &AstArena,
    dir: &DirModule,
    normalize_zero_add: bool,
) -> Vec<String> {
    let mut preds =
        refinement::effective_refinement_predicates(&callee_fn.ret_ty, &dir.type_aliases);
    if let Some(param_name) = proof_returned_parameter(callee_fn, arena, dir, normalize_zero_add) {
        if let Some(param) = callee_fn.params.iter().find(|p| p.name == param_name) {
            for pred in refinement::effective_refinement_predicates(&param.ty, &dir.type_aliases) {
                if !preds.iter().any(|existing| existing == &pred) {
                    preds.push(pred);
                }
            }
        }
    }
    let base = refinement::unwrap_alias_type_ref(&callee_fn.ret_ty, &dir.type_aliases);
    if base.optional || base.error_ty.is_some() || proof_scalar_int_range(&base.name).is_none() {
        return preds;
    }
    let FnBody::Block(stmts) = &callee_fn.body else {
        return preds;
    };
    let mut returns = Vec::new();
    proof_collect_guarded_returns(stmts, arena, &[], &mut returns);
    if returns.is_empty() {
        return preds;
    }
    let mut candidates = vec![
        "self != 0".to_string(),
        "self > 0".to_string(),
        "self >= 1".to_string(),
    ];
    let mut body_consts = Vec::new();
    for &(expr, ref guards) in &returns {
        if let Some(n) = proof_int_lit(expr, arena) {
            body_consts.push(n);
        }
        for &(cond, _) in guards {
            proof_collect_cond_consts(cond, arena, dir, &mut body_consts);
        }
    }
    body_consts.sort_unstable();
    body_consts.dedup();
    for c in body_consts {
        candidates.push(format!("self <= {c}"));
        candidates.push(format!("self < {c}"));
        candidates.push(format!("self >= {c}"));
        candidates.push(format!("self == {c}"));
    }
    for param in &callee_fn.params {
        let pbase = refinement::unwrap_alias_type_ref(&param.ty, &dir.type_aliases);
        if proof_scalar_int_range(&pbase.name).is_some() {
            candidates.push(format!("self == {}", param.name));
            candidates.push(format!("self < {}", param.name));
            candidates.push(format!("self <= {}", param.name));
        }
    }
    candidates.retain(|pred| {
        returns.iter().all(|(expr, guards)| {
            proof_return_satisfies_pred(
                *expr,
                guards,
                pred,
                callee_fn,
                arena,
                dir,
                normalize_zero_add,
            )
        })
    });
    for pred in candidates {
        if !preds.iter().any(|existing| existing == &pred) {
            preds.push(pred);
        }
    }
    preds
}

fn proof_collect_guarded_returns(
    stmts: &[StmtId],
    arena: &AstArena,
    guards: &[(ExprId, bool)],
    out: &mut Vec<(ExprId, Vec<(ExprId, bool)>)>,
) {
    let mut live = guards.to_vec();
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Return(Some(expr)) => out.push((*expr, live.clone())),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let mut then_guards = live.clone();
                then_guards.push((*cond, true));
                proof_collect_guarded_returns(then_body, arena, &then_guards, out);
                let mut else_guards = live.clone();
                else_guards.push((*cond, false));
                proof_collect_guarded_returns(else_body, arena, &else_guards, out);
                let then_ret = proof_block_always_returns(then_body, arena);
                let else_ret = proof_block_always_returns(else_body, arena);
                if then_ret && else_ret {
                    return;
                }
                if then_ret {
                    live.push((*cond, false));
                } else if else_ret {
                    live.push((*cond, true));
                }
            }
            _ => {}
        }
    }
}

fn proof_block_always_returns(stmts: &[StmtId], arena: &AstArena) -> bool {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Return(_) => return true,
            Stmt::If {
                then_body,
                else_body,
                ..
            } if proof_block_always_returns(then_body, arena)
                && proof_block_always_returns(else_body, arena) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn proof_collect_cond_consts(cond: ExprId, arena: &AstArena, dir: &DirModule, out: &mut Vec<i128>) {
    match arena.expr(unwrap_proof_grouped(cond, arena)) {
        Expr::Binary { lhs, rhs, .. } => {
            if let Some(n) = proof_const_int(*lhs, arena, dir) {
                out.push(n);
            }
            if let Some(n) = proof_const_int(*rhs, arena, dir) {
                out.push(n);
            }
        }
        Expr::Unary { rhs, .. } => proof_collect_cond_consts(*rhs, arena, dir, out),
        _ => {}
    }
}

fn proof_returned_ident(
    expr: ExprId,
    arena: &AstArena,
    dir: &DirModule,
    normalize_zero_add: bool,
) -> Option<String> {
    let u = unwrap_proof_grouped(expr, arena);
    match arena.expr(u) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        Expr::Binary {
            op: BinaryOp::Add,
            lhs,
            rhs,
        } if normalize_zero_add => {
            if proof_const_int(*rhs, arena, dir) == Some(0) {
                proof_returned_ident(*lhs, arena, dir, true)
            } else if proof_const_int(*lhs, arena, dir) == Some(0) {
                proof_returned_ident(*rhs, arena, dir, true)
            } else {
                None
            }
        }
        Expr::Binary {
            op: BinaryOp::Sub,
            lhs,
            rhs,
        } if normalize_zero_add && proof_const_int(*rhs, arena, dir) == Some(0) => {
            proof_returned_ident(*lhs, arena, dir, true)
        }
        _ => None,
    }
}

fn proof_returned_parameter(
    callee_fn: &FnDecl,
    arena: &AstArena,
    dir: &DirModule,
    normalize_zero_add: bool,
) -> Option<String> {
    let FnBody::Block(stmts) = &callee_fn.body else {
        return None;
    };
    let mut returns = Vec::new();
    proof_collect_return_exprs(stmts, arena, &mut returns);
    if returns.is_empty() {
        return None;
    }
    let mut chosen: Option<String> = None;
    for expr in returns {
        let name = proof_returned_ident(expr, arena, dir, normalize_zero_add)?;
        if !callee_fn.params.iter().any(|p| p.name == name) {
            return None;
        }
        match &chosen {
            None => chosen = Some(name),
            Some(prev) if prev == &name => {}
            Some(_) => return None,
        }
    }
    let name = chosen?;
    if proof_param_is_assigned(stmts, arena, &name) {
        return None;
    }
    Some(name)
}

fn proof_collect_return_exprs(stmts: &[StmtId], arena: &AstArena, out: &mut Vec<ExprId>) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Return(Some(expr)) => out.push(*expr),
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                proof_collect_return_exprs(then_body, arena, out);
                proof_collect_return_exprs(else_body, arena, out);
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. }
            | Stmt::GhostBlock(body) => proof_collect_return_exprs(body, arena, out),
            Stmt::With {
                body, else_body, ..
            } => {
                proof_collect_return_exprs(body, arena, out);
                proof_collect_return_exprs(else_body, arena, out);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    proof_collect_return_exprs(&arm.body, arena, out);
                }
            }
            _ => {}
        }
    }
}

fn proof_param_is_assigned(stmts: &[StmtId], arena: &AstArena, name: &str) -> bool {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Assign { target, op, .. } => {
                if matches!(
                    op,
                    AssignOp::Assign
                        | AssignOp::AddAssign
                        | AssignOp::SubAssign
                        | AssignOp::MulAssign
                        | AssignOp::DivAssign
                ) && matches!(
                    arena.expr(unwrap_proof_grouped(*target, arena)),
                    Expr::Ident(sym) if arena.text.resolve(*sym) == name
                ) {
                    return true;
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if proof_param_is_assigned(then_body, arena, name)
                    || proof_param_is_assigned(else_body, arena, name)
                {
                    return true;
                }
            }
            Stmt::While { body, .. }
            | Stmt::For { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. }
            | Stmt::GhostBlock(body) => {
                if proof_param_is_assigned(body, arena, name) {
                    return true;
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                if proof_param_is_assigned(body, arena, name)
                    || proof_param_is_assigned(else_body, arena, name)
                {
                    return true;
                }
            }
            Stmt::Switch { arms, .. }
                if arms
                    .iter()
                    .any(|arm| proof_param_is_assigned(&arm.body, arena, name)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn proof_return_satisfies_pred(
    expr: ExprId,
    guards: &[(ExprId, bool)],
    pred: &str,
    callee_fn: &FnDecl,
    arena: &AstArena,
    dir: &DirModule,
    normalize_zero_add: bool,
) -> bool {
    if let Some(n) = proof_int_lit(unwrap_proof_grouped(expr, arena), arena)
        .or_else(|| proof_folded_const_arith(expr, arena, dir))
    {
        return proof_literal_satisfies_pred(n, pred);
    }
    if let Some(delta) = proof_bounded_increment(expr, guards, callee_fn, arena, dir) {
        return delta > 0
            && (pred == "self != 0"
                || pred == "self > 0"
                || pred == "self >= 1"
                || pred == format!("self >= {delta}"));
    }
    let Some(name) = proof_returned_ident(expr, arena, dir, normalize_zero_add) else {
        return false;
    };
    let FnBody::Block(stmts) = &callee_fn.body else {
        return false;
    };
    if proof_param_is_assigned(stmts, arena, &name) {
        return false;
    }
    if pred == format!("self == {name}") {
        return true;
    }
    if let Some(param) = callee_fn.params.iter().find(|p| p.name == name) {
        if refinement::effective_refinement_predicates(&param.ty, &dir.type_aliases)
            .iter()
            .any(|have| {
                let h = have.replace(' ', "");
                let w = pred.replace(' ', "");
                h == w || h == w.replace("self", &name) || h.replace(&name, "self") == w
            })
        {
            return true;
        }
    }
    if callee_fn.contracts.iter().any(|contract| {
        contract.kind == ContractKind::Requires
            && contract.expr_text.replace(' ', "") == pred.replace(' ', "").replace("self", &name)
    }) {
        return true;
    }
    guards
        .iter()
        .any(|(cond, truth)| proof_guard_implies_pred(*cond, *truth, &name, pred, arena, dir))
}

fn proof_literal_satisfies_pred(n: i128, pred: &str) -> bool {
    if pred == "self != 0" {
        return n != 0;
    }
    if pred == "self > 0" || pred == "self >= 1" {
        return n > 0;
    }
    if let Some(c) = pred.strip_prefix("self <= ").and_then(|s| s.parse().ok()) {
        return n <= c;
    }
    if let Some(c) = pred.strip_prefix("self < ").and_then(|s| s.parse().ok()) {
        return n < c;
    }
    if let Some(c) = pred.strip_prefix("self >= ").and_then(|s| s.parse().ok()) {
        return n >= c;
    }
    if let Some(c) = pred.strip_prefix("self == ").and_then(|s| s.parse().ok()) {
        return n == c;
    }
    false
}

fn proof_folded_const_arith(expr: ExprId, arena: &AstArena, dir: &DirModule) -> Option<i128> {
    let Expr::Binary { op, lhs, rhs } = arena.expr(unwrap_proof_grouped(expr, arena)) else {
        return None;
    };
    let l = proof_const_int(*lhs, arena, dir)?;
    let r = proof_const_int(*rhs, arena, dir)?;
    match op {
        BinaryOp::Add => l.checked_add(r),
        BinaryOp::Sub if l >= r => l.checked_sub(r),
        BinaryOp::Mul => l.checked_mul(r),
        _ => None,
    }
}

fn proof_bounded_increment(
    expr: ExprId,
    guards: &[(ExprId, bool)],
    callee_fn: &FnDecl,
    arena: &AstArena,
    dir: &DirModule,
) -> Option<i128> {
    let Expr::Binary {
        op: BinaryOp::Add,
        lhs,
        rhs,
    } = arena.expr(unwrap_proof_grouped(expr, arena))
    else {
        return None;
    };
    let (name, delta) = if let Some(name) = proof_returned_ident(*lhs, arena, dir, false) {
        (name, proof_const_int(*rhs, arena, dir)?)
    } else {
        let name = proof_returned_ident(*rhs, arena, dir, false)?;
        (name, proof_const_int(*lhs, arena, dir)?)
    };
    if delta <= 0 {
        return None;
    }
    let param = callee_fn.params.iter().find(|p| p.name == name)?;
    let base = refinement::unwrap_alias_type_ref(&param.ty, &dir.type_aliases);
    let (lo, hi) = proof_scalar_int_range(&base.name)?;
    if lo != 0 {
        return None;
    }
    let limit = hi.checked_sub(delta)?;
    let mut bound_preds = refinement::effective_refinement_predicates(&param.ty, &dir.type_aliases);
    for contract in &callee_fn.contracts {
        if contract.kind == ContractKind::Requires {
            bound_preds.push(contract.expr_text.clone());
        }
    }
    let bounded = guards.iter().any(|(cond, truth)| {
        proof_guard_implies_pred(
            *cond,
            *truth,
            &name,
            &format!("self <= {limit}"),
            arena,
            dir,
        ) || proof_guard_implies_pred(
            *cond,
            *truth,
            &name,
            &format!("self < {}", limit + 1),
            arena,
            dir,
        )
    }) || bound_preds
        .iter()
        .any(|p| proof_pred_upper_bound(p, &name).is_some_and(|b| b <= limit));
    bounded.then_some(delta)
}

fn proof_pred_upper_bound(pred: &str, name: &str) -> Option<i128> {
    let compact = pred.replace(' ', "");
    for prefix in [format!("{name}<="), "self<=".to_string()] {
        if let Some(rest) = compact.strip_prefix(&prefix) {
            return rest.parse().ok();
        }
    }
    for prefix in [format!("{name}<"), "self<".to_string()] {
        if let Some(rest) = compact.strip_prefix(&prefix) {
            return rest.parse::<i128>().ok()?.checked_sub(1);
        }
    }
    None
}

fn proof_guard_implies_pred(
    cond: ExprId,
    truth: bool,
    name: &str,
    pred: &str,
    arena: &AstArena,
    dir: &DirModule,
) -> bool {
    let Expr::Binary { op, lhs, rhs } = arena.expr(unwrap_proof_grouped(cond, arena)) else {
        return false;
    };
    let left = proof_returned_ident(*lhs, arena, dir, false);
    let right = proof_returned_ident(*rhs, arena, dir, false);
    let left_c = proof_const_int(*lhs, arena, dir);
    let right_c = proof_const_int(*rhs, arena, dir);
    if truth {
        if left.as_deref() == Some(name) {
            if let Some(other) = right.as_deref() {
                if pred == format!("self < {other}") && *op == BinaryOp::Lt {
                    return true;
                }
                if pred == format!("self <= {other}") && matches!(*op, BinaryOp::Lt | BinaryOp::Le)
                {
                    return true;
                }
            }
        } else if right.as_deref() == Some(name) {
            if let Some(other) = left.as_deref() {
                if pred == format!("self < {other}") && *op == BinaryOp::Gt {
                    return true;
                }
                if pred == format!("self <= {other}") && matches!(*op, BinaryOp::Gt | BinaryOp::Ge)
                {
                    return true;
                }
            }
        }
    }
    let (konst, cmp_op) = if left.as_deref() == Some(name) {
        (right_c, *op)
    } else if right.as_deref() == Some(name) {
        let flipped = match *op {
            BinaryOp::Lt => BinaryOp::Gt,
            BinaryOp::Le => BinaryOp::Ge,
            BinaryOp::Gt => BinaryOp::Lt,
            BinaryOp::Ge => BinaryOp::Le,
            other => other,
        };
        (left_c, flipped)
    } else {
        return false;
    };
    match (pred, truth, cmp_op, konst) {
        ("self != 0", true, BinaryOp::Ne, Some(0))
        | ("self != 0", false, BinaryOp::Eq, Some(0))
        | ("self != 0", true, BinaryOp::Gt, Some(0))
        | ("self > 0" | "self >= 1", true, BinaryOp::Gt, Some(0))
        | ("self > 0" | "self >= 1", true, BinaryOp::Ne, Some(0))
        | ("self > 0" | "self >= 1", false, BinaryOp::Eq, Some(0)) => true,
        (p, true, BinaryOp::Le, Some(c)) if p == format!("self <= {c}") => true,
        (p, true, BinaryOp::Lt, Some(c)) if p == format!("self < {c}") => true,
        (p, false, BinaryOp::Gt, Some(c)) if p == format!("self <= {c}") => true,
        (p, false, BinaryOp::Ge, Some(c)) if p == format!("self < {c}") => true,
        (p, true, BinaryOp::Eq, Some(c)) if p == format!("self == {c}") => true,
        (p, true, BinaryOp::Ge, Some(c)) if p == format!("self >= {c}") => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_front::parser::parse_module;

    #[test]
    fn flattens_columns_and_infers_effects() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Sim.Test;

columns Motion { f32 PosX; f32 VelX; }
[Static, Tmr]
region Bodies[1024] { include Motion; u32 Flags; }

[Vectorize]
void Step<P>(P items, f32 dt) where P : has Motion
{
    parallel foreach (var e in items)
    {
        e.PosX += e.VelX * dt;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("test.dk"));
        assert_eq!(dir.regions[0].columns.len(), 3);
        assert!(dir.regions[0].columns[0].is_tmr);
        let effs = &dir.functions[0].inferred_effects;
        assert!(effs.contains(&ColumnEffect {
            region: "Motion".to_string(),
            column: "PosX".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(effs.contains(&ColumnEffect {
            region: "Motion".to_string(),
            column: "VelX".to_string(),
            access: ColumnAccess::Read,
        }));
    }

    #[test]
    fn propagates_interprocedural_effects_and_schedules_pipeline_waves() {
        let src = r#"
namespace Concurrency.Test;

region Drones[128] { f32 PosX; f32 VelX; f32 TempC; u32 Alert; }

void StepPos(Drones d) { foreach (var e in d) { e.PosX += e.VelX; } }
void StepTemp(Drones d) { foreach (var e in d) { e.TempC *= 0.5f; } }
void CheckAlert(Drones d)
{
    foreach (var e in d)
    {
        if (e.PosX > 10.0f && e.TempC < 50.0f) { e.Alert = 1; }
    }
}

void Wrapper(Drones d) { StepPos(d); }

void GoodParallel(Drones d)
{
    parallel
    {
        Wrapper(d);
        StepTemp(d);
    }
}

pipeline Frame(Drones d)
{
    StepPos(d);
    StepTemp(d);
    CheckAlert(d);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("conc.dk"));

        // Wrapper must transitively inherit Drones.PosX write & Drones.VelX read from StepPos
        let w_idx = dir.fn_index["Wrapper"];
        assert!(dir.functions[w_idx]
            .inferred_effects
            .contains(&ColumnEffect {
                region: "Drones".to_string(),
                column: "PosX".to_string(),
                access: ColumnAccess::Write,
            }));

        // Pipeline DAG: Wave 0 = [StepPos, StepTemp], Wave 1 = [CheckAlert]
        assert_eq!(dir.pipelines.len(), 1);
        assert_eq!(dir.pipelines[0].waves, vec![vec![0, 1], vec![2]]);
    }

    #[test]
    fn rejects_parallel_data_race_with_dk_e501() {
        let src = r#"
namespace Race.Test;

region Drones[64] { f32 PosX; }
void WritePos(Drones d) { foreach (var e in d) { e.PosX += 1.0f; } }
void ReadPos(in Drones d) { foreach (var e in d) { var x = e.PosX; } }

void BadParallel(Drones d)
{
    parallel
    {
        WritePos(d);
        ReadPos(d);
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _ = lower_to_dir(&module, &mut diags);
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 data race error, got: {}",
            diags.to_human("race.dk")
        );
    }

    #[test]
    fn rejects_duplicate_column_shadowing_and_seal_logic_on_io() {
        let src = r#"
[ModulePolicy(ForbidCapabilities = [Capability.Net])]
namespace Security.Test;

columns Base { f32 X; }
region Bad[64] { include Base; f32 X; }

[SealLogic, Capability(Fs)]
void CloakedWriter() { return; }
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _ = lower_to_dir(&module, &mut diags);
        assert!(diags.items().iter().any(|d| d.code == "DK-E214"));
        assert!(diags.items().iter().any(|d| d.code == "DK-E910"));
    }

    #[test]
    fn enforces_canonical_camel_case_locals_and_params() {
        let bad = r#"
namespace Naming.Test;
void Step(u32 BadParam) {
    var supply_before = BadParam;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(bad, &mut diags);
        let _ = lower_to_dir(&module, &mut diags);
        let camel_errs: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E012")
            .collect();
        assert_eq!(camel_errs.len(), 2, "{}", diags.to_human("naming.dk"));
    }

    #[test]
    fn checks_module_constant_pascal_case_without_functions() {
        let diags = check_src("namespace Naming.Constants; const u32 badName = 1;");
        let naming_errors: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E012")
            .collect();
        assert_eq!(naming_errors.len(), 1, "{}", diags.to_human("naming.dk"));
    }

    #[test]
    fn tracks_try_get_at_and_structurally_frozen_regions() {
        let src = r#"
namespace Arena.FrozenTest;

region Nodes[256] {
    u64 Value;
    SliceRange<Nodes> Children;
}

u64 SumRange(in Nodes nodes, SliceRange<Nodes> range) {
    u64 total = 0;
    for (u32 i = 0; i < range.Len; i += 1) {
        if (nodes.TryGetAt(range.Offset + i, out var child)) {
            total += child.Value;
        }
    }
    return total;
}

void MutateLayout(Nodes nodes) {
    var id = nodes.Spawn();
    nodes.Destroy(id);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("frozen.dk"));

        let sum_fn = &dir.functions[dir.fn_index["SumRange"]];
        assert!(sum_fn.is_structurally_frozen("Nodes"));
        assert!(sum_fn.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Value".to_string(),
            access: ColumnAccess::Read,
        }));

        let mut_fn = &dir.functions[dir.fn_index["MutateLayout"]];
        assert!(!mut_fn.is_structurally_frozen("Nodes"));

        let skel = emit_context_skeleton(&module, &dir);
        assert!(skel.contains("frozen_regions(Nodes)"));
    }

    #[test]
    fn lowers_variant_region_and_enforces_exhaustive_switch_dk_e320() {
        let good = r#"
namespace Ast.VariantDir;

[Static]
variant region Exprs[512] {
    u32 Line;
    case Literal {
        u64 Value;
    }
    case Add {
        Id<Exprs> Left;
        Id<Exprs> Right;
    }
}

u64 Eval(in Exprs exprs, Id<Exprs> id) {
    if (!exprs.TryGet(id, out var node)) {
        return 0;
    }
    switch (node.Tag) {
        case ExprsTag.Literal: {
            return node.Value;
        }
        case ExprsTag.Add: {
            return 1;
        }
    }
}
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(good, &mut d1);
        let dir1 = lower_to_dir(&m1, &mut d1);
        assert!(!d1.has_errors(), "{}", d1.to_human("good_var.dk"));
        assert!(dir1.regions[0].is_variant);
        assert_eq!(dir1.regions[0].columns[0].name, "Tag");
        assert_eq!(
            dir1.variant_tag_enums.get("ExprsTag"),
            Some(&vec!["Literal".to_string(), "Add".to_string()])
        );

        let bad = r#"
namespace Ast.NonExhaustive;

variant region Exprs[64] {
    case Literal { u64 Value; }
    case Add { Id<Exprs> Left; }
}

u64 Eval(in Exprs exprs, Id<Exprs> id) {
    if (!exprs.TryGet(id, out var node)) {
        return 0;
    }
    switch (node.Tag) {
        case ExprsTag.Literal: {
            return node.Value;
        }
    }
}
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(bad, &mut d2);
        let _ = lower_to_dir(&m2, &mut d2);
        assert!(
            d2.items().iter().any(|d| d.code == "DK-E320"),
            "expected DK-E320 non-exhaustive switch, got: {}",
            d2.to_human("bad_var.dk")
        );
    }

    #[test]
    fn enforces_capability_fs_gate_dk_e706() {
        let bad = r#"
[ModulePolicy(ForbidCapabilities = [Capability.Net])]
namespace Cap.Test;

bool Load(str path, Arena buf) {
    return FsReadFile(path, buf);
}
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(bad, &mut d1);
        let _ = lower_to_dir(&m1, &mut d1);
        assert!(
            d1.items().iter().any(|d| d.code == "DK-E706"),
            "expected DK-E706 ambient fs error, got: {}",
            d1.to_human("cap.dk")
        );

        let good = r#"
[ModulePolicy(ForbidCapabilities = [Capability.Net])]
namespace Cap.Good;

[Capability(Fs)]
bool Load(str path, Arena buf) {
    return FsReadFile(path, buf);
}
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(good, &mut d2);
        let dir2 = lower_to_dir(&m2, &mut d2);
        assert!(!d2.has_errors(), "{}", d2.to_human("good_cap.dk"));
        assert!(dir2.functions[0].capabilities.contains("Fs"));
    }

    fn check_src(src: &str) -> DiagnosticBag {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let _ = lower_to_dir(&module, &mut diags);
        diags
    }

    #[test]
    fn typechecks_numeric_conversion_result_types_and_numeric_targets() {
        let valid = check_src(
            r#"
namespace Good.NumericConversions;
enum Kind : u8 { Value = 1 }
u16 Clamp(u64 source) { return source.ClampTo<u16>(); }
u16? Try(u64 source) { return source.TryTo<u16>(); }
u64 Proven(u32 source) { return source.ProvenTo<u64>(); }
u32 EnumSource(Kind source) { return source.ClampTo<u32>(); }
u64 TextIdSource(TextId source) { return source.ProvenTo<u64>(); }
"#,
        );
        assert!(
            !valid.has_errors(),
            "{}",
            valid.to_human("good_conversions.dk")
        );

        let invalid = check_src(
            r#"
namespace Bad.NumericConversions;
enum Kind : u8 { Value = 1 }
u8 BadReceiver(bool source) { return source.ClampTo<u8>(); }
Kind BadTarget(u64 source) { return source.ProvenTo<Kind>(); }
u8 BadId(Id<Nodes> source) { return source.TryTo<u8>(); }
region Nodes[8] { u32 Value; }
"#,
        );
        let conversion_errors: Vec<_> = invalid
            .items()
            .iter()
            .filter(|d| d.code == "DK-E303")
            .collect();
        let handle_errors: Vec<_> = invalid
            .items()
            .iter()
            .filter(|d| d.code == "DK-E328")
            .collect();
        assert!(
            conversion_errors.len() >= 2 && !handle_errors.is_empty(),
            "expected invalid receiver/target DK-E303 and Id DK-E328 diagnostics, got: {}",
            invalid.to_human("bad_conversions.dk")
        );
        assert!(conversion_errors
            .iter()
            .any(|d| d.message.contains("not a numeric conversion target")));
        assert!(conversion_errors
            .iter()
            .any(|d| d.message.contains("requires an integer")));
    }

    #[test]
    fn typecheck_rejects_ill_typed_programs() {
        let undef = check_src(
            r#"
namespace Bad.Types;
i32 Main() {
    u64 x = "hello";
    return undeclaredName;
}
"#,
        );
        assert!(undef.has_errors(), "{}", undef.to_human("bad_types.dk"));

        let arity = check_src(
            r#"
namespace Bad.Arity;
void F(i32 a, i32 b) { return; }
i32 Main() { F(1); return 0; }
"#,
        );
        assert!(
            arity.items().iter().any(|d| d.code == "DK-E304"),
            "{}",
            arity.to_human("arity.dk")
        );

        let noret = check_src(
            r#"
namespace Bad.NoRet;
i32 F() { }
i32 Main() { return 0; }
"#,
        );
        assert!(
            noret.items().iter().any(|d| d.code == "DK-E305"),
            "{}",
            noret.to_human("noret.dk")
        );

        let inwrite = check_src(
            r#"
namespace Bad.InWrite;
region R[8] { u32 X; }
void Bad(in R r) {
    foreach (var e in r) { e.X = 1; }
}
"#,
        );
        assert!(
            inwrite.items().iter().any(|d| d.code == "DK-E306"),
            "{}",
            inwrite.to_human("inwrite.dk")
        );

        let dup = check_src(
            r#"
namespace Bad.Dup;
void F() { return; }
void F() { return; }
"#,
        );
        assert!(
            dup.items().iter().any(|d| d.code == "DK-E211"),
            "{}",
            dup.to_human("dup.dk")
        );

        let iface = check_src(
            r#"
namespace Bad.Iface;
interface Resettable { u32 ResetFlags(); }
region Drones[8] { u32 StatusWord; }
implement Resettable for Drones {
    u32 TotallyDifferent() { return 0; }
}
"#,
        );
        assert!(
            iface.items().iter().any(|d| d.code == "DK-E307"),
            "{}",
            iface.to_human("iface.dk")
        );
    }

    #[test]
    fn typecheck_rejects_nested_parallel_and_impl_fs() {
        let nest = check_src(
            r#"
namespace Bad.Nest;
region R[8] { u32 X; u32 Y; }
void W(R r) { foreach (var e in r) { e.X = 1; } }
void RY(R r) { foreach (var e in r) { var y = e.Y; } }
void F(R r) {
    parallel {
        parallel {
            W(r);
            W(r);
        }
        RY(r);
    }
}
"#,
        );
        assert!(
            nest.items().iter().any(|d| d.code == "DK-E501"),
            "{}",
            nest.to_human("nest.dk")
        );

        let fs = check_src(
            r#"
namespace Bad.FsImpl;
interface I { bool Load(str path, Arena buf); }
implement I for i32 {
    bool Load(str path, Arena buf) {
        return FsReadFile(path, buf);
    }
}
"#,
        );
        assert!(
            fs.items().iter().any(|d| d.code == "DK-E706"),
            "{}",
            fs.to_human("fsimpl.dk")
        );
    }

    #[test]
    fn enforces_policy_seal_logic_and_ambient_caps_on_implements_and_pipelines() {
        let impl_forbid = check_src(
            r#"
[ModulePolicy(ForbidCapabilities = [Capability.Fs])]
namespace Bad.ImplForbid;
interface Loader { bool Load(str path, Arena buf); }
implement Loader for i32 {
    [Capability(Fs)]
    bool Load(str path, Arena buf) {
        return FsReadFile(path, buf);
    }
}
"#,
        );
        assert!(
            impl_forbid.items().iter().any(|d| d.code == "DK-E701"),
            "expected DK-E701 on implement method requesting forbidden Fs, got: {}",
            impl_forbid.to_human("impl_forbid.dk")
        );

        let impl_seal_cap = check_src(
            r#"
namespace Bad.ImplSealCap;
interface Loader { bool Load(str path, Arena buf); }
implement Loader for i32 {
    [SealLogic, Capability(Fs)]
    bool Load(str path, Arena buf) {
        return FsReadFile(path, buf);
    }
}
"#,
        );
        assert!(
            impl_seal_cap.items().iter().any(|d| d.code == "DK-E910"),
            "expected DK-E910 on [SealLogic, Capability(Fs)] implement method, got: {}",
            impl_seal_cap.to_human("impl_seal_cap.dk")
        );

        let impl_seal_hot = check_src(
            r#"
namespace Bad.ImplSealHot;
interface Runner { void Step(); }
implement Runner for i32 {
    [SealLogic, Hot]
    void Step() {
        return;
    }
}
"#,
        );
        assert!(
            impl_seal_hot.items().iter().any(|d| d.code == "DK-E911"),
            "expected DK-E911 on [SealLogic, Hot] implement method, got: {}",
            impl_seal_hot.to_human("impl_seal_hot.dk")
        );

        let pipe_ambient = check_src(
            r#"
namespace Bad.PipeFs;
pipeline ReadPipe(str path, Arena buf) {
    FsReadFile(path, buf);
}
"#,
        );
        assert!(
            pipe_ambient.items().iter().any(|d| d.code == "DK-E706"),
            "expected DK-E706 on pipeline calling FsReadFile without capability, got: {}",
            pipe_ambient.to_human("pipe_fs.dk")
        );

        let pipe_forbid = check_src(
            r#"
[ModulePolicy(ForbidCapabilities = [Capability.Fs])]
namespace Bad.PipeForbid;
[Capability(Fs)]
pipeline ReadPipe(str path, Arena buf) {
    FsReadFile(path, buf);
}
"#,
        );
        assert!(
            pipe_forbid.items().iter().any(|d| d.code == "DK-E701"),
            "expected DK-E701 on pipeline with forbidden Fs capability, got: {}",
            pipe_forbid.to_human("pipe_forbid.dk")
        );

        let pipe_seal = check_src(
            r#"
namespace Bad.PipeSeal;
[SealLogic, Capability(Fs)]
pipeline ReadPipe(str path, Arena buf) {
    FsReadFile(path, buf);
}
"#,
        );
        assert!(
            pipe_seal.items().iter().any(|d| d.code == "DK-E910"),
            "expected DK-E910 on [SealLogic, Capability(Fs)] pipeline, got: {}",
            pipe_seal.to_human("pipe_seal.dk")
        );
    }

    #[test]
    fn typecheck_rejects_untyped_none_and_plain_coalesce() {
        let untyped = check_src(
            r#"
namespace Bad.None;
i32 Main() {
    var missing = none;
    return 0;
}
"#,
        );
        assert!(
            untyped.items().iter().any(|d| d.code == "DK-E303"),
            "{}",
            untyped.to_human("none.dk")
        );

        let plain = check_src(
            r#"
namespace Bad.Coalesce;
i32 Main() {
    u64 x = 1 ?? 2;
    return 0;
}
"#,
        );
        assert!(
            plain.items().iter().any(|d| d.code == "DK-E303"),
            "{}",
            plain.to_human("coalesce.dk")
        );

        let ok = check_src(
            r#"
namespace Ok.Optional;
i32? Maybe(bool present) {
    if (present) {
        return 7;
    }
    return none;
}
i32 Main() {
    i32? a = Maybe(true);
    i32? b = none;
    i32 x = a ?? 0;
    if (b is some var n) {
        x = n;
    }
    return x;
}
"#,
        );
        assert!(!ok.has_errors(), "{}", ok.to_human("optional.dk"));
    }

    #[test]
    fn typecheck_accepts_in_tree_examples() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let dekker1 =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../dekker1/dekker.toml");
        let mut pkg_diags = DiagnosticBag::new();
        let pkg = crate::manifest::load_package(&dekker1, &mut pkg_diags)
            .unwrap_or_else(|| panic!("{}:\n{}", dekker1.display(), pkg_diags.to_human("dekker1")));
        let _ = lower_to_dir(&pkg.merged_module, &mut pkg_diags);
        assert!(
            !pkg_diags.has_errors(),
            "dekker1 package:\n{}",
            pkg_diags.to_human("dekker1")
        );
        for name in [
            "ledger.dk",
            "pipeline_sim.dk",
            "ast_arena.dk",
            "compiler_core.dk",
            "telemetry.dk",
            "native_x64.dk",
            "optional.dk",
        ] {
            let path = root.join(name);
            let src = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let diags = check_src(&src);
            assert!(!diags.has_errors(), "{}:\n{}", name, diags.to_human(name));
        }
    }

    #[test]
    fn canonical_ast_sha256_ignores_formatting_and_detects_semantic_changes() {
        let digest_of = |src: &str| -> String {
            let mut diags = DiagnosticBag::new();
            let module = parse_module(src, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors(), "{}", diags.to_human("digest.dk"));
            dir.ast_sha256
        };

        let base = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Digest.Test;

const u32 Limit = 10;

enum Status : u8 {
    Ok = 1,
    Fail = 2,
}

struct Header {
    u32 Seq;
}

u32 AddOne(u32 a)
    requires(a < Limit)
    ensures(result > a)
{
    return a + 1;
}
"#;

        let reformatted = r#"
// Leading comment should not affect canonical AST digest
[ModulePolicy(
    NoDynamicGrowth = true,
    Deterministic = true,
)]
namespace Digest.Test;

/* Block comment */
const u32 Limit = 10;
enum Status : u8 { Ok = 1, Fail = 2 }
struct Header { u32 Seq; }

u32 AddOne(u32 a) requires(a < Limit) ensures(result > a) {
    // Inline comment
    return a + 1;
}
"#;

        let base_hash = digest_of(base);
        let reformatted_hash = digest_of(reformatted);
        assert_eq!(
            base_hash, reformatted_hash,
            "whitespace/comment-only changes must preserve ast_sha256"
        );

        let body_changed = base.replace("return a + 1;", "return a + 2;");
        assert_ne!(
            base_hash,
            digest_of(&body_changed),
            "changing function body expression must alter ast_sha256"
        );

        let contract_changed = base.replace("requires(a < Limit)", "requires(a <= Limit)");
        assert_ne!(
            base_hash,
            digest_of(&contract_changed),
            "changing requires contract must alter ast_sha256"
        );

        let policy_changed = base.replace("Deterministic = true", "Deterministic = false");
        assert_ne!(
            base_hash,
            digest_of(&policy_changed),
            "toggling [ModulePolicy(Deterministic = ...)] must alter ast_sha256"
        );

        let const_changed = base.replace("const u32 Limit = 10;", "const u32 Limit = 20;");
        assert_ne!(
            base_hash,
            digest_of(&const_changed),
            "changing const initializer must alter ast_sha256"
        );

        let enum_changed = base.replace("Fail = 2,", "Fail = 3,");
        assert_ne!(
            base_hash,
            digest_of(&enum_changed),
            "changing enum discriminant must alter ast_sha256"
        );

        let struct_changed = base.replace("u32 Seq;", "u64 Seq;");
        assert_ne!(
            base_hash,
            digest_of(&struct_changed),
            "changing struct field type must alter ast_sha256"
        );
    }

    #[test]
    fn splits_structural_effects_into_spawn_and_destroy_and_tracks_monotonic() {
        let src = r#"
namespace Effects.StructuralSplit;

[Monotonic]
region Events[64] {
    u32 Code;
}

region Items[64] {
    u32 Value;
}

Id<Items> SpawnOnly(Items items) {
    return items.SpawnDefault();
}

void DestroyOnly(Items items, Id<Items> id) {
    items.Destroy(id);
}

void SpawnAndDestroy(Items items) {
    var id = items.SpawnDefault();
    items.Destroy(id);
}

u32 ReadOnly(in Items items) {
    u32 total = 0;
    foreach (var e in items) {
        total += e.Value;
    }
    return total;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("split.dk"));

        assert!(dir.regions[dir.region_index["Events"]].is_monotonic);
        assert!(!dir.regions[dir.region_index["Items"]].is_monotonic);

        let spawn_fn = &dir.functions[dir.fn_index["SpawnOnly"]];
        assert!(!spawn_fn.is_structurally_frozen("Items"));
        assert!(spawn_fn.is_destroy_free("Items"));
        assert!(spawn_fn.inferred_effects.contains(&ColumnEffect {
            region: "Items".to_string(),
            column: "*".to_string(),
            access: ColumnAccess::Spawn,
        }));

        let destroy_fn = &dir.functions[dir.fn_index["DestroyOnly"]];
        assert!(!destroy_fn.is_structurally_frozen("Items"));
        assert!(!destroy_fn.is_destroy_free("Items"));
        assert!(destroy_fn.inferred_effects.contains(&ColumnEffect {
            region: "Items".to_string(),
            column: "*".to_string(),
            access: ColumnAccess::Destroy,
        }));

        let read_fn = &dir.functions[dir.fn_index["ReadOnly"]];
        assert!(read_fn.is_structurally_frozen("Items"));
        assert!(read_fn.is_destroy_free("Items"));

        let skel = emit_context_skeleton(&module, &dir);
        assert!(skel.contains("[Monotonic]\nregion Events[64]"));
        assert!(skel.contains("mutates_layout(Items)"));
        assert!(!skel.contains("mutates_layout(Items, Items)"));
    }

    #[test]
    fn tracks_proven_id_index_with_and_optional_field_effects_and_races() {
        let ok_src = r#"
namespace Effects.ProvenAndWith;

region Nodes[64] {
    u32 Val;
    u32 Out;
}

void CopyIndexed(Nodes nodes, ProvenId<Nodes> id) {
    nodes[id].Out = nodes[id].Val;
}

void BumpIndexed(Nodes nodes, ProvenId<Nodes> id) {
    nodes[id].Out += 1;
}

void CopyWith(Nodes nodes, Id<Nodes> id) {
    with (var e = nodes.Get(id)) {
        e.Out = e.Val;
    }
}

u32 ReadOptField(in Nodes nodes, Id<Nodes> id) {
    return nodes.Get(id)?.Val ?? 0;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(ok_src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("proven.dk"));

        let copy_idx = &dir.functions[dir.fn_index["CopyIndexed"]];
        assert!(copy_idx.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(copy_idx.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Out".to_string(),
            access: ColumnAccess::Write,
        }));

        let bump_idx = &dir.functions[dir.fn_index["BumpIndexed"]];
        assert!(bump_idx.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Out".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(bump_idx.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Out".to_string(),
            access: ColumnAccess::Write,
        }));

        let copy_with = &dir.functions[dir.fn_index["CopyWith"]];
        assert!(copy_with.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(copy_with.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Out".to_string(),
            access: ColumnAccess::Write,
        }));

        let read_opt = &dir.functions[dir.fn_index["ReadOptField"]];
        assert!(read_opt.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Val".to_string(),
            access: ColumnAccess::Read,
        }));

        let race_src = r#"
namespace Effects.ProvenRace;

region Nodes[64] {
    u32 Out;
}

void WriteIndexed(Nodes nodes, ProvenId<Nodes> id) {
    nodes[id].Out = 1;
}

u32 ReadOpt(in Nodes nodes, Id<Nodes> id) {
    return nodes.Get(id)?.Out ?? 0;
}

void BadParallel(Nodes nodes, ProvenId<Nodes> pid, Id<Nodes> id) {
    parallel {
        WriteIndexed(nodes, pid);
        ReadOpt(nodes, id);
    }
}
"#;
        let race_diags = check_src(race_src);
        assert!(
            race_diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 race between r[id].Out write and r.Get(id)?.Out read, got:\n{}",
            race_diags.to_human("proven_race.dk")
        );
    }

    #[test]
    fn opaque_closure_call_fails_closed_for_destroy_free_on_non_monotonic_regions() {
        let src = r#"
namespace Effects.OpaqueClosure;

region Nodes[64] {
    u32 Value;
}

[Monotonic]
region Events[64] {
    u32 Code;
}

void RunWithCallback(Nodes nodes, Events events, fn(u32) -> void cb) {
    cb(1);
    Print(nodes.LiveCount + events.LiveCount);
}

void RunBuiltinOnly(in Nodes nodes) {
    Print(nodes.LiveCount);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("closure_eff.dk"));

        let cb_fn = &dir.functions[dir.fn_index["RunWithCallback"]];
        assert!(
            !cb_fn.is_destroy_free("Nodes"),
            "opaque closure call must conservatively mark non-[Monotonic] region `Nodes` as potentially destroyed"
        );
        assert!(
            cb_fn.is_destroy_free("Events"),
            "[Monotonic] region `Events` remains destroy-free across opaque closure calls"
        );

        let builtin_fn = &dir.functions[dir.fn_index["RunBuiltinOnly"]];
        assert!(
            builtin_fn.is_destroy_free("Nodes"),
            "known builtin `Print` must not taint `is_destroy_free`"
        );
    }

    #[test]
    fn infers_monotonic_automatically_when_destroy_free_and_respects_impl_destroy() {
        let src = r#"
namespace Effects.AutoMonotonic;

interface Killer {
    void Kill(Id<ImplDestroyed> id);
}

region PureAppend[64] {
    u32 Val;
}

region FnDestroyed[64] {
    u32 Val;
}

region ImplDestroyed[64] {
    u32 Val;
}

[Frame]
region FrameScratch[64] {
    u32 Val;
}

[Monotonic]
region ExplicitMono[64] {
    u32 Val;
}

implement Killer for ImplDestroyed {
    void Kill(Id<ImplDestroyed> id) {
        self.Destroy(id);
    }
}

void UseAll(PureAppend pa, FnDestroyed fd, FrameScratch fs, ExplicitMono em) {
    var p = pa.SpawnDefault();
    pa[p].Val = 1;
    var f = fd.SpawnDefault();
    fd.Destroy(f);
    fs.FlipFrame();
    var e = em.SpawnDefault();
    em[e].Val = 2;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("auto_mono.dk"));

        let pa = &dir.regions[dir.region_index["PureAppend"]];
        assert!(pa.is_monotonic);
        assert!(pa.is_inferred_monotonic);
        assert!(!pa.is_explicit_monotonic);

        let fd = &dir.regions[dir.region_index["FnDestroyed"]];
        assert!(!fd.is_monotonic);
        assert!(!fd.is_inferred_monotonic);

        let imp_d = &dir.regions[dir.region_index["ImplDestroyed"]];
        assert!(!imp_d.is_monotonic);
        assert!(!imp_d.is_inferred_monotonic);

        let fs = &dir.regions[dir.region_index["FrameScratch"]];
        assert!(fs.is_frame);
        assert!(!fs.is_monotonic);
        assert!(!fs.is_inferred_monotonic);

        let em = &dir.regions[dir.region_index["ExplicitMono"]];
        assert!(em.is_monotonic);
        assert!(em.is_explicit_monotonic);
        assert!(!em.is_inferred_monotonic);

        let skel = emit_context_skeleton(&module, &dir);
        assert!(skel.contains("// inferred [Monotonic]"));
        assert!(skel.contains("[Frame]\nregion FrameScratch[64]"));
        assert!(skel.contains("[Monotonic]\nregion ExplicitMono[64]"));
    }

    #[test]
    fn records_flip_frame_as_destroy_effect_and_rejects_parallel_conflict_dk_e501() {
        let src = r#"
namespace Effects.FrameRace;

[Frame]
region Scratch[64] {
    u32 Val;
}

void Flip(Scratch s) {
    s.FlipFrame();
}

u32 Read(in Scratch s) {
    u32 acc = 0;
    foreach (var e in s) {
        acc += e.Val;
    }
    return acc;
}

void BadParallel(Scratch s) {
    parallel {
        Flip(s);
        Read(s);
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 conflict between FlipFrame() and Read(), got:\n{}",
            diags.to_human("frame_race.dk")
        );
        let flip_fn = &dir.functions[dir.fn_index["Flip"]];
        assert!(!flip_fn.is_destroy_free("Scratch"));
        assert!(flip_fn.inferred_effects.contains(&ColumnEffect {
            region: "Scratch".to_string(),
            column: "*".to_string(),
            access: ColumnAccess::Destroy,
        }));
    }

    #[test]
    fn parses_resizable_bounds_and_app_env_defaults() {
        let src = r#"
[ModulePolicy(Environment = Std.Env.App)]
namespace Policy.AppResizable;

region ImplicitGrow[32] {
    u32 Val;
}

[Static]
region FixedStatic[32] {
    u32 Val;
}

[Resizable(4096)]
region ExplicitPos[32] {
    u32 Val;
}

[Resizable(Max = 8192)]
region ExplicitNamed[32] {
    u32 Val;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("app_res.dk"));

        let imp_grow = &dir.regions[dir.region_index["ImplicitGrow"]];
        assert!(imp_grow.is_resizable);
        assert_eq!(imp_grow.resizable_max_capacity, None);

        let fixed = &dir.regions[dir.region_index["FixedStatic"]];
        assert!(fixed.is_static);
        assert!(!fixed.is_resizable);

        let exp_pos = &dir.regions[dir.region_index["ExplicitPos"]];
        assert!(exp_pos.is_resizable);
        assert_eq!(exp_pos.resizable_max_capacity, Some(4096));

        let exp_named = &dir.regions[dir.region_index["ExplicitNamed"]];
        assert!(exp_named.is_resizable);
        assert_eq!(exp_named.resizable_max_capacity, Some(8192));
    }

    #[test]
    fn classifies_m13_stack_promotions_and_excludes_large_or_resizable_or_escaping() {
        let src = r#"
namespace Opt.M13StackPromo;

region SmallMono[16] {
    u32 Val;
}

region SmallDestroy[16] {
    u32 Val;
}

region TooBig[128] {
    u32 Val;
}

[Resizable(256)]
region Growable[16] {
    u32 Val;
}

void TouchRegion(in SmallMono r) {
    Print(r.LiveCount);
}

u32 Run() {
    using var arr = SmallMono.Init();
    var id = arr.SpawnDefault();
    arr[id].Val = 7;

    using var passed = SmallMono.Init();
    TouchRegion(passed);

    using var withDestroy = SmallDestroy.Init();
    var d = withDestroy.SpawnDefault();
    withDestroy.Destroy(d);

    using var big = TooBig.Init();
    using var dynReg = Growable.Init();
    return arr[id].Val + big.LiveCount + dynReg.LiveCount;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("m13.dk"));

        let run_fn = &module.functions[dir.fn_index["Run"]];
        let FnBody::Block(stmts) = &run_fn.body else {
            panic!("expected block body");
        };
        let find_decl = |var_name: &str| -> StmtId {
            stmts
                .iter()
                .copied()
                .find(|&sid| {
                    matches!(
                        module.arena.stmt(sid),
                        Stmt::VarDecl { name, .. } if module.arena.text.resolve(*name) == var_name
                    )
                })
                .unwrap_or_else(|| panic!("missing decl `{var_name}`"))
        };

        assert_eq!(
            dir.stack_promoted_locals.get(&find_decl("arr")),
            Some(&StackPromotionKind::StackArrays)
        );
        assert_eq!(
            dir.stack_promoted_locals.get(&find_decl("passed")),
            Some(&StackPromotionKind::StackDkRegion)
        );
        assert_eq!(
            dir.stack_promoted_locals.get(&find_decl("withDestroy")),
            Some(&StackPromotionKind::StackDkRegion)
        );
        assert_eq!(dir.stack_promoted_locals.get(&find_decl("big")), None);
        assert_eq!(dir.stack_promoted_locals.get(&find_decl("dynReg")), None);
    }

    #[test]
    fn m13_enforces_realistic_caps_escape_rules_and_strict_try_get_get() {
        // 1. MaxStackBytes = 2048 must prevent promoting a 4,736 B StackDkRegion,
        //    while still promoting a 192 B StackArrays region.
        let cap_src = r#"
[ModulePolicy(MaxStackBytes = 2048)]
namespace Opt.M13PolicyCap;

region SmallMono[16] { u64 Val; }
region SmallDyn[16] { u64 Val; }

void Run() {
    using var arr = SmallMono.Init();
    var a = arr.SpawnDefault();
    arr[a].Val = 1;

    using var dynReg = SmallDyn.Init();
    var d = dynReg.SpawnDefault();
    dynReg.Destroy(d);
}
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(cap_src, &mut d1);
        let dir1 = lower_to_dir(&m1, &mut d1);
        assert!(!d1.has_errors(), "{}", d1.to_human("m13_cap.dk"));
        let FnBody::Block(stmts1) = &m1.functions[dir1.fn_index["Run"]].body else {
            panic!("expected block body");
        };
        let decl1 = |n: &str| {
            stmts1
                .iter()
                .copied()
                .find(|&sid| {
                    matches!(
                        m1.arena.stmt(sid),
                        Stmt::VarDecl { name, .. } if m1.arena.text.resolve(*name) == n
                    )
                })
                .unwrap()
        };
        assert_eq!(
            dir1.stack_promoted_locals.get(&decl1("arr")),
            Some(&StackPromotionKind::StackArrays)
        );
        assert_eq!(dir1.stack_promoted_locals.get(&decl1("dynReg")), None);
        assert_eq!(
            stack_promoted_region_bytes(
                &m1,
                &dir1,
                &dir1.regions[dir1.region_index["SmallMono"]],
                StackPromotionKind::StackArrays,
            ),
            192
        );
        assert_eq!(
            stack_promoted_region_bytes(
                &m1,
                &dir1,
                &dir1.regions[dir1.region_index["SmallDyn"]],
                StackPromotionKind::StackDkRegion,
            ),
            4736
        );

        // 2. Escape rules (todo/ffi/ref) and strict TryGet/Get demotion from StackArrays -> StackDkRegion.
        let rules_src = r#"
namespace Opt.M13Rules;

region Small[16] { u32 Val; }

void RefTake(ref Small r) { Print(r.LiveCount); }
[Capability(Ffi)]
void FfiTake(Small r) { Print(r.LiveCount); }
void TodoTake(Small r) todo;

u32 Check(bool flag) {
    using var okArr = Small.Init();
    var id1 = okArr.SpawnDefault();
    if (okArr.TryGet(id1, out var c1)) {
        c1.Val = 5;
    }
    u32 optRead = okArr.Get(id1)?.Val ?? 0;
    with (var w1 = okArr.Get(id1)) {
        w1.Val = optRead + 1;
    }

    using var compoundTry = Small.Init();
    var id2 = compoundTry.SpawnDefault();
    if (flag && compoundTry.TryGet(id2, out var c2)) {
        Print(compoundTry.LiveCount);
    }

    using var rawGet = Small.Init();
    var id3 = rawGet.SpawnDefault();
    var maybeCursor = rawGet.Get(id3);
    if (maybeCursor is some var cur) {
        cur.Val = 3;
    }

    using var refEsc = Small.Init();
    RefTake(refEsc);

    using var ffiEsc = Small.Init();
    FfiTake(ffiEsc);

    using var todoEsc = Small.Init();
    TodoTake(todoEsc);

    return optRead;
}
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(rules_src, &mut d2);
        let dir2 = lower_to_dir(&m2, &mut d2);
        assert!(!d2.has_errors(), "{}", d2.to_human("m13_rules.dk"));
        let FnBody::Block(stmts2) = &m2.functions[dir2.fn_index["Check"]].body else {
            panic!("expected block body");
        };
        let decl2 = |n: &str| {
            stmts2
                .iter()
                .copied()
                .find(|&sid| {
                    matches!(
                        m2.arena.stmt(sid),
                        Stmt::VarDecl { name, .. } if m2.arena.text.resolve(*name) == n
                    )
                })
                .unwrap()
        };
        assert_eq!(
            dir2.stack_promoted_locals.get(&decl2("okArr")),
            Some(&StackPromotionKind::StackArrays)
        );
        assert_eq!(
            dir2.stack_promoted_locals.get(&decl2("compoundTry")),
            Some(&StackPromotionKind::StackDkRegion)
        );
        assert_eq!(
            dir2.stack_promoted_locals.get(&decl2("rawGet")),
            Some(&StackPromotionKind::StackDkRegion)
        );
        assert_eq!(dir2.stack_promoted_locals.get(&decl2("refEsc")), None);
        assert_eq!(dir2.stack_promoted_locals.get(&decl2("ffiEsc")), None);
        assert_eq!(dir2.stack_promoted_locals.get(&decl2("todoEsc")), None);
    }

    #[test]
    fn lambda_destroy_prevents_auto_monotonic_and_impl_method_propagates_destroy() {
        let src = r#"
namespace Effects.LambdaAndImplProp;

region LamLocal[32] { u32 Val; }
[Frame]
region Scratch[32] { u32 Val; }

interface Resettable {
    void Reset();
}

implement Resettable for Scratch {
    void Reset() {
        self.FlipFrame();
    }
}

void RunCb(fn() -> void cb) {
    cb();
}

void DestroyInLambda() {
    RunCb(() => {
        using var r = (LamLocal.Init());
        var id = r.SpawnDefault();
        r.Destroy(id);
    });
}

void CallReset(Scratch s) {
    s.Reset();
}

u32 ReadScratch(in Scratch s) {
    u32 acc = 0;
    foreach (var e in s) {
        acc += e.Val;
    }
    return acc;
}

void ParallelRaceViaImpl(Scratch s) {
    parallel {
        CallReset(s);
        ReadScratch(s);
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 data race via implement method calling FlipFrame(), got:\n{}",
            diags.to_human("lam_impl.dk")
        );

        let lam_reg = &dir.regions[dir.region_index["LamLocal"]];
        assert!(
            !lam_reg.is_monotonic && !lam_reg.is_inferred_monotonic,
            "Destroy on grouped local Init() inside lambda block must prevent auto-[Monotonic]"
        );

        let call_reset = &dir.functions[dir.fn_index["CallReset"]];
        assert!(
            !call_reset.is_destroy_free("Scratch"),
            "CallReset must inherit Destroy effect from Scratch.Reset()"
        );
        assert!(dir
            .impl_method_effects
            .get("Scratch.Reset")
            .is_some_and(|effs| effs.contains(&ColumnEffect {
                region: "Scratch".to_string(),
                column: "*".to_string(),
                access: ColumnAccess::Destroy,
            })));
    }

    #[test]
    fn compact_effects_disable_auto_monotonic_conflict_in_parallel_and_demote_m13() {
        let src = r#"
namespace Effects.CompactSuite;

region Nodes[16] {
    u32 Val;
}

region Edges[16] {
    Id<Nodes> From;
    Id<Nodes>? To;
    u32 Weight;
}

void DoCompact(Nodes n, Edges e) {
    n.Compact(ref e);
}

u32 ReadNodes(in Nodes n) {
    u32 acc = 0;
    foreach (var c in n) {
        acc += c.Val;
    }
    return acc;
}

u32 ReadEdgeFrom(in Edges e) {
    u32 acc = 0;
    foreach (var c in e) {
        if (c.To is some var _) {
            acc += 1;
        }
        var fromId = c.From;
        if (fromId == fromId) {
            acc += 1;
        }
    }
    return acc;
}

u32 ReadEdgeWeight(in Edges e) {
    u32 acc = 0;
    foreach (var c in e) {
        acc += c.Weight;
    }
    return acc;
}

void LocalCompactStackPromo() {
    using var localNodes = Nodes.Init();
    using var localEdges = Edges.Init();
    var nid = localNodes.SpawnDefault();
    var eid = localEdges.SpawnDefault();
    localEdges[eid].From = nid;
    localNodes.Compact(ref localEdges);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("compact_ok.dk"));

        // 1. Direct Compact effects: Destroy on receiver `Nodes.*` + Write on dep FK columns only.
        let compact_fn = &dir.functions[dir.fn_index["DoCompact"]];
        assert!(compact_fn.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "*".to_string(),
            access: ColumnAccess::Destroy,
        }));
        assert!(compact_fn.inferred_effects.contains(&ColumnEffect {
            region: "Edges".to_string(),
            column: "From".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(compact_fn.inferred_effects.contains(&ColumnEffect {
            region: "Edges".to_string(),
            column: "To".to_string(),
            access: ColumnAccess::Write,
        }));
        assert!(!compact_fn.inferred_effects.contains(&ColumnEffect {
            region: "Edges".to_string(),
            column: "Weight".to_string(),
            access: ColumnAccess::Write,
        }));

        // 2. Auto-[Monotonic] disabled on compacted receiver `Nodes`, preserved on destroy-free `Edges`.
        let nodes_reg = &dir.regions[dir.region_index["Nodes"]];
        let edges_reg = &dir.regions[dir.region_index["Edges"]];
        assert!(
            !nodes_reg.is_monotonic && !nodes_reg.is_inferred_monotonic,
            "Compact() must disable auto-[Monotonic] on receiver region"
        );
        assert!(
            edges_reg.is_monotonic && edges_reg.is_inferred_monotonic,
            "dependent region passed by ref to Compact() stays auto-[Monotonic]"
        );

        // 3. M13 stack promotion: both receiver and dependent `ref localEdges` demote to
        //    `StackDkRegion` (NEVER `StackArrays` and NOT escaped/`None`).
        let FnBody::Block(stmts) = &module.functions[dir.fn_index["LocalCompactStackPromo"]].body
        else {
            panic!("expected block body");
        };
        let decl = |n: &str| {
            stmts
                .iter()
                .copied()
                .find(|&sid| {
                    matches!(
                        module.arena.stmt(sid),
                        Stmt::VarDecl { name, .. } if module.arena.text.resolve(*name) == n
                    )
                })
                .unwrap()
        };
        assert_eq!(
            dir.stack_promoted_locals.get(&decl("localNodes")),
            Some(&StackPromotionKind::StackDkRegion)
        );
        assert_eq!(
            dir.stack_promoted_locals.get(&decl("localEdges")),
            Some(&StackPromotionKind::StackDkRegion)
        );

        // 4. `parallel` DK-E501 conflict on receiver `Nodes` and on dependent FK column `Edges.From`.
        let recv_race_src = r#"
namespace Effects.CompactRecvRace;
region Nodes[16] { u32 Val; }
region Edges[16] { Id<Nodes> From; }
void DoCompact(Nodes n, Edges e) { n.Compact(ref e); }
u32 ReadNodes(in Nodes n) {
    u32 acc = 0;
    foreach (var c in n) { acc += c.Val; }
    return acc;
}
void Race(Nodes n, Edges e) {
    parallel {
        DoCompact(n, e);
        ReadNodes(n);
    }
}
"#;
        let mut r_diags = DiagnosticBag::new();
        let r_mod = parse_module(recv_race_src, &mut r_diags);
        let _ = lower_to_dir(&r_mod, &mut r_diags);
        assert!(
            r_diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 receiver conflict with Compact(), got:\n{}",
            r_diags.to_human("recv_race.dk")
        );

        let fk_race_src = r#"
namespace Effects.CompactFkRace;
region Nodes[16] { u32 Val; }
region Edges[16] { Id<Nodes> From; }
void DoCompact(Nodes n, Edges e) { n.Compact(ref e); }
u32 ReadFk(in Edges e) {
    u32 acc = 0;
    foreach (var c in e) {
        var f = c.From;
        if (f == f) { acc += 1; }
    }
    return acc;
}
void Race(Nodes n, Edges e) {
    parallel {
        DoCompact(n, e);
        ReadFk(e);
    }
}
"#;
        let mut fk_diags = DiagnosticBag::new();
        let fk_mod = parse_module(fk_race_src, &mut fk_diags);
        let _ = lower_to_dir(&fk_mod, &mut fk_diags);
        assert!(
            fk_diags.items().iter().any(|d| d.code == "DK-E501"),
            "expected DK-E501 FK column conflict with Compact(ref dep), got:\n{}",
            fk_diags.to_human("fk_race.dk")
        );
    }

    #[test]
    fn column_span_records_read_write_effects_and_flags_parallel_race() {
        let race_src = r#"
namespace Effects.ColumnSpanRace;
[Monotonic]
region Data[32] {
    u32 Val;
    u32 Other;
}
void MutateViaSpan(Data d) {
    var sp = d.ColumnSpan(Val);
    if (sp.Len > 0) {
        sp[0] = sp[0] +% 1;
    }
}
u32 ReadViaSpan(in Data d) {
    var sp = d.ColumnSpan(Val);
    return sp.Len;
}
void Race(Data d) {
    parallel {
        MutateViaSpan(d);
        ReadViaSpan(d);
    }
}
void OkParallelReads(in Data d) {
    parallel {
        ReadViaSpan(d);
        ReadViaSpan(d);
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(race_src, &mut diags);
        let _ = lower_to_dir(&module, &mut diags);
        let e501: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E501")
            .collect();
        assert_eq!(
            e501.len(),
            1,
            "expected exactly 1 DK-E501 (Race fails, OkParallelReads passes), got:\n{}",
            diags.to_human("col_span_race.dk")
        );
    }

    #[test]
    fn p26_snapshot_write_mask_sum_race_and_multi_parent_cascade_soundness() {
        let src = r#"
namespace Effects.P26Verifier;

[Snapshot]
region Ledger[32] {
    u64 Balance;
    u64 Memo;
}

region Parents[16] {
    u32 Tag;
}

region Children[32] {
    [CascadeFrom(Parents)]
    Id<Parents> ParentId;
    u32 Val;
}

void SnapSequentialCursor(Ledger l, Id<Ledger> id) {
    snapshot (l) {
        if (!l.TryGet(id, out var e)) {
            return;
        }
        e.Balance = 999;
    }
}

void SnapOuterCursor(Ledger l, Id<Ledger> id) {
    with (var e = l.Get(id)) {
        snapshot (l) {
            e.Memo = 77;
        }
    }
}

void SnapSpawnDefault(Ledger l) {
    snapshot (l) {
        var x = l.SpawnDefault();
        if (x == x) {}
    }
}

void DestroyOne(Parents p, Id<Parents> id) {
    p.Destroy(id);
}

pipeline MultiParentPipe(Parents p1, Parents p2, Children c, Id<Parents> id) {
    DestroyOne(p1, id);
}

void WriteVal(Children c) {
    foreach (var e in c) {
        e.Val = 1;
    }
}

void SumRace(Children c) {
    parallel {
        var s = c.Sum(Val);
        WriteVal(c);
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);

        // Finding 9: `c.Sum(Val)` vs `WriteVal(c)` must emit DK-E501
        let e501: Vec<_> = diags
            .items()
            .iter()
            .filter(|d| d.code == "DK-E501")
            .collect();
        assert_eq!(
            e501.len(),
            1,
            "expected DK-E501 on Sum(Val) vs WriteVal, got:\n{}",
            diags.to_human("p26_verif.dk")
        );

        // Finding 1: All 3 snapshots must have exact non-zero WriteMasks:
        // SnapSequentialCursor -> bit 0 (Balance = 0b01)
        // SnapOuterCursor -> bit 1 (Memo = 0b10)
        // SnapSpawnDefault -> bits 0|1 (all = 0b11)
        let masks: Vec<u64> = dir.snapshot_write_masks.values().copied().collect();
        assert_eq!(masks.len(), 3, "expected 3 snapshot masks, got {:?}", masks);
        assert!(
            masks.contains(&0b01),
            "sequential cursor Balance mask missing: {:?}",
            masks
        );
        assert!(
            masks.contains(&0b10),
            "outer with cursor Memo mask missing: {:?}",
            masks
        );
        assert!(
            masks.contains(&0b11),
            "SpawnDefault all-cols mask missing: {:?}",
            masks
        );

        // Finding 6: MultiParentPipe has 2 Parents params -> must NOT auto-cascade
        let pipe = &dir.pipelines[dir.pipeline_index["MultiParentPipe"]];
        assert!(
            pipe.post_wave_cascades.is_empty(),
            "ambiguous multi-parent pipeline must not auto-schedule cascades: {:?}",
            pipe.post_wave_cascades
        );
    }

    #[test]
    fn p29_wave0_contracts_mono_channel_multiquery_effects_and_docs() {
        let src = r#"
namespace Demo.P29Wave0;

const u32 ChanCap = 16;

/// Monotonic max join semilattice.
pub lattice u64 MaxJoin(u64 a, u64 b) {
    if (a >= b) {
        return a;
    }
    return b;
}

pub interface Scorer {
    void Apply(Nodes n) reads(n.Key) writes(n.Score);
}

[Replicated]
pub region Nodes[64] {
    lattice(Max) u32 Key;
    lattice(MaxJoin) u64 Score;
    [Diff] lattice(LWW, clock = Ts, replica = NodeId) f32 Weight;
    u64 Ts;
    u32 NodeId;
}

pub region Orders[64] {
    u32 NodeKey;
    u64 Amount;
}

[Diff]
pub f32 EvalWeight(f32 x) {
    return x * x + 1.0f;
}

pub u64 QueryAndReduce(in Nodes n, in Orders o, Channel<OwnedId<Nodes>, ChanCap> ch) {
    u64 total = 0;
    parallel foreach (var e in n) reduce(total : +) {
        total += e.Score;
    }
    u32 cnt = query(n) |> count();
    u64 joined = query(n)
        |> join(o, (a, b) => a.Key == b.NodeKey)
        |> sum((a, b) => b.Amount)
        ?? 0;
    return total + joined + cnt.ProvenTo<u64>();
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics:\n{}",
            diags.to_human("p29_wave0.dk")
        );

        // 1. Monomorphizer resolved `ChanCap` -> `16` inside `Channel<OwnedId<Nodes>, 16>`
        let mono = dir
            .mono_module
            .as_ref()
            .expect("symbolic Channel cap must run mono");
        let qr_ast = mono
            .functions
            .iter()
            .find(|f| f.name == "QueryAndReduce")
            .unwrap();
        assert_eq!(qr_ast.params[2].ty.split_channel(), Some(("Nodes", "16")));
        assert_eq!(mono.lattices.len(), 1);
        assert_eq!(mono.lattices[0].name, "MaxJoin");

        // 2. DIR metadata populated for `[Replicated]`, `lattice(...)`, `[Diff]` column & `[Diff]` fn
        let nodes_reg = &dir.regions[dir.region_index["Nodes"]];
        assert!(nodes_reg.is_replicated);
        let score_col = nodes_reg
            .columns
            .iter()
            .find(|c| c.name == "Score")
            .unwrap();
        assert_eq!(
            score_col.lattice_spec.as_ref().map(|s| s.kind.as_str()),
            Some("MaxJoin")
        );
        let weight_col = nodes_reg
            .columns
            .iter()
            .find(|c| c.name == "Weight")
            .unwrap();
        assert!(weight_col.is_diff);
        let eval_fn = &dir.functions[dir.fn_index["EvalWeight"]];
        assert!(eval_fn.is_diff_fn);

        // 3. Multi-region `query |> join(o, (a, b) => ...)` records Read effects on both Nodes & Orders
        let qr_fn = &dir.functions[dir.fn_index["QueryAndReduce"]];
        assert!(qr_fn.inferred_effects.contains(&ColumnEffect {
            region: "Nodes".to_string(),
            column: "Key".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(qr_fn.inferred_effects.contains(&ColumnEffect {
            region: "Orders".to_string(),
            column: "NodeKey".to_string(),
            access: ColumnAccess::Read,
        }));
        assert!(qr_fn.inferred_effects.contains(&ColumnEffect {
            region: "Orders".to_string(),
            column: "Amount".to_string(),
            access: ColumnAccess::Read,
        }));

        // 4. Docs & context skeleton render interface effects, lattice columns, and top-level lattices
        let bundle = doc::generate_docs(
            "P29Wave0",
            &[doc::DocSourceModule {
                file_path: "p29_wave0.dk".to_string(),
                source: src,
                module: &module,
                dir: &dir,
            }],
        );
        assert!(bundle.markdown.contains("reads(n.Key) writes(n.Score)"));
        assert!(bundle.markdown.contains("lattice(MaxJoin)"));
        assert!(bundle
            .markdown
            .contains("lattice u64 MaxJoin(u64 a, u64 b)"));
        let skel = emit_context_skeleton(&module, &dir);
        assert!(skel.contains("reads(n.Key) writes(n.Score)"));
        assert!(skel.contains("lattice(MaxJoin) u64 Score;"));
        assert!(skel.contains("lattice u64 MaxJoin(u64 a, u64 b)"));
    }

    #[test]
    fn max_solver_ms_module_policy_parses_and_rejects_malformed_dk_e709() {
        let src = r#"
[ModulePolicy(Deterministic = true, MaxSolverMs = 2_500)]
namespace Policy.SolverMs;

u64 Id(u64 x) {
    return x;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("solver_ms.dk"));
        assert_eq!(dir.policy.max_solver_ms, Some(2500));

        let bad_src = r#"
[ModulePolicy(MaxSolverMs = "invalid")]
namespace Policy.BadSolverMs;

u64 Id(u64 x) {
    return x;
}
"#;
        let mut bad_diags = DiagnosticBag::new();
        let bad_mod = parse_module(bad_src, &mut bad_diags);
        let _ = lower_to_dir(&bad_mod, &mut bad_diags);
        assert!(
            bad_diags
                .items()
                .iter()
                .any(|d| d.code == "DK-E709" && d.message.contains("MaxSolverMs")),
            "expected DK-E709 for malformed ModulePolicy MaxSolverMs, got:\n{}",
            bad_diags.to_human("bad_solver_ms.dk")
        );
    }

    #[test]
    fn canonical_proof_interface_sha256_preserves_compositional_cache_and_invalidates_dependencies()
    {
        fn digest_dk(src: &str) -> String {
            let mut diags = DiagnosticBag::new();
            let module = parse_module(src, &mut diags);
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors(), "{}", diags.to_human("proof_iface.dk"));
            canonical_proof_interface_sha256(&module, &dir)
        }

        fn digest_bck(src: &str) -> String {
            let mut diags = DiagnosticBag::new();
            let module = dekker_front::parse_module_for_path(
                std::path::Path::new("iface.bck"),
                src,
                &mut diags,
            );
            let dir = lower_to_dir(&module, &mut diags);
            assert!(!diags.has_errors(), "{}", diags.to_human("iface.bck"));
            canonical_proof_interface_sha256(&module, &dir)
        }

        // 1. Compositional stability (C5): editing the body of a contracted (`ensures`) callee
        //    MUST NOT change `canonical_proof_interface_sha256`.
        let base_contracted_v1 = r#"
namespace Proof.Iface;

[Endian(Big), Packed]
wire struct FrameHdr {
    u16 Magic;
    u16 Len;
}

interface CounterOps {
    u64 Bump(u64 x)
        requires(x < 1000)
        ensures(result > x);
}

region Items[64] {
    [PackedBits(10)]
    u16 Code;
    u64 Total;
}

implement CounterOps for Items {
    u64 Bump(u64 x)
        requires(x < 1000)
        ensures(result > x)
    {
        return x + 1;
    }
}

ghost u64 SpecOffset(u64 x) {
    return x + 1;
}

u64 Helper(u64 x)
    requires(x < 1000)
    ensures(result > x)
{
    return x + 1;
}

u64 NonZero() {
    return 1;
}

f64 Scale(f64 v) {
    return v * 0.5;
}

u64 Caller(u64 a)
    requires(a < 500)
{
    return Helper(a);
}
"#;
        let base_contracted_v2 = base_contracted_v1.replace(
            "u64 Helper(u64 x)\n    requires(x < 1000)\n    ensures(result > x)\n{\n    return x + 1;\n}",
            "u64 Helper(u64 x)\n    requires(x < 1000)\n    ensures(result > x)\n{\n    return x + 2;\n}",
        );
        assert_ne!(base_contracted_v1, base_contracted_v2);
        let h_base = digest_dk(base_contracted_v1);
        let h_contracted_body_edit = digest_dk(&base_contracted_v2);
        assert_eq!(
            h_base, h_contracted_body_edit,
            "editing body of contracted (`requires`/`ensures`) callee must NOT change canonical_proof_interface_sha256"
        );

        // 2. Editing an `interface` contract MUST invalidate `canonical_proof_interface_sha256`.
        let iface_edit =
            base_contracted_v1.replace("ensures(result > x);", "ensures(result >= x);");
        assert_ne!(iface_edit, base_contracted_v1);
        assert_ne!(
            h_base,
            digest_dk(&iface_edit),
            "editing an interface contract must change canonical_proof_interface_sha256"
        );

        // 3. Editing a `ghost` function body MUST invalidate `canonical_proof_interface_sha256`.
        let ghost_edit = base_contracted_v1.replace(
            "ghost u64 SpecOffset(u64 x) {\n    return x + 1;\n}",
            "ghost u64 SpecOffset(u64 x) {\n    return x + 2;\n}",
        );
        assert_ne!(ghost_edit, base_contracted_v1);
        assert_ne!(
            h_base,
            digest_dk(&ghost_edit),
            "editing a ghost function body must change canonical_proof_interface_sha256"
        );

        // 4. Editing a contract-free helper body (`NonZero() { return 1; }` -> `{ return 0; }`)
        //    MUST invalidate `canonical_proof_interface_sha256` (both standalone and with callers).
        let nonzero_edit = base_contracted_v1.replace(
            "u64 NonZero() {\n    return 1;\n}",
            "u64 NonZero() {\n    return 0;\n}",
        );
        assert_ne!(nonzero_edit, base_contracted_v1);
        assert_ne!(
            h_base,
            digest_dk(&nonzero_edit),
            "editing a contract-free helper body must change canonical_proof_interface_sha256"
        );

        // 5. Editing an `f64` helper body MUST invalidate `canonical_proof_interface_sha256`.
        let f64_edit = base_contracted_v1.replace("return v * 0.5;", "return v * 0.25;");
        assert_ne!(f64_edit, base_contracted_v1);
        assert_ne!(
            h_base,
            digest_dk(&f64_edit),
            "editing an f64 helper body must change canonical_proof_interface_sha256"
        );

        // 6. Editing `[PackedBits]` column width MUST invalidate `canonical_proof_interface_sha256`.
        let packed_edit = base_contracted_v1.replace("[PackedBits(10)]", "[PackedBits(12)]");
        assert_ne!(packed_edit, base_contracted_v1);
        assert_ne!(
            h_base,
            digest_dk(&packed_edit),
            "editing [PackedBits] column width must change canonical_proof_interface_sha256"
        );

        // 7. Editing `wire struct` endianness (`wire_layouts`) MUST invalidate.
        let wire_edit =
            base_contracted_v1.replace("[Endian(Big), Packed]", "[Endian(Little), Packed]");
        assert_ne!(wire_edit, base_contracted_v1);
        assert_ne!(
            h_base,
            digest_dk(&wire_edit),
            "editing wire_layouts must change canonical_proof_interface_sha256"
        );

        // 8. Editing `implement` method effects (`impl_method_effects`) MUST invalidate.
        let impl_eff_edit = base_contracted_v1.replace(
            "implement CounterOps for Items {\n    u64 Bump(u64 x)\n        requires(x < 1000)\n        ensures(result > x)\n    {\n        return x + 1;\n    }\n}",
            "implement CounterOps for Items {\n    u64 Bump(u64 x)\n        requires(x < 1000)\n        ensures(result > x)\n    {\n        foreach (var e in self) { e.Total = 0; }\n        return x + 1;\n    }\n}",
        );
        assert_ne!(impl_eff_edit, base_contracted_v1);
        assert_ne!(
            h_base,
            digest_dk(&impl_eff_edit),
            "editing implement method effects must change canonical_proof_interface_sha256"
        );

        // 9. Editing Phase U1 `.bck` `profile`, `state`, `variant`, `effect`, `schema` invariant,
        //    and parameter/return/function metadata MUST invalidate `canonical_proof_interface_sha256`.
        let bck_base = r#"@profile(systems)
module demo.iface exports [EscrowState, ParseErr, Clock, Account, check_bal]

state EscrowState {
    Created | Funded
}

variant ParseErr {
    Truncated(needed : usize)
    BadMagic
}

effect Clock {
    fn now_ms() -> u64
}

schema Account {
    balance : u64
    invariant balance >= 10
}

fn check_bal(acc : val Account) -> secret u64 using [Clock] {
    return acc.balance
}
"#;
        let h_bck = digest_bck(bck_base);
        assert_ne!(
            h_bck,
            digest_bck(&bck_base.replace("@profile(systems)", "@profile(app)")),
            "changing .bck @profile must change canonical_proof_interface_sha256"
        );
        assert_ne!(
            h_bck,
            digest_bck(&bck_base.replace("Created | Funded", "Created | Funded | Released")),
            "changing .bck state set must change canonical_proof_interface_sha256"
        );
        assert_ne!(
            h_bck,
            digest_bck(&bck_base.replace("Truncated(needed : usize)", "Truncated(needed : u32)")),
            "changing .bck variant arm field must change canonical_proof_interface_sha256"
        );
        assert_ne!(
            h_bck,
            digest_bck(&bck_base.replace("fn now_ms() -> u64", "fn now_ms() -> u32")),
            "changing .bck effect signature must change canonical_proof_interface_sha256"
        );
        assert_ne!(
            h_bck,
            digest_bck(&bck_base.replace("invariant balance >= 10", "invariant balance >= 20")),
            "changing .bck schema invariant must change canonical_proof_interface_sha256"
        );
        assert_ne!(
            h_bck,
            digest_bck(&bck_base.replace("acc : val Account", "acc : mut Account")),
            "changing .bck bck_param_meta ownership cap must change canonical_proof_interface_sha256"
        );
        assert_ne!(
            h_bck,
            digest_bck(&bck_base.replace("-> secret u64", "-> u64")),
            "changing .bck bck_ret_meta secret qualifier must change canonical_proof_interface_sha256"
        );
    }
}
