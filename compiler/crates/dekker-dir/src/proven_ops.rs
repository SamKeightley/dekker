#![forbid(unsafe_code)]

//! Shared proof-unlocked codegen contracts (`P3.5` — `U4`, `U5`, `R036`).
//!
//! Populated by `dekker-smt` during `--mode=release` verification and consumed
//! by `dekker-c23` without introducing a `dekker-c23 -> dekker-smt` crate edge.

use std::collections::{BTreeMap, BTreeSet};

use dekker_front::ast::{ExprId, StmtId};

/// Category of runtime trap proven unreachable at a specific expression or statement site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProvenTrapKind {
    /// Checked arithmetic overflow/underflow (`+`, `-`, `*`, `<<`, unary `-`, signed `INT_MIN / -1`).
    ArithOverflow,
    /// Division or remainder by zero (`/`, `%`).
    DivByZero,
    /// Shift count bounds (`0 <= count < width`).
    ShiftBounds,
    /// `Span<T>` / `ReadOnlySpan<T>` / `.bck` `Slice[T]` bounds check.
    SliceBounds,
    /// Bit-index `x[bit]` and bit-slice `x[hi..lo]` bounds check.
    BitBounds,
}

/// Certified strength-reduction plan for an integer division or remainder expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DivStrengthPlan {
    /// Unsigned division/remainder by power of two `2^k` (`x >> k` / `x & ((1 << k) - 1)`).
    UnsignedShift { k: u8 },
    /// Signed division by power of two `2^k` where SMT proved `x >= 0` (`x >> k`).
    SignedNonNegShift { k: u8 },
    /// Signed division by power of two `2^k` using branchless sign-bias adjustment.
    SignedPow2Branchless { k: u8, bits: u8 },
    /// SMT-certified Granlund-Montgomery unsigned 32-bit constant division by `divisor`.
    UnsignedMagicMulU32 {
        divisor: u32,
        magic: u64,
        add_indicator: bool,
        post_shift: u8,
    },
}

/// SMT-certified bit-level superoptimization peephole rewrite (`U4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuperoptRewrite {
    /// `(a & b) + (a ^ b)` or `(a & b) +% (a ^ b)` -> `a | b`.
    BitOrFromAndPlusXor { lhs: ExprId, rhs: ExprId },
    /// `(a & b) +% (a | b)` -> `a +% b`.
    WrapAddFromAndPlusOr { lhs: ExprId, rhs: ExprId },
    /// `((a ^ b) >> 1) + (a & b)` — certified overflow-free floor average (no trap).
    OverflowFreeFloorAvg { lhs: ExprId, rhs: ExprId },
}

/// Per-module map of SMT-proven trap elisions, division strength reductions, and
/// certified peephole rewrites passed from `dekker-smt` into `dekker-c23`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProvenOps {
    pub expr_traps: BTreeMap<ExprId, BTreeSet<ProvenTrapKind>>,
    pub stmt_traps: BTreeMap<StmtId, BTreeSet<ProvenTrapKind>>,
    /// Fallback keyed by `(subject_fn, (span.start, span.end))` for dialect/specialized sites.
    pub span_traps: BTreeMap<(String, (u32, u32)), BTreeSet<ProvenTrapKind>>,
    pub div_plans: BTreeMap<ExprId, DivStrengthPlan>,
    pub span_div_plans: BTreeMap<(String, (u32, u32)), DivStrengthPlan>,
    pub superopt_rewrites: BTreeMap<ExprId, SuperoptRewrite>,
}

impl ProvenOps {
    pub fn is_empty(&self) -> bool {
        self.expr_traps.is_empty()
            && self.stmt_traps.is_empty()
            && self.span_traps.is_empty()
            && self.div_plans.is_empty()
            && self.span_div_plans.is_empty()
            && self.superopt_rewrites.is_empty()
    }

    pub fn record_expr_trap(
        &mut self,
        expr_id: ExprId,
        subject: Option<&str>,
        span: Option<(u32, u32)>,
        kind: ProvenTrapKind,
    ) {
        self.expr_traps.entry(expr_id).or_default().insert(kind);
        if let (Some(subj), Some(sp)) = (subject, span) {
            self.span_traps
                .entry((subj.to_string(), sp))
                .or_default()
                .insert(kind);
        }
    }

    pub fn record_stmt_trap(
        &mut self,
        stmt_id: StmtId,
        subject: Option<&str>,
        span: Option<(u32, u32)>,
        kind: ProvenTrapKind,
    ) {
        self.stmt_traps.entry(stmt_id).or_default().insert(kind);
        if let (Some(subj), Some(sp)) = (subject, span) {
            self.span_traps
                .entry((subj.to_string(), sp))
                .or_default()
                .insert(kind);
        }
    }

    pub fn has_expr_trap(
        &self,
        expr_id: ExprId,
        subject: Option<&str>,
        span: Option<(u32, u32)>,
        kind: ProvenTrapKind,
    ) -> bool {
        if self
            .expr_traps
            .get(&expr_id)
            .is_some_and(|set| set.contains(&kind))
        {
            return true;
        }
        if let (Some(subj), Some(sp)) = (subject, span) {
            if self
                .span_traps
                .get(&(subj.to_string(), sp))
                .is_some_and(|set| set.contains(&kind))
            {
                return true;
            }
        }
        false
    }

    pub fn has_stmt_trap(
        &self,
        stmt_id: StmtId,
        subject: Option<&str>,
        span: Option<(u32, u32)>,
        kind: ProvenTrapKind,
    ) -> bool {
        if self
            .stmt_traps
            .get(&stmt_id)
            .is_some_and(|set| set.contains(&kind))
        {
            return true;
        }
        if let (Some(subj), Some(sp)) = (subject, span) {
            if self
                .span_traps
                .get(&(subj.to_string(), sp))
                .is_some_and(|set| set.contains(&kind))
            {
                return true;
            }
        }
        false
    }

    pub fn div_plan_for_expr(
        &self,
        expr_id: ExprId,
        subject: Option<&str>,
        span: Option<(u32, u32)>,
    ) -> Option<&DivStrengthPlan> {
        if let Some(plan) = self.div_plans.get(&expr_id) {
            return Some(plan);
        }
        if let (Some(subj), Some(sp)) = (subject, span) {
            return self.span_div_plans.get(&(subj.to_string(), sp));
        }
        None
    }

    pub fn superopt_for_expr(&self, expr_id: ExprId) -> Option<&SuperoptRewrite> {
        self.superopt_rewrites.get(&expr_id)
    }
}
