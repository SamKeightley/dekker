//! `verid-sema`: Binchkn v3.0-aligned Three-Pass Modular Semantic Checker (`Freeze 0.2`)
//! and Expanded `.vdi` Contract Outliner for Verid.

#![forbid(unsafe_code)]

pub mod checker;
pub mod outline;
pub mod types;

pub use checker::{
    check_module, FnCapSummary, FnSig, ModulePolicy, ProtocolSchema, RecordSchema, SemaReport,
    SumSchema, TableSchema,
};
pub use outline::emit_vdi_outline;
pub use types::{AccessPath, DiagCode, PathStep, QualType, SemaError, TypeKind, UnitVec};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_vec_abelian_cancellation_and_canonical_display() {
        let kg = UnitVec::single("kg", 1);
        let m = UnitVec::single("m", 1);
        let s = UnitVec::single("s", 1);
        let force = kg.combine(&m, 1).combine(&s.scale(2), -1);
        assert_eq!(force.display_canonical(), "kg * m / s^2");
        let accel = force.combine(&kg, -1);
        assert_eq!(accel.display_canonical(), "m / s^2");
        let cancelled = accel.combine(&accel, -1);
        assert!(cancelled.is_dimensionless());
        assert_eq!(cancelled.display_canonical(), "1");
    }

    #[test]
    fn access_path_disjoint_fields_vs_overlapping_prefixes() {
        let root = AccessPath::var("acc");
        let f_avail = root.push_field("avail");
        let f_locked = root.push_field("locked");
        assert!(root.overlaps(&f_avail));
        assert!(f_avail.overlaps(&root));
        assert!(!f_avail.overlaps(&f_locked));

        let col_a = AccessPath::var("tbl").push_index().push_field("pos_x");
        let col_b = AccessPath::var("tbl").push_index().push_field("pos_y");
        let col_a2 = AccessPath::var("tbl").push_index().push_field("pos_x");
        assert!(!col_a.overlaps(&col_b));
        assert!(col_a.overlaps(&col_a2));
    }
}

