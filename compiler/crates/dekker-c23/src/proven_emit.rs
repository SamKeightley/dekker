#![forbid(unsafe_code)]

//! Proof-unlocked C11/C23 unchecked helpers, division strength reduction, and
//! SMT-certified superoptimization lowering (`P3.5` — `U4`, `U5`, `R036`).

use std::cell::RefCell;
use std::rc::Rc;

use dekker_dir::proven_ops::{DivStrengthPlan, ProvenOps, ProvenTrapKind, SuperoptRewrite};
use dekker_front::ast::{AssignOp, BinaryOp, ExprId, StmtId};

struct ActiveProvenState {
    proven_ops: Option<Rc<ProvenOps>>,
    subject_fn: Option<String>,
}

thread_local! {
    static ACTIVE_PROVEN: RefCell<ActiveProvenState> = const {
        RefCell::new(ActiveProvenState {
            proven_ops: None,
            subject_fn: None,
        })
    };
}

/// RAII guard scoping `options.proven_ops` for classic `.dk` C23 emission on the
/// current thread without altering `FnGenCtx` fields or sibling module signatures.
pub(crate) struct ProvenOpsScope {
    prev_ops: Option<Rc<ProvenOps>>,
    prev_subject: Option<String>,
}

impl ProvenOpsScope {
    pub(crate) fn enter(proven_ops: Option<&ProvenOps>) -> Self {
        let next_ops = proven_ops.cloned().map(Rc::new);
        ACTIVE_PROVEN.with(|cell| {
            let mut state = cell.borrow_mut();
            let prev_ops = std::mem::replace(&mut state.proven_ops, next_ops);
            let prev_subject = state.subject_fn.take();
            Self {
                prev_ops,
                prev_subject,
            }
        })
    }
}

impl Drop for ProvenOpsScope {
    fn drop(&mut self) {
        ACTIVE_PROVEN.with(|cell| {
            let mut state = cell.borrow_mut();
            state.proven_ops = self.prev_ops.take();
            state.subject_fn = self.prev_subject.take();
        });
    }
}

/// RAII guard scoping the current Dekker function/method/pipeline subject name
/// for span-keyed `ProvenOps` lookups.
pub(crate) struct SubjectFnScope {
    prev_subject: Option<String>,
}

impl SubjectFnScope {
    pub(crate) fn enter(subject: Option<&str>) -> Self {
        let next_subject = subject.map(str::to_string);
        ACTIVE_PROVEN.with(|cell| {
            let mut state = cell.borrow_mut();
            let prev_subject = std::mem::replace(&mut state.subject_fn, next_subject);
            Self { prev_subject }
        })
    }
}

impl Drop for SubjectFnScope {
    fn drop(&mut self) {
        ACTIVE_PROVEN.with(|cell| {
            let mut state = cell.borrow_mut();
            state.subject_fn = self.prev_subject.take();
        });
    }
}

pub(crate) fn active_has_expr_trap(
    expr_id: ExprId,
    span: Option<(u32, u32)>,
    kind: ProvenTrapKind,
) -> bool {
    ACTIVE_PROVEN.with(|cell| {
        let state = cell.borrow();
        let Some(proven) = state.proven_ops.as_deref() else {
            return false;
        };
        proven.has_expr_trap(expr_id, state.subject_fn.as_deref(), span, kind)
    })
}

pub(crate) fn active_has_stmt_trap(
    stmt_id: StmtId,
    span: Option<(u32, u32)>,
    kind: ProvenTrapKind,
) -> bool {
    ACTIVE_PROVEN.with(|cell| {
        let state = cell.borrow();
        let Some(proven) = state.proven_ops.as_deref() else {
            return false;
        };
        proven.has_stmt_trap(stmt_id, state.subject_fn.as_deref(), span, kind)
    })
}

pub(crate) fn active_div_plan_for_expr(
    expr_id: ExprId,
    span: Option<(u32, u32)>,
) -> Option<DivStrengthPlan> {
    ACTIVE_PROVEN.with(|cell| {
        let state = cell.borrow();
        let proven = state.proven_ops.as_deref()?;
        proven
            .div_plan_for_expr(expr_id, state.subject_fn.as_deref(), span)
            .cloned()
    })
}

