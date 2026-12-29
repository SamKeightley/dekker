#![forbid(unsafe_code)]

//! SSA Weakest-Precondition (WP) / DAG Path-Condition VC Generator (`P3.2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::ssa_cfg::{
    BlockId, SafetyCheckKind, SignedArithOp, SsaBinOp, SsaCheckSite, SsaExpr, SsaFnCfg, SsaInst,
    SsaSort, SsaTerminator, SsaUnOp, SsaVar, UnsignedArithOp,
};
use crate::tier0_bounds::{Tier0Reason, Tier0Report};
use crate::vc_kinds::{
    ArithWitnessMeta, GeneratedVc, KIND_BIT_BOUNDS, KIND_CALL_REQUIRES, KIND_DIV_BY_ZERO,
    KIND_LOOP_INVARIANT_ENTRY, KIND_LOOP_INVARIANT_STEP, KIND_NUMERIC_CONVERSION_RANGE,
    KIND_OVERFLOW_GUARD, KIND_SHIFT_BOUNDS, KIND_SLICE_BOUNDS, KIND_UNDERFLOW_GUARD,
    KIND_WIRE_BOUNDS,
};

pub fn generate_ssa_wp_vcs(cfg: &SsaFnCfg, tier0: &Tier0Report) -> Vec<GeneratedVc> {
    let index = CfgIndex::build(cfg);
    let mut out = Vec::new();
    for block in &cfg.blocks {
        for (idx, inst) in block.insts.iter().enumerate() {
            let SsaInst::Check(site) = inst else {
                continue;
            };
            if let Some(vc) = emit_check_vc(cfg, &index, tier0, block.id, idx, site) {
                out.push(vc);
            }
        }
    }
    out
}

struct CfgIndex {
    headers: BTreeSet<usize>,
    regions: BTreeMap<usize, BTreeSet<BlockId>>,
    region_prev_names: BTreeMap<usize, BTreeSet<String>>,
    vars: Vec<SsaVar>,
}

impl CfgIndex {
    fn build(cfg: &SsaFnCfg) -> Self {
        let mut headers = BTreeSet::new();
        let mut regions = BTreeMap::new();
        let mut region_prev_names = BTreeMap::new();
        let uninterp = uninterp_names(cfg);
        for block in &cfg.blocks {
            if is_loop_header(cfg, block.id) {
                let reg = loop_region(cfg, block.id);
                let prev_names = compute_region_prev_names(cfg, &reg, &uninterp);
                headers.insert(block.id.0);
                regions.insert(block.id.0, reg);
                region_prev_names.insert(block.id.0, prev_names);
            }
        }
        Self {
            headers,
            regions,
            region_prev_names,
            vars: cfg_vars(cfg),
        }
    }

    fn is_header(&self, b: BlockId) -> bool {
        self.headers.contains(&b.0)
    }

    fn region(&self, b: BlockId) -> &BTreeSet<BlockId> {
        self.regions.get(&b.0).unwrap_or(&EMPTY_REGION)
    }

    fn prev_names(&self, header: BlockId) -> &BTreeSet<String> {
        self.region_prev_names
            .get(&header.0)
            .unwrap_or(&EMPTY_NAMES)
    }

    fn prev_reach_name(&self, header: BlockId, b: BlockId) -> String {
        let count = self.regions.values().filter(|reg| reg.contains(&b)).count();
        if count <= 1 {
            format!("prev_reach_b{}", b.0)
        } else {
            format!("prev_reach_h{}_b{}", header.0, b.0)
        }
    }
}

static EMPTY_REGION: BTreeSet<BlockId> = BTreeSet::new();
static EMPTY_NAMES: BTreeSet<String> = BTreeSet::new();

fn compute_region_prev_names(
    cfg: &SsaFnCfg,
    region: &BTreeSet<BlockId>,
    uninterp: &BTreeMap<String, SsaSort>,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for &bid in region {
        let Some(block) = cfg.blocks.get(bid.0) else {
            continue;
        };
        for phi in &block.phis {
            let n = phi.dst.smt_name();
            names.insert(format!("len_{n}"));
            names.insert(format!("used_{n}"));
            names.insert(format!("cap_{n}"));
            names.insert(n);
        }
        for inst in &block.insts {
            if let SsaInst::Assign { dst, .. } = inst {
                let n = dst.smt_name();
                names.insert(format!("len_{n}"));
                names.insert(format!("used_{n}"));
                names.insert(format!("cap_{n}"));
                names.insert(n);
            }
        }
    }
    for name in uninterp.keys() {
        names.insert(name.clone());
    }
    names
}

#[derive(Default)]
struct ScriptEncoder {
    lia: bool,
    next_skolem: usize,
    skolem_decls: Vec<String>,
    aux_asserts: Vec<String>,
}

impl ScriptEncoder {
    fn new(lia: bool) -> Self {
        Self {
            lia,
            next_skolem: 0,
            skolem_decls: Vec::new(),
            aux_asserts: Vec::new(),
        }
    }

    fn fresh_lia_skolem(&mut self, tag: &str, sort: &SsaSort) -> String {
        let id = self.next_skolem;
        self.next_skolem += 1;
        let name = format!("__u_{tag}_{id}");
        if matches!(sort, SsaSort::Bool) {
            self.skolem_decls
                .push(format!("(declare-const {name} Bool)"));
        } else {
            self.skolem_decls
                .push(format!("(declare-const {name} Int)"));
            if let Some((lo, hi)) = sort.int_bounds() {
                self.aux_asserts
                    .push(format!("(assert (<= {} {name}))", fmt_int(lo)));
                self.aux_asserts
                    .push(format!("(assert (<= {name} {}))", fmt_int(hi)));
            }
        }
        name
    }

    fn fresh_bv_skolem(&mut self, tag: &str, bits: u32, is_bool: bool) -> String {
        let id = self.next_skolem;
        self.next_skolem += 1;
        let name = format!("__u_{tag}_{id}");
        if is_bool {
            self.skolem_decls
                .push(format!("(declare-const {name} Bool)"));
        } else {
            let w = bits.max(1);
            self.skolem_decls
                .push(format!("(declare-const {name} (_ BitVec {w}))"));
        }
        name
    }

    fn encode_bool(&mut self, expr: &SsaExpr) -> String {
        if self.lia {
            self.encode_lia_bool(expr)
        } else {
            self.encode_bv_bool(expr)
        }
    }

    fn encode_val_for_sort(&mut self, expr: &SsaExpr, sort: &SsaSort) -> String {
        if matches!(sort, SsaSort::Bool) {
            return self.encode_bool(expr);
        }
        if self.lia {
            let raw = self.encode_lia_int(expr);
            if let Some((dst_lo, dst_hi)) = sort.int_bounds() {
                let fits = match expr {
                    SsaExpr::IntConst(c) => *c >= dst_lo && *c <= dst_hi,
                    _ => expr
                        .sort()
                        .int_bounds()
                        .is_some_and(|(elo, ehi)| elo >= dst_lo && ehi <= dst_hi),
                };
                if !fits {
                    let k = self.fresh_lia_skolem("coerce", sort);
                    let lo_s = fmt_int(dst_lo);
                    let hi_s = fmt_int(dst_hi);
                    self.aux_asserts.push(format!(
                        "(assert (=> (and (<= {lo_s} {raw}) (<= {raw} {hi_s})) (= {k} {raw})))"
                    ));
                    return k;
                }
            }
            raw
        } else {
            self.encode_bv_val(expr, width_of(sort))
        }
    }

    fn encode_lia_bool(&mut self, expr: &SsaExpr) -> String {
        match expr {
            SsaExpr::BoolConst(true) => "true".into(),
            SsaExpr::BoolConst(false) => "false".into(),
            SsaExpr::Var(v) if matches!(v.sort, SsaSort::Bool) => v.smt_name(),
            SsaExpr::OldVar(n, SsaSort::Bool) => format!("old_{}", smt_id(n)),
            SsaExpr::Uninterp {
                tag,
                sort: SsaSort::Bool,
            } => format!("u_{}", smt_id(tag)),
            SsaExpr::Unary {
                op: SsaUnOp::Not,
                rhs,
                ..
            } => format!("(not {})", self.encode_lia_bool(rhs)),
            SsaExpr::Binary { op, lhs, rhs, .. } => match op {
                SsaBinOp::And => format!(
                    "(and {} {})",
                    self.encode_lia_bool(lhs),
                    self.encode_lia_bool(rhs)
                ),
                SsaBinOp::Or => format!(
                    "(or {} {})",
                    self.encode_lia_bool(lhs),
                    self.encode_lia_bool(rhs)
                ),
                SsaBinOp::Implies => format!(
                    "(=> {} {})",
                    self.encode_lia_bool(lhs),
                    self.encode_lia_bool(rhs)
                ),
                SsaBinOp::Eq | SsaBinOp::Ne
                    if matches!(lhs.sort(), SsaSort::Bool)
                        || matches!(rhs.sort(), SsaSort::Bool) =>
                {
                    let l = self.encode_lia_bool(lhs);
                    let r = self.encode_lia_bool(rhs);
                    if *op == SsaBinOp::Eq {
                        format!("(= {l} {r})")
                    } else {
                        format!("(not (= {l} {r}))")
                    }
                }
                SsaBinOp::Eq
                | SsaBinOp::Ne
                | SsaBinOp::Lt
                | SsaBinOp::Le
                | SsaBinOp::Gt
                | SsaBinOp::Ge => {
                    let l = self.encode_lia_int(lhs);
                    let r = self.encode_lia_int(rhs);
                    match op {
                        SsaBinOp::Eq => format!("(= {l} {r})"),
                        SsaBinOp::Ne => format!("(not (= {l} {r}))"),
                        SsaBinOp::Lt => format!("(< {l} {r})"),
                        SsaBinOp::Le => format!("(<= {l} {r})"),
                        SsaBinOp::Gt => format!("(> {l} {r})"),
                        SsaBinOp::Ge => format!("(>= {l} {r})"),
                        _ => unreachable!(),
                    }
                }
                _ => self.fresh_lia_skolem("bool", &SsaSort::Bool),
            },
            SsaExpr::Ite {
                cond,
                then_val,
                else_val,
                ..
            } => format!(
                "(ite {} {} {})",
                self.encode_lia_bool(cond),
                self.encode_lia_bool(then_val),
                self.encode_lia_bool(else_val)
            ),
            _ => self.fresh_lia_skolem("bool", &SsaSort::Bool),
        }
    }

