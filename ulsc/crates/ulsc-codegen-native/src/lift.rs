//! Spec 16: Constructive Plane-0 `UlscArena` (`16B UlscNode`) Synthesis Bridge.
//!
//! Lifts crystallized Stratum-0 `LogicalPrimitive` molecules produced by
//! `ulsc_condense::bubble::condense_rule_trace` directly into canonical 16-byte
//! Plane-0 `UlscNode` RVSDG subgraphs inside a `UlscArena`.

use ulsc_condense::bubble::LogicalPrimitive;
use ulsc_core::{Cap, NodeFlags, NodeId, Opcode, Origin, Stratum, UlscArena, UlscNode};

const TY_U32: u16 = 1;
const TY_U64: u16 = 2;
const TY_U128: u16 = 3;
const TY_BOOL: u16 = 4;
const TY_SIMD: u16 = 5;
const TY_HANDLE: u16 = 6;
const TY_REGION: u16 = 7;

#[allow(clippy::too_many_arguments)]
fn push_op(
    arena: &mut UlscArena,
    opcode: Opcode,
    cap: Cap,
    stratum: Stratum,
    pure_subgraph: bool,
    type_id: u16,
    in_a: NodeId,
    in_b: NodeId,
    in_c: NodeId,
) -> NodeId {
    arena.push_node(UlscNode {
        opcode,
        flags: NodeFlags::pack(cap, stratum, Origin::Inferred, pure_subgraph),
        type_id,
        in_a: in_a.0,
        in_b: in_b.0,
        in_c: in_c.0,
    })
}

