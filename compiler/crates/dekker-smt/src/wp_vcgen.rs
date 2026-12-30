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