    fn encode_lia_int(&mut self, expr: &SsaExpr) -> String {
        match expr {
            SsaExpr::IntConst(v) => fmt_int(*v),
            SsaExpr::Var(v) if !matches!(v.sort, SsaSort::Bool) => v.smt_name(),
            SsaExpr::SpanLen(v) => format!("len_{}", v.smt_name()),
            SsaExpr::ArenaUsed(v) => format!("used_{}", v.smt_name()),
            SsaExpr::ArenaCap(v) => format!("cap_{}", v.smt_name()),
            SsaExpr::OldVar(n, sort) if !matches!(sort, SsaSort::Bool) => {
                format!("old_{}", smt_id(n))
            }
            SsaExpr::Uninterp { tag, sort } if !matches!(sort, SsaSort::Bool) => {
                format!("u_{}", smt_id(tag))
            }
            SsaExpr::RegionMetric { region, metric } => {
                format!("m_{}_{}", smt_id(region), smt_id(metric))
            }
            SsaExpr::RegionSum { region, col, old } => format!(
                "{}_{}_{}",
                if *old { "oldsum" } else { "sum" },
                smt_id(region),
                smt_id(col)
            ),
            SsaExpr::Unary { op, rhs, sort } => match op {
                SsaUnOp::Neg => format!("(- {})", self.encode_lia_int(rhs)),
                SsaUnOp::BitNot | SsaUnOp::Not => self.fresh_lia_skolem("unop", sort),
            },
            SsaExpr::Binary { op, lhs, rhs, sort } => match op {
                SsaBinOp::Add => format!(
                    "(+ {} {})",
                    self.encode_lia_int(lhs),
                    self.encode_lia_int(rhs)
                ),
                SsaBinOp::Sub => format!(
                    "(- {} {})",
                    self.encode_lia_int(lhs),
                    self.encode_lia_int(rhs)
                ),
                SsaBinOp::Mul => {
                    if matches!(lhs.as_ref(), SsaExpr::IntConst(_))
                        || matches!(rhs.as_ref(), SsaExpr::IntConst(_))
                    {
                        format!(
                            "(* {} {})",
                            self.encode_lia_int(lhs),
                            self.encode_lia_int(rhs)
                        )
                    } else {
                        self.fresh_lia_skolem("mul", sort)
                    }
                }
                SsaBinOp::AddWrap | SsaBinOp::SubWrap => {
                    let l = self.encode_lia_int(lhs);
                    let r = self.encode_lia_int(rhs);
                    let k = self.fresh_lia_skolem("wrap", sort);
                    if let Some((lo, hi)) = sort.int_bounds() {
                        if let Some(span) = hi.checked_sub(lo).and_then(|d| d.checked_add(1)) {
                            let raw = if *op == SsaBinOp::AddWrap {
                                format!("(+ {l} {r})")
                            } else {
                                format!("(- {l} {r})")
                            };
                            let lo_s = fmt_int(lo);
                            let hi_s = fmt_int(hi);
                            let span_s = fmt_int(span);
                            self.aux_asserts.push(format!(
                                "(assert (=> (and (<= {lo_s} {l}) (<= {l} {hi_s}) (<= {lo_s} {r}) (<= {r} {hi_s})) (ite (< {raw} {lo_s}) (= {k} (+ {raw} {span_s})) (ite (> {raw} {hi_s}) (= {k} (- {raw} {span_s})) (= {k} {raw})))))"
                            ));
                        }
                    }
                    k
                }
                SsaBinOp::AddSat | SsaBinOp::SubSat => {
                    let l = self.encode_lia_int(lhs);
                    let r = self.encode_lia_int(rhs);
                    let k = self.fresh_lia_skolem("sat", sort);
                    if let Some((lo, hi)) = sort.int_bounds() {
                        let raw = if *op == SsaBinOp::AddSat {
                            format!("(+ {l} {r})")
                        } else {
                            format!("(- {l} {r})")
                        };
                        let lo_s = fmt_int(lo);
                        let hi_s = fmt_int(hi);
                        self.aux_asserts.push(format!(
                            "(assert (ite (< {raw} {lo_s}) (= {k} {lo_s}) (ite (> {raw} {hi_s}) (= {k} {hi_s}) (= {k} {raw}))))"
                        ));
                    }
                    k
                }
                SsaBinOp::MulWrap => {
                    if let (SsaExpr::IntConst(a), SsaExpr::IntConst(b), Some((lo, hi))) =
                        (lhs.as_ref(), rhs.as_ref(), sort.int_bounds())
                    {
                        if let (Some(prod), Some(span)) = (
                            a.checked_mul(*b),
                            hi.checked_sub(lo).and_then(|d| d.checked_add(1)),
                        ) {
                            let rem = (prod - lo).rem_euclid(span) + lo;
                            return fmt_int(rem);
                        }
                    }
                    self.fresh_lia_skolem("mulwrap", sort)
                }
                SsaBinOp::MulSat => {
                    if let (SsaExpr::IntConst(a), SsaExpr::IntConst(b), Some((lo, hi))) =
                        (lhs.as_ref(), rhs.as_ref(), sort.int_bounds())
                    {
                        if let Some(prod) = a.checked_mul(*b) {
                            return fmt_int(prod.clamp(lo, hi));
                        }
                    }
                    self.fresh_lia_skolem("mulsat", sort)
                }
                SsaBinOp::Div => {
                    if let (SsaExpr::IntConst(a), SsaExpr::IntConst(b)) =
                        (lhs.as_ref(), rhs.as_ref())
                    {
                        if *b != 0 {
                            if let Some(q) = a.checked_div(*b) {
                                return fmt_int(q);
                            }
                        }
                    }
                    self.fresh_lia_skolem("div", sort)
                }
                SsaBinOp::Rem => {
                    if let (SsaExpr::IntConst(a), SsaExpr::IntConst(b)) =
                        (lhs.as_ref(), rhs.as_ref())
                    {
                        if *b != 0 {
                            if let Some(r) = a.checked_rem(*b) {
                                return fmt_int(r);
                            }
                        }
                    }
                    self.fresh_lia_skolem("rem", sort)
                }
                _ => self.fresh_lia_skolem("expr", sort),
            },
            SsaExpr::Ite {
                cond,
                then_val,
                else_val,
                sort,
            } => {
                let c = self.encode_lia_bool(cond);
                let t = self.encode_lia_int(then_val);
                let e = self.encode_lia_int(else_val);
                let k = self.fresh_lia_skolem("ite", sort);
                self.aux_asserts
                    .push(format!("(assert (ite {c} (= {k} {t}) (= {k} {e})))"));
                k
            }
            SsaExpr::Conversion { to_sort, .. } => self.fresh_lia_skolem("conv", to_sort),
            other => self.fresh_lia_skolem("expr", &other.sort()),
        }
    }

    fn encode_bv_bool(&mut self, expr: &SsaExpr) -> String {
        match expr {
            SsaExpr::BoolConst(true) => "true".into(),
            SsaExpr::BoolConst(false) => "false".into(),
            SsaExpr::Var(v) if matches!(v.sort, SsaSort::Bool) => v.smt_name(),
            SsaExpr::OldVar(n, SsaSort::Bool) => format!("old_{}", smt_id(n)),
            SsaExpr::Uninterp {
                tag,
                sort: SsaSort::Bool,
            } => format!("u_{}", smt_id(tag)),
            SsaExpr::Unary {
                op: SsaUnOp::Not,
                rhs,
                ..
            } => format!("(not {})", self.encode_bv_bool(rhs)),
            SsaExpr::Binary { op, lhs, rhs, .. } => match op {
                SsaBinOp::And => format!(
                    "(and {} {})",
                    self.encode_bv_bool(lhs),
                    self.encode_bv_bool(rhs)
                ),
                SsaBinOp::Or => format!(
                    "(or {} {})",
                    self.encode_bv_bool(lhs),
                    self.encode_bv_bool(rhs)
                ),
                SsaBinOp::Implies => format!(
                    "(=> {} {})",
                    self.encode_bv_bool(lhs),
                    self.encode_bv_bool(rhs)
                ),
                SsaBinOp::Eq | SsaBinOp::Ne
                    if matches!(lhs.sort(), SsaSort::Bool)
                        || matches!(rhs.sort(), SsaSort::Bool) =>
                {
                    let l = self.encode_bv_bool(lhs);
                    let r = self.encode_bv_bool(rhs);
                    if *op == SsaBinOp::Eq {
                        format!("(= {l} {r})")
                    } else {
                        format!("(not (= {l} {r}))")
                    }
                }
                SsaBinOp::Eq
                | SsaBinOp::Ne
                | SsaBinOp::Lt
                | SsaBinOp::Le
                | SsaBinOp::Gt
                | SsaBinOp::Ge => {
                    let cmp_w = infer_bv_width_opt(lhs)
                        .into_iter()
                        .chain(infer_bv_width_opt(rhs))
                        .max()
                        .unwrap_or(64)
                        .max(1);
                    let signed = pair_is_signed(lhs, rhs);
                    let l = self.encode_bv_val(lhs, cmp_w);
                    let r = self.encode_bv_val(rhs, cmp_w);
                    match (op, signed) {
                        (SsaBinOp::Eq, _) => format!("(= {l} {r})"),
                        (SsaBinOp::Ne, _) => format!("(not (= {l} {r}))"),
                        (SsaBinOp::Lt, true) => format!("(bvslt {l} {r})"),
                        (SsaBinOp::Lt, false) => format!("(bvult {l} {r})"),
                        (SsaBinOp::Le, true) => format!("(bvsle {l} {r})"),
                        (SsaBinOp::Le, false) => format!("(bvule {l} {r})"),
                        (SsaBinOp::Gt, true) => format!("(bvsgt {l} {r})"),
                        (SsaBinOp::Gt, false) => format!("(bvugt {l} {r})"),
                        (SsaBinOp::Ge, true) => format!("(bvsge {l} {r})"),
                        (SsaBinOp::Ge, false) => format!("(bvuge {l} {r})"),
                        _ => unreachable!(),
                    }
                }
                _ => self.fresh_bv_skolem("bool", 1, true),
            },
            SsaExpr::Ite {
                cond,
                then_val,
                else_val,
                ..
            } => format!(
                "(ite {} {} {})",
                self.encode_bv_bool(cond),
                self.encode_bv_bool(then_val),
                self.encode_bv_bool(else_val)
            ),
            _ => self.fresh_bv_skolem("bool", 1, true),
        }
    }