pub(crate) fn active_span_div_plan(span: Option<(u32, u32)>) -> Option<DivStrengthPlan> {
    ACTIVE_PROVEN.with(|cell| {
        let state = cell.borrow();
        let proven = state.proven_ops.as_deref()?;
        let (subj, sp) = (state.subject_fn.as_deref()?, span?);
        proven.span_div_plans.get(&(subj.to_string(), sp)).cloned()
    })
}

pub(crate) fn active_superopt_for_expr(expr_id: ExprId) -> Option<SuperoptRewrite> {
    ACTIVE_PROVEN.with(|cell| {
        let state = cell.borrow();
        let proven = state.proven_ops.as_deref()?;
        proven.superopt_for_expr(expr_id).cloned()
    })
}

/// Fail-closed multi-VC trap elision gate for binary integer operations.
///
/// - `+`, `-`, `*`: requires `ArithOverflow`.
/// - Unsigned `/`, `%`: requires `DivByZero`.
/// - Signed `/`, `%`: requires BOTH `DivByZero` AND `ArithOverflow` (`INT_MIN / -1`).
/// - `<<`: requires BOTH `ShiftBounds` AND `ArithOverflow`.
/// - `>>`: requires `ShiftBounds`.
pub(crate) fn can_elide_binop_trap(
    op: BinaryOp,
    is_unsigned: bool,
    has_trap: impl Fn(ProvenTrapKind) -> bool,
) -> bool {
    match op {
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => has_trap(ProvenTrapKind::ArithOverflow),
        BinaryOp::Div | BinaryOp::Rem => {
            if is_unsigned {
                has_trap(ProvenTrapKind::DivByZero)
            } else {
                has_trap(ProvenTrapKind::DivByZero) && has_trap(ProvenTrapKind::ArithOverflow)
            }
        }
        BinaryOp::Shl => {
            has_trap(ProvenTrapKind::ShiftBounds) && has_trap(ProvenTrapKind::ArithOverflow)
        }
        BinaryOp::Shr => has_trap(ProvenTrapKind::ShiftBounds),
        _ => false,
    }
}

pub(crate) fn assign_op_to_binop(op: AssignOp) -> Option<BinaryOp> {
    match op {
        AssignOp::Assign => None,
        AssignOp::AddAssign => Some(BinaryOp::Add),
        AssignOp::SubAssign => Some(BinaryOp::Sub),
        AssignOp::MulAssign => Some(BinaryOp::Mul),
        AssignOp::DivAssign => Some(BinaryOp::Div),
    }
}

pub(crate) fn superopt_operands(rewrite: &SuperoptRewrite) -> (ExprId, ExprId) {
    match *rewrite {
        SuperoptRewrite::BitOrFromAndPlusXor { lhs, rhs }
        | SuperoptRewrite::WrapAddFromAndPlusOr { lhs, rhs }
        | SuperoptRewrite::OverflowFreeFloorAvg { lhs, rhs } => (lhs, rhs),
    }
}

/// Emits UBSan-clean, strict ISO C11/C23 (`-Wall -Wextra -Wpedantic -Werror`,
/// MSVC `/std:c11 /W4 /WX`) unchecked arithmetic, bit, division strength-reduction,
/// and single-evaluation superopt helpers with zero `dk_assert`.
pub(crate) fn emit_proven_unchecked_helpers(out: &mut String) {
    out.push_str(
        r#"/* SMT-proven unchecked arithmetic, division strength-reduction & superopt helpers (P3.5) */
DK_MAYBE_UNUSED static inline uint64_t dk_unchecked_add_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return ((a & mask) + (b & mask)) & mask;
}
DK_MAYBE_UNUSED static inline uint64_t dk_unchecked_sub_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return ((a & mask) - (b & mask)) & mask;
}
DK_MAYBE_UNUSED static inline uint64_t dk_unchecked_mul_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return ((a & mask) * (b & mask)) & mask;
}
DK_MAYBE_UNUSED static inline uint64_t dk_unchecked_div_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return (a & mask) / (b & mask);
}
DK_MAYBE_UNUSED static inline uint64_t dk_unchecked_rem_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return (a & mask) % (b & mask);
}
DK_MAYBE_UNUSED static inline uint64_t dk_unchecked_shl_u(uint64_t a, uint64_t count, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return ((a & mask) << (uint32_t)(count & 63u)) & mask;
}
DK_MAYBE_UNUSED static inline uint64_t dk_unchecked_shr_u(uint64_t a, uint64_t count, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return (a & mask) >> (uint32_t)(count & 63u);
}

