use std::collections::BTreeMap;

use primary_ir::{
    ColumnFootprint, ColumnarSlabDecl, ExecProfile, FnDecl, ParamDecl, PassMode, PrimaryModule,
    PrimaryStmt, PrimaryType, SchemaDecl, SourceDialect,
};

/// Binchkn v3.0 (`.bck`) frontend subset modeling `@profile`, `schema Name[@G]`,
/// `Columnar[Schema, N]`, `Link[Schema @G]`, `using [...]` `@tail` OCap effects, and `must` guards.
#[derive(Debug, Clone)]
pub struct BinchknSchema {
    pub name: String,
    pub brand_param: Option<String>,
    pub states: Vec<String>,
    pub fields: BTreeMap<String, PrimaryType>,
}

#[derive(Debug, Clone)]
pub struct BinchknFn {
    pub name: String,
    pub brand_params: Vec<String>,
    pub params: Vec<(PassMode, String, PrimaryType)>,
    pub ret_ty: PrimaryType,
    pub using_effects: Vec<String>,
    pub columnar_footprints: BTreeMap<String, ColumnFootprint>,
    pub isr_budget: Option<u32>,
    pub stmts: Vec<PrimaryStmt>,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct BinchknSubsetModule {
    pub module_name: String,
    pub profile: ExecProfile,
    pub ceiling_effects: Option<Vec<String>>,
    pub schemas: Vec<BinchknSchema>,
    pub columnar_slabs: Vec<(String, String, u32)>,
    pub functions: Vec<BinchknFn>,
}

/// Lowers a Binchkn v3.0 (`.bck`) subset module into the unified `PrimaryModule` IR.
pub fn lower_binchkn_subset(bck: &BinchknSubsetModule) -> PrimaryModule {
    let mut m = PrimaryModule::new(&bck.module_name, SourceDialect::Binchkn, bck.profile)
        .with_standard_ocap_effects();

    if let Some(ceil) = &bck.ceiling_effects {
        m.module_ceiling_caps = Some(ceil.iter().cloned().collect());
    }

    for s in &bck.schemas {
        m.schemas.insert(
            s.name.clone(),
            SchemaDecl {
                name: s.name.clone(),
                brand_param: s.brand_param.clone(),
                states: s.states.iter().cloned().collect(),
                fields: s.fields.clone(),
            },
        );
    }

    for (name, schema, capacity) in &bck.columnar_slabs {
        m.slabs.insert(
            name.clone(),
            ColumnarSlabDecl {
                name: name.clone(),
                schema: schema.clone(),
                capacity: *capacity,
            },
        );
    }

    for f in &bck.functions {
        let params = f
            .params
            .iter()
            .map(|(mode, name, ty)| ParamDecl {
                name: name.clone(),
                mode: *mode,
                ty: ty.clone(),
            })
            .collect();
        m.functions.insert(
            f.name.clone(),
            FnDecl {
                name: f.name.clone(),
                brand_params: f.brand_params.clone(),
                params,
                ret_ty: f.ret_ty.clone(),
                using_caps: Some(f.using_effects.iter().cloned().collect()),
                column_footprints: f.columnar_footprints.clone(),
                isr_max_stack_bytes: f.isr_budget,
                body: f.stmts.clone(),
                line: f.line,
            },
        );
    }

    m
}