    fn encode_bv_val(&mut self, expr: &SsaExpr, target_bits: u32) -> String {
        let target_bits = target_bits.max(1);
        if let SsaSort::Int {
            signed: own_signed,
            bits: own_bits,
        } = expr.sort()
        {
            if own_bits > 0 && own_bits != target_bits {
                let inner = self.encode_bv_exact(expr, own_bits);
                return bv_resize(&inner, own_bits, target_bits, own_signed);
            }
        }
        self.encode_bv_exact(expr, target_bits)
    }

    fn encode_bv_exact(&mut self, expr: &SsaExpr, bits: u32) -> String {
        let bits = bits.max(1);
        match expr {
            SsaExpr::IntConst(v) => bv_int_const(bits, *v),
            SsaExpr::Var(v) if !matches!(v.sort, SsaSort::Bool) => bv_resize(
                &v.smt_name(),
                width_of(&v.sort),
                bits,
                sort_is_signed(&v.sort),
            ),
            SsaExpr::OldVar(n, sort) if !matches!(sort, SsaSort::Bool) => bv_resize(
                &format!("old_{}", smt_id(n)),
                width_of(sort),
                bits,
                sort_is_signed(sort),
            ),
            SsaExpr::SpanLen(v) => bv_resize(&format!("len_{}", v.smt_name()), 32, bits, false),
            SsaExpr::ArenaUsed(v) => bv_resize(&format!("used_{}", v.smt_name()), 32, bits, false),
            SsaExpr::ArenaCap(v) => bv_resize(&format!("cap_{}", v.smt_name()), 32, bits, false),
            SsaExpr::RegionMetric { region, metric } => bv_resize(
                &format!("m_{}_{}", smt_id(region), smt_id(metric)),
                64,
                bits,
                false,
            ),
            SsaExpr::RegionSum { region, col, old } => bv_resize(
                &format!(
                    "{}_{}_{}",
                    if *old { "oldsum" } else { "sum" },
                    smt_id(region),
                    smt_id(col)
                ),
                64,
                bits,
                true,
            ),
            SsaExpr::Uninterp { tag, sort } if !matches!(sort, SsaSort::Bool) => bv_resize(
                &format!("u_{}", smt_id(tag)),
                width_of(sort),
                bits,
                sort_is_signed(sort),
            ),
            SsaExpr::Unary { op, rhs, .. } => match op {
                SsaUnOp::Neg => format!("(bvneg {})", self.encode_bv_val(rhs, bits)),
                SsaUnOp::BitNot => format!("(bvnot {})", self.encode_bv_val(rhs, bits)),
                SsaUnOp::Not => self.fresh_bv_skolem("unop", bits, false),
            },
            SsaExpr::Binary { op, lhs, rhs, sort } => {
                let signed =
                    expr_explicit_signedness(expr).unwrap_or_else(|| pair_is_signed(lhs, rhs));
                let l = self.encode_bv_val(lhs, bits);
                let r = self.encode_bv_val(rhs, bits);
                match op {
                    SsaBinOp::Add | SsaBinOp::AddWrap => format!("(bvadd {l} {r})"),
                    SsaBinOp::Sub | SsaBinOp::SubWrap => format!("(bvsub {l} {r})"),
                    SsaBinOp::Mul | SsaBinOp::MulWrap => format!("(bvmul {l} {r})"),
                    SsaBinOp::AddSat => encode_bv_add_sat(&l, &r, bits, signed),
                    SsaBinOp::SubSat => encode_bv_sub_sat(&l, &r, bits, signed),
                    SsaBinOp::MulSat => {
                        if bits <= 64 {
                            encode_bv_mul_sat(&l, &r, bits, signed)
                        } else {
                            self.fresh_bv_skolem("mulsat", bits, false)
                        }
                    }
                    SsaBinOp::Div => {
                        if signed {
                            format!("(bvsdiv {l} {r})")
                        } else {
                            format!("(bvudiv {l} {r})")
                        }
                    }
                    SsaBinOp::Rem => {
                        if signed {
                            format!("(bvsrem {l} {r})")
                        } else {
                            format!("(bvurem {l} {r})")
                        }
                    }
                    SsaBinOp::BitAnd => format!("(bvand {l} {r})"),
                    SsaBinOp::BitOr => format!("(bvor {l} {r})"),
                    SsaBinOp::BitXor => format!("(bvxor {l} {r})"),
                    SsaBinOp::Shl => format!("(bvshl {l} {r})"),
                    SsaBinOp::Shr => {
                        if expr_is_signed(lhs) {
                            format!("(bvashr {l} {r})")
                        } else {
                            format!("(bvlshr {l} {r})")
                        }
                    }
                    _ => {
                        let _ = sort;
                        self.fresh_bv_skolem("binop", bits, false)
                    }
                }
            }
            SsaExpr::Ite {
                cond,
                then_val,
                else_val,
                ..
            } => format!(
                "(ite {} {} {})",
                self.encode_bv_bool(cond),
                self.encode_bv_val(then_val, bits),
                self.encode_bv_val(else_val, bits)
            ),
            SsaExpr::Conversion { .. } => self.fresh_bv_skolem("conv", bits, false),
            _ => self.fresh_bv_skolem("expr", bits, false),
        }
    }
}

fn encode_bv_add_sat(l: &str, r: &str, bits: u32, signed: bool) -> String {
    if signed && bits < 128 {
        let sum = format!("(bvadd ((_ sign_extend 1) {l}) ((_ sign_extend 1) {r}))");
        let min_ext = bv_min_ext(bits);
        let max_ext = bv_max_ext(bits);
        let min_v = bv_min(bits);
        let max_v = bv_max(bits, true);
        format!(
            "(ite (bvslt {sum} {min_ext}) {min_v} (ite (bvsgt {sum} {max_ext}) {max_v} (bvadd {l} {r})))"
        )
    } else {
        let max_v = bv_max(bits, false);
        format!("(ite (bvult (bvadd {l} {r}) {l}) {max_v} (bvadd {l} {r}))")
    }
}

fn encode_bv_sub_sat(l: &str, r: &str, bits: u32, signed: bool) -> String {
    if signed && bits < 128 {
        let diff = format!("(bvsub ((_ sign_extend 1) {l}) ((_ sign_extend 1) {r}))");
        let min_ext = bv_min_ext(bits);
        let max_ext = bv_max_ext(bits);
        let min_v = bv_min(bits);
        let max_v = bv_max(bits, true);
        format!(
            "(ite (bvslt {diff} {min_ext}) {min_v} (ite (bvsgt {diff} {max_ext}) {max_v} (bvsub {l} {r})))"
        )
    } else {
        let zero = bv_zero(bits);
        format!("(ite (bvult {l} {r}) {zero} (bvsub {l} {r}))")
    }
}

fn encode_bv_mul_sat(l: &str, r: &str, bits: u32, signed: bool) -> String {
    if signed {
        let prod = format!("(bvmul ((_ sign_extend {bits}) {l}) ((_ sign_extend {bits}) {r}))");
        let min_v = bv_min(bits);
        let max_v = bv_max(bits, true);
        let min_ext = format!("((_ sign_extend {bits}) {min_v})");
        let max_ext = format!("((_ sign_extend {bits}) {max_v})");
        format!(
            "(ite (bvslt {prod} {min_ext}) {min_v} (ite (bvsgt {prod} {max_ext}) {max_v} (bvmul {l} {r})))"
        )
    } else {
        let prod = format!("(bvmul ((_ zero_extend {bits}) {l}) ((_ zero_extend {bits}) {r}))");
        let max_v = bv_max(bits, false);
        let max_ext = format!("((_ zero_extend {bits}) {max_v})");
        format!("(ite (bvugt {prod} {max_ext}) {max_v} (bvmul {l} {r}))")
    }
}

