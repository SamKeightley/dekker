//! Spec 07: Whole-Function Capability & 4-Stratum Laminar Region Inference Engine (`ulsc-infer`).
//!
//! Synthesizes `Cap` (`Tag < Val < Mut < Iso`), `Multiplicity` (`0, 1, Omega`),
//! `Stratum` (`S0LoopScratch`, `S0FrameLocal`, `S1CallerDps`, `S2PerceusReuse`, `S3ColumnarPool`),
//! automatic last-use `Consume`, and `EffectRow` propagation from clean unannotated code.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use ulsc_core::{Cap, Multiplicity, Origin, Stratum, SymId};

/// Lexical binding declaration role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingRole {
    Param,
    Local,
}

/// Physical representation class for capability inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueClass {
    Scalar,
    Aggregate,
}

/// Provenance of an aggregate binding inside the function body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocProvenance {
    BorrowedExternal,
    FreshLocal,
}

/// Store-promotion discipline when inserting a local value into an outer container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreEdge {
    NotStored,
    DirectRef { container: SymId },
    PromotedCopy { container: SymId },
}

#[derive(Debug, Clone)]
pub struct BindingFacts {
    pub sym: SymId,
    pub role: BindingRole,
    pub value_class: ValueClass,
    pub provenance: AllocProvenance,
    pub alloc_loop_depth: u16,
    pub max_use_loop_depth: u16,
    pub used_across_loop_backedge: bool,
    pub read_count: u32,
    pub mutated: bool,
    pub returned: bool,
    pub store_edge: StoreEdge,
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

fn infer_single_binding(f: &BindingFacts) -> InferredBinding {
    let multiplicity = if f.read_count == 0 && !f.mutated {
        Multiplicity::Zero
    } else if f.read_count <= 1 && !f.used_across_loop_backedge {
        Multiplicity::One
    } else {
        Multiplicity::Omega
    };

    if f.value_class == ValueClass::Scalar {
        return InferredBinding {
            cap: Cap::Scalar,
            origin: Origin::Inferred,
            multiplicity,
            stratum: Stratum::S0FrameLocal,
            auto_consume_on_last_use: false,
        };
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
        if f.provenance == AllocProvenance::FreshLocal && f.returned {
            c = Cap::Iso;
        }
        (c, Origin::Inferred)
    };

    let auto_consume = cap == Cap::Iso && f.returned;
    if f.role == BindingRole::Param && cap == Cap::Tag && f.read_count > 0 {
        cap = Cap::Val;
    }

    InferredBinding {
        cap,
        origin,
        multiplicity,
        stratum: Stratum::S0FrameLocal,
        auto_consume_on_last_use: auto_consume,
    }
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

    for (&sym, f) in facts {
        out.insert(sym, infer_single_binding(f));
    }

    let snapshot = out.clone();
    for (&sym, f) in facts {
        if f.value_class == ValueClass::Scalar || f.role == BindingRole::Param {
            continue;
        }
        let Some(entry) = out.get_mut(&sym) else {
            continue;
        };

        if f.returned {
            entry.stratum = Stratum::S1CallerDps;
            continue;
        }

        match f.store_edge {
            StoreEdge::DirectRef { container } | StoreEdge::PromotedCopy { container } => {
                let promoted = matches!(f.store_edge, StoreEdge::PromotedCopy { .. });
                let dest_escapes = facts.get(&container).is_some_and(|df| df.returned)
                    || snapshot
                        .get(&container)
                        .is_some_and(|db| db.cap == Cap::Iso);
                if dest_escapes && f.alloc_loop_depth > 0 && !promoted {
                    diagnostics.push(InferDiag::InferredRegionEscape {
                        temp_sym: sym,
                        escaping_container: container,
                    });
                } else if f.alloc_loop_depth > 0 && !f.used_across_loop_backedge {
                    entry.stratum = Stratum::S0LoopScratch;
                    auto_loop_scratch_slots += 1;
                } else {
                    entry.stratum = Stratum::S0FrameLocal;
                }
            }
            StoreEdge::NotStored => {
                if f.alloc_loop_depth > 0 && !f.used_across_loop_backedge {
                    entry.stratum = Stratum::S0LoopScratch;
                    auto_loop_scratch_slots += 1;
                }
            }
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

        facts.insert(
            s_raw,
            BindingFacts {
                sym: s_raw,
                role: BindingRole::Param,
                value_class: ValueClass::Aggregate,
                provenance: AllocProvenance::BorrowedExternal,
                alloc_loop_depth: 0,
                max_use_loop_depth: 1,
                used_across_loop_backedge: true,
                read_count: 2,
                mutated: false,
                returned: false,
                store_edge: StoreEdge::NotStored,
                explicit_cap: None,
            },
        );
        facts.insert(
            s_tel,
            BindingFacts {
                sym: s_tel,
                role: BindingRole::Param,
                value_class: ValueClass::Aggregate,
                provenance: AllocProvenance::BorrowedExternal,
                alloc_loop_depth: 0,
                max_use_loop_depth: 1,
                used_across_loop_backedge: true,
                read_count: 1,
                mutated: true,
                returned: false,
                store_edge: StoreEdge::NotStored,
                explicit_cap: None,
            },
        );
        facts.insert(
            s_batch,
            BindingFacts {
                sym: s_batch,
                role: BindingRole::Local,
                value_class: ValueClass::Aggregate,
                provenance: AllocProvenance::FreshLocal,
                alloc_loop_depth: 0,
                max_use_loop_depth: 1,
                used_across_loop_backedge: true,
                read_count: 2,
                mutated: true,
                returned: true,
                store_edge: StoreEdge::NotStored,
                explicit_cap: None,
            },
        );
        facts.insert(
            s_hdr,
            BindingFacts {
                sym: s_hdr,
                role: BindingRole::Local,
                value_class: ValueClass::Aggregate,
                provenance: AllocProvenance::FreshLocal,
                alloc_loop_depth: 1,
                max_use_loop_depth: 1,
                used_across_loop_backedge: false,
                read_count: 1,
                mutated: false,
                returned: false,
                store_edge: StoreEdge::PromotedCopy { container: s_batch },
                explicit_cap: None,
            },
        );

        let rep = infer_function_semantics(&facts, &BTreeSet::from([SymId(99)]));
        assert_eq!(rep.diagnostics, Vec::new());
        assert_eq!(rep.bindings[&s_raw].cap, Cap::Val);
        assert_eq!(rep.bindings[&s_tel].cap, Cap::Mut);
        assert_eq!(rep.bindings[&s_batch].cap, Cap::Iso);
        assert_eq!(rep.bindings[&s_batch].stratum, Stratum::S1CallerDps);
        assert!(rep.bindings[&s_batch].auto_consume_on_last_use);
        assert_eq!(rep.bindings[&s_hdr].stratum, Stratum::S0LoopScratch);
        assert_eq!(rep.auto_loop_scratch_slots, 1);
    }
}
