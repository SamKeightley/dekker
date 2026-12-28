use std::collections::{BTreeMap, BTreeSet};

use primary_ir::{
    ColumnFootprint, ColumnarSlabDecl, ExecProfile, FnDecl, LinkWidth, ParamDecl, PassMode,
    PrimaryModule, PrimaryStmt, PrimaryType, SchemaDecl, SourceDialect,
};

/// Dekker (`.dk`) frontend subset modeling `[ModulePolicy]`, `columns`, `region Name[N]`,
/// `Id<Region>`, `[Capability(...)]`, `reads`/`writes` footprints, and `T ! E` functions.
#[derive(Debug, Clone)]
pub struct DekkerColumnsDecl {
    pub name: String,
    pub has_id_brand: Option<String>,
    pub fields: BTreeMap<String, PrimaryType>,
}

#[derive(Debug, Clone)]
pub struct DekkerRegionDecl {
    pub name: String,
    pub columns_schema: String,
    pub capacity: u32,
    pub id_width: LinkWidth,
}

#[derive(Debug, Clone)]
pub struct DekkerFnDecl {
    pub name: String,
    pub capabilities: Vec<String>,
    pub max_stack_bytes: Option<u32>,
    pub params: Vec<(PassMode, String, PrimaryType)>,
    pub ret_ty: PrimaryType,
    pub region_effects: BTreeMap<String, ColumnFootprint>,
    pub body: Vec<PrimaryStmt>,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct DekkerSubsetModule {
    pub namespace: String,
    pub environment: ExecProfile,
    pub allowed_capabilities: Option<Vec<String>>,
    pub columns: Vec<DekkerColumnsDecl>,
    pub regions: Vec<DekkerRegionDecl>,
    pub functions: Vec<DekkerFnDecl>,
}

/// Lowers a Dekker (`.dk`) subset module into the unified `PrimaryModule` IR.
pub fn lower_dekker_subset(dk: &DekkerSubsetModule) -> PrimaryModule {
    let mut m = PrimaryModule::new(&dk.namespace, SourceDialect::Dekker, dk.environment)
        .with_standard_ocap_effects();

    if let Some(caps) = &dk.allowed_capabilities {
        m.module_ceiling_caps = Some(caps.iter().cloned().collect());
    }

    for col in &dk.columns {
        m.schemas.insert(
            col.name.clone(),
            SchemaDecl {
                name: col.name.clone(),
                brand_param: col.has_id_brand.clone(),
                states: BTreeSet::new(),
                fields: col.fields.clone(),
            },
        );
    }

    for reg in &dk.regions {
        m.slabs.insert(
            reg.name.clone(),
            ColumnarSlabDecl {
                name: reg.name.clone(),
                schema: reg.columns_schema.clone(),
                capacity: reg.capacity,
            },
        );
    }

    for f in &dk.functions {
        let params = f
            .params
            .iter()
            .map(|(mode, name, ty)| ParamDecl {
                name: name.clone(),
                mode: *mode,
                ty: ty.clone(),
            })
            .collect();
        let using_caps = Some(f.capabilities.iter().cloned().collect());
        m.functions.insert(
            f.name.clone(),
            FnDecl {
                name: f.name.clone(),
                brand_params: Vec::new(),
                params,
                ret_ty: f.ret_ty.clone(),
                using_caps,
                column_footprints: f.region_effects.clone(),
                isr_max_stack_bytes: f.max_stack_bytes,
                body: f.body.clone(),
                line: f.line,
            },
        );
    }

    m
}
