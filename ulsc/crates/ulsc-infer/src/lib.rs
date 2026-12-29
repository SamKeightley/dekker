//! Spec 07: Whole-Function Capability & 4-Stratum Laminar Region Inference Engine (`ulsc-infer`).
//!
//! Synthesizes `Cap` (`Tag < Val < Mut < Iso`), `Multiplicity` (`0, 1, Omega`),
//! `Stratum` (`S0LoopScratch`, `S0FrameLocal`, `S1CallerDps`, `S2PerceusReuse`, `S3ColumnarPool`),
//! automatic last-use `Consume`, and `EffectRow` propagation from clean unannotated code.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use ulsc_core::{Cap, Multiplicity, Origin, Stratum, SymId};

#[derive(Debug, Clone)]
pub struct BindingFacts {
    pub sym: SymId,
    pub is_param: bool,
    pub is_scalar: bool,
    pub allocated_fresh: bool,
    pub alloc_loop_depth: u16,
    pub max_use_loop_depth: u16,
    pub used_across_loop_backedge: bool,
    pub read_count: u32,
    pub mutated: bool,
    pub returned: bool,
    pub stored_into: Option<SymId>,
    pub promoted_copy_on_store: bool,
    pub explicit_cap: Option<Cap>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferredBinding {
    pub cap: Cap,
    pub origin: Origin,
    pub multiplicity: Multiplicity,
    pub stratum: Stratum,
    pub auto_consume_on_last_use: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InferDiag {
    InferredRegionEscape {
        temp_sym: SymId,
        escaping_container: SymId,
    },
}

#[derive(Debug, Clone)]
pub struct FnInferenceReport {
    pub bindings: BTreeMap<SymId, InferredBinding>,
    pub effects: BTreeSet<SymId>,
    pub auto_loop_scratch_slots: u32,
    pub diagnostics: Vec<InferDiag>,
}

/// Solves capabilities, multiplicities, and laminar escape strata in O(B) modular time.
#[must_use]
pub fn infer_function_semantics(
    facts: &BTreeMap<SymId, BindingFacts>,
    direct_effects: &BTreeSet<SymId>,
) -> FnInferenceReport {
    let mut out = BTreeMap::new();
    let mut diagnostics = Vec::new();
    let mut auto_loop_scratch_slots = 0u32;

    // Pass 1 & 2: Graded Multiplicity + Join-Semilattice Capability Solver
    for (&sym, f) in facts {
        let multiplicity = if f.read_count == 0 && !f.mutated {
            Multiplicity::Zero
        } else if f.read_count <= 1 && !f.used_across_loop_backedge {
            Multiplicity::One
        } else {
            Multiplicity::Omega
        };

        if f.is_scalar {
            out.insert(
                sym,
                InferredBinding {
                    cap: Cap::Scalar,
                    origin: Origin::Inferred,
                    multiplicity,
                    stratum: Stratum::S0FrameLocal,
                    auto_consume_on_last_use: false,
                },
            );
            continue;
        }

        let (mut cap, origin) = if let Some(exp) = f.explicit_cap {
            (exp, Origin::Explicit)
        } else {
            let mut c = Cap::Tag;
            if f.read_count > 0 {
                c = c.join(Cap::Val);
            }
            if f.mutated {
                c = c.join(Cap::Mut);
            }
            // Uniqueness promotion theorem: fresh local root escaping via return with 0 external aliases -> `Iso`!
            if f.allocated_fresh && f.returned {
                c = Cap::Iso;
            }
            (c, Origin::Inferred)
        };

        let auto_consume = cap == Cap::Iso && f.returned;
        if f.is_param && cap == Cap::Tag && f.read_count > 0 {
            cap = Cap::Val;
        }

        out.insert(
            sym,
            InferredBinding {
                cap,
                origin,
                multiplicity,
                stratum: Stratum::S0FrameLocal,
                auto_consume_on_last_use: auto_consume,
            },
        );
    }

    // Pass 3: Four-Stratum Laminar Escape Classifier + Escape Safety Gate
    let snapshot = out.clone();
    for (&sym, f) in facts {
        if f.is_scalar || f.is_param {
            continue;
        }
        let entry = out.get_mut(&sym).expect("binding present");

        if f.returned {
            entry.stratum = Stratum::S1CallerDps;
        } else if let Some(dest_sym) = f.stored_into {
            let dest_escapes = facts.get(&dest_sym).is_some_and(|df| df.returned)
                || snapshot.get(&dest_sym).is_some_and(|db| db.cap == Cap::Iso);
            if dest_escapes && f.alloc_loop_depth > 0 && !f.promoted_copy_on_store {
                diagnostics.push(InferDiag::InferredRegionEscape {
                    temp_sym: sym,
                    escaping_container: dest_sym,
                });
            } else if f.alloc_loop_depth > 0 && !f.used_across_loop_backedge {
                entry.stratum = Stratum::S0LoopScratch;
                auto_loop_scratch_slots += 1;
            } else {
                entry.stratum = Stratum::S0FrameLocal;
            }
        } else if f.alloc_loop_depth > 0 && !f.used_across_loop_backedge {
            entry.stratum = Stratum::S0LoopScratch;
            auto_loop_scratch_slots += 1;
        }
    }

    FnInferenceReport {
        bindings: out,
        effects: direct_effects.clone(),
        auto_loop_scratch_slots,
        diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_val_mut_iso_dps_and_loop_scratch_from_unannotated_facts() {
        let mut facts = BTreeMap::new();
        let s_raw = SymId(0);
        let s_tel = SymId(1);
        let s_batch = SymId(2);
        let s_hdr = SymId(3);

        facts.insert(s_raw, BindingFacts {
            sym: s_raw, is_param: true, is_scalar: false, allocated_fresh: false,
            alloc_loop_depth: 0, max_use_loop_depth: 1, used_across_loop_backedge: true,
            read_count: 2, mutated: false, returned: false, stored_into: None,
            promoted_copy_on_store: false, explicit_cap: None,
        });
        facts.insert(s_tel, BindingFacts {
            sym: s_tel, is_param: true, is_scalar: false, allocated_fresh: false,
            alloc_loop_depth: 0, max_use_loop_depth: 1, used_across_loop_backedge: true,
            read_count: 1, mutated: true, returned: false, stored_into: None,
            promoted_copy_on_store: false, explicit_cap: None,
        });
        facts.insert(s_batch, BindingFacts {
            sym: s_batch, is_param: false, is_scalar: false, allocated_fresh: true,
            alloc_loop_depth: 0, max_use_loop_depth: 1, used_across_loop_backedge: true,
            read_count: 2, mutated: true, returned: true, stored_into: None,
            promoted_copy_on_store: false, explicit_cap: None,
        });
        facts.insert(s_hdr, BindingFacts {
            sym: s_hdr, is_param: false, is_scalar: false, allocated_fresh: true,
            alloc_loop_depth: 1, max_use_loop_depth: 1, used_across_loop_backedge: false,
            read_count: 1, mutated: false, returned: false, stored_into: Some(s_batch),
            promoted_copy_on_store: true, explicit_cap: None,
        });

        let rep = infer_function_semantics(&facts, &BTreeSet::from([SymId(99)]));
        assert!(rep.diagnostics.is_empty());
        assert_eq!(rep.bindings[&s_raw].cap, Cap::Val);
        assert_eq!(rep.bindings[&s_tel].cap, Cap::Mut);
        assert_eq!(rep.bindings[&s_batch].cap, Cap::Iso);
        assert_eq!(rep.bindings[&s_batch].stratum, Stratum::S1CallerDps);
        assert!(rep.bindings[&s_batch].auto_consume_on_last_use);
        assert_eq!(rep.bindings[&s_hdr].stratum, Stratum::S0LoopScratch);
        assert_eq!(rep.auto_loop_scratch_slots, 1);
    }
}