fn emit_check_vc(
    cfg: &SsaFnCfg,
    index: &CfgIndex,
    tier0: &Tier0Report,
    bb: BlockId,
    idx: usize,
    site: &SsaCheckSite,
) -> Option<GeneratedVc> {
    let algebraic = matches!(
        tier0.discharged.get(&(bb, idx)),
        Some(Tier0Reason::AlgebraicDivGuardedMul)
    );
    let (kind, bits, signed) = kind_and_width(&site.kind);
    let use_lia = algebraic
        || matches!(
            site.kind,
            SafetyCheckKind::ProvenConversion { .. }
                | SafetyCheckKind::CallRequires
                | SafetyCheckKind::LoopInvariant { .. }
        );
    let mut smt = String::new();
    let _ = writeln!(
        smt,
        "; Dekker VC: {} in `{}` (`{}`)",
        kind,
        sanitize(&cfg.subject),
        sanitize(&site.source_expr)
    );
    if use_lia {
        smt.push_str("(set-logic QF_LIA)\n");
    } else {
        smt.push_str("(set-logic QF_BV)\n");
    }
    let mut enc = ScriptEncoder::new(use_lia);
    let mut body = String::new();
    encode_cfg(cfg, index, bb, idx, &mut enc, &mut body);
    if matches!(site.kind, SafetyCheckKind::LoopInvariant { step: false }) {
        for block in &cfg.blocks {
            if index.is_header(block.id) {
                let _ = writeln!(body, "(assert (not loop_back_b{}))", block.id.0);
            }
        }
    }
    for g in &site.inline_guard {
        let g_enc = enc.encode_bool(g);
        let _ = writeln!(body, "(assert {g_enc})");
    }
    if matches!(
        site.kind,
        SafetyCheckKind::CallRequires | SafetyCheckKind::LoopInvariant { .. }
    ) {
        let lhs_enc = enc.encode_bool(&site.lhs);
        for aux in &enc.aux_asserts {
            let _ = writeln!(body, "{aux}");
        }
        body.push_str("(declare-const lhs Bool)\n");
        let _ = writeln!(body, "(assert (= lhs {lhs_enc}))");
        body.push_str("(assert (not lhs))\n");
        body.push_str("(check-sat)\n");
        declare_used_vars(cfg, index, &body, &enc.skolem_decls, &mut smt, use_lia);
        smt.push_str(&body);
        return Some(GeneratedVc {
            subject: cfg.subject.clone(),
            kind: match site.kind {
                SafetyCheckKind::LoopInvariant { step: false } => {
                    KIND_LOOP_INVARIANT_ENTRY.to_string()
                }
                SafetyCheckKind::LoopInvariant { step: true } => {
                    KIND_LOOP_INVARIANT_STEP.to_string()
                }
                _ => KIND_CALL_REQUIRES.to_string(),
            },
            expr: site.source_expr.clone(),
            smt2: smt,
            fallback_smt2: None,
            dev_trappable: false,
            tier0_discharged: false,
            expr_id: site.expr_id,
            stmt_id: site.stmt_id,
            fallback_cex: None,
            arith_witness_meta: None,
        });
    }
    if use_lia {
        let lhs_enc = enc.encode_lia_int(&site.lhs);
        let rhs_enc = site.rhs.as_ref().map(|r| enc.encode_lia_int(r));
        let extra_enc = site.extra.as_ref().map(|e| enc.encode_lia_int(e));
        for aux in &enc.aux_asserts {
            let _ = writeln!(body, "{aux}");
        }
        body.push_str("(declare-const lhs Int)\n");
        let _ = writeln!(body, "(assert (= lhs {lhs_enc}))");
        if let Some(r_enc) = rhs_enc {
            body.push_str("(declare-const rhs Int)\n");
            let _ = writeln!(body, "(assert (= rhs {r_enc}))");
        }
        encode_lia_goal(site, algebraic, extra_enc.as_deref(), &mut body);
    } else {
        let w = if matches!(
            site.kind,
            SafetyCheckKind::SliceBounds { .. } | SafetyCheckKind::WireBounds { .. }
        ) {
            infer_bv_width(&site.lhs)
                .max(site.rhs.as_ref().map(infer_bv_width).unwrap_or(32))
                .max(site.extra.as_ref().map(infer_bv_width).unwrap_or(32))
                .max(32)
        } else {
            bits.max(1)
        };
        let lhs_enc = enc.encode_bv_val(&site.lhs, w);
        let rhs_enc = site.rhs.as_ref().map(|r| enc.encode_bv_val(r, w));
        let extra_enc = site.extra.as_ref().map(|e| enc.encode_bv_val(e, w));
        for aux in &enc.aux_asserts {
            let _ = writeln!(body, "{aux}");
        }
        let _ = writeln!(body, "(declare-const lhs (_ BitVec {w}))");
        let _ = writeln!(body, "(assert (= lhs {lhs_enc}))");
        if let Some(r_enc) = rhs_enc {
            let _ = writeln!(body, "(declare-const rhs (_ BitVec {w}))");
            let _ = writeln!(body, "(assert (= rhs {r_enc}))");
        }
        encode_bv_goal(site, w, extra_enc.as_deref(), &mut body);
    }
    body.push_str("(check-sat)\n");
    declare_used_vars(cfg, index, &body, &enc.skolem_decls, &mut smt, use_lia);
    smt.push_str(&body);
    Some(GeneratedVc {
        subject: cfg.subject.clone(),
        kind: kind.to_string(),
        expr: site.source_expr.clone(),
        smt2: smt,
        fallback_smt2: None,
        dev_trappable: true,
        tier0_discharged: algebraic || tier0.discharged.contains_key(&(bb, idx)),
        expr_id: site.expr_id,
        stmt_id: site.stmt_id,
        fallback_cex: None,
        arith_witness_meta: Some(ArithWitnessMeta {
            lhs_smt_var: "lhs".into(),
            rhs_smt_var: site.rhs.as_ref().map(|_| "rhs".into()),
            signed,
            bits,
        }),
    })
}

fn kind_and_width(kind: &SafetyCheckKind) -> (&'static str, u32, bool) {
    match kind {
        SafetyCheckKind::UnsignedUnderflow { bits } => (KIND_UNDERFLOW_GUARD, *bits, false),
        SafetyCheckKind::UnsignedOverflow { bits, .. }
        | SafetyCheckKind::SignedOverflow { bits, .. } => (
            KIND_OVERFLOW_GUARD,
            *bits,
            matches!(kind, SafetyCheckKind::SignedOverflow { .. }),
        ),
        SafetyCheckKind::DivByZero { signed, bits, .. } => (KIND_DIV_BY_ZERO, *bits, *signed),
        SafetyCheckKind::ShiftWidth { signed, bits, .. }
        | SafetyCheckKind::ShiftOverflow { signed, bits } => (KIND_SHIFT_BOUNDS, *bits, *signed),
        SafetyCheckKind::ProvenConversion { .. } => (KIND_NUMERIC_CONVERSION_RANGE, 64, true),
        SafetyCheckKind::SliceBounds { .. } => (KIND_SLICE_BOUNDS, 64, false),
        SafetyCheckKind::BitBounds { bits, .. } => (KIND_BIT_BOUNDS, *bits, false),
        SafetyCheckKind::WireBounds { .. } => (KIND_WIRE_BOUNDS, 64, false),
        SafetyCheckKind::CallRequires => (KIND_CALL_REQUIRES, 64, false),
        SafetyCheckKind::LoopInvariant { step: false } => (KIND_LOOP_INVARIANT_ENTRY, 64, false),
        SafetyCheckKind::LoopInvariant { step: true } => (KIND_LOOP_INVARIANT_STEP, 64, false),
    }
}

fn smt_mentions(body: &str, name: &str) -> bool {
    let bytes = body.as_bytes();
    let needle = name.as_bytes();
    let mut start = 0;
    while let Some(rel) = body[start..].find(name) {
        let i = start + rel;
        let before_ok = i == 0 || !is_smt_ident_byte(bytes[i - 1]);
        let after = i + needle.len();
        let after_ok = after >= bytes.len() || !is_smt_ident_byte(bytes[after]);
        if before_ok && after_ok {
            return true;
        }
        start = i + 1;
    }
    false
}

fn is_smt_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn declare_used_vars(
    cfg: &SsaFnCfg,
    index: &CfgIndex,
    body: &str,
    skolem_decls: &[String],
    smt: &mut String,
    lia: bool,
) {
    let mut declared = String::new();
    declare_vars(cfg, index, &mut declared, lia);
    for line in declared.lines() {
        let name = line
            .strip_prefix("(declare-const ")
            .and_then(|rest| rest.split_whitespace().next());
        if let Some(name) = name {
            if name == "lhs" || name == "rhs" || smt_mentions(body, name) {
                let _ = writeln!(smt, "{line}");
            }
            continue;
        }
        let mut keep = false;
        for token in line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if token.is_empty() || token.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            if matches!(token, "assert" | "and" | "or" | "not" | "bvule" | "bvuge") {
                continue;
            }
            if smt_mentions(body, token) {
                keep = true;
                break;
            }
        }
        if keep {
            let _ = writeln!(smt, "{line}");
        }
    }
    for decl in skolem_decls {
        let _ = writeln!(smt, "{decl}");
    }
}