/// Constructively synthesizes canonical 16-byte Plane-0 `UlscNode` subgraphs in `arena`
/// for each hardware-bubbled `LogicalPrimitive` molecule, returning the root `NodeId`
/// produced for each crystallized primitive.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn synthesize_plane0_arena(
    primitives: &[LogicalPrimitive],
    arena: &mut UlscArena,
) -> Vec<NodeId> {
    let mut roots = Vec::with_capacity(primitives.len());
    let zero_id = NodeId::NONE;

    for (idx, prim) in primitives.iter().enumerate() {
        let slot = u32::try_from(idx).unwrap_or(0);
        let param_a = arena.push_node(UlscNode {
            opcode: Opcode::Param,
            flags: NodeFlags::pack(Cap::Scalar, Stratum::S0FrameLocal, Origin::Inferred, true),
            type_id: TY_U64,
            in_a: slot,
            in_b: 0,
            in_c: 0,
        });

        let root = match prim {
            LogicalPrimitive::SpectreMaskedDeref { .. } => {
                let mask_c = arena.push_const_i64(0x3FF, TY_U32);
                let masked = push_op(
                    arena,
                    Opcode::BitLogic,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U32,
                    param_a,
                    mask_c,
                    zero_id,
                );
                push_op(
                    arena,
                    Opcode::HandleTrapDeref,
                    Cap::Val,
                    Stratum::S3ColumnarPool,
                    true,
                    TY_U64,
                    masked,
                    zero_id,
                    zero_id,
                )
            }
            LogicalPrimitive::CarryFlagMustGuard { bound, .. } => {
                let b_val = bound.parse::<i64>().unwrap_or(8);
                let b_node = arena.push_const_i64(b_val, TY_U64);
                let cmp = push_op(
                    arena,
                    Opcode::Cmp,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_BOOL,
                    param_a,
                    b_node,
                    zero_id,
                );
                let abort = push_op(
                    arena,
                    Opcode::AbortRet,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    false,
                    TY_U32,
                    cmp,
                    zero_id,
                    zero_id,
                );
                push_op(
                    arena,
                    Opcode::MustGuard,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    false,
                    TY_BOOL,
                    cmp,
                    abort,
                    zero_id,
                )
            }
            LogicalPrimitive::LaminarLoopScratchRewind { reclaimed_bytes, .. } => {
                let bytes = reclaimed_bytes
                    .trim_start_matches('+')
                    .parse::<i64>()
                    .unwrap_or(64);
                let cap_c = arena.push_const_i64(bytes, TY_U64);
                let scope = push_op(
                    arena,
                    Opcode::RegionScope,
                    Cap::Mut,
                    Stratum::S0LoopScratch,
                    false,
                    TY_REGION,
                    cap_c,
                    zero_id,
                    zero_id,
                );
                push_op(
                    arena,
                    Opcode::ThetaLoop,
                    Cap::Mut,
                    Stratum::S0LoopScratch,
                    false,
                    TY_REGION,
                    scope,
                    param_a,
                    zero_id,
                )
            }
            LogicalPrimitive::RfoBypassingSoaStream { .. } => push_op(
                arena,
                Opcode::OmegaSimd,
                Cap::Mut,
                Stratum::S3ColumnarPool,
                false,
                TY_SIMD,
                param_a,
                zero_id,
                zero_id,
            ),
            LogicalPrimitive::ExactCarryChainWideArith { .. } => {
                let lo_sum = push_op(
                    arena,
                    Opcode::Add,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U64,
                    param_a,
                    param_a,
                    zero_id,
                );
                let hi_sum = push_op(
                    arena,
                    Opcode::Add,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U64,
                    lo_sum,
                    param_a,
                    zero_id,
                );
                push_op(
                    arena,
                    Opcode::Pack,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U128,
                    lo_sum,
                    hi_sum,
                    zero_id,
                )
            }
            LogicalPrimitive::SparseBitsetPopIter {
                with_rank_popcnt, ..
            } => {
                let ctz = push_op(
                    arena,
                    Opcode::BitLogic,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U64,
                    param_a,
                    zero_id,
                    zero_id,
                );
                let cleared = push_op(
                    arena,
                    Opcode::BitLogic,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U64,
                    param_a,
                    ctz,
                    zero_id,
                );
                let rank_or_zero = if *with_rank_popcnt {
                    push_op(
                        arena,
                        Opcode::BitLogic,
                        Cap::Scalar,
                        Stratum::S0FrameLocal,
                        true,
                        TY_U64,
                        cleared,
                        zero_id,
                        zero_id,
                    )
                } else {
                    zero_id
                };
                push_op(
                    arena,
                    Opcode::ThetaLoop,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U64,
                    ctz,
                    cleared,
                    rank_or_zero,
                )
            }
            LogicalPrimitive::FusedSpatialTemporalCapGuard { .. } => {
                let pred = push_op(
                    arena,
                    Opcode::Cmp,
                    Cap::Tag,
                    Stratum::S3ColumnarPool,
                    true,
                    TY_BOOL,
                    param_a,
                    param_a,
                    zero_id,
                );
                push_op(
                    arena,
                    Opcode::HandleOptGet,
                    Cap::Val,
                    Stratum::S3ColumnarPool,
                    true,
                    TY_HANDLE,
                    param_a,
                    pred,
                    zero_id,
                )
            }
            LogicalPrimitive::SimdLanePredicateMask { .. } => {
                let vec_cmp = push_op(
                    arena,
                    Opcode::OmegaSimd,
                    Cap::Val,
                    Stratum::S0FrameLocal,
                    true,
                    TY_SIMD,
                    param_a,
                    zero_id,
                    zero_id,
                );
                push_op(
                    arena,
                    Opcode::BitLogic,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U32,
                    vec_cmp,
                    zero_id,
                    zero_id,
                )
            }
            LogicalPrimitive::LinearIsoOwnershipTransfer {
                reused_in_place, ..
            } => {
                let consumed = push_op(
                    arena,
                    Opcode::Consume,
                    Cap::Iso,
                    Stratum::S2PerceusReuse,
                    false,
                    TY_U64,
                    param_a,
                    zero_id,
                    zero_id,
                );
                if *reused_in_place {
                    push_op(
                        arena,
                        Opcode::Pack,
                        Cap::Iso,
                        Stratum::S2PerceusReuse,
                        false,
                        TY_U64,
                        consumed,
                        zero_id,
                        zero_id,
                    )
                } else {
                    push_op(
                        arena,
                        Opcode::EffCall,
                        Cap::Iso,
                        Stratum::S1CallerDps,
                        false,
                        TY_U64,
                        consumed,
                        zero_id,
                        zero_id,
                    )
                }
            }
            LogicalPrimitive::DeterministicFuelLease { quantum_cycles } => {
                let q = quantum_cycles.parse::<i64>().unwrap_or(64);
                let q_node = arena.push_const_i64(q, TY_U32);
                push_op(
                    arena,
                    Opcode::Contract,
                    Cap::Scalar,
                    Stratum::S0FrameLocal,
                    true,
                    TY_U32,
                    q_node,
                    zero_id,
                    zero_id,
                )
            }
        };
        roots.push(root);
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use ulsc_condense::bubble::{condense_rule_trace, parse_typed_isa_catalog, RuleInvocation};

    #[test]
    fn synthesizes_16b_plane0_nodes_from_bubbled_x86_64_and_aarch64_molecules() {
        let x64_cat = parse_typed_isa_catalog(include_str!("../../../isa/x86_64_core.ulsc"))
            .expect("x86_64 catalog");
        let trace = vec![
            RuleInvocation::new("x64.add_u64_carry_init", &["rax", "rcx"]),
            RuleInvocation::new("x64.adc_u64_carry_chain", &["rdx", "r8"]),
            RuleInvocation::new("x64.tzcnt_u64", &["r9", "rsi"]),
            RuleInvocation::new("x64.blsr_clear_lsb", &["rsi", "rsi"]),
            RuleInvocation::new("x64.mov_release_send_iso", &["rdi", "r10"]),
            RuleInvocation::new("x64.sub_r15_fuel_lease", &["64"]),
        ];
        let iso = BTreeSet::from(["r10".to_owned()]);
        let rep = condense_rule_trace(&x64_cat, &BTreeMap::new(), &iso, &trace, true)
            .expect("bubbled report");
        assert_eq!(rep.primitives.len(), 4);

        let mut arena = UlscArena::with_capacity(32);
        let roots = synthesize_plane0_arena(&rep.primitives, &mut arena);
        assert_eq!(roots.len(), 4);
        assert_eq!(arena.get(roots[0]).opcode, Opcode::Pack);
        assert_eq!(arena.get(roots[1]).opcode, Opcode::ThetaLoop);
        assert_eq!(arena.get(roots[2]).opcode, Opcode::EffCall);
        assert_eq!(arena.get(roots[3]).opcode, Opcode::Contract);
    }
}