DK_MAYBE_UNUSED static inline int64_t dk_unchecked_add_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    return dk_sign_extend_i(((uint64_t)a + (uint64_t)b) & dk_width_mask_u(w), w);
}
DK_MAYBE_UNUSED static inline int64_t dk_unchecked_sub_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    return dk_sign_extend_i(((uint64_t)a - (uint64_t)b) & dk_width_mask_u(w), w);
}
DK_MAYBE_UNUSED static inline int64_t dk_unchecked_mul_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    return dk_sign_extend_i(((uint64_t)a * (uint64_t)b) & dk_width_mask_u(w), w);
}
DK_MAYBE_UNUSED static inline int64_t dk_unchecked_div_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    int64_t aa = dk_sign_extend_i((uint64_t)a, w);
    int64_t bb = dk_sign_extend_i((uint64_t)b, w);
    return dk_sign_extend_i((uint64_t)(aa / bb), w);
}
DK_MAYBE_UNUSED static inline int64_t dk_unchecked_rem_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    int64_t aa = dk_sign_extend_i((uint64_t)a, w);
    int64_t bb = dk_sign_extend_i((uint64_t)b, w);
    return dk_sign_extend_i((uint64_t)(aa % bb), w);
}
DK_MAYBE_UNUSED static inline int64_t dk_unchecked_shl_i(int64_t a, int64_t count, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    uint64_t mask = dk_width_mask_u(w);
    uint32_t n = (uint32_t)((uint64_t)count & 63u);
    return dk_sign_extend_i((((uint64_t)a & mask) << n) & mask, w);
}
DK_MAYBE_UNUSED static inline int64_t dk_unchecked_shr_i(int64_t a, int64_t count, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    int64_t aa = dk_sign_extend_i((uint64_t)a, w);
    uint32_t n = (uint32_t)((uint64_t)count & 63u);
    if (aa >= 0) {
        return (int64_t)((uint64_t)aa >> n);
    }
    uint64_t out = ((uint64_t)aa) >> n;
    if (n > 0u) {
        out |= (UINT64_MAX << (64u - n));
    }
    return dk_sign_extend_i(out, w);
}
DK_MAYBE_UNUSED static inline int64_t dk_unchecked_neg_i(int64_t val, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    return dk_sign_extend_i((0ULL - (uint64_t)val) & dk_width_mask_u(w), w);
}

DK_MAYBE_UNUSED static inline bool dk_bit_index_unchecked_u(uint64_t val, uint64_t bit) {
    return ((val >> (uint32_t)(bit & 63u)) & 1ULL) != 0ULL;
}
DK_MAYBE_UNUSED static inline uint64_t dk_bit_slice_unchecked_u(uint64_t val, uint64_t hi, uint64_t lo) {
    uint64_t width = (hi - lo) + 1ULL;
    uint64_t mask = (width >= 64ULL) ? UINT64_MAX : ((1ULL << (uint32_t)width) - 1ULL);
    return (val >> (uint32_t)(lo & 63u)) & mask;
}

