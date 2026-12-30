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
