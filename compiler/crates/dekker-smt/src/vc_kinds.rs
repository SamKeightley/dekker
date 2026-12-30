#![forbid(unsafe_code)]

//! Canonical `ProofObligation.kind` strings and generated VC metadata for Phase 3 (`P3.2`).

use dekker_front::ast::{ExprId, StmtId};

pub const KIND_UNDERFLOW_GUARD: &str = "underflow_guard";
pub const KIND_OVERFLOW_GUARD: &str = "overflow_guard";
pub const KIND_DIV_BY_ZERO: &str = "div_by_zero";
pub const KIND_SHIFT_BOUNDS: &str = "shift_bounds";
pub const KIND_SLICE_BOUNDS: &str = "slice_bounds";
pub const KIND_BIT_BOUNDS: &str = "bit_bounds";
pub const KIND_WIRE_BOUNDS: &str = "wire_bounds";
pub const KIND_NUMERIC_CONVERSION_RANGE: &str = "numeric_conversion_range";
pub const KIND_REQUIRES: &str = "requires";
pub const KIND_CALL_REQUIRES: &str = "call_requires";
pub const KIND_ENSURES: &str = "ensures";
pub const KIND_ENSURES_RESULT: &str = "ensures_result";
pub const KIND_ENSURES_CONSERVATION: &str = "ensures_conservation";
pub const KIND_LOOP_INVARIANT_ENTRY: &str = "loop_invariant_entry";
pub const KIND_LOOP_INVARIANT_STEP: &str = "loop_invariant_step";
pub const KIND_LOOP_DECREASES_NONNEG: &str = "loop_decreases_nonneg";
pub const KIND_LOOP_DECREASES_STEP: &str = "loop_decreases_step";
pub const KIND_FN_DECREASES: &str = "fn_decreases";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArithWitnessMeta {
    pub lhs_smt_var: String,
    pub rhs_smt_var: Option<String>,
    pub signed: bool,
    pub bits: u32,
}

#[derive(Debug, Clone)]
pub struct GeneratedVc {
    pub subject: String,
    pub kind: String,
    pub expr: String,
    pub smt2: String,
    /// Optional BV fallback used when a faster LIA encoding returns Unknown.
    pub fallback_smt2: Option<String>,
    /// True if deterministic runtime traps guard this site in `VerifyMode::Dev`.
    pub dev_trappable: bool,
    /// True when Tier-0 local `QF_LIA`/octagon/algebraic pass already discharged this VC
    /// (the `smt2` certificate is still checked by `solve_or_builtin` / `--solver=z3`).
    pub tier0_discharged: bool,
    pub expr_id: Option<ExprId>,
    pub stmt_id: Option<StmtId>,
    pub fallback_cex: Option<String>,
    pub arith_witness_meta: Option<ArithWitnessMeta>,
}
