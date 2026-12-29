//! Unified Logic Separation Core (`ulsc-core` v1.0).
//! Strictly `#![forbid(unsafe_code)]` and zero-dependency.

#![forbid(unsafe_code)]

pub mod bcast;
pub mod hash;
pub mod node;
pub mod switches;
pub mod symbol;
pub mod trivia;
pub mod types;

pub use bcast::{BcastArtifact, BcastHeader, FourTierDigests, BCAST_MAGIC};
pub use node::{
    Cap, Multiplicity, NodeFlags, NodeId, Opcode, Origin, Stratum, UlscArena, UlscNode,
};
pub use switches::{
    AliasSurfacePolicy, EffectDispatchPolicy, ErrorAbiPolicy, GrammarPolicy, HandlePolicy,
    HeaderGeometryPolicy, PolicySwitches, VerifyAndScratchPolicy,
};
pub use symbol::{AcronymMask, CasingStyle, SymId, WordInterner, WordVec};
pub use trivia::{NodeTrivia, TriviaSidecar, UnitDisplayHint};
pub use types::{CoreType, LayoutKind, TypeId, TypeInterner, UnitVec};