DK_MAYBE_UNUSED static inline int64_t dk_div_pow2_branchless_i(int64_t a, uint32_t k, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    int64_t v = dk_sign_extend_i((uint64_t)a, w);
    if (k == 0u) { return v; }
    if (k >= 64u) { return 0; }
    uint64_t sign_mask = 0ULL - (((uint64_t)v) >> 63u);
    uint64_t bias = sign_mask & ((1ULL << k) - 1ULL);
    uint64_t biased = (uint64_t)v + bias;
    uint64_t shifted = biased >> k;
    if ((biased >> 63u) != 0ULL) {
        shifted |= (UINT64_MAX << (64u - k));
    }
    return dk_sign_extend_i(shifted, w);
}
DK_MAYBE_UNUSED static inline int64_t dk_rem_pow2_branchless_i(int64_t a, uint32_t k, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    int64_t v = dk_sign_extend_i((uint64_t)a, w);
    if (k == 0u) { return 0; }
    if (k >= 64u) { return v; }
    int64_t q = dk_div_pow2_branchless_i(v, k, w);
    return dk_sign_extend_i((uint64_t)v - ((uint64_t)q << k), w);
}

DK_MAYBE_UNUSED static inline uint32_t dk_div_magic_u32(uint32_t n, uint64_t magic, uint32_t post_shift) {
    uint32_t t = (uint32_t)(((uint64_t)n * magic) >> 32u);
    return t >> (post_shift & 31u);
}
DK_MAYBE_UNUSED static inline uint32_t dk_div_magic_add_u32(uint32_t n, uint64_t magic, uint32_t post_shift) {
    uint32_t t = (uint32_t)(((uint64_t)n * (magic & 0xFFFFFFFFULL)) >> 32u);
    uint32_t sh = (post_shift > 0u) ? ((post_shift - 1u) & 31u) : 0u;
    return (t + ((n - t) >> 1u)) >> sh;
}
DK_MAYBE_UNUSED static inline uint32_t dk_rem_magic_u32(uint32_t n, uint32_t divisor, uint64_t magic, uint32_t post_shift) {
    uint32_t q = dk_div_magic_u32(n, magic, post_shift);
    return n - (q * divisor);
}
DK_MAYBE_UNUSED static inline uint32_t dk_rem_magic_add_u32(uint32_t n, uint32_t divisor, uint64_t magic, uint32_t post_shift) {
    uint32_t q = dk_div_magic_add_u32(n, magic, post_shift);
    return n - (q * divisor);
}

DK_MAYBE_UNUSED static inline uint64_t dk_superopt_bitor_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return ((a & mask) | (b & mask)) & mask;
}
DK_MAYBE_UNUSED static inline int64_t dk_superopt_bitor_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    return dk_sign_extend_i(((uint64_t)a | (uint64_t)b) & dk_width_mask_u(w), w);
}
DK_MAYBE_UNUSED static inline uint64_t dk_superopt_wrap_add_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    return ((a & mask) + (b & mask)) & mask;
}
DK_MAYBE_UNUSED static inline int64_t dk_superopt_wrap_add_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    return dk_sign_extend_i(((uint64_t)a + (uint64_t)b) & dk_width_mask_u(w), w);
}
DK_MAYBE_UNUSED static inline uint64_t dk_superopt_floor_avg_u(uint64_t a, uint64_t b, uint32_t bits) {
    uint64_t mask = dk_width_mask_u(bits);
    uint64_t aa = a & mask;
    uint64_t bb = b & mask;
    return ((aa & bb) + ((aa ^ bb) >> 1u)) & mask;
}
DK_MAYBE_UNUSED static inline int64_t dk_superopt_floor_avg_i(int64_t a, int64_t b, uint32_t bits) {
    uint32_t w = (bits == 0u || bits > 64u) ? 64u : bits;
    int64_t aa = dk_sign_extend_i((uint64_t)a, w);
    int64_t bb = dk_sign_extend_i((uint64_t)b, w);
    uint64_t x = (uint64_t)aa ^ (uint64_t)bb;
    uint64_t half = (x >> 1u) | ((x >> 63u) != 0ULL ? (1ULL << 63u) : 0ULL);
    uint64_t both = (uint64_t)aa & (uint64_t)bb;
    return dk_sign_extend_i((both + half) & dk_width_mask_u(w), w);
}

"#,
    );
}

