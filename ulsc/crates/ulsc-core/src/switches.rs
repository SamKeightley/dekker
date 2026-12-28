//! Bifurcated Decision Switch Matrix (`PolicySwitches`).
//!
//! Encodes all 7 conflicting language-design decisions as orthogonal projection/lowering
//! policies over ONE invariant Plane-0 Canonical Semantic Core (`UlscArena`).
//! Changing any switch alters surface projection or target ABI lowering while preserving
//! the underlying semantic truth and domain invariants.

/// Conflict 1: Surface Grammar & Parsing Philosophy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrammarPolicy {
    /// Strict k=1 LL(1) Clean C-Brace (`.bck` Freeze 0.1/0.2: `[T]`, `:=`, `<-`, `@label`, zero `;`).
    StrictLl1CleanBrace,
    /// Multi-Skin Bidirectional Muscle-Memory Lenses (`.dek` C# `<T>`, `.pyk` Indent, `.rsk` Rust/ML).
    MultiSkinIsomorphicLens,
}

/// Conflict 2: Pool & Cyclic Graph Handle Law.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandlePolicy {
    /// 64-bit `(slot: u32, gen: u32)` with `u32::MAX` retirement, `~>` trap, and `.get() -> Option`.
    /// Required whenever arbitrary dynamic `destroy()` slot recycling is enabled.
    Generational64Recycle,
    /// 32-bit `coord & ((1 << K) - 1)` branchless Spectre-PHT-safe coordinate.
    /// Optimal for `SealedPool`, append-only slabs, and Dekker Quiescent-Epoch compacted regions.
    MaskedPow2Coord32 { log2_capacity: u8 },
}

/// Conflict 3: Borrow & Aliasing Surface Discipline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AliasSurfacePolicy {
    /// Mutable Value Semantics second-class projections (`in`, `inout`, `iso` — zero `'a` lifetimes).
    SecondClassProjections,
    /// Explicit Pony-derived reference capability lattice (`val`, `mut`, `iso`, `tag`).
    ExplicitCapabilityTypes,
    /// Spec-07 Zero-Ceremony Whole-Function Inference (`Origin::Inferred`, hidden in `LogicClean` view).
    WholeFunctionInferred,
}

/// Conflict 4: Value Error Return ABI (`T ! E`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorAbiPolicy {
    /// Stage-A Portable C23 Tagged Struct (`struct { ErrTag tag; T val; }`).
    PortableTaggedStruct,
    /// Stage-B Fast-Path Register/Flag Split (`RAX`/`X0` value + `RDX` error / CPU `CF=1` branch).
    FastRegisterFlagSplit,
}

/// Conflict 5: Algebraic Effect & Service DI Dispatch (`using [...]` / `provide`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectDispatchPolicy {
    /// Dekker/Blood `provide` compile-time layer monomorphization (zero vtable hops, direct inline).
    StaticLayerMonomorph,
    /// Binchkn/Koka `@tail` evidence-passing vtable pointer (`R14` / `const VTable*` — zero code bloat, hot-swappable).
    TailEvidenceVTable,
    /// Hybrid: monomorphize `@hot` leaves statically; pass `@tail` vtable across DLL/plugin/test boundaries.
    ProfileAdaptiveHybrid,
}

/// Conflict 6: Module Header & Agent Context Geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeaderGeometryPolicy {
    /// Line-1 F-Pattern Contract Spine (`module foo exports [...] using [...]`).
    Line1ContractSpine,
    /// Blood-style Zero-Import Self-Contained Qualified Paths (`@prelude` + `std.fs.read`, 0 import merge conflicts).
    ZeroImportSelfQualified,
}

/// Conflict 7: Verification & Scratch Memory Stratum Policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerifyAndScratchPolicy {
    /// Instant dev-mode turnaround: emit all `must` guards as runtime traps + explicit scoped arenas.
    DevRuntimeGuards,
    /// Release-mode `QF_LIA` + `KnownBits` dominator proof elision + automatic `S0LoopScratch` 1-cycle rewind.
    ReleaseProofElidedAndS0Rewind,
}

/// Complete compiler switch vector governing frontend projection and backend lowering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PolicySwitches {
    pub grammar: GrammarPolicy,
    pub handles: HandlePolicy,
    pub alias_surface: AliasSurfacePolicy,
    pub error_abi: ErrorAbiPolicy,
    pub effect_dispatch: EffectDispatchPolicy,
    pub header_geometry: HeaderGeometryPolicy,
    pub verify_and_scratch: VerifyAndScratchPolicy,
}

impl PolicySwitches {
    /// Boring, rock-solid Stage-A portable baseline (Freeze 0.2 / `dekker0` oracle bar).
    #[must_use]
    pub const fn portable_baseline() -> Self {
        Self {
            grammar: GrammarPolicy::StrictLl1CleanBrace,
            handles: HandlePolicy::Generational64Recycle,
            alias_surface: AliasSurfacePolicy::SecondClassProjections,
            error_abi: ErrorAbiPolicy::PortableTaggedStruct,
            effect_dispatch: EffectDispatchPolicy::TailEvidenceVTable,
            header_geometry: HeaderGeometryPolicy::Line1ContractSpine,
            verify_and_scratch: VerifyAndScratchPolicy::DevRuntimeGuards,
        }
    }

    /// Bare-metal / Menhir OS / HPC roofline profile.
    #[must_use]
    pub const fn bare_metal_roofline() -> Self {
        Self {
            grammar: GrammarPolicy::MultiSkinIsomorphicLens,
            handles: HandlePolicy::MaskedPow2Coord32 { log2_capacity: 10 },
            alias_surface: AliasSurfacePolicy::WholeFunctionInferred,
            error_abi: ErrorAbiPolicy::FastRegisterFlagSplit,
            effect_dispatch: EffectDispatchPolicy::StaticLayerMonomorph,
            header_geometry: HeaderGeometryPolicy::Line1ContractSpine,
            verify_and_scratch: VerifyAndScratchPolicy::ReleaseProofElidedAndS0Rewind,
        }
    }
}
