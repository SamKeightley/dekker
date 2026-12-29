//! Modular Safety Verifier (`ulsc-verify` v0.2):
//! 1. Pairwise Disjoint Syntactic Access-Path Checker (`in`/`inout` & `val`/`mut`/`iso`).
//! 2. `QF_LIA` Difference-Bound Dominator Solver for `MustGuard` Bounds-Check Elision.

#![forbid(unsafe_code)]

use ulsc_core::{Cap, SymId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathStep {
    Field(SymId),
    WildcardIndex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessPath {
    pub root: SymId,
    pub steps: Vec<PathStep>,
}

impl AccessPath {
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        if self.root != other.root {
            return false;
        }
        for (a, b) in self.steps.iter().zip(other.steps.iter()) {
            match (a, b) {
                (PathStep::WildcardIndex, _) | (_, PathStep::WildcardIndex) => {}
                (PathStep::Field(fa), PathStep::Field(fb)) if fa == fb => {}
                _ => return false,
            }
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallArgProjection {
    pub cap: Cap,
    pub path: Option<AccessPath>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasConflict {
    pub arg_i: usize,
    pub arg_j: usize,
    pub root: SymId,
}

/// Checks pairwise syntactic access-path disjointness across all call arguments.
///
/// # Errors
/// Returns `AliasConflict` if two arguments overlap and at least one requires `Mut` or `Iso` exclusivity.
pub fn check_call_disjointness(args: &[CallArgProjection]) -> Result<(), AliasConflict> {
    for i in 0..args.len() {
        for j in (i + 1)..args.len() {
            let exclusive_i = matches!(args[i].cap, Cap::Mut | Cap::Iso);
            let exclusive_j = matches!(args[j].cap, Cap::Mut | Cap::Iso);
            if exclusive_i || exclusive_j {
                if let (Some(pi), Some(pj)) = (&args[i].path, &args[j].path) {
                    if pi.overlaps(pj) {
                        return Err(AliasConflict {
                            arg_i: i,
                            arg_j: j,
                            root: pi.root,
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

/// Linear slice-length lower-bound context (`len(slice_sym) >= min_proven_bytes`).
/// Discharges `read_u32_le(off)` whenever `off + width <= proven_min_len(slice)` in O(1) time!
#[derive(Debug, Clone, Default)]
pub struct QfLiaSliceBoundsCtx {
    proven_min_len: std::collections::BTreeMap<SymId, u64>,
}

impl QfLiaSliceBoundsCtx {
    /// Promotes `must slice.len >= k else fail ...` into the dominating lexical context.
    pub fn record_must_len_ge(&mut self, slice_sym: SymId, min_bytes: u64) {
        let entry = self.proven_min_len.entry(slice_sym).or_insert(0);
        if min_bytes > *entry {
            *entry = min_bytes;
        }
    }

    /// Returns `true` if `offset + access_width <= slice.len` is statically guaranteed!
    #[must_use]
    pub fn can_elide_bounds_check(&self, slice_sym: SymId, offset: u64, access_width: u64) -> bool {
        let Some(&proven) = self.proven_min_len.get(&slice_sym) else {
            return false;
        };
        offset
            .checked_add(access_width)
            .is_some_and(|need| need <= proven)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qf_lia_dominator_elides_header_reads() {
        let mut ctx = QfLiaSliceBoundsCtx::default();
        let buf = SymId(1);
        ctx.record_must_len_ge(buf, 8);
        assert!(ctx.can_elide_bounds_check(buf, 0, 4)); // u32_le(0) proven!
        assert!(ctx.can_elide_bounds_check(buf, 4, 2)); // u16_le(4) proven!
        assert!(!ctx.can_elide_bounds_check(buf, 6, 4)); // 6 + 4 > 8 -> keep runtime check!
    }
}
