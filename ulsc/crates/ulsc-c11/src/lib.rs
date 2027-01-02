//! Spec 11: ISO C11/C23 Surface Docking (`ulsc cc` — Skin 4 over `ulsc-core` & `ulsc-condense`).
//!
//! Docks standard `.c` source functions directly onto Plane-0 `UlscArena` semantics:
//!   1. `const T * restrict` -> `Cap::Val` (`in` disjoint read-only Separation-Logic droplet).
//!   2. `T * restrict` -> `Cap::Mut` (`inout` disjoint writable Separation-Logic droplet).
//!   3. Unqualified multi-pointer mutation (`int *a, int *b`) -> `C11Diag::UnprovenPointerSeparation`.
//!   4. ISO C11 §6.5 Signed Overflow (`*counter + delta`) -> Interval-checked UB obligation
//!      (discharged with `U5` trap elision when bounded, or guarded via 1-cycle `jo`/`b.vs` in dev).
//!   5. Cross-skin lifting (`lift_to_bck` / `lift_to_dek` / `lift_to_pyk`).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use ulsc_core::{Cap, CasingStyle, WordInterner};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval32 {
    pub lo: i64,
    pub hi: i64,
}

impl Interval32 {
    #[must_use]
    pub const fn new(lo: i32, hi: i32) -> Self {
        Self { lo: lo as i64, hi: hi as i64 }
    }

    #[must_use]
    pub const fn fits_i32(self) -> bool {
        self.lo >= (i32::MIN as i64) && self.hi <= (i32::MAX as i64)
    }

    #[must_use]
    pub const fn add(self, rhs: Self) -> Self {
        Self { lo: self.lo + rhs.lo, hi: self.hi + rhs.hi }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct C11ParamDecl {
    pub name: String,
    pub is_pointer: bool,
    pub is_const: bool,
    pub is_restrict: bool,
    pub inferred_cap: Cap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum C11Diag {
    UnprovenPointerSeparation { params: Vec<String> },
    SecretIndexedArrayLookup { array: String, index: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct C11DockedFunction {
    pub fn_name: String,
    pub params: Vec<C11ParamDecl>,
    pub ub_obligations: Vec<String>,
    pub elided_overflow_traps: u32,
    pub diagnostics: Vec<C11Diag>,
}

impl C11DockedFunction {
    /// Lifts a docked ISO C11 function into canonical `.bck` (k=1 LL(1)) syntax.
    #[must_use]
    pub fn lift_to_bck(&self, interner: &mut WordInterner) -> String {
        let fn_id = interner.intern(&self.fn_name);
        let fn_snake = interner.resolve(fn_id).format(CasingStyle::SnakeCase);
        let p_strs: Vec<String> = self
            .params
            .iter()
            .map(|p| {
                let pid = interner.intern(&p.name);
                let ps = interner.resolve(pid).format(CasingStyle::SnakeCase);
                match p.inferred_cap {
                    Cap::Mut => format!("{ps} : inout i32"),
                    Cap::Val => format!("{ps} : in i32"),
                    _ => format!("{ps} : i32"),
                }
            })
            .collect();
        format!("fn {fn_snake}({}) -> i32 /* docked from ISO C11 */", p_strs.join(", "))
    }
}

/// Docks a C11 function signature and statement list onto ULSC capabilities and UB proof obligations.
#[must_use]
pub fn dock_c11_function(
    fn_name: &str,
    raw_params: &[(&str, bool, bool, bool)], // (name, is_ptr, is_const, is_restrict)
    signed_adds: &[(&str, &str, &str)],      // (dst, lhs, rhs)
    indexed_loads: &[(&str, &str)],          // (array, idx)
    caller_bounds: &BTreeMap<String, Interval32>,
    secret_vars: &BTreeSet<String>,
) -> C11DockedFunction {
    let mut params = Vec::with_capacity(raw_params.len());
    let mut ptr_names = Vec::new();
    let mut any_mut_ptr = false;
    let mut all_ptrs_restrict = true;

    for &(name, is_ptr, is_const, is_restrict) in raw_params {
        let cap = if !is_ptr {
            Cap::Scalar
        } else if is_const {
            Cap::Val
        } else {
            any_mut_ptr = true;
            Cap::Mut
        };
        if is_ptr {
            ptr_names.push(name.to_owned());
            if !is_restrict {
                all_ptrs_restrict = false;
            }
        }
        params.push(C11ParamDecl {
            name: name.to_owned(),
            is_pointer: is_ptr,
            is_const,
            is_restrict,
            inferred_cap: cap,
        });
    }

    let mut diagnostics = Vec::new();
    if ptr_names.len() >= 2 && any_mut_ptr && !all_ptrs_restrict {
        diagnostics.push(C11Diag::UnprovenPointerSeparation { params: ptr_names });
    }

    for &(arr, idx) in indexed_loads {
        if secret_vars.contains(idx) {
            diagnostics.push(C11Diag::SecretIndexedArrayLookup {
                array: arr.to_owned(),
                index: idx.to_owned(),
            });
        }
    }

    let mut ub_obligations = Vec::new();
    let mut elided_overflow_traps = 0u32;
    let mut env_bounds = caller_bounds.clone();

    for &(dst, lhs, rhs) in signed_adds {
        if let (Some(&bl), Some(&br)) = (env_bounds.get(lhs), env_bounds.get(rhs)) {
            let sum = bl.add(br);
            if sum.fits_i32() {
                env_bounds.insert(dst.to_owned(), sum);
                elided_overflow_traps += 1;
                continue;
            }
        }
        ub_obligations.push(format!(
            "C11_SIGNED_OVERFLOW_UB({fn_name}): prove `not sadd_ovf32({lhs}, {rhs})` or retain `jo`/`b.vs` trap"
        ));
    }

    C11DockedFunction {
        fn_name: fn_name.to_owned(),
        params,
        ub_obligations,
        elided_overflow_traps,
        diagnostics,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c11_docking_enforces_restrict_and_elides_bounded_overflow() {
        let mut bounds = BTreeMap::new();
        bounds.insert("counter".to_owned(), Interval32::new(0, 10_000));
        bounds.insert("delta".to_owned(), Interval32::new(0, 100));

        let ok_fn = dock_c11_function(
            "step_counter",
            &[("counter", true, false, true), ("delta", false, true, false)],
            &[("next", "counter", "delta")],
            &[],
            &bounds,
            &BTreeSet::new(),
        );
        assert_eq!(ok_fn.diagnostics.len(), 0);
        assert_eq!(ok_fn.ub_obligations.len(), 0);
        assert_eq!(ok_fn.elided_overflow_traps, 1);

        let bad_alias = dock_c11_function(
            "bad_add",
            &[("a", true, false, false), ("b", true, false, false)],
            &[("next", "a", "b")],
            &[],
            &BTreeMap::new(),
            &BTreeSet::new(),
        );
        assert_eq!(bad_alias.diagnostics.len(), 1);
        assert_eq!(bad_alias.ub_obligations.len(), 1);
    }
}
