use std::collections::{BTreeMap, BTreeSet};

use primary_ir::{
    ColumnFootprint, ColumnarSlabDecl, ExecProfile, FnDecl, ParamDecl, PassMode, PrimaryModule,
    PrimaryStmt, PrimaryType, SchemaDecl, SourceDialect,
};

/// Verid (`.vd`) frontend subset modeling `record Name<@G>`, relational SoA `table Name[N]`,
/// `Handle<Record @G>`, `Quantity<T, Unit>`, `Secret<T>`, and `caps(...)` clauses.
#[derive(Debug, Clone)]
pub struct VeridRecord {
    pub name: String,
    pub arena_brand: Option<String>,
    pub fields: BTreeMap<String, PrimaryType>,
}

#[derive(Debug, Clone)]
pub struct VeridTable {
    pub name: String,
    pub record: String,
    pub rows: u32,
}

#[derive(Debug, Clone)]
pub struct VeridProc {
    pub name: String,
    pub params: Vec<(PassMode, String, PrimaryType)>,
    pub ret_ty: PrimaryType,
    pub caps: Vec<String>,
    pub table_contracts: BTreeMap<String, ColumnFootprint>,
    pub isr_stack_limit: Option<u32>,
    pub body: Vec<PrimaryStmt>,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct VeridSubsetModule {
    pub name: String,
    pub profile: ExecProfile,
    pub max_caps: Option<Vec<String>>,
    pub records: Vec<VeridRecord>,
    pub tables: Vec<VeridTable>,
    pub procs: Vec<VeridProc>,
}

/// Lowers a Verid (`.vd`) subset module into the unified `PrimaryModule` IR.
pub fn lower_verid_subset(vd: &VeridSubsetModule) -> PrimaryModule {
    let mut m = PrimaryModule::new(&vd.name, SourceDialect::Verid, vd.profile)
        .with_standard_ocap_effects();

    if let Some(mc) = &vd.max_caps {
        m.module_ceiling_caps = Some(mc.iter().cloned().collect());
    }

    for rec in &vd.records {
        m.schemas.insert(
            rec.name.clone(),
            SchemaDecl {
                name: rec.name.clone(),
                brand_param: rec.arena_brand.clone(),
                states: BTreeSet::new(),
                fields: rec.fields.clone(),
            },
        );
    }

    for tbl in &vd.tables {
        m.slabs.insert(
            tbl.name.clone(),
            ColumnarSlabDecl {
                name: tbl.name.clone(),
                schema: tbl.record.clone(),
                capacity: tbl.rows,
            },
        );
    }

    for p in &vd.procs {
        let params = p
            .params
            .iter()
            .map(|(mode, name, ty)| ParamDecl {
                name: name.clone(),
                mode: *mode,
                ty: ty.clone(),
            })
            .collect();
        m.functions.insert(
            p.name.clone(),
            FnDecl {
                name: p.name.clone(),
                brand_params: Vec::new(),
                params,
                ret_ty: p.ret_ty.clone(),
                using_caps: Some(p.caps.iter().cloned().collect()),
                column_footprints: p.table_contracts.clone(),
                isr_max_stack_bytes: p.isr_stack_limit,
                body: p.body.clone(),
                line: p.line,
            },
        );
    }

    m
}