fn declare_vars(cfg: &SsaFnCfg, index: &CfgIndex, smt: &mut String, lia: bool) {
    let mut seen = BTreeSet::new();
    for (_, var) in &cfg.param_vars {
        seen.insert(var.smt_name());
        declare_one(smt, &var.smt_name(), &var.sort, lia);
        if matches!(var.sort, SsaSort::Span { .. } | SsaSort::Arena) {
            for prefix in [
                "len_",
                "prev_len_",
                "used_",
                "prev_used_",
                "cap_",
                "prev_cap_",
            ] {
                let m = format!("{prefix}{}", var.smt_name());
                if seen.insert(m.clone()) {
                    declare_nonneg_metric(smt, &m, lia);
                }
            }
        }
    }
    for block in &cfg.blocks {
        for phi in &block.phis {
            if seen.insert(phi.dst.smt_name()) {
                declare_one(smt, &phi.dst.smt_name(), &phi.dst.sort, lia);
            }
        }
        for inst in &block.insts {
            if let SsaInst::Assign { dst, .. } = inst {
                if seen.insert(dst.smt_name()) {
                    declare_one(smt, &dst.smt_name(), &dst.sort, lia);
                }
                if matches!(dst.sort, SsaSort::Span { .. } | SsaSort::Arena) {
                    for prefix in [
                        "len_",
                        "prev_len_",
                        "used_",
                        "prev_used_",
                        "cap_",
                        "prev_cap_",
                    ] {
                        let m = format!("{prefix}{}", dst.smt_name());
                        if seen.insert(m.clone()) {
                            declare_nonneg_metric(smt, &m, lia);
                        }
                    }
                }
            }
        }
        let reach = format!("reach_b{}", block.id.0);
        if seen.insert(reach.clone()) {
            let _ = writeln!(smt, "(declare-const {reach} Bool)");
        }
        if index.is_header(block.id) {
            let lb = format!("loop_back_b{}", block.id.0);
            if seen.insert(lb.clone()) {
                let _ = writeln!(smt, "(declare-const {lb} Bool)");
            }
            for &rb in index.region(block.id) {
                let pr = index.prev_reach_name(block.id, rb);
                if seen.insert(pr.clone()) {
                    let _ = writeln!(smt, "(declare-const {pr} Bool)");
                }
            }
        }
    }
    for var in &index.vars {
        if seen.insert(var.smt_name()) {
            declare_one(smt, &var.smt_name(), &var.sort, lia);
        }
        let prev = format!("prev_{}", var.smt_name());
        if seen.insert(prev.clone()) {
            declare_one(smt, &prev, &var.sort, lia);
        }
        if matches!(var.sort, SsaSort::Span { .. } | SsaSort::Arena) {
            for prefix in [
                "len_",
                "prev_len_",
                "used_",
                "prev_used_",
                "cap_",
                "prev_cap_",
            ] {
                let m = format!("{prefix}{}", var.smt_name());
                if seen.insert(m.clone()) {
                    declare_nonneg_metric(smt, &m, lia);
                }
            }
        }
    }
    for (name, sort) in uninterp_names(cfg) {
        for decl in [name.clone(), format!("prev_{name}")] {
            if seen.insert(decl.clone()) {
                if matches!(sort, SsaSort::Bool) {
                    let _ = writeln!(smt, "(declare-const {decl} Bool)");
                } else if lia {
                    let _ = writeln!(smt, "(declare-const {decl} Int)");
                } else {
                    let bits =
                        if decl.contains("len_") || decl.contains("used_") || decl.contains("cap_")
                        {
                            32
                        } else {
                            match sort {
                                SsaSort::Int { bits, .. } => bits,
                                _ => 64,
                            }
                        };
                    let _ = writeln!(smt, "(declare-const {decl} (_ BitVec {bits}))");
                }
            }
        }
    }
}

fn cfg_vars(cfg: &SsaFnCfg) -> Vec<SsaVar> {
    let mut vars = Vec::new();
    fn walk(expr: &SsaExpr, vars: &mut Vec<SsaVar>) {
        match expr {
            SsaExpr::Var(v)
            | SsaExpr::SpanLen(v)
            | SsaExpr::ArenaUsed(v)
            | SsaExpr::ArenaCap(v) => {
                vars.push(v.clone());
            }
            SsaExpr::Unary { rhs, .. } => walk(rhs, vars),
            SsaExpr::Binary { lhs, rhs, .. } => {
                walk(lhs, vars);
                walk(rhs, vars);
            }
            SsaExpr::Ite {
                cond,
                then_val,
                else_val,
                ..
            } => {
                walk(cond, vars);
                walk(then_val, vars);
                walk(else_val, vars);
            }
            SsaExpr::Conversion { src, .. } => walk(src, vars),
            _ => {}
        }
    }
    for (_, var) in &cfg.param_vars {
        vars.push(var.clone());
    }
    for block in &cfg.blocks {
        for phi in &block.phis {
            vars.push(phi.dst.clone());
            for (_, expr) in &phi.incoming {
                walk(expr, &mut vars);
            }
        }
        for inst in &block.insts {
            match inst {
                SsaInst::Assign { dst, val } => {
                    vars.push(dst.clone());
                    walk(val, &mut vars);
                }
                SsaInst::Assume { pred, .. } => walk(pred, &mut vars),
                SsaInst::Check(site) => {
                    walk(&site.lhs, &mut vars);
                    if let Some(rhs) = &site.rhs {
                        walk(rhs, &mut vars);
                    }
                    if let Some(extra) = &site.extra {
                        walk(extra, &mut vars);
                    }
                    for g in &site.inline_guard {
                        walk(g, &mut vars);
                    }
                }
            }
        }
        match &block.term {
            SsaTerminator::Branch { cond, .. } => walk(cond, &mut vars),
            SsaTerminator::Return { val: Some(v), .. } => walk(v, &mut vars),
            _ => {}
        }
    }
    vars
}

fn uninterp_names(cfg: &SsaFnCfg) -> BTreeMap<String, SsaSort> {
    let mut names = BTreeMap::new();
    fn walk(expr: &SsaExpr, names: &mut BTreeMap<String, SsaSort>) {
        match expr {
            SsaExpr::OldVar(n, sort) => {
                names.insert(format!("old_{}", smt_id(n)), sort.clone());
            }
            SsaExpr::Uninterp { tag, sort } => {
                names.insert(format!("u_{}", smt_id(tag)), sort.clone());
            }
            SsaExpr::RegionMetric { region, metric } => {
                names.insert(
                    format!("m_{}_{}", smt_id(region), smt_id(metric)),
                    SsaSort::UnboundedInt,
                );
            }
            SsaExpr::RegionSum { region, col, old } => {
                names.insert(
                    format!(
                        "{}_{}_{}",
                        if *old { "oldsum" } else { "sum" },
                        smt_id(region),
                        smt_id(col)
                    ),
                    SsaSort::UnboundedInt,
                );
            }
            SsaExpr::ArenaUsed(v) => {
                names.insert(format!("used_{}", v.smt_name()), SsaSort::UnboundedInt);
            }
            SsaExpr::ArenaCap(v) => {
                names.insert(format!("cap_{}", v.smt_name()), SsaSort::UnboundedInt);
            }
            SsaExpr::Unary { rhs, .. } => walk(rhs, names),
            SsaExpr::Binary { lhs, rhs, .. } => {
                walk(lhs, names);
                walk(rhs, names);
            }
            SsaExpr::Ite {
                cond,
                then_val,
                else_val,
                ..
            } => {
                walk(cond, names);
                walk(then_val, names);
                walk(else_val, names);
            }
            SsaExpr::Conversion { src, .. } => walk(src, names),
            _ => {}
        }
    }
    for block in &cfg.blocks {
        for phi in &block.phis {
            for (_, expr) in &phi.incoming {
                walk(expr, &mut names);
            }
        }
        for inst in &block.insts {
            match inst {
                SsaInst::Assign { val, .. } => walk(val, &mut names),
                SsaInst::Assume { pred, .. } => walk(pred, &mut names),
                SsaInst::Check(site) => {
                    walk(&site.lhs, &mut names);
                    if let Some(rhs) = &site.rhs {
                        walk(rhs, &mut names);
                    }
                    if let Some(extra) = &site.extra {
                        walk(extra, &mut names);
                    }
                    for g in &site.inline_guard {
                        walk(g, &mut names);
                    }
                }
            }
        }
        if let SsaTerminator::Branch { cond, .. } = &block.term {
            walk(cond, &mut names);
        }
    }
    names
}

fn smt_id(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "anon".into()
    } else {
        out
    }
}

fn declare_nonneg_metric(smt: &mut String, name: &str, lia: bool) {
    if lia {
        let _ = writeln!(smt, "(declare-const {name} Int)");
        let _ = writeln!(smt, "(assert (>= {name} 0))");
    } else {
        let _ = writeln!(smt, "(declare-const {name} (_ BitVec 32))");
    }
}

fn declare_one(smt: &mut String, name: &str, sort: &SsaSort, lia: bool) {
    if matches!(sort, SsaSort::Bool) {
        let _ = writeln!(smt, "(declare-const {name} Bool)");
        return;
    }
    if lia {
        let _ = writeln!(smt, "(declare-const {name} Int)");
        if let Some((lo, hi)) = sort.int_bounds() {
            let _ = writeln!(smt, "(assert (<= {} {name}))", fmt_int(lo));
            let _ = writeln!(smt, "(assert (<= {name} {}))", fmt_int(hi));
        }
    } else {
        let bits = match sort {
            SsaSort::Int { bits, .. } => *bits,
            _ => 64,
        };
        let _ = writeln!(smt, "(declare-const {name} (_ BitVec {bits}))");
    }
}

fn encode_cfg(
    cfg: &SsaFnCfg,
    index: &CfgIndex,
    target: BlockId,
    target_idx: usize,
    enc: &mut ScriptEncoder,
    smt: &mut String,
) {
    let ancestors = ancestors(cfg, target);
    let _ = writeln!(smt, "(assert reach_b{})", cfg.entry.0);
    for &b in &ancestors {
        if b == cfg.entry {
            continue;
        }
        let mut disj = Vec::new();
        for pred in preds_of(cfg, b) {
            if is_back_edge(cfg, pred, b) {
                continue;
            }
            if ancestors.contains(&pred) {
                disj.push(format!(
                    "(and reach_b{} {})",
                    pred.0,
                    edge_cond(cfg, pred, b, enc)
                ));
            }
        }
        let entered = disj.clone();
        if index.is_header(b) && index.region(b).contains(&target) {
            disj.push(format!("loop_back_b{}", b.0));
        }
        if disj.is_empty() {
            let _ = writeln!(smt, "(assert (not reach_b{}))", b.0);
        } else {
            let _ = writeln!(smt, "(assert (= reach_b{} (or {})))", b.0, disj.join(" "));
        }
        if index.is_header(b) && index.region(b).contains(&target) && !entered.is_empty() {
            let _ = writeln!(
                smt,
                "(assert (=> loop_back_b{} (or {})))",
                b.0,
                entered.join(" ")
            );
        }
    }
    for &b in &ancestors {
        let Some(block) = cfg.blocks.get(b.0) else {
            continue;
        };
        for phi in &block.phis {
            for (pred, expr) in &phi.incoming {
                if index.is_header(b)
                    && is_back_edge(cfg, *pred, b)
                    && index.region(b).contains(&target)
                {
                    let prev_names = index.prev_names(b);
                    let aux_start = enc.aux_asserts.len();
                    let incoming = enc.encode_val_for_sort(expr, &phi.dst.sort);
                    prevify_aux_slice(&mut enc.aux_asserts[aux_start..], prev_names);
                    let prev_cond = prev_edge_cond(cfg, *pred, b, prev_names, enc);
                    let prev_reach = index.prev_reach_name(b, *pred);
                    let _ = writeln!(
                        smt,
                        "(assert (=> (and loop_back_b{} {prev_reach} {prev_cond}) (= {} {})))",
                        b.0,
                        phi.dst.smt_name(),
                        prevify(&incoming, prev_names)
                    );
                } else if ancestors.contains(pred) {
                    let visit = if index.is_header(b) && index.region(b).contains(&target) {
                        format!("(not loop_back_b{})", b.0)
                    } else {
                        "true".into()
                    };
                    let e_cond = edge_cond(cfg, *pred, b, enc);
                    let val_enc = enc.encode_val_for_sort(expr, &phi.dst.sort);
                    let _ = writeln!(
                        smt,
                        "(assert (=> (and reach_b{} {e_cond} {visit}) (= {} {val_enc})))",
                        pred.0,
                        phi.dst.smt_name(),
                    );
                }
            }
        }
        let limit = if b == target {
            target_idx
        } else {
            block.insts.len()
        };
        for inst in block.insts.iter().take(limit) {
            match inst {
                SsaInst::Assign { dst, val } => {
                    let val_enc = enc.encode_val_for_sort(val, &dst.sort);
                    let _ = writeln!(
                        smt,
                        "(assert (=> reach_b{} (= {} {val_enc})))",
                        b.0,
                        dst.smt_name(),
                    );
                }
                SsaInst::Assume { pred, .. } => {
                    let pred_enc = enc.encode_bool(pred);
                    let _ = writeln!(smt, "(assert (=> reach_b{} {pred_enc}))", b.0);
                }
                SsaInst::Check(_) => {}
            }
        }
    }
    for &b in &ancestors {
        if index.is_header(b) && index.region(b).contains(&target) {
            encode_prev_loop(cfg, index, b, enc, smt);
        }
    }
    let _ = writeln!(smt, "(assert reach_b{})", target.0);
}

fn prevify_aux_slice(aux: &mut [String], prev_names: &BTreeSet<String>) {
    for item in aux {
        *item = prevify(item, prev_names);
    }
}

fn encode_prev_loop(
    cfg: &SsaFnCfg,
    index: &CfgIndex,
    header: BlockId,
    enc: &mut ScriptEncoder,
    smt: &mut String,
) {
    let region = index.region(header);
    let prev_names = index.prev_names(header);
    let header_pr = index.prev_reach_name(header, header);
    let _ = writeln!(smt, "(assert (= {header_pr} loop_back_b{}))", header.0);

    // 1. Per-block previous-iteration DAG reachability inside `loop_region(header)`.
    for &b in region {
        if b == header {
            continue;
        }
        let pr_b = index.prev_reach_name(header, b);
        let mut disj = Vec::new();
        for pred in preds_of(cfg, b) {
            if !region.contains(&pred) || is_back_edge(cfg, pred, b) {
                continue;
            }
            let pr_pred = index.prev_reach_name(header, pred);
            let cond_prev = prev_edge_cond(cfg, pred, b, prev_names, enc);
            disj.push(format!("(and {pr_pred} {cond_prev})"));
        }
        if disj.is_empty() {
            let _ = writeln!(smt, "(assert (not {pr_b}))");
        } else {
            let _ = writeln!(smt, "(assert (= {pr_b} (or {})))", disj.join(" "));
        }
    }

    // 2. Connect `loop_back_b{header}` to the disjunction of back-edge latches reaching `header`.
    let mut latch_disj = Vec::new();
    for latch in preds_of(cfg, header) {
        if region.contains(&latch) && is_back_edge(cfg, latch, header) {
            let pr_latch = index.prev_reach_name(header, latch);
            let cond_prev = prev_edge_cond(cfg, latch, header, prev_names, enc);
            latch_disj.push(format!("(and {pr_latch} {cond_prev})"));
        }
    }
    if latch_disj.is_empty() {
        let _ = writeln!(smt, "(assert (not loop_back_b{}))", header.0);
    } else {
        let _ = writeln!(
            smt,
            "(assert (=> loop_back_b{} (or {})))",
            header.0,
            latch_disj.join(" ")
        );
    }

    // 3. Inner join phis, assignments, and block-guarded `Assume`s in `region`.
    for &b in region {
        let Some(block) = cfg.blocks.get(b.0) else {
            continue;
        };
        let pr_b = index.prev_reach_name(header, b);
        if b != header {
            for phi in &block.phis {
                for (pred, expr) in &phi.incoming {
                    if !region.contains(pred) || is_back_edge(cfg, *pred, b) {
                        continue;
                    }
                    let pr_pred = index.prev_reach_name(header, *pred);
                    let cond_prev = prev_edge_cond(cfg, *pred, b, prev_names, enc);
                    let aux_start = enc.aux_asserts.len();
                    let val_enc = enc.encode_val_for_sort(expr, &phi.dst.sort);
                    prevify_aux_slice(&mut enc.aux_asserts[aux_start..], prev_names);
                    let _ = writeln!(
                        smt,
                        "(assert (=> (and loop_back_b{} {pr_pred} {cond_prev}) (= prev_{} {})))",
                        header.0,
                        phi.dst.smt_name(),
                        prevify(&val_enc, prev_names)
                    );
                }
            }
        }
        for inst in &block.insts {
            match inst {
                SsaInst::Assign { dst, val } => {
                    let aux_start = enc.aux_asserts.len();
                    let rhs = enc.encode_val_for_sort(val, &dst.sort);
                    prevify_aux_slice(&mut enc.aux_asserts[aux_start..], prev_names);
                    let _ = writeln!(
                        smt,
                        "(assert (=> (and loop_back_b{} {pr_b}) (= prev_{} {})))",
                        header.0,
                        dst.smt_name(),
                        prevify(&rhs, prev_names)
                    );
                }
                SsaInst::Assume { pred, .. } => {
                    let aux_start = enc.aux_asserts.len();
                    let encoded = enc.encode_bool(pred);
                    prevify_aux_slice(&mut enc.aux_asserts[aux_start..], prev_names);
                    let _ = writeln!(
                        smt,
                        "(assert (=> (and loop_back_b{} {pr_b}) {}))",
                        header.0,
                        prevify(&encoded, prev_names)
                    );
                }
                SsaInst::Check(_) => {}
            }
        }
    }
}

fn loop_region(cfg: &SsaFnCfg, header: BlockId) -> BTreeSet<BlockId> {
    let mut region = BTreeSet::new();
    for block in &cfg.blocks {
        if dominates(cfg, header, block.id) && can_reach(cfg, block.id, header) {
            region.insert(block.id);
        }
    }
    region.insert(header);
    region
}

fn dominates(cfg: &SsaFnCfg, a: BlockId, mut b: BlockId) -> bool {
    let mut guard = 0;
    loop {
        if a == b {
            return true;
        }
        let Some(idom) = cfg.blocks.get(b.0).and_then(|block| block.idom) else {
            return false;
        };
        if idom == b {
            return a == b;
        }
        b = idom;
        guard += 1;
        if guard > cfg.blocks.len() + 2 {
            return false;
        }
    }
}

fn can_reach(cfg: &SsaFnCfg, from: BlockId, to: BlockId) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack = vec![from];
    while let Some(b) = stack.pop() {
        if !seen.insert(b) {
            continue;
        }
        if b == to {
            return true;
        }
        let Some(block) = cfg.blocks.get(b.0) else {
            continue;
        };
        match &block.term {
            SsaTerminator::Goto(d) => stack.push(*d),
            SsaTerminator::Branch {
                then_bb, else_bb, ..
            } => {
                stack.push(*then_bb);
                stack.push(*else_bb);
            }
            _ => {}
        }
    }
    false
}

fn prevify(encoded: &str, names: &BTreeSet<String>) -> String {
    let mut out = String::new();
    let bytes = encoded.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if is_smt_ident_byte(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_smt_ident_byte(bytes[i]) {
                i += 1;
            }
            let tok = &encoded[start..i];
            if names.contains(tok) {
                out.push_str("prev_");
            }
            out.push_str(tok);
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

fn ancestors(cfg: &SsaFnCfg, target: BlockId) -> BTreeSet<BlockId> {
    let mut set = BTreeSet::new();
    let mut stack = vec![target];
    while let Some(b) = stack.pop() {
        if !set.insert(b) {
            continue;
        }
        for p in preds_of(cfg, b) {
            if is_back_edge(cfg, p, b) {
                continue;
            }
            stack.push(p);
        }
    }
    set
}

fn is_loop_header(cfg: &SsaFnCfg, b: BlockId) -> bool {
    preds_of(cfg, b)
        .into_iter()
        .any(|pred| is_back_edge(cfg, pred, b))
}

fn is_back_edge(cfg: &SsaFnCfg, pred: BlockId, dest: BlockId) -> bool {
    let mut cur = Some(pred);
    let mut guard = 0;
    while let Some(b) = cur {
        if b == dest {
            return true;
        }
        guard += 1;
        if guard > cfg.blocks.len() + 2 {
            break;
        }
        cur = cfg.blocks.get(b.0).and_then(|block| block.idom);
    }
    false
}

fn preds_of(cfg: &SsaFnCfg, b: BlockId) -> Vec<BlockId> {
    let mut preds = Vec::new();
    for block in &cfg.blocks {
        match &block.term {
            SsaTerminator::Goto(d) if *d == b => preds.push(block.id),
            SsaTerminator::Branch {
                then_bb, else_bb, ..
            } if *then_bb == b || *else_bb == b => preds.push(block.id),
            _ => {}
        }
    }
    preds
}

fn edge_cond(cfg: &SsaFnCfg, pred: BlockId, dest: BlockId, enc: &mut ScriptEncoder) -> String {
    let Some(block) = cfg.blocks.get(pred.0) else {
        return "true".into();
    };
    match &block.term {
        SsaTerminator::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            if then_bb == else_bb {
                return "true".into();
            }
            let c = enc.encode_bool(cond);
            if *then_bb == dest {
                c
            } else if *else_bb == dest {
                format!("(not {c})")
            } else {
                "true".into()
            }
        }
        _ => "true".into(),
    }
}

fn prev_edge_cond(
    cfg: &SsaFnCfg,
    pred: BlockId,
    dest: BlockId,
    prev_names: &BTreeSet<String>,
    enc: &mut ScriptEncoder,
) -> String {
    let aux_start = enc.aux_asserts.len();
    let raw = edge_cond(cfg, pred, dest, enc);
    prevify_aux_slice(&mut enc.aux_asserts[aux_start..], prev_names);
    prevify(&raw, prev_names)
}

fn encode_lia_goal(
    site: &SsaCheckSite,
    algebraic: bool,
    extra_enc: Option<&str>,
    smt: &mut String,
) {
    if algebraic {
        smt.push_str("(assert (or (< lhs 0) (< rhs 1)))\n");
        return;
    }
    match &site.kind {
        SafetyCheckKind::ProvenConversion {
            min_val, max_val, ..
        } => {
            let _ = writeln!(
                smt,
                "(assert (or (< lhs {}) (> lhs {})))",
                fmt_int(*min_val),
                fmt_int(*max_val)
            );
        }
        SafetyCheckKind::SliceBounds { is_subslice: false } => {
            smt.push_str("(assert (or (< lhs 0) (>= lhs rhs)))\n");
        }
        SafetyCheckKind::SliceBounds { is_subslice: true } => {
            if let Some(cap_enc) = extra_enc {
                let _ = writeln!(smt, "(declare-const cap Int)");
                let _ = writeln!(smt, "(assert (= cap {cap_enc}))");
                smt.push_str("(assert (or (< lhs 0) (< rhs 0) (> (+ lhs rhs) cap)))\n");
            }
        }
        SafetyCheckKind::WireBounds { needed_bytes } => {
            let _ = writeln!(
                smt,
                "(assert (or (< lhs 0) (> (+ lhs {needed_bytes}) rhs)))"
            );
        }
        SafetyCheckKind::CallRequires | SafetyCheckKind::LoopInvariant { .. } => {
            smt.push_str("(assert (not lhs))\n");
        }
        SafetyCheckKind::UnsignedUnderflow { .. } => {
            smt.push_str("(assert (< lhs rhs))\n");
        }
        SafetyCheckKind::UnsignedOverflow {
            op: UnsignedArithOp::Add,
            bits,
        } => {
            let _ = writeln!(
                smt,
                "(assert (> (+ lhs rhs) {}))",
                fmt_int(unsigned_max(*bits))
            );
        }
        SafetyCheckKind::UnsignedOverflow {
            op: UnsignedArithOp::Mul,
            bits,
        } => {
            let _ = writeln!(
                smt,
                "(assert (> (* lhs rhs) {}))",
                fmt_int(unsigned_max(*bits))
            );
        }
        SafetyCheckKind::SignedOverflow { op, bits } => match op {
            SignedArithOp::Neg => {
                let _ = writeln!(smt, "(assert (= lhs {}))", fmt_int(signed_min(*bits)));
            }
            SignedArithOp::DivMinNegOne | SignedArithOp::RemMinNegOne => {
                let _ = writeln!(
                    smt,
                    "(assert (and (= lhs {}) (= rhs (- 1))))",
                    fmt_int(signed_min(*bits))
                );
            }
            SignedArithOp::Sub => {
                let _ = writeln!(
                    smt,
                    "(assert (or (< (- lhs rhs) {}) (> (- lhs rhs) {})))",
                    fmt_int(signed_min(*bits)),
                    fmt_int(signed_max(*bits))
                );
            }
            SignedArithOp::Mul => {
                let _ = writeln!(
                    smt,
                    "(assert (or (< (* lhs rhs) {}) (> (* lhs rhs) {})))",
                    fmt_int(signed_min(*bits)),
                    fmt_int(signed_max(*bits))
                );
            }
            SignedArithOp::Add => {
                let _ = writeln!(
                    smt,
                    "(assert (or (< (+ lhs rhs) {}) (> (+ lhs rhs) {})))",
                    fmt_int(signed_min(*bits)),
                    fmt_int(signed_max(*bits))
                );
            }
        },
        SafetyCheckKind::DivByZero { .. } => {
            smt.push_str("(assert (= rhs 0))\n");
        }
        _ => smt.push_str("(assert true)\n"),
    }
}

fn unsigned_max(bits: u32) -> i128 {
    if bits >= 127 {
        i128::MAX
    } else {
        (1i128 << bits) - 1
    }
}

fn signed_min(bits: u32) -> i128 {
    if bits == 0 {
        0
    } else if bits >= 128 {
        i128::MIN
    } else {
        -(1i128 << (bits - 1))
    }
}

fn signed_max(bits: u32) -> i128 {
    if bits == 0 {
        0
    } else if bits >= 128 {
        i128::MAX
    } else {
        (1i128 << (bits - 1)) - 1
    }
}

fn encode_bv_goal(site: &SsaCheckSite, bits: u32, extra_enc: Option<&str>, smt: &mut String) {
    match &site.kind {
        SafetyCheckKind::UnsignedUnderflow { .. } => smt.push_str("(assert (bvult lhs rhs))\n"),
        SafetyCheckKind::UnsignedOverflow {
            op: UnsignedArithOp::Add,
            ..
        } => {
            smt.push_str("(assert (bvult (bvadd lhs rhs) lhs))\n");
        }
        SafetyCheckKind::UnsignedOverflow {
            op: UnsignedArithOp::Mul,
            bits,
        } => {
            let _ = writeln!(
                smt,
                "(assert (bvugt (bvmul ((_ zero_extend {bits}) lhs) ((_ zero_extend {bits}) rhs)) ((_ zero_extend {bits}) {})))",
                bv_max(*bits, false)
            );
        }
        SafetyCheckKind::SignedOverflow { op, bits } => match op {
            SignedArithOp::Neg => {
                let _ = writeln!(smt, "(assert (= lhs {}))", bv_min(*bits));
            }
            SignedArithOp::DivMinNegOne | SignedArithOp::RemMinNegOne => {
                let _ = writeln!(
                    smt,
                    "(assert (and (= lhs {}) (= rhs {})))",
                    bv_min(*bits),
                    bv_all_ones(*bits)
                );
            }
            SignedArithOp::Sub => {
                let _ = writeln!(
                    smt,
                    "(assert (or (bvslt (bvsub ((_ sign_extend 1) lhs) ((_ sign_extend 1) rhs)) {}) (bvsgt (bvsub ((_ sign_extend 1) lhs) ((_ sign_extend 1) rhs)) {})))",
                    bv_min_ext(*bits),
                    bv_max_ext(*bits)
                );
            }
            SignedArithOp::Mul => {
                let _ = writeln!(
                    smt,
                    "(assert (or (bvslt (bvmul ((_ sign_extend {bits}) lhs) ((_ sign_extend {bits}) rhs)) ((_ sign_extend {bits}) {})) (bvsgt (bvmul ((_ sign_extend {bits}) lhs) ((_ sign_extend {bits}) rhs)) ((_ sign_extend {bits}) {}))))",
                    bv_min(*bits),
                    bv_max(*bits, true)
                );
            }
            SignedArithOp::Add => {
                let _ = writeln!(
                    smt,
                    "(assert (or (bvslt (bvadd ((_ sign_extend 1) lhs) ((_ sign_extend 1) rhs)) {}) (bvsgt (bvadd ((_ sign_extend 1) lhs) ((_ sign_extend 1) rhs)) {})))",
                    bv_min_ext(*bits),
                    bv_max_ext(*bits)
                );
            }
        },
        SafetyCheckKind::SliceBounds { is_subslice: false } => {
            if expr_is_signed(&site.lhs) {
                let _ = writeln!(
                    smt,
                    "(assert (or (bvslt lhs {}) (bvuge lhs rhs)))",
                    bv_zero(bits)
                );
            } else {
                smt.push_str("(assert (bvuge lhs rhs))\n");
            }
        }
        SafetyCheckKind::SliceBounds { is_subslice: true } => {
            if let Some(cap_enc) = extra_enc {
                let _ = writeln!(smt, "(declare-const cap (_ BitVec {bits}))");
                let _ = writeln!(smt, "(assert (= cap {cap_enc}))");
                let mut disj = Vec::new();
                if expr_is_signed(&site.lhs) {
                    disj.push(format!("(bvslt lhs {})", bv_zero(bits)));
                }
                if site.rhs.as_ref().is_some_and(expr_is_signed) {
                    disj.push(format!("(bvslt rhs {})", bv_zero(bits)));
                }
                if bits < 128 {
                    disj.push("(bvugt (bvadd ((_ zero_extend 1) lhs) ((_ zero_extend 1) rhs)) ((_ zero_extend 1) cap))".to_string());
                } else {
                    disj.push(
                        "(or (bvult (bvadd lhs rhs) lhs) (bvugt (bvadd lhs rhs) cap))".to_string(),
                    );
                }
                if disj.len() == 1 {
                    let _ = writeln!(smt, "(assert {})", disj[0]);
                } else {
                    let _ = writeln!(smt, "(assert (or {}))", disj.join(" "));
                }
            } else {
                smt.push_str("(assert true)\n");
            }
        }
        SafetyCheckKind::WireBounds { needed_bytes } => {
            let mut disj = Vec::new();
            if expr_is_signed(&site.lhs) {
                disj.push(format!("(bvslt lhs {})", bv_zero(bits)));
            }
            if bits < 128 {
                disj.push(format!(
                    "(bvugt (bvadd ((_ zero_extend 1) lhs) {}) ((_ zero_extend 1) rhs))",
                    bv_int_const(bits + 1, i128::from(*needed_bytes))
                ));
            } else {
                let nb = bv_int_const(bits, i128::from(*needed_bytes));
                disj.push(format!(
                    "(or (bvult (bvadd lhs {nb}) lhs) (bvugt (bvadd lhs {nb}) rhs))"
                ));
            }
            if disj.len() == 1 {
                let _ = writeln!(smt, "(assert {})", disj[0]);
            } else {
                let _ = writeln!(smt, "(assert (or {}))", disj.join(" "));
            }
        }
        SafetyCheckKind::DivByZero { .. } => {
            let _ = writeln!(smt, "(assert (= rhs {}))", bv_zero(bits));
        }
        SafetyCheckKind::ShiftWidth { signed, bits, .. } => {
            if *signed || site.rhs.as_ref().is_some_and(expr_is_signed) {
                let _ = writeln!(
                    smt,
                    "(assert (or (bvslt rhs {}) (bvsge rhs {})))",
                    bv_zero(*bits),
                    bv_bits_const(*bits, *bits)
                );
            } else {
                let _ = writeln!(smt, "(assert (bvuge rhs {}))", bv_bits_const(*bits, *bits));
            }
        }
        SafetyCheckKind::ShiftOverflow { signed, bits } => {
            if *signed {
                let _ = writeln!(
                    smt,
                    "(assert (and (bvsge rhs {}) (bvslt rhs {}) (not (= (bvashr (bvshl lhs rhs) rhs) lhs))))",
                    bv_zero(*bits),
                    bv_bits_const(*bits, *bits)
                );
            } else {
                let _ = writeln!(
                    smt,
                    "(assert (and (bvult rhs {}) (bvugt lhs (bvlshr {} rhs))))",
                    bv_bits_const(*bits, *bits),
                    bv_max(*bits, false)
                );
            }
        }
        SafetyCheckKind::BitBounds {
            bits,
            is_range: false,
        } => {
            let _ = writeln!(smt, "(assert (bvuge lhs {}))", bv_bits_const(*bits, *bits));
        }
        SafetyCheckKind::BitBounds {
            bits,
            is_range: true,
        } => {
            let _ = writeln!(
                smt,
                "(assert (or (bvugt rhs lhs) (bvuge lhs {})))",
                bv_bits_const(*bits, *bits)
            );
        }
        _ => smt.push_str("(assert true)\n"),
    }
}

fn sort_is_signed(sort: &SsaSort) -> bool {
    matches!(sort, SsaSort::Int { signed: true, .. })
}

fn expr_explicit_signedness(expr: &SsaExpr) -> Option<bool> {
    match expr.sort() {
        SsaSort::Int { signed, .. } => Some(signed),
        _ => match expr {
            SsaExpr::SpanLen(_)
            | SsaExpr::ArenaUsed(_)
            | SsaExpr::ArenaCap(_)
            | SsaExpr::RegionMetric { .. } => Some(false),
            SsaExpr::RegionSum { .. } => Some(true),
            _ => None,
        },
    }
}

fn expr_is_signed(expr: &SsaExpr) -> bool {
    if let Some(s) = expr_explicit_signedness(expr) {
        return s;
    }
    match expr {
        SsaExpr::IntConst(v) => *v < 0,
        SsaExpr::Unary { rhs, .. } => expr_is_signed(rhs),
        SsaExpr::Binary { lhs, rhs, .. } => pair_is_signed(lhs, rhs),
        SsaExpr::Ite {
            then_val, else_val, ..
        } => pair_is_signed(then_val, else_val),
        _ => false,
    }
}

fn pair_is_signed(lhs: &SsaExpr, rhs: &SsaExpr) -> bool {
    match (expr_explicit_signedness(lhs), expr_explicit_signedness(rhs)) {
        (Some(ls), Some(rs)) => ls || rs,
        (Some(ls), None) => ls,
        (None, Some(rs)) => rs,
        (None, None) => expr_is_signed(lhs) || expr_is_signed(rhs),
    }
}

fn infer_bv_width_opt(expr: &SsaExpr) -> Option<u32> {
    match expr {
        SsaExpr::IntConst(_) => None,
        SsaExpr::Var(v) => Some(width_of(&v.sort)),
        SsaExpr::SpanLen(_) | SsaExpr::ArenaUsed(_) | SsaExpr::ArenaCap(_) => Some(32),
        SsaExpr::Unary { rhs, sort, .. } => {
            if matches!(sort, SsaSort::Bool | SsaSort::UnboundedInt) {
                infer_bv_width_opt(rhs)
            } else {
                Some(width_of(sort))
            }
        }
        SsaExpr::Binary { lhs, rhs, sort, .. } => {
            let lw = infer_bv_width_opt(lhs);
            let rw = infer_bv_width_opt(rhs);
            let child_w = lw.into_iter().chain(rw).max();
            if matches!(sort, SsaSort::Bool | SsaSort::UnboundedInt) {
                child_w
            } else {
                Some(width_of(sort).max(child_w.unwrap_or(0)))
            }
        }
        SsaExpr::Ite {
            then_val, else_val, ..
        } => infer_bv_width_opt(then_val)
            .into_iter()
            .chain(infer_bv_width_opt(else_val))
            .max(),
        _ => Some(64),
    }
}

fn infer_bv_width(expr: &SsaExpr) -> u32 {
    infer_bv_width_opt(expr).unwrap_or(64).max(1)
}

fn width_of(sort: &SsaSort) -> u32 {
    match sort {
        SsaSort::Int { bits, .. } => *bits,
        _ => 64,
    }
}

fn fmt_int(v: i128) -> String {
    crate::solver::rat::format_smt_int(v)
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn bv_resize(name: &str, from: u32, to: u32, signed: bool) -> String {
    if from == to || from == 0 || to == 0 {
        name.to_string()
    } else if from < to {
        if signed {
            format!("((_ sign_extend {}) {name})", to - from)
        } else {
            format!("((_ zero_extend {}) {name})", to - from)
        }
    } else {
        format!("((_ extract {} 0) {name})", to - 1)
    }
}

fn bv_zero(bits: u32) -> String {
    let b = bits.max(1);
    format!("(_ bv0 {b})")
}

fn bv_max(bits: u32, signed: bool) -> String {
    let b = bits.max(1);
    let val: u128 = if signed {
        if b >= 128 {
            i128::MAX as u128
        } else {
            (1u128 << (b - 1)) - 1
        }
    } else if b >= 128 {
        u128::MAX
    } else {
        (1u128 << b) - 1
    };
    format!("(_ bv{val} {b})")
}

fn bv_min(bits: u32) -> String {
    let b = bits.max(1);
    if b > 128 {
        bv_zero(b)
    } else {
        format!("(_ bv{} {b})", 1u128 << (b - 1))
    }
}

fn bv_all_ones(bits: u32) -> String {
    bv_max(bits, false)
}

fn bv_min_ext(bits: u32) -> String {
    format!("((_ sign_extend 1) {})", bv_min(bits))
}

fn bv_max_ext(bits: u32) -> String {
    format!("((_ sign_extend 1) {})", bv_max(bits, true))
}

fn bv_bits_const(width: u32, value: u32) -> String {
    let w = width.max(1);
    format!("(_ bv{value} {w})")
}

fn bv_int_const(width: u32, value: i128) -> String {
    let w = width.max(1);
    let mask = if w >= 128 {
        u128::MAX
    } else {
        (1u128 << w) - 1
    };
    format!("(_ bv{} {w})", (value as u128) & mask)
}
