#![forbid(unsafe_code)]

//! Deterministic fixed-point monomorphization pass for generic `struct`s,
//! generic `region`s (including `const` capacity parameters), and generic
//! functions with type and `const` value parameters (`P1.5` / `G5`).
//!
//! Functions constrained by `where P : has Schema` (with no `const` generic
//! parameters) are preserved for the schema-driven monomorphizer in `dekker-c23`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::comptime::{evaluate_module_constants, ConstValue};
use dekker_front::ast::{
    format_expr_canonical, AstArena, Attr, AttrArg, ColumnDecl, ColumnsDecl, ContractClause, Expr,
    ExprId, FieldDecl, FnBody, FnDecl, GenericParam, InterfaceDecl, InterfaceMethodSig, InterpPart,
    LambdaBody, LambdaParam, MigrateClause, MigrateDecl, Module, ParamDecl, QueryStage,
    ReduceClause, RegionDecl, RegionMember, Stmt, StmtId, StructDecl, SwitchArm, SwitchExprArm,
    SwitchPattern, SymId, TypeRef, UnaryOp, VariantCaseDecl,
};
use dekker_front::diag::{DiagnosticBag, Span};

const MAX_MONO_INSTANCES: usize = 256;
const MAX_MONO_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum MonoArg {
    Type(String),
    Const(i128),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WorkItem {
    Struct {
        name: String,
        args: Vec<MonoArg>,
        depth: usize,
        span: Span,
    },
    Region {
        name: String,
        args: Vec<MonoArg>,
        depth: usize,
        span: Span,
    },
    Fn {
        name: String,
        args: Vec<MonoArg>,
        depth: usize,
        span: Span,
    },
    OwnedRegion {
        schema: String,
        cap: Option<u32>,
        mangled: String,
        depth: usize,
        span: Span,
    },
}

fn is_has_schema_fn(f: &FnDecl) -> bool {
    !f.where_preds.is_empty()
        && f.where_preds.iter().any(|w| w.is_has)
        && !f
            .generic_params
            .iter()
            .any(|p| matches!(p, GenericParam::Const { .. }))
}

fn type_ref_mentions_owned_region(ty: &TypeRef) -> bool {
    if ty.name == "OwnedRegion" {
        return true;
    }
    if let Some((_, cap)) = ty.split_channel() {
        if !cap.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
            return true;
        }
    }
    if ty
        .unit
        .as_deref()
        .is_some_and(|u| u.contains("OwnedRegion"))
    {
        return true;
    }
    ty.error_ty
        .as_deref()
        .is_some_and(type_ref_mentions_owned_region)
}

/// Returns `true` if `module` declares or references any monomorphizable generics.
pub fn has_monomorphizable_generics(module: &Module) -> bool {
    if module.structs.iter().any(|s| !s.generic_params.is_empty())
        || module.regions.iter().any(|r| !r.generic_params.is_empty())
        || module
            .functions
            .iter()
            .any(|f| !f.generic_params.is_empty() && !is_has_schema_fn(f))
        || module
            .lattices
            .iter()
            .any(|f| !f.generic_params.is_empty() && !is_has_schema_fn(f))
    {
        return true;
    }
    if module.arena.exprs.iter().any(|e| match e {
        Expr::GenericInst { name, type_args } => {
            let n = module.arena.text.resolve(*name);
            if n == "Channel" {
                type_args.iter().any(|a| a.contains("OwnedRegion"))
                    || type_args.get(1).is_some_and(|cap| {
                        let t = cap.trim();
                        !t.is_empty() && !t.bytes().all(|b| b.is_ascii_digit() || b == b'_')
                    })
            } else if matches!(
                n,
                "ChunkPool" | "ChunkRange" | "SliceBuilder" | "SliceRange"
            ) {
                type_args.iter().any(|a| a.contains("OwnedRegion"))
            } else {
                true
            }
        }
        Expr::StructLit { type_args, .. } => !type_args.is_empty(),
        Expr::Lambda { params, .. } => params
            .iter()
            .any(|p| p.ty.as_ref().is_some_and(type_ref_mentions_owned_region)),
        _ => false,
    }) {
        return true;
    }
    if module.arena.stmts.iter().any(|s| match s {
        Stmt::VarDecl { ty: Some(t), .. } => type_ref_mentions_owned_region(t),
        _ => false,
    }) {
        return true;
    }
    module
        .type_aliases
        .iter()
        .any(|ta| type_ref_mentions_owned_region(&ta.base_ty))
        || module
            .consts
            .iter()
            .any(|c| type_ref_mentions_owned_region(&c.ty))
        || module.structs.iter().any(|s| {
            s.fields
                .iter()
                .any(|f| type_ref_mentions_owned_region(&f.ty))
        })
        || module.columns.iter().any(|c| {
            c.columns
                .iter()
                .any(|col| type_ref_mentions_owned_region(&col.ty))
        })
        || module.interfaces.iter().any(|i| {
            i.methods.iter().any(|m| {
                type_ref_mentions_owned_region(&m.ret_ty)
                    || m.params
                        .iter()
                        .any(|p| type_ref_mentions_owned_region(&p.ty))
            })
        })
        || module.regions.iter().any(|r| {
            r.members.iter().any(|m| match m {
                RegionMember::Column(col) => type_ref_mentions_owned_region(&col.ty),
                RegionMember::Include { .. } => false,
            }) || r.cases.iter().any(|c| {
                c.members.iter().any(|m| match m {
                    RegionMember::Column(col) => type_ref_mentions_owned_region(&col.ty),
                    RegionMember::Include { .. } => false,
                })
            })
        })
        || module.implements.iter().any(|imp| {
            imp.methods.iter().any(|m| {
                type_ref_mentions_owned_region(&m.ret_ty)
                    || m.params
                        .iter()
                        .any(|p| type_ref_mentions_owned_region(&p.ty))
            })
        })
        || module.functions.iter().any(|f| {
            type_ref_mentions_owned_region(&f.ret_ty)
                || f.params
                    .iter()
                    .any(|p| type_ref_mentions_owned_region(&p.ty))
        })
        || module.lattices.iter().any(|f| {
            type_ref_mentions_owned_region(&f.ret_ty)
                || f.params
                    .iter()
                    .any(|p| type_ref_mentions_owned_region(&p.ty))
        })
        || module.pipelines.iter().any(|p| {
            p.params
                .iter()
                .any(|pa| type_ref_mentions_owned_region(&pa.ty))
        })
}

/// Monomorphizes all reachable generic `struct`, `region`, and `fn` instantiations
/// into a concrete `Module`, or returns `None` when `module` uses no monomorphizable generics.
pub fn monomorphize_module(module: &Module, diags: &mut DiagnosticBag) -> Option<Module> {
    if !has_monomorphizable_generics(module) {
        return None;
    }
    let mut ctx = Monomorphizer::new(module, diags);
    ctx.run();
    Some(ctx.out)
}

struct Monomorphizer<'a> {
    src: &'a Module,
    diags: &'a mut DiagnosticBag,
    out: Module,
    const_ints: BTreeMap<String, i128>,
    generic_structs: BTreeMap<String, usize>,
    generic_regions: BTreeMap<String, usize>,
    generic_fns: BTreeMap<String, usize>,
    /// `(base_name, args) -> mangled_name`
    struct_insts: BTreeMap<(String, Vec<MonoArg>), String>,
    region_insts: BTreeMap<(String, Vec<MonoArg>), String>,
    fn_insts: BTreeMap<(String, Vec<MonoArg>), String>,
    owned_region_insts: BTreeSet<String>,
    /// `mangled_name -> (base_name, args)` for bidirectional call type-arg inference.
    mangled_origins: BTreeMap<String, (String, Vec<MonoArg>)>,
    emitted_structs: Vec<StructDecl>,
    emitted_regions: Vec<RegionDecl>,
    emitted_fns: Vec<FnDecl>,
    queue: VecDeque<WorkItem>,
    total_instances: usize,
    fn_ret_map: BTreeMap<String, TypeRef>,
    struct_fields_map: BTreeMap<String, BTreeMap<String, TypeRef>>,
    region_cols_map: BTreeMap<String, BTreeMap<String, TypeRef>>,
}

#[derive(Clone, Default)]
struct SubstEnv {
    types: BTreeMap<String, TypeRef>,
    consts: BTreeMap<String, i128>,
    shadowed: BTreeSet<String>,
    locals: BTreeMap<String, TypeRef>,
    depth: usize,
}

impl<'a> Monomorphizer<'a> {
    fn new(src: &'a Module, diags: &'a mut DiagnosticBag) -> Self {
        let mut const_ints = BTreeMap::new();
        for (name, val) in evaluate_module_constants(src).values {
            if let ConstValue::Int(v) = val {
                const_ints.insert(name, v);
            }
        }
        let mut generic_structs = BTreeMap::new();
        let mut struct_fields_map = BTreeMap::new();
        for (i, st) in src.structs.iter().enumerate() {
            if !st.generic_params.is_empty() {
                generic_structs.insert(st.name.clone(), i);
            } else {
                let fields = st
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty.clone()))
                    .collect();
                struct_fields_map.insert(st.name.clone(), fields);
            }
        }
        let mut generic_regions = BTreeMap::new();
        let mut region_cols_map = BTreeMap::new();
        for (i, reg) in src.regions.iter().enumerate() {
            if !reg.generic_params.is_empty() {
                generic_regions.insert(reg.name.clone(), i);
            } else {
                let mut cols = BTreeMap::new();
                for m in &reg.members {
                    if let RegionMember::Column(c) = m {
                        cols.insert(c.name.clone(), c.ty.clone());
                    }
                }
                region_cols_map.insert(reg.name.clone(), cols);
            }
        }
        let mut generic_fns = BTreeMap::new();
        let mut fn_ret_map = BTreeMap::new();
        for (i, f) in src.functions.iter().enumerate() {
            if !f.generic_params.is_empty() && !is_has_schema_fn(f) {
                generic_fns.insert(f.name.clone(), i);
            } else {
                fn_ret_map.insert(f.name.clone(), f.ret_ty.clone());
            }
        }
        for f in &src.lattices {
            if f.generic_params.is_empty() || is_has_schema_fn(f) {
                fn_ret_map.insert(f.name.clone(), f.ret_ty.clone());
            }
        }

        let out = Module {
            policy: src.policy.clone(),
            policy_span: src.policy_span,
            namespace: src.namespace.clone(),
            namespace_span: src.namespace_span,
            usings: src.usings.clone(),
            units: src.units.clone(),
            type_aliases: Vec::new(),
            consts: Vec::new(),
            enums: src.enums.clone(),
            structs: Vec::new(),
            columns: Vec::new(),
            interfaces: Vec::new(),
            protocols: src.protocols.clone(),
            phases: src.phases.clone(),
            regions: Vec::new(),
            implements: Vec::new(),
            functions: Vec::new(),
            lattices: Vec::new(),
            pipelines: Vec::new(),
            migrations: Vec::new(),
            claims: src.claims.clone(),
            arena: AstArena::new(),
            visibility_resolved: src.visibility_resolved,
            ..Module::default()
        };

        Self {
            src,
            diags,
            out,
            const_ints,
            generic_structs,
            generic_regions,
            generic_fns,
            struct_insts: BTreeMap::new(),
            region_insts: BTreeMap::new(),
            fn_insts: BTreeMap::new(),
            owned_region_insts: BTreeSet::new(),
            mangled_origins: BTreeMap::new(),
            emitted_structs: Vec::new(),
            emitted_regions: Vec::new(),
            emitted_fns: Vec::new(),
            queue: VecDeque::new(),
            total_instances: 0,
            fn_ret_map,
            struct_fields_map,
            region_cols_map,
        }
    }

    fn run(&mut self) {
        let empty = SubstEnv::default();

        // 0. Rewrite type aliases so generic instantiations in aliases (e.g. `type U32Box = Box<u32>;`) work
        for ta in &self.src.type_aliases {
            let mut ta_out = ta.clone();
            ta_out.base_ty = self.rewrite_type(&ta.base_ty, &empty);
            self.out.type_aliases.push(ta_out);
        }

        // 1. Copy & rewrite module constants
        for c in &self.src.consts {
            let mut c_out = c.clone();
            c_out.ty = self.rewrite_type(&c.ty, &empty);
            c_out.init = self.rewrite_expr(c.init, &mut empty.clone());
            self.out.consts.push(c_out);
        }

        // 2. Rewrite non-generic structs
        for st in &self.src.structs {
            if !st.generic_params.is_empty() {
                continue;
            }
            let fields: Vec<FieldDecl> = st
                .fields
                .iter()
                .map(|f| {
                    let mut f2 = f.clone();
                    f2.ty = self.rewrite_type(&f.ty, &empty);
                    f2
                })
                .collect();
            self.struct_fields_map.insert(
                st.name.clone(),
                fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty.clone()))
                    .collect(),
            );
            self.out.structs.push(StructDecl {
                attrs: st.attrs.clone(),
                is_pub: st.is_pub,
                is_wire: st.is_wire,
                name: st.name.clone(),
                generic_params: Vec::new(),
                fields,
                span: st.span,
            });
        }

        // 2b. Copy & rewrite `columns` schemas (types, `[CascadeFrom]`, and `derived_expr` into `out.arena`)
        for schema in &self.src.columns {
            let col_names: BTreeSet<String> =
                schema.columns.iter().map(|c| c.name.clone()).collect();
            let columns = schema
                .columns
                .iter()
                .map(|col| ColumnDecl {
                    attrs: self.rewrite_column_attrs(&col.attrs, &empty),
                    lattice_spec: col.lattice_spec.clone(),
                    is_ghost: col.is_ghost,
                    ty: self.rewrite_type(&col.ty, &empty),
                    name: col.name.clone(),
                    derived_expr: self.rewrite_derived_expr(col.derived_expr, &col_names, &empty),
                    span: col.span,
                })
                .collect();
            self.out.columns.push(ColumnsDecl {
                attrs: schema.attrs.clone(),
                is_pub: schema.is_pub,
                name: schema.name.clone(),
                columns,
                span: schema.span,
            });
        }

        // 2c. Rewrite `interface` declarations (types and contract expressions into `out.arena`)
        for iface in &self.src.interfaces {
            let methods = iface
                .methods
                .iter()
                .map(|m| {
                    let mut m_env = empty.clone();
                    m_env.shadowed.insert("self".to_string());
                    let ret_ty = self.rewrite_type(&m.ret_ty, &m_env);
                    let params: Vec<ParamDecl> = m
                        .params
                        .iter()
                        .map(|p| {
                            let mut p2 = p.clone();
                            p2.ty = self.rewrite_type(&p.ty, &m_env);
                            m_env.shadowed.insert(p2.name.clone());
                            m_env.locals.insert(p2.name.clone(), p2.ty.clone());
                            p2
                        })
                        .collect();
                    let contracts = self.rewrite_contracts(&m.contracts, &m_env);
                    InterfaceMethodSig {
                        attrs: m.attrs.clone(),
                        ret_ty,
                        name: m.name.clone(),
                        params,
                        effects: m.effects.clone(),
                        contracts,
                        span: m.span,
                    }
                })
                .collect();
            self.out.interfaces.push(InterfaceDecl {
                attrs: iface.attrs.clone(),
                is_pub: iface.is_pub,
                name: iface.name.clone(),
                methods,
                span: iface.span,
            });
        }

        // 3. Rewrite non-generic regions
        for reg in &self.src.regions {
            if !reg.generic_params.is_empty() {
                continue;
            }
            let rewritten =
                self.rewrite_region_decl(reg, reg.name.clone(), reg.capacity, None, &empty);
            self.out.regions.push(rewritten);
        }

        // 4. Rewrite implements
        for imp in &self.src.implements {
            let mut imp_out = imp.clone();
            let mut imp_env = empty.clone();
            imp_env.shadowed.insert("self".to_string());
            imp_out.methods = imp
                .methods
                .iter()
                .map(|m| self.rewrite_fn_decl(m, m.name.clone(), &imp_env))
                .collect();
            self.out.implements.push(imp_out);
        }

        // 5. Rewrite non-generic functions (and `where P : has Schema` functions) & `lattice` functions
        for f in &self.src.functions {
            if !f.generic_params.is_empty() && !is_has_schema_fn(f) {
                continue;
            }
            let rewritten = self.rewrite_fn_decl(f, f.name.clone(), &empty);
            self.fn_ret_map
                .insert(rewritten.name.clone(), rewritten.ret_ty.clone());
            self.out.functions.push(rewritten);
        }
        for f in &self.src.lattices {
            let rewritten = self.rewrite_fn_decl(f, f.name.clone(), &empty);
            self.fn_ret_map
                .insert(rewritten.name.clone(), rewritten.ret_ty.clone());
            self.out.lattices.push(rewritten);
        }

        // 6. Rewrite pipelines
        for pipe in &self.src.pipelines {
            let mut env = SubstEnv::default();
            let params: Vec<ParamDecl> = pipe
                .params
                .iter()
                .map(|p| {
                    let mut p2 = p.clone();
                    p2.ty = self.rewrite_type(&p.ty, &env);
                    env.locals.insert(p2.name.clone(), p2.ty.clone());
                    p2
                })
                .collect();
            let steps: Vec<StmtId> = pipe
                .steps
                .iter()
                .map(|&s| self.rewrite_stmt(s, &mut env))
                .collect();
            let mut pipe_out = pipe.clone();
            pipe_out.params = params;
            pipe_out.steps = steps;
            self.out.pipelines.push(pipe_out);
        }

        // 6b. Rewrite `migrate region` declarations (remapping `ExprId`s into `out.arena`)
        for mig in &self.src.migrations {
            let from_parsed = parse_type_ref_str(&mig.from_region, mig.span);
            let to_parsed = parse_type_ref_str(&mig.to_region, mig.span);
            let from_region = self.rewrite_type(&from_parsed, &empty).name;
            let to_region = self.rewrite_type(&to_parsed, &empty).name;
            let mut col_names = BTreeSet::new();
            if let Some(src_reg) = self.src.regions.iter().find(|r| r.name == mig.from_region) {
                col_names = self.collect_region_col_names(src_reg);
            }
            let clauses = mig
                .clauses
                .iter()
                .map(|cl| match cl {
                    MigrateClause::Keep { col, span } => MigrateClause::Keep {
                        col: col.clone(),
                        span: *span,
                    },
                    MigrateClause::Rename { from, to, span } => MigrateClause::Rename {
                        from: from.clone(),
                        to: to.clone(),
                        span: *span,
                    },
                    MigrateClause::Drop { col, span } => MigrateClause::Drop {
                        col: col.clone(),
                        span: *span,
                    },
                    MigrateClause::Add { col, expr, span } => {
                        let mut env = empty.clone();
                        for cn in &col_names {
                            env.shadowed.insert(cn.clone());
                        }
                        MigrateClause::Add {
                            col: col.clone(),
                            expr: self.rewrite_expr(*expr, &mut env),
                            span: *span,
                        }
                    }
                    MigrateClause::Transform {
                        from,
                        to,
                        expr,
                        span,
                    } => {
                        let mut env = empty.clone();
                        for cn in &col_names {
                            env.shadowed.insert(cn.clone());
                        }
                        env.shadowed.insert(from.clone());
                        MigrateClause::Transform {
                            from: from.clone(),
                            to: to.clone(),
                            expr: self.rewrite_expr(*expr, &mut env),
                            span: *span,
                        }
                    }
                })
                .collect();
            let mut contract_env = empty.clone();
            for cn in &col_names {
                contract_env.shadowed.insert(cn.clone());
            }
            if let Some(dst_reg) = self.src.regions.iter().find(|r| r.name == mig.to_region) {
                for cn in self.collect_region_col_names(dst_reg) {
                    contract_env.shadowed.insert(cn);
                }
            }
            let contracts = self.rewrite_contracts(&mig.contracts, &contract_env);
            self.out.migrations.push(MigrateDecl {
                attrs: mig.attrs.clone(),
                is_pub: mig.is_pub,
                from_region,
                to_region,
                clauses,
                contracts,
                span: mig.span,
            });
        }

        // 7. Drain monomorphization worklist to fixed point
        while let Some(item) = self.queue.pop_front() {
            match item {
                WorkItem::Struct {
                    name,
                    args,
                    depth,
                    span,
                } => self.instantiate_struct(&name, &args, depth, span),
                WorkItem::Region {
                    name,
                    args,
                    depth,
                    span,
                } => self.instantiate_region(&name, &args, depth, span),
                WorkItem::Fn {
                    name,
                    args,
                    depth,
                    span,
                } => self.instantiate_fn(&name, &args, depth, span),
                WorkItem::OwnedRegion {
                    schema,
                    cap,
                    mangled,
                    depth,
                    span,
                } => self.instantiate_owned_region(&schema, cap, &mangled, depth, span),
            }
        }

        // 8. Append instantiated declarations and topologically sort structs for C11 ordering
        self.out.structs.append(&mut self.emitted_structs);
        topo_sort_structs(&mut self.out.structs);
        self.out.regions.append(&mut self.emitted_regions);
        self.out.functions.append(&mut self.emitted_fns);
    }

    fn build_subst_env(
        &self,
        params: &[GenericParam],
        args: &[MonoArg],
        depth: usize,
        span: Span,
    ) -> SubstEnv {
        let mut env = SubstEnv {
            depth,
            ..SubstEnv::default()
        };
        for (p, a) in params.iter().zip(args.iter()) {
            match (p, a) {
                (GenericParam::Type { name, .. }, MonoArg::Type(t)) => {
                    env.types.insert(name.clone(), parse_type_ref_str(t, span));
                }
                (GenericParam::Const { name, .. }, MonoArg::Const(v)) => {
                    env.consts.insert(name.clone(), *v);
                }
                _ => {}
            }
        }
        env
    }

    fn instantiate_struct(&mut self, name: &str, args: &[MonoArg], depth: usize, span: Span) {
        let Some(&idx) = self.generic_structs.get(name) else {
            return;
        };
        let template = self.src.structs[idx].clone();
        let mangled = self.struct_insts[&(name.to_string(), args.to_vec())].clone();
        let env = self.build_subst_env(&template.generic_params, args, depth, span);
        let fields: Vec<FieldDecl> = template
            .fields
            .iter()
            .map(|f| {
                let mut f2 = f.clone();
                f2.ty = self.rewrite_type(&f.ty, &env);
                f2
            })
            .collect();
        self.struct_fields_map.insert(
            mangled.clone(),
            fields
                .iter()
                .map(|f| (f.name.clone(), f.ty.clone()))
                .collect(),
        );
        self.emitted_structs.push(StructDecl {
            attrs: template.attrs,
            is_pub: template.is_pub,
            is_wire: template.is_wire,
            name: mangled,
            generic_params: Vec::new(),
            fields,
            span: template.span,
        });
    }

    fn instantiate_region(&mut self, name: &str, args: &[MonoArg], depth: usize, span: Span) {
        let Some(&idx) = self.generic_regions.get(name) else {
            return;
        };
        let template = self.src.regions[idx].clone();
        let mangled = self.region_insts[&(name.to_string(), args.to_vec())].clone();
        let env = self.build_subst_env(&template.generic_params, args, depth, span);

        let mut capacity = template.capacity;
        let mut capacity_const = template.capacity_const.clone();
        if let Some(ref cname) = template.capacity_const {
            if let Some(&val) = env.consts.get(cname) {
                match u32::try_from(val) {
                    Ok(n) if n > 0 => {
                        capacity = n;
                        capacity_const = None;
                    }
                    _ => {
                        self.diags.error(
                            "DK-E303",
                            "generics",
                            format!(
                                "region `{name}` capacity `{cname}` must be a positive `u32`, found `{val}`"
                            ),
                            span,
                        );
                        capacity = 1;
                        capacity_const = None;
                    }
                }
            }
        }

        let rewritten =
            self.rewrite_region_decl(&template, mangled.clone(), capacity, capacity_const, &env);
        let mut cols = BTreeMap::new();
        for m in &rewritten.members {
            if let RegionMember::Column(c) = m {
                cols.insert(c.name.clone(), c.ty.clone());
            }
        }
        self.region_cols_map.insert(mangled, cols);
        self.emitted_regions.push(rewritten);
    }

    fn instantiate_fn(&mut self, name: &str, args: &[MonoArg], depth: usize, span: Span) {
        let Some(&idx) = self.generic_fns.get(name) else {
            return;
        };
        let template = self.src.functions[idx].clone();
        let mangled = self.fn_insts[&(name.to_string(), args.to_vec())].clone();
        let env = self.build_subst_env(&template.generic_params, args, depth, span);
        let rewritten = self.rewrite_fn_decl(&template, mangled.clone(), &env);
        self.fn_ret_map.insert(mangled, rewritten.ret_ty.clone());
        self.emitted_fns.push(rewritten);
    }

    fn request_owned_region(
        &mut self,
        schema_raw: &str,
        opt_cap_raw: Option<&str>,
        env: &SubstEnv,
        span: Span,
    ) -> String {
        let parsed_schema = parse_type_ref_str(schema_raw, span);
        let rewritten_schema = self.rewrite_type(&parsed_schema, env);
        let schema = rewritten_schema.name.clone();

        let is_columns_schema = self.src.columns.iter().any(|c| c.name == schema);
        let is_region_schema = self
            .src
            .regions
            .iter()
            .any(|r| r.name == schema && r.generic_params.is_empty())
            || self.region_cols_map.contains_key(&schema)
            || self.mangled_origins.contains_key(&schema);

        if !is_columns_schema && !is_region_schema {
            self.diags.error(
                "DK-E301",
                "generics",
                format!("unknown `columns` schema or `region` `{schema}` in `OwnedRegion`"),
                span,
            );
            return format!("OwnedRegion__{schema}");
        }

        if let Some(cap_raw) = opt_cap_raw {
            let trimmed = cap_raw.trim();
            let (cap_u32, cap_mangle) = match self.eval_const_arg(trimmed, env) {
                Some(val) => match u32::try_from(val) {
                    Ok(n) if n > 0 => (n, n.to_string()),
                    _ => {
                        self.diags.error(
                            "DK-E303",
                            "generics",
                            format!(
                                "`OwnedRegion<{schema}, {trimmed}>` capacity must be a positive `u32`, found `{val}`"
                            ),
                            span,
                        );
                        (1, sanitize_type_for_mangle(trimmed))
                    }
                },
                None => {
                    self.diags.error(
                        "DK-E303",
                        "generics",
                        format!(
                            "`OwnedRegion<{schema}, {trimmed}>` capacity must be a positive compile-time integer constant, found `{trimmed}`"
                        ),
                        span,
                    );
                    (1, sanitize_type_for_mangle(trimmed))
                }
            };
            let mangled = format!("OwnedRegion__{schema}__{cap_mangle}");
            if self.owned_region_insts.insert(mangled.clone()) {
                if !self.check_mono_limits(&mangled, env.depth, span) {
                    return mangled;
                }
                self.mangled_origins.insert(
                    mangled.clone(),
                    (
                        "OwnedRegion".to_string(),
                        vec![
                            MonoArg::Type(schema.clone()),
                            MonoArg::Const(i128::from(cap_u32)),
                        ],
                    ),
                );
                self.queue.push_back(WorkItem::OwnedRegion {
                    schema,
                    cap: Some(cap_u32),
                    mangled: mangled.clone(),
                    depth: env.depth + 1,
                    span,
                });
            }
            mangled
        } else {
            if !is_region_schema {
                self.diags.error(
                    "DK-E304",
                    "generics",
                    format!(
                        "`OwnedRegion<{schema}>` requires a capacity argument for `columns` schema `{schema}` (use `OwnedRegion<{schema}, Cap>`)"
                    ),
                    span,
                );
                return format!("OwnedRegion__{schema}");
            }
            let mangled = format!("OwnedRegion__{schema}");
            if self.owned_region_insts.insert(mangled.clone()) {
                if !self.check_mono_limits(&mangled, env.depth, span) {
                    return mangled;
                }
                self.mangled_origins.insert(
                    mangled.clone(),
                    (
                        "OwnedRegion".to_string(),
                        vec![MonoArg::Type(schema.clone())],
                    ),
                );
                self.queue.push_back(WorkItem::OwnedRegion {
                    schema,
                    cap: None,
                    mangled: mangled.clone(),
                    depth: env.depth + 1,
                    span,
                });
            }
            mangled
        }
    }

    fn expand_owned_region_members(
        &mut self,
        members: &[RegionMember],
        col_names: &BTreeSet<String>,
        self_env: &SubstEnv,
        from_out_arena: bool,
    ) -> Vec<RegionMember> {
        let mut out = Vec::new();
        for member in members {
            match member {
                RegionMember::Column(col) => {
                    let derived_expr = if from_out_arena {
                        col.derived_expr
                    } else {
                        self.rewrite_derived_expr(col.derived_expr, col_names, self_env)
                    };
                    out.push(RegionMember::Column(ColumnDecl {
                        attrs: self.rewrite_column_attrs(&col.attrs, self_env),
                        lattice_spec: col.lattice_spec.clone(),
                        is_ghost: col.is_ghost,
                        ty: self.rewrite_type(&col.ty, self_env),
                        name: col.name.clone(),
                        derived_expr,
                        span: col.span,
                    }));
                }
                RegionMember::Include { schema, span } => {
                    if let Some(cols_decl) =
                        self.src.columns.iter().find(|c| c.name == *schema).cloned()
                    {
                        for col in &cols_decl.columns {
                            out.push(RegionMember::Column(ColumnDecl {
                                attrs: self.rewrite_column_attrs(&col.attrs, self_env),
                                lattice_spec: col.lattice_spec.clone(),
                                is_ghost: col.is_ghost,
                                ty: self.rewrite_type(&col.ty, self_env),
                                name: col.name.clone(),
                                derived_expr: self.rewrite_derived_expr(
                                    col.derived_expr,
                                    col_names,
                                    self_env,
                                ),
                                span: col.span,
                            }));
                        }
                    } else {
                        out.push(RegionMember::Include {
                            schema: schema.clone(),
                            span: *span,
                        });
                    }
                }
            }
        }
        out
    }

    fn instantiate_owned_region(
        &mut self,
        schema: &str,
        cap: Option<u32>,
        mangled: &str,
        depth: usize,
        span: Span,
    ) {
        let mut self_env = SubstEnv {
            depth,
            ..SubstEnv::default()
        };
        self_env.types.insert(
            "Self".to_string(),
            TypeRef {
                name: mangled.to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span,
            },
        );
        let island_attrs = vec![Attr {
            name: "OwnedIsland".to_string(),
            args: Vec::new(),
            span,
        }];

        let synthesized =
            if let Some(cols_decl) = self.src.columns.iter().find(|c| c.name == schema).cloned() {
                let col_names: BTreeSet<String> =
                    cols_decl.columns.iter().map(|c| c.name.clone()).collect();
                let members: Vec<RegionMember> = cols_decl
                    .columns
                    .iter()
                    .map(|col| {
                        RegionMember::Column(ColumnDecl {
                            attrs: self.rewrite_column_attrs(&col.attrs, &self_env),
                            lattice_spec: col.lattice_spec.clone(),
                            is_ghost: col.is_ghost,
                            ty: self.rewrite_type(&col.ty, &self_env),
                            name: col.name.clone(),
                            derived_expr: self.rewrite_derived_expr(
                                col.derived_expr,
                                &col_names,
                                &self_env,
                            ),
                            span: col.span,
                        })
                    })
                    .collect();
                RegionDecl {
                    attrs: island_attrs,
                    is_pub: cols_decl.is_pub,
                    is_variant: false,
                    name: mangled.to_string(),
                    generic_params: Vec::new(),
                    capacity: cap.unwrap_or(1),
                    capacity_const: None,
                    phase: None,
                    members,
                    cases: Vec::new(),
                    span: cols_decl.span,
                }
            } else if let Some((src_reg, from_out_arena)) = self
                .src
                .regions
                .iter()
                .find(|r| r.name == schema && r.generic_params.is_empty())
                .map(|r| (r.clone(), false))
                .or_else(|| {
                    self.emitted_regions
                        .iter()
                        .find(|r| r.name == schema)
                        .map(|r| (r.clone(), true))
                })
                .or_else(|| {
                    self.out
                        .regions
                        .iter()
                        .find(|r| r.name == schema)
                        .map(|r| (r.clone(), true))
                })
            {
                let (capacity, capacity_const) = if let Some(c) = cap {
                    (c, None)
                } else if let Some(n) = src_reg
                    .capacity_const
                    .as_ref()
                    .and_then(|cname| self.const_ints.get(cname))
                    .and_then(|&val| u32::try_from(val).ok())
                    .filter(|&n| n > 0)
                {
                    (n, None)
                } else {
                    (src_reg.capacity, src_reg.capacity_const.clone())
                };
                let col_names = self.collect_region_col_names(&src_reg);
                let members = self.expand_owned_region_members(
                    &src_reg.members,
                    &col_names,
                    &self_env,
                    from_out_arena,
                );
                let cases = src_reg
                    .cases
                    .iter()
                    .map(|c| VariantCaseDecl {
                        name: c.name.clone(),
                        members: self.expand_owned_region_members(
                            &c.members,
                            &col_names,
                            &self_env,
                            from_out_arena,
                        ),
                        span: c.span,
                    })
                    .collect();
                RegionDecl {
                    attrs: island_attrs,
                    is_pub: src_reg.is_pub,
                    is_variant: src_reg.is_variant,
                    name: mangled.to_string(),
                    generic_params: Vec::new(),
                    capacity,
                    capacity_const,
                    phase: src_reg.phase.clone(),
                    members,
                    cases,
                    span: src_reg.span,
                }
            } else {
                return;
            };

        let mut cols = BTreeMap::new();
        for m in &synthesized.members {
            if let RegionMember::Column(c) = m {
                cols.insert(c.name.clone(), c.ty.clone());
            }
        }
        self.region_cols_map.insert(mangled.to_string(), cols);
        self.emitted_regions.push(synthesized);
    }

    fn collect_region_col_names(&self, reg: &RegionDecl) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let mut collect_members = |members: &[RegionMember]| {
            for m in members {
                match m {
                    RegionMember::Column(c) => {
                        names.insert(c.name.clone());
                    }
                    RegionMember::Include { schema, .. } => {
                        if let Some(cols) = self.src.columns.iter().find(|cs| cs.name == *schema) {
                            for c in &cols.columns {
                                names.insert(c.name.clone());
                            }
                        }
                    }
                }
            }
        };
        collect_members(&reg.members);
        for c in &reg.cases {
            collect_members(&c.members);
        }
        names
    }

    fn rewrite_derived_expr(
        &mut self,
        derived_expr: Option<ExprId>,
        col_names: &BTreeSet<String>,
        env: &SubstEnv,
    ) -> Option<ExprId> {
        derived_expr.map(|e| {
            let mut col_env = env.clone();
            for name in col_names {
                col_env.shadowed.insert(name.clone());
            }
            self.rewrite_expr(e, &mut col_env)
        })
    }

    fn rewrite_column_attrs(&mut self, attrs: &[Attr], env: &SubstEnv) -> Vec<Attr> {
        attrs
            .iter()
            .map(|a| {
                if a.name != "CascadeFrom" {
                    return a.clone();
                }
                let args = a
                    .args
                    .iter()
                    .map(|arg| {
                        let parsed = parse_type_ref_str(&arg.value, a.span);
                        let rewritten = self.rewrite_type(&parsed, env).format_dekker();
                        AttrArg {
                            key: arg.key.clone(),
                            value: rewritten,
                        }
                    })
                    .collect();
                Attr {
                    name: a.name.clone(),
                    args,
                    span: a.span,
                }
            })
            .collect()
    }

    fn rewrite_region_decl(
        &mut self,
        reg: &RegionDecl,
        name: String,
        capacity: u32,
        capacity_const: Option<String>,
        env: &SubstEnv,
    ) -> RegionDecl {
        let col_names = self.collect_region_col_names(reg);
        let members = reg
            .members
            .iter()
            .map(|m| self.rewrite_region_member(m, &col_names, env))
            .collect();
        let cases = reg
            .cases
            .iter()
            .map(|c| VariantCaseDecl {
                name: c.name.clone(),
                members: c
                    .members
                    .iter()
                    .map(|m| self.rewrite_region_member(m, &col_names, env))
                    .collect(),
                span: c.span,
            })
            .collect();
        RegionDecl {
            attrs: reg.attrs.clone(),
            is_pub: reg.is_pub,
            is_variant: reg.is_variant,
            name,
            generic_params: Vec::new(),
            capacity,
            capacity_const,
            phase: reg.phase.clone(),
            members,
            cases,
            span: reg.span,
        }
    }

    fn rewrite_region_member(
        &mut self,
        member: &RegionMember,
        col_names: &BTreeSet<String>,
        env: &SubstEnv,
    ) -> RegionMember {
        match member {
            RegionMember::Include { schema, span } => RegionMember::Include {
                schema: schema.clone(),
                span: *span,
            },
            RegionMember::Column(col) => RegionMember::Column(ColumnDecl {
                attrs: self.rewrite_column_attrs(&col.attrs, env),
                lattice_spec: col.lattice_spec.clone(),
                is_ghost: col.is_ghost,
                ty: self.rewrite_type(&col.ty, env),
                name: col.name.clone(),
                derived_expr: self.rewrite_derived_expr(col.derived_expr, col_names, env),
                span: col.span,
            }),
        }
    }

    fn rewrite_contracts(
        &mut self,
        contracts: &[ContractClause],
        env: &SubstEnv,
    ) -> Vec<ContractClause> {
        contracts
            .iter()
            .map(|c| {
                let mut contract_env = env.clone();
                contract_env.shadowed.insert("old".to_string());
                contract_env.shadowed.insert("result".to_string());
                contract_env.shadowed.insert("decreases".to_string());
                let expr = c.expr.map(|e| self.rewrite_expr(e, &mut contract_env));
                let extra_exprs: Vec<ExprId> = c
                    .extra_exprs
                    .iter()
                    .map(|&e| self.rewrite_expr(e, &mut contract_env))
                    .collect();
                let expr_text = if let Some(first_id) = expr {
                    let mut parts = vec![format_expr_canonical(&self.out.arena, first_id)];
                    for &extra_id in &extra_exprs {
                        parts.push(format_expr_canonical(&self.out.arena, extra_id));
                    }
                    parts.join(", ")
                } else {
                    substitute_consts_in_pred(&c.expr_text, &env.consts)
                };
                ContractClause {
                    kind: c.kind,
                    expr,
                    extra_exprs,
                    expr_text,
                    span: c.span,
                }
            })
            .collect()
    }

    fn rewrite_fn_decl(&mut self, f: &FnDecl, name: String, base_env: &SubstEnv) -> FnDecl {
        let mut env = base_env.clone();
        let ret_ty = self.rewrite_type(&f.ret_ty, &env);
        let params: Vec<ParamDecl> = f
            .params
            .iter()
            .map(|p| {
                let mut p2 = p.clone();
                p2.ty = self.rewrite_type(&p.ty, &env);
                env.shadowed.insert(p2.name.clone());
                env.locals.insert(p2.name.clone(), p2.ty.clone());
                p2
            })
            .collect();
        let contracts = self.rewrite_contracts(&f.contracts, &env);
        let body = match &f.body {
            FnBody::Todo => FnBody::Todo,
            FnBody::Block(stmts) => {
                let mut body_env = env.clone();
                let new_stmts = stmts
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut body_env))
                    .collect();
                FnBody::Block(new_stmts)
            }
        };
        let keep_has = is_has_schema_fn(f);
        FnDecl {
            attrs: f.attrs.clone(),
            is_pub: f.is_pub,
            is_ghost: f.is_ghost,
            ret_ty,
            name,
            type_params: if keep_has {
                f.type_params.clone()
            } else {
                Vec::new()
            },
            generic_params: if keep_has {
                f.generic_params.clone()
            } else {
                Vec::new()
            },
            params,
            where_preds: f.where_preds.clone(),
            effects: f.effects.clone(),
            contracts,
            body,
            span: f.span,
        }
    }

    fn resolve_generic_args(
        &mut self,
        item_kind: &str,
        item_name: &str,
        params: &[GenericParam],
        raw_args: &[String],
        env: &SubstEnv,
        span: Span,
    ) -> Option<Vec<MonoArg>> {
        if params.len() != raw_args.len() {
            self.diags.error(
                "DK-E304",
                "generics",
                format!(
                    "{item_kind} `{item_name}` expects {} generic argument(s), found {}",
                    params.len(),
                    raw_args.len()
                ),
                span,
            );
            return None;
        }
        let mut resolved = Vec::with_capacity(params.len());
        for (param, raw) in params.iter().zip(raw_args.iter()) {
            match param {
                GenericParam::Type { .. } => {
                    let parsed = parse_type_ref_str(raw, span);
                    let rewritten = self.rewrite_type(&parsed, env);
                    resolved.push(MonoArg::Type(rewritten.format_dekker()));
                }
                GenericParam::Const { name, .. } => {
                    let trimmed = raw.trim();
                    if let Some(val) = self.eval_const_arg(trimmed, env) {
                        resolved.push(MonoArg::Const(val));
                    } else {
                        self.diags.error(
                            "DK-E303",
                            "generics",
                            format!(
                                "const generic argument `{name}` for `{item_name}` must be a compile-time integer constant, found `{trimmed}`"
                            ),
                            span,
                        );
                        return None;
                    }
                }
            }
        }
        Some(resolved)
    }

    fn eval_const_arg(&self, raw: &str, env: &SubstEnv) -> Option<i128> {
        if let Some(&v) = env.consts.get(raw) {
            return Some(v);
        }
        if let Some(&v) = self.const_ints.get(raw) {
            return Some(v);
        }
        parse_int_literal_str(raw)
    }

    fn request_struct(
        &mut self,
        name: &str,
        args: Vec<MonoArg>,
        depth: usize,
        span: Span,
    ) -> String {
        let key = (name.to_string(), args.clone());
        if let Some(existing) = self.struct_insts.get(&key) {
            return existing.clone();
        }
        if !self.check_mono_limits(name, depth, span) {
            return name.to_string();
        }
        let mangled = mangle_name(name, &args);
        self.struct_insts.insert(key, mangled.clone());
        self.mangled_origins
            .insert(mangled.clone(), (name.to_string(), args.clone()));
        self.queue.push_back(WorkItem::Struct {
            name: name.to_string(),
            args,
            depth: depth + 1,
            span,
        });
        mangled
    }

    fn request_region(
        &mut self,
        name: &str,
        args: Vec<MonoArg>,
        depth: usize,
        span: Span,
    ) -> String {
        let key = (name.to_string(), args.clone());
        if let Some(existing) = self.region_insts.get(&key) {
            return existing.clone();
        }
        if !self.check_mono_limits(name, depth, span) {
            return name.to_string();
        }
        let mangled = mangle_name(name, &args);
        self.region_insts.insert(key, mangled.clone());
        self.mangled_origins
            .insert(mangled.clone(), (name.to_string(), args.clone()));
        self.queue.push_back(WorkItem::Region {
            name: name.to_string(),
            args,
            depth: depth + 1,
            span,
        });
        mangled
    }

    fn request_fn(&mut self, name: &str, args: Vec<MonoArg>, depth: usize, span: Span) -> String {
        let key = (name.to_string(), args.clone());
        if let Some(existing) = self.fn_insts.get(&key) {
            return existing.clone();
        }
        if !self.check_mono_limits(name, depth, span) {
            return name.to_string();
        }
        let mangled = mangle_name(name, &args);
        self.fn_insts.insert(key, mangled.clone());
        self.queue.push_back(WorkItem::Fn {
            name: name.to_string(),
            args,
            depth: depth + 1,
            span,
        });
        mangled
    }

    fn check_mono_limits(&mut self, name: &str, depth: usize, span: Span) -> bool {
        if depth > MAX_MONO_DEPTH || self.total_instances >= MAX_MONO_INSTANCES {
            self.diags.error(
                "DK-E303",
                "generics",
                format!("monomorphization limit exceeded while instantiating `{name}` (possible cyclic generic)"),
                span,
            );
            return false;
        }
        self.total_instances += 1;
        true
    }

    fn rewrite_type(&mut self, ty: &TypeRef, env: &SubstEnv) -> TypeRef {
        let substituted_refinement = ty
            .refinement
            .as_deref()
            .map(|pred| substitute_consts_in_pred(pred, &env.consts));

        // Direct type-parameter substitution (preserving outer `?`, `where`, and `! E`)
        if ty.unit.is_none() {
            if let Some(sub) = env.types.get(&ty.name) {
                let mut out = sub.clone();
                out.span = ty.span;
                if ty.optional {
                    out.optional = true;
                }
                out.refinement = match (out.refinement.take(), substituted_refinement) {
                    (Some(a), Some(b)) => Some(format!("({a}) && ({b})")),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                if let Some(err) = &ty.error_ty {
                    out.error_ty = Some(Box::new(self.rewrite_type(err, env)));
                }
                return out;
            }
        }

        let error_ty = ty
            .error_ty
            .as_ref()
            .map(|e| Box::new(self.rewrite_type(e, env)));

        // Handle non-escaping callable types `fn(P1, P2) -> R`
        if ty.name == "fn" {
            if let Some((param_strs, ret_str)) = ty.split_fn_sig() {
                let new_params: Vec<String> = param_strs
                    .iter()
                    .map(|p| {
                        let parsed = parse_type_ref_str(p, ty.span);
                        self.rewrite_type(&parsed, env).format_dekker()
                    })
                    .collect();
                let new_ret = self
                    .rewrite_type(&parse_type_ref_str(&ret_str, ty.span), env)
                    .format_dekker();
                return TypeRef {
                    name: "fn".to_string(),
                    unit: Some(format!("({}) -> {}", new_params.join(", "), new_ret)),
                    optional: ty.optional,
                    refinement: substituted_refinement,
                    error_ty,
                    span: ty.span,
                };
            }
        }

        // Handle `OwnedRegion<Schema, Cap>` and `OwnedRegion<Region>` synthesis
        if ty.name == "OwnedRegion" {
            if let Some((schema_raw, opt_cap_raw)) = ty.split_owned_region() {
                let mangled = self.request_owned_region(schema_raw, opt_cap_raw, env, ty.span);
                return TypeRef {
                    name: mangled,
                    unit: None,
                    optional: ty.optional,
                    refinement: substituted_refinement,
                    error_ty,
                    span: ty.span,
                };
            }
            self.diags.error(
                "DK-E304",
                "generics",
                "`OwnedRegion` requires `<Schema, Cap>` or `<Region>` type arguments".to_string(),
                ty.span,
            );
            return TypeRef {
                name: ty.name.clone(),
                unit: ty.unit.clone(),
                optional: ty.optional,
                refinement: substituted_refinement,
                error_ty,
                span: ty.span,
            };
        }

        // Handle `Span<T>` / `ReadOnlySpan<T>` element type rewriting
        if let Some((_, elem_raw)) = ty.split_span_elem() {
            let elem_ty = parse_type_ref_str(elem_raw, ty.span);
            let rewritten_elem = self.rewrite_type(&elem_ty, env).format_dekker();
            return TypeRef {
                name: ty.name.clone(),
                unit: Some(rewritten_elem),
                optional: ty.optional,
                refinement: substituted_refinement,
                error_ty,
                span: ty.span,
            };
        }

        // Handle `Channel<OwnedId<R>, Cap>` region & `const` capacity rewriting
        if let Some((reg_raw, cap_raw)) = ty.split_channel() {
            let reg_ty = parse_type_ref_str(reg_raw, ty.span);
            let rewritten_reg = self.rewrite_type(&reg_ty, env).format_dekker();
            let rewritten_cap = if let Some(val) = self.eval_const_arg(cap_raw.trim(), env) {
                val.to_string()
            } else {
                cap_raw.trim().to_string()
            };
            return TypeRef {
                name: "Channel".to_string(),
                unit: Some(format!("OwnedId<{rewritten_reg}>, {rewritten_cap}")),
                optional: ty.optional,
                refinement: substituted_refinement,
                error_ty,
                span: ty.span,
            };
        }

        // Handle `ChunkPool<R>` / `ChunkRange<R>` / `SliceBuilder<R>` region type rewriting
        if let Some((_, reg_raw)) = ty.split_chunk_or_slice_region() {
            let reg_ty = parse_type_ref_str(reg_raw, ty.span);
            let rewritten_reg = self.rewrite_type(&reg_ty, env).format_dekker();
            return TypeRef {
                name: ty.name.clone(),
                unit: Some(rewritten_reg),
                optional: ty.optional,
                refinement: substituted_refinement,
                error_ty,
                span: ty.span,
            };
        }

        // Handle Id<Region<...>> / ProvenId<Region<...>> / OwnedId<Region<...>[, Proto.State]> / SliceRange<Region<...>>
        if matches!(
            ty.name.as_str(),
            "Id" | "ProvenId" | "OwnedId" | "SliceRange"
        ) {
            let unit = if let Some((region_raw, proto, state)) = ty.split_owned_protocol() {
                let inner_ty = parse_type_ref_str(region_raw, ty.span);
                let rewritten_region = self.rewrite_type(&inner_ty, env).format_dekker();
                Some(format!("{rewritten_region}, {proto}.{state}"))
            } else {
                ty.unit.as_ref().map(|inner| {
                    let inner_ty = parse_type_ref_str(inner, ty.span);
                    self.rewrite_type(&inner_ty, env).format_dekker()
                })
            };
            return TypeRef {
                name: ty.name.clone(),
                unit,
                optional: ty.optional,
                refinement: substituted_refinement,
                error_ty,
                span: ty.span,
            };
        }

        // Generic struct instantiation in type position
        if let Some(&s_idx) = self.generic_structs.get(&ty.name) {
            let params = self.src.structs[s_idx].generic_params.clone();
            let raw_args = ty
                .unit
                .as_deref()
                .map(split_generic_args)
                .unwrap_or_default();
            if let Some(resolved) =
                self.resolve_generic_args("struct", &ty.name, &params, &raw_args, env, ty.span)
            {
                let mangled = self.request_struct(&ty.name, resolved, env.depth, ty.span);
                return TypeRef {
                    name: mangled,
                    unit: None,
                    optional: ty.optional,
                    refinement: substituted_refinement,
                    error_ty,
                    span: ty.span,
                };
            }
            return TypeRef {
                name: ty.name.clone(),
                unit: None,
                optional: ty.optional,
                refinement: substituted_refinement,
                error_ty,
                span: ty.span,
            };
        }

        // Generic region instantiation in type position
        if let Some(&r_idx) = self.generic_regions.get(&ty.name) {
            let params = self.src.regions[r_idx].generic_params.clone();
            let raw_args = ty
                .unit
                .as_deref()
                .map(split_generic_args)
                .unwrap_or_default();
            if let Some(resolved) =
                self.resolve_generic_args("region", &ty.name, &params, &raw_args, env, ty.span)
            {
                let mangled = self.request_region(&ty.name, resolved, env.depth, ty.span);
                return TypeRef {
                    name: mangled,
                    unit: None,
                    optional: ty.optional,
                    refinement: substituted_refinement,
                    error_ty,
                    span: ty.span,
                };
            }
            return TypeRef {
                name: ty.name.clone(),
                unit: None,
                optional: ty.optional,
                refinement: substituted_refinement,
                error_ty,
                span: ty.span,
            };
        }

        TypeRef {
            name: ty.name.clone(),
            unit: ty.unit.clone(),
            optional: ty.optional,
            refinement: substituted_refinement,
            error_ty,
            span: ty.span,
        }
    }

    fn remap_sym(&mut self, sym: SymId) -> SymId {
        self.out.arena.text.intern(self.src.arena.text.resolve(sym))
    }

    fn rewrite_stmt(&mut self, stmt_id: StmtId, env: &mut SubstEnv) -> StmtId {
        let span = self.src.arena.stmt_span(stmt_id);
        let is_const = self.src.arena.const_stmts.contains(&stmt_id);
        let is_comptime_if = self.src.arena.comptime_if_stmts.contains(&stmt_id);
        let is_ghost = self.src.arena.ghost_stmts.contains(&stmt_id);
        let src_loop_contracts = self.src.arena.loop_contracts.get(&stmt_id).cloned();
        let mut rewritten_loop_contracts: Option<Vec<ContractClause>> = None;
        let mapped = match self.src.arena.stmt(stmt_id).clone() {
            Stmt::VarDecl {
                is_using,
                ty,
                name,
                init,
            } => {
                let new_ty = ty.as_ref().map(|t| self.rewrite_type(t, env));
                let new_init = self.rewrite_expr(init, env);
                let vname = self.src.arena.text.resolve(name).to_string();
                env.shadowed.insert(vname.clone());
                let inferred = new_ty
                    .clone()
                    .or_else(|| self.infer_out_expr_type(new_init, env));
                if let Some(lt) = inferred {
                    env.locals.insert(vname, lt);
                }
                Stmt::VarDecl {
                    is_using,
                    ty: new_ty,
                    name: self.remap_sym(name),
                    init: new_init,
                }
            }
            Stmt::Assign { target, op, value } => Stmt::Assign {
                target: self.rewrite_expr(target, env),
                op,
                value: self.rewrite_expr(value, env),
            },
            Stmt::ExprStmt(e) => Stmt::ExprStmt(self.rewrite_expr(e, env)),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let new_cond = self.rewrite_expr(cond, env);
                let mut then_env = env.clone();
                let new_then = then_body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut then_env))
                    .collect();
                let mut else_env = env.clone();
                let new_else = else_body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut else_env))
                    .collect();
                Stmt::If {
                    cond: new_cond,
                    then_body: new_then,
                    else_body: new_else,
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let new_init = self.rewrite_expr(init, env);
                let mut body_env = env.clone();
                let vname = self.src.arena.text.resolve(var).to_string();
                body_env.shadowed.insert(vname.clone());
                if let Some(mut it) = self.infer_out_expr_type(new_init, env) {
                    if it.optional {
                        it.optional = false;
                        body_env.locals.insert(vname, it);
                    }
                }
                let new_body = body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut body_env))
                    .collect();
                let mut else_env = env.clone();
                let new_else = else_body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut else_env))
                    .collect();
                Stmt::With {
                    var: self.remap_sym(var),
                    init: new_init,
                    body: new_body,
                    else_body: new_else,
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                let new_scr = self.rewrite_expr(scrutinee, env);
                let new_arms = arms
                    .iter()
                    .map(|arm| {
                        let mut arm_env = env.clone();
                        let pattern = self.rewrite_switch_pattern(&arm.pattern, &mut arm_env);
                        let body = arm
                            .body
                            .iter()
                            .map(|&s| self.rewrite_stmt(s, &mut arm_env))
                            .collect();
                        SwitchArm {
                            pattern,
                            body,
                            span: arm.span,
                        }
                    })
                    .collect();
                Stmt::Switch {
                    scrutinee: new_scr,
                    arms: new_arms,
                }
            }
            Stmt::While { cond, body } => {
                let new_cond = self.rewrite_expr(cond, env);
                let mut body_env = env.clone();
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts = Some(self.rewrite_contracts(cs, &body_env));
                }
                let new_body = body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut body_env))
                    .collect();
                Stmt::While {
                    cond: new_cond,
                    body: new_body,
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut loop_env = env.clone();
                let new_init = init.map(|s| self.rewrite_stmt(s, &mut loop_env));
                let new_cond = cond.map(|e| self.rewrite_expr(e, &mut loop_env));
                let new_step = step.map(|s| self.rewrite_stmt(s, &mut loop_env));
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts = Some(self.rewrite_contracts(cs, &loop_env));
                }
                let new_body = body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut loop_env))
                    .collect();
                Stmt::For {
                    init: new_init,
                    cond: new_cond,
                    step: new_step,
                    body: new_body,
                }
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let new_start = self.rewrite_expr(start, env);
                let new_end = self.rewrite_expr(end, env);
                let mut body_env = env.clone();
                let vname = self.src.arena.text.resolve(var).to_string();
                body_env.shadowed.insert(vname.clone());
                if let Some(t) = self
                    .infer_out_expr_type(new_start, env)
                    .or_else(|| self.infer_out_expr_type(new_end, env))
                {
                    body_env.locals.insert(vname, t);
                }
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts = Some(self.rewrite_contracts(cs, &body_env));
                }
                let new_body = body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut body_env))
                    .collect();
                Stmt::ForRange {
                    var: self.remap_sym(var),
                    start: new_start,
                    end: new_end,
                    body: new_body,
                }
            }
            Stmt::Defer { body } => {
                let mut body_env = env.clone();
                Stmt::Defer {
                    body: body
                        .iter()
                        .map(|&s| self.rewrite_stmt(s, &mut body_env))
                        .collect(),
                }
            }
            Stmt::Break => Stmt::Break,
            Stmt::Continue => Stmt::Continue,
            Stmt::Parallel(body) => {
                let mut body_env = env.clone();
                Stmt::Parallel(
                    body.iter()
                        .map(|&s| self.rewrite_stmt(s, &mut body_env))
                        .collect(),
                )
            }
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions,
                body,
            } => {
                let new_reg = self.rewrite_expr(region_expr, env);
                let new_reductions = reductions
                    .iter()
                    .map(|r| ReduceClause {
                        acc: self.remap_sym(r.acc),
                        op: r.op,
                        span: r.span,
                    })
                    .collect();
                let mut body_env = env.clone();
                let vname = self.src.arena.text.resolve(var).to_string();
                body_env.shadowed.insert(vname);
                if let Some(cs) = src_loop_contracts.as_deref() {
                    rewritten_loop_contracts = Some(self.rewrite_contracts(cs, &body_env));
                }
                let new_body = body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut body_env))
                    .collect();
                Stmt::Foreach {
                    parallel,
                    var: self.remap_sym(var),
                    region_expr: new_reg,
                    reductions: new_reductions,
                    body: new_body,
                }
            }
            Stmt::Snapshot { region_expr, body } => {
                let new_reg = self.rewrite_expr(region_expr, env);
                let mut body_env = env.clone();
                let new_body = body
                    .iter()
                    .map(|&s| self.rewrite_stmt(s, &mut body_env))
                    .collect();
                Stmt::Snapshot {
                    region_expr: new_reg,
                    body: new_body,
                }
            }
            Stmt::GhostBlock(body) => {
                let mut body_env = env.clone();
                Stmt::GhostBlock(
                    body.iter()
                        .map(|&s| self.rewrite_stmt(s, &mut body_env))
                        .collect(),
                )
            }
            Stmt::Return(opt) => Stmt::Return(opt.map(|e| self.rewrite_expr(e, env))),
        };
        let final_loop_contracts = rewritten_loop_contracts.or_else(|| {
            src_loop_contracts
                .as_deref()
                .map(|cs| self.rewrite_contracts(cs, env))
        });
        let new_id = self.out.arena.alloc_stmt(mapped, span);
        if is_const {
            self.out.arena.const_stmts.insert(new_id);
        }
        if is_comptime_if {
            self.out.arena.comptime_if_stmts.insert(new_id);
        }
        if is_ghost {
            self.out.arena.ghost_stmts.insert(new_id);
        }
        if let Some(cs) = final_loop_contracts {
            self.out.arena.loop_contracts.insert(new_id, cs);
        }
        new_id
    }

    fn rewrite_switch_pattern(
        &mut self,
        pattern: &SwitchPattern,
        env: &mut SubstEnv,
    ) -> SwitchPattern {
        match pattern {
            SwitchPattern::Expr(e) => SwitchPattern::Expr(self.rewrite_expr(*e, env)),
            SwitchPattern::Ok(b) => {
                if let Some(sym) = b {
                    env.shadowed
                        .insert(self.src.arena.text.resolve(*sym).to_string());
                }
                SwitchPattern::Ok(b.map(|s| self.remap_sym(s)))
            }
            SwitchPattern::Err(b) => {
                if let Some(sym) = b {
                    env.shadowed
                        .insert(self.src.arena.text.resolve(*sym).to_string());
                }
                SwitchPattern::Err(b.map(|s| self.remap_sym(s)))
            }
            SwitchPattern::Some(b) => {
                if let Some(sym) = b {
                    env.shadowed
                        .insert(self.src.arena.text.resolve(*sym).to_string());
                }
                SwitchPattern::Some(b.map(|s| self.remap_sym(s)))
            }
            SwitchPattern::None => SwitchPattern::None,
            SwitchPattern::Default => SwitchPattern::Default,
        }
    }

    fn rewrite_expr(&mut self, expr_id: ExprId, env: &mut SubstEnv) -> ExprId {
        let span = self.src.arena.expr_span(expr_id);
        let mapped = match self.src.arena.expr(expr_id).clone() {
            Expr::IntLit(s) => Expr::IntLit(s),
            Expr::FloatLit(s) => Expr::FloatLit(s),
            Expr::StrLit(s) => Expr::StrLit(s),
            Expr::InterpStr(parts) => Expr::InterpStr(
                parts
                    .into_iter()
                    .map(|p| match p {
                        InterpPart::Literal(s) => InterpPart::Literal(s),
                        InterpPart::Expr(e) => InterpPart::Expr(self.rewrite_expr(e, env)),
                    })
                    .collect(),
            ),
            Expr::CharLit(v, raw) => Expr::CharLit(v, raw),
            Expr::BoolLit(b) => Expr::BoolLit(b),
            Expr::NoneLit => Expr::NoneLit,
            Expr::Ident(sym) => {
                let name = self.src.arena.text.resolve(sym);
                if !env.shadowed.contains(name) {
                    if let Some(&val) = env.consts.get(name) {
                        if val < 0 {
                            let inner = self
                                .out
                                .arena
                                .alloc_expr(Expr::IntLit(val.unsigned_abs().to_string()), span);
                            return self.out.arena.alloc_expr(
                                Expr::Unary {
                                    op: UnaryOp::Neg,
                                    rhs: inner,
                                },
                                span,
                            );
                        }
                        return self
                            .out
                            .arena
                            .alloc_expr(Expr::IntLit(val.to_string()), span);
                    }
                    if let Some(sub_ty) = env.types.get(name) {
                        let s = self.out.arena.text.intern(&sub_ty.name);
                        return self.out.arena.alloc_expr(Expr::Ident(s), span);
                    }
                }
                Expr::Ident(self.remap_sym(sym))
            }
            Expr::GenericInst { name, type_args } => {
                let gname = self.src.arena.text.resolve(name).to_string();
                if gname == "Channel" {
                    let new_args = type_args
                        .iter()
                        .enumerate()
                        .map(|(idx, a)| {
                            if idx == 0 {
                                let parsed = parse_type_ref_str(a, span);
                                self.rewrite_type(&parsed, env).format_dekker()
                            } else if let Some(val) = self.eval_const_arg(a.trim(), env) {
                                val.to_string()
                            } else {
                                a.trim().to_string()
                            }
                        })
                        .collect();
                    Expr::GenericInst {
                        name: self.remap_sym(name),
                        type_args: new_args,
                    }
                } else if matches!(
                    gname.as_str(),
                    "ChunkPool" | "ChunkRange" | "SliceBuilder" | "SliceRange"
                ) {
                    let new_args = type_args
                        .iter()
                        .map(|a| {
                            let parsed = parse_type_ref_str(a, span);
                            self.rewrite_type(&parsed, env).format_dekker()
                        })
                        .collect();
                    Expr::GenericInst {
                        name: self.remap_sym(name),
                        type_args: new_args,
                    }
                } else {
                    let mangled = self.resolve_generic_inst(&gname, &type_args, env, span);
                    let sym = self.out.arena.text.intern(&mangled);
                    Expr::Ident(sym)
                }
            }
            Expr::Field { base, field } => Expr::Field {
                base: self.rewrite_expr(base, env),
                field: self.remap_sym(field),
            },
            Expr::OptionalField { base, field } => Expr::OptionalField {
                base: self.rewrite_expr(base, env),
                field: self.remap_sym(field),
            },
            Expr::NumericConversion {
                receiver,
                method,
                target,
            } => {
                let target_name = self.src.arena.text.resolve(target);
                let resolved_target = env
                    .types
                    .get(target_name)
                    .map(|t| t.name.as_str())
                    .unwrap_or(target_name);
                let target_sym = self.out.arena.text.intern(resolved_target);
                Expr::NumericConversion {
                    receiver: self.rewrite_expr(receiver, env),
                    method: self.remap_sym(method),
                    target: target_sym,
                }
            }
            Expr::BitIndex { base, bit } => Expr::BitIndex {
                base: self.rewrite_expr(base, env),
                bit: self.rewrite_expr(bit, env),
            },
            Expr::BitSlice { base, hi, lo } => Expr::BitSlice {
                base: self.rewrite_expr(base, env),
                hi: self.rewrite_expr(hi, env),
                lo: self.rewrite_expr(lo, env),
            },
            Expr::Grouped(inner) => Expr::Grouped(self.rewrite_expr(inner, env)),
            Expr::Unary { op, rhs } => Expr::Unary {
                op,
                rhs: self.rewrite_expr(rhs, env),
            },
            Expr::Binary { op, lhs, rhs } => Expr::Binary {
                op,
                lhs: self.rewrite_expr(lhs, env),
                rhs: self.rewrite_expr(rhs, env),
            },
            Expr::Call { callee, args } => {
                let is_column_arg_method = matches!(
                    self.src.arena.expr(callee),
                    Expr::Field { field, .. }
                        if matches!(
                            self.src.arena.text.resolve(*field),
                            "ColumnSpan" | "Sum" | "Min" | "Max" | "Avg" | "Count"
                        )
                );
                let new_args: Vec<ExprId> = args
                    .iter()
                    .enumerate()
                    .map(|(idx, &a)| {
                        match (
                            is_column_arg_method && idx == 0 && args.len() == 1,
                            self.src.arena.expr(a),
                        ) {
                            (true, Expr::Ident(sym))
                                if !env.consts.contains_key(self.src.arena.text.resolve(*sym))
                                    && !env
                                        .locals
                                        .contains_key(self.src.arena.text.resolve(*sym)) =>
                            {
                                let arg_span = self.src.arena.expr_span(a);
                                let sym_out = self.remap_sym(*sym);
                                self.out.arena.alloc_expr(Expr::Ident(sym_out), arg_span)
                            }
                            _ => self.rewrite_expr(a, env),
                        }
                    })
                    .collect();
                // Support inferred generic function calls (`Swap(p)`, `Max(a, b)`) without `<...>`.
                let new_callee = if let Expr::Ident(fn_sym) = self.src.arena.expr(callee) {
                    let fname = self.src.arena.text.resolve(*fn_sym).to_string();
                    if self.generic_fns.contains_key(&fname) {
                        let mangled = self.infer_and_request_fn(&fname, &new_args, env, span);
                        let sym = self.out.arena.text.intern(&mangled);
                        self.out.arena.alloc_expr(Expr::Ident(sym), span)
                    } else {
                        self.rewrite_expr(callee, env)
                    }
                } else {
                    self.rewrite_expr(callee, env)
                };
                Expr::Call {
                    callee: new_callee,
                    args: new_args,
                }
            }
            Expr::StructLit {
                ty_name,
                type_args,
                fields,
                has_default_rest,
            } => {
                let new_ty_name = match ty_name {
                    Some(sym) => {
                        let sname = self.src.arena.text.resolve(sym).to_string();
                        if !type_args.is_empty() {
                            if let Some(&s_idx) = self.generic_structs.get(&sname) {
                                let params = self.src.structs[s_idx].generic_params.clone();
                                if let Some(resolved) = self.resolve_generic_args(
                                    "struct", &sname, &params, &type_args, env, span,
                                ) {
                                    let mangled =
                                        self.request_struct(&sname, resolved, env.depth, span);
                                    Some(self.out.arena.text.intern(&mangled))
                                } else {
                                    Some(self.remap_sym(sym))
                                }
                            } else {
                                self.diags.error(
                                    "DK-E301",
                                    "generics",
                                    format!("`{sname}` is not a generic struct"),
                                    span,
                                );
                                Some(self.remap_sym(sym))
                            }
                        } else if let Some(sub) = env.types.get(&sname) {
                            Some(self.out.arena.text.intern(&sub.name))
                        } else {
                            Some(self.remap_sym(sym))
                        }
                    }
                    None => None,
                };
                let new_fields = fields
                    .iter()
                    .map(|&(fsym, val)| (self.remap_sym(fsym), self.rewrite_expr(val, env)))
                    .collect();
                Expr::StructLit {
                    ty_name: new_ty_name,
                    type_args: Vec::new(),
                    fields: new_fields,
                    has_default_rest,
                }
            }
            Expr::Switch { scrutinee, arms } => {
                let new_scr = self.rewrite_expr(scrutinee, env);
                let new_arms = arms
                    .iter()
                    .map(|arm| {
                        let mut arm_env = env.clone();
                        let pattern = self.rewrite_switch_pattern(&arm.pattern, &mut arm_env);
                        let value = self.rewrite_expr(arm.value, &mut arm_env);
                        SwitchExprArm {
                            pattern,
                            value,
                            span: arm.span,
                        }
                    })
                    .collect();
                Expr::Switch {
                    scrutinee: new_scr,
                    arms: new_arms,
                }
            }
            Expr::Try(inner) => Expr::Try(self.rewrite_expr(inner, env)),
            Expr::Ref(inner) => Expr::Ref(self.rewrite_expr(inner, env)),
            Expr::Move(inner) => Expr::Move(self.rewrite_expr(inner, env)),
            Expr::OutVar(sym) => {
                env.shadowed
                    .insert(self.src.arena.text.resolve(sym).to_string());
                Expr::OutVar(self.remap_sym(sym))
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => {
                let new_scr = self.rewrite_expr(scrutinee, env);
                if let Some(sym) = binding {
                    env.shadowed
                        .insert(self.src.arena.text.resolve(sym).to_string());
                }
                Expr::IsPattern {
                    scrutinee: new_scr,
                    kind,
                    binding: binding.map(|s| self.remap_sym(s)),
                }
            }
            Expr::Query { source, stages } => {
                let new_src = self.rewrite_expr(source, env);
                let new_stages = stages
                    .iter()
                    .map(|st| {
                        let new_rhs = st.rhs_region.map(|rhs| self.rewrite_expr(rhs, env));
                        let mut stage_env = env.clone();
                        stage_env
                            .shadowed
                            .insert(self.src.arena.text.resolve(st.lambda_param).to_string());
                        if let Some(sp) = st.second_param {
                            stage_env
                                .shadowed
                                .insert(self.src.arena.text.resolve(sp).to_string());
                        }
                        QueryStage {
                            op: st.op.clone(),
                            rhs_region: new_rhs,
                            lambda_param: self.remap_sym(st.lambda_param),
                            second_param: st.second_param.map(|s| self.remap_sym(s)),
                            lambda_body: self.rewrite_expr(st.lambda_body, &mut stage_env),
                            is_zero_arg: st.is_zero_arg,
                            span: st.span,
                        }
                    })
                    .collect();
                Expr::Query {
                    source: new_src,
                    stages: new_stages,
                }
            }
            Expr::Lambda { params, body } => {
                let mut lam_env = env.clone();
                let new_params: Vec<LambdaParam> = params
                    .iter()
                    .map(|lp| {
                        let new_ty = lp.ty.as_ref().map(|t| self.rewrite_type(t, env));
                        let pname = self.src.arena.text.resolve(lp.name).to_string();
                        lam_env.shadowed.insert(pname.clone());
                        if let Some(t) = &new_ty {
                            lam_env.locals.insert(pname, t.clone());
                        } else {
                            lam_env.locals.remove(&pname);
                        }
                        LambdaParam {
                            ty: new_ty,
                            name: self.remap_sym(lp.name),
                            span: lp.span,
                        }
                    })
                    .collect();
                let new_body = match body {
                    LambdaBody::Expr(e) => LambdaBody::Expr(self.rewrite_expr(e, &mut lam_env)),
                    LambdaBody::Block(stmts) => LambdaBody::Block(
                        stmts
                            .iter()
                            .map(|&s| self.rewrite_stmt(s, &mut lam_env))
                            .collect(),
                    ),
                };
                Expr::Lambda {
                    params: new_params,
                    body: new_body,
                }
            }
            Expr::OkVal(opt) => Expr::OkVal(opt.map(|e| self.rewrite_expr(e, env))),
            Expr::ErrVal(e) => Expr::ErrVal(self.rewrite_expr(e, env)),
        };
        self.out.arena.alloc_expr(mapped, span)
    }

    fn resolve_generic_inst(
        &mut self,
        name: &str,
        raw_args: &[String],
        env: &SubstEnv,
        span: Span,
    ) -> String {
        if name == "OwnedRegion" {
            return match raw_args {
                [schema_raw] => self.request_owned_region(schema_raw, None, env, span),
                [schema_raw, cap_raw] => {
                    self.request_owned_region(schema_raw, Some(cap_raw), env, span)
                }
                _ => {
                    self.diags.error(
                        "DK-E304",
                        "generics",
                        format!(
                            "`OwnedRegion` expects 1 or 2 generic arguments (`OwnedRegion<Schema, Cap>` or `OwnedRegion<Region>`), found {}",
                            raw_args.len()
                        ),
                        span,
                    );
                    name.to_string()
                }
            };
        }
        if let Some(&r_idx) = self.generic_regions.get(name) {
            let params = self.src.regions[r_idx].generic_params.clone();
            if let Some(resolved) =
                self.resolve_generic_args("region", name, &params, raw_args, env, span)
            {
                return self.request_region(name, resolved, env.depth, span);
            }
            return name.to_string();
        }
        if let Some(&f_idx) = self.generic_fns.get(name) {
            let params = self.src.functions[f_idx].generic_params.clone();
            if let Some(resolved) =
                self.resolve_generic_args("function", name, &params, raw_args, env, span)
            {
                return self.request_fn(name, resolved, env.depth, span);
            }
            return name.to_string();
        }
        if let Some(&s_idx) = self.generic_structs.get(name) {
            let params = self.src.structs[s_idx].generic_params.clone();
            if let Some(resolved) =
                self.resolve_generic_args("struct", name, &params, raw_args, env, span)
            {
                return self.request_struct(name, resolved, env.depth, span);
            }
            return name.to_string();
        }
        self.diags.error(
            "DK-E301",
            "generics",
            format!("unknown generic `{name}`"),
            span,
        );
        name.to_string()
    }

    fn infer_and_request_fn(
        &mut self,
        fname: &str,
        args: &[ExprId],
        env: &SubstEnv,
        span: Span,
    ) -> String {
        let f_idx = self.generic_fns[fname];
        let func = self.src.functions[f_idx].clone();
        let mut bound_types: BTreeMap<String, String> = BTreeMap::new();
        let mut bound_consts: BTreeMap<String, i128> = BTreeMap::new();

        for (param, &arg_id) in func.params.iter().zip(args.iter()) {
            if let Some(arg_ty) = self.infer_out_expr_type(arg_id, env) {
                self.unify_pattern_type(
                    &param.ty,
                    &arg_ty,
                    &func.generic_params,
                    &mut bound_types,
                    &mut bound_consts,
                    span,
                );
            }
        }

        let mut resolved = Vec::with_capacity(func.generic_params.len());
        for gp in &func.generic_params {
            match gp {
                GenericParam::Type { name, .. } => {
                    if let Some(ty) = bound_types.get(name) {
                        resolved.push(MonoArg::Type(ty.clone()));
                    } else {
                        self.diags.error(
                            "DK-E303",
                            "generics",
                            format!(
                                "cannot infer generic type argument `{name}` for `{fname}`; specify explicit `<...>` arguments"
                            ),
                            span,
                        );
                        return fname.to_string();
                    }
                }
                GenericParam::Const { name, .. } => {
                    if let Some(&val) = bound_consts.get(name) {
                        resolved.push(MonoArg::Const(val));
                    } else {
                        self.diags.error(
                            "DK-E303",
                            "generics",
                            format!(
                                "cannot infer const generic argument `{name}` for `{fname}`; specify explicit `<...>` arguments"
                            ),
                            span,
                        );
                        return fname.to_string();
                    }
                }
            }
        }
        self.request_fn(fname, resolved, env.depth, span)
    }

    fn unify_pattern_type(
        &mut self,
        pattern: &TypeRef,
        actual: &TypeRef,
        params: &[GenericParam],
        bound_types: &mut BTreeMap<String, String>,
        bound_consts: &mut BTreeMap<String, i128>,
        span: Span,
    ) {
        if pattern.unit.is_none()
            && params
                .iter()
                .any(|p| matches!(p, GenericParam::Type { name, .. } if name == &pattern.name))
        {
            let mut concrete = actual.clone();
            if pattern.optional {
                concrete.optional = false;
            }
            if pattern.error_ty.is_some() {
                concrete.error_ty = None;
            }
            let rendered = concrete.format_dekker();
            if let Some(prev) = bound_types.get(&pattern.name) {
                if prev != &rendered {
                    self.diags.error(
                        "DK-E303",
                        "generics",
                        format!(
                            "conflicting inferred types for `{}`: `{}` vs `{}`",
                            pattern.name, prev, rendered
                        ),
                        span,
                    );
                }
            } else {
                bound_types.insert(pattern.name.clone(), rendered);
            }
            return;
        }

        if let (Some(pe), Some(ae)) = (&pattern.error_ty, &actual.error_ty) {
            self.unify_pattern_type(pe, ae, params, bound_types, bound_consts, span);
        }

        if pattern.name == "Channel" && actual.name == "Channel" {
            if let (Some((pr, pcap)), Some((ar, acap))) =
                (pattern.split_channel(), actual.split_channel())
            {
                let p_inner = parse_type_ref_str(pr, span);
                let a_inner = parse_type_ref_str(ar, span);
                self.unify_pattern_type(
                    &p_inner,
                    &a_inner,
                    params,
                    bound_types,
                    bound_consts,
                    span,
                );
                let trimmed = pcap.trim();
                if params
                    .iter()
                    .any(|p| matches!(p, GenericParam::Const { name, .. } if name == trimmed))
                {
                    if let Some(val) = self.eval_const_arg(acap.trim(), &SubstEnv::default()) {
                        if let Some(&prev) = bound_consts.get(trimmed) {
                            if prev != val {
                                self.diags.error(
                                    "DK-E303",
                                    "generics",
                                    format!(
                                        "conflicting inferred const values for `{trimmed}`: `{prev}` vs `{val}`"
                                    ),
                                    span,
                                );
                            }
                        } else {
                            bound_consts.insert(trimmed.to_string(), val);
                        }
                    }
                }
            }
            return;
        }

        // Match `Id<Ring<T, N>>` / `ProvenId<Ring<T, N>>` / `ChunkPool<Ring<T, N>>` / `Span<T>` against concrete types
        if matches!(
            pattern.name.as_str(),
            "Id" | "ProvenId"
                | "OwnedId"
                | "SliceRange"
                | "ChunkPool"
                | "ChunkRange"
                | "SliceBuilder"
                | "Span"
                | "ReadOnlySpan"
        ) && pattern.name == actual.name
        {
            if let (Some((pr, _, _)), Some((ar, _, _))) = (
                pattern.split_owned_protocol(),
                actual.split_owned_protocol(),
            ) {
                let p_inner = parse_type_ref_str(pr, span);
                let a_inner = parse_type_ref_str(ar, span);
                self.unify_pattern_type(
                    &p_inner,
                    &a_inner,
                    params,
                    bound_types,
                    bound_consts,
                    span,
                );
                return;
            }
            if let (Some(pu), Some(au)) = (&pattern.unit, &actual.unit) {
                let p_inner = parse_type_ref_str(pu, span);
                let a_inner = parse_type_ref_str(au, span);
                self.unify_pattern_type(
                    &p_inner,
                    &a_inner,
                    params,
                    bound_types,
                    bound_consts,
                    span,
                );
            }
            return;
        }

        // Match generic struct/region `Pair<T, U>` / `Ring<T, N>` against mangled `Pair__u32__i32` / `Ring__u32__16`
        if let Some((orig_base, orig_args)) = self.mangled_origins.get(&actual.name).cloned() {
            if orig_base == pattern.name {
                let pat_args = pattern
                    .unit
                    .as_deref()
                    .map(split_generic_args)
                    .unwrap_or_default();
                for (raw_pat, orig_arg) in pat_args.iter().zip(orig_args.iter()) {
                    match orig_arg {
                        MonoArg::Type(t_str) => {
                            let p_sub = parse_type_ref_str(raw_pat, span);
                            let a_sub = parse_type_ref_str(t_str, span);
                            self.unify_pattern_type(
                                &p_sub,
                                &a_sub,
                                params,
                                bound_types,
                                bound_consts,
                                span,
                            );
                        }
                        MonoArg::Const(val) => {
                            let trimmed = raw_pat.trim();
                            if params.iter().any(
                                |p| matches!(p, GenericParam::Const { name, .. } if name == trimmed),
                            ) {
                                if let Some(&prev) = bound_consts.get(trimmed) {
                                    if prev != *val {
                                        self.diags.error(
                                            "DK-E303",
                                            "generics",
                                            format!(
                                                "conflicting inferred const values for `{trimmed}`: `{prev}` vs `{val}`"
                                            ),
                                            span,
                                        );
                                    }
                                } else {
                                    bound_consts.insert(trimmed.to_string(), *val);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn infer_out_expr_type(&self, expr_id: ExprId, env: &SubstEnv) -> Option<TypeRef> {
        let span = self.out.arena.expr_span(expr_id);
        let simple = |name: &str| TypeRef {
            name: name.to_string(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        };
        match self.out.arena.expr(expr_id) {
            Expr::BoolLit(_) => Some(simple("bool")),
            Expr::StrLit(_) | Expr::InterpStr(_) => Some(simple("str")),
            Expr::CharLit(_, _) => Some(simple("u8")),
            Expr::FloatLit(raw) => {
                let numeric = raw.split('<').next().unwrap_or(raw);
                if matches!(numeric.chars().last(), Some('f' | 'F')) {
                    Some(simple("f32"))
                } else {
                    None
                }
            }
            Expr::Ident(sym) => {
                let name = self.out.arena.text.resolve(*sym);
                if let Some(ty) = env.locals.get(name) {
                    return Some(ty.clone());
                }
                for c in &self.out.consts {
                    if c.name == name {
                        return Some(c.ty.clone());
                    }
                }
                None
            }
            Expr::Grouped(inner) | Expr::Move(inner) => self.infer_out_expr_type(*inner, env),
            Expr::StructLit {
                ty_name: Some(sym), ..
            } => Some(simple(self.out.arena.text.resolve(*sym))),
            Expr::Field { base, field } => {
                let fname = self.out.arena.text.resolve(*field);
                let bty = self.infer_out_expr_type(*base, env)?;
                if let Some(fields) = self.struct_fields_map.get(&bty.name) {
                    return fields.get(fname).cloned();
                }
                if matches!(fname, "LiveCount" | "Capacity" | "RetiredCount")
                    && (self.region_cols_map.contains_key(&bty.name)
                        || self.mangled_origins.contains_key(&bty.name))
                {
                    return Some(simple("u32"));
                }
                None
            }
            Expr::OptionalField { base, field } => {
                let fname = self.out.arena.text.resolve(*field);
                let bty = self.infer_out_expr_type(*base, env)?;
                if let Some(fields) = self.struct_fields_map.get(&bty.name) {
                    let mut fty = fields.get(fname)?.clone();
                    fty.optional = true;
                    return Some(fty);
                }
                None
            }
            Expr::Call { callee, .. } => match self.out.arena.expr(*callee) {
                Expr::Ident(sym) => self
                    .fn_ret_map
                    .get(self.out.arena.text.resolve(*sym))
                    .cloned(),
                Expr::Field { base, field } => {
                    let method = self.out.arena.text.resolve(*field);
                    if let Expr::GenericInst { name, type_args } = self.out.arena.expr(*base) {
                        let gname = self.out.arena.text.resolve(*name);
                        if method == "Init" && gname == "Channel" && type_args.len() == 2 {
                            return Some(TypeRef {
                                name: "Channel".to_string(),
                                unit: Some(format!("{}, {}", type_args[0], type_args[1])),
                                optional: false,
                                refinement: None,
                                error_ty: None,
                                span,
                            });
                        }
                        if method == "Init"
                            && matches!(gname, "ChunkPool" | "SliceBuilder")
                            && !type_args.is_empty()
                        {
                            return Some(TypeRef {
                                name: gname.to_string(),
                                unit: Some(type_args[0].clone()),
                                optional: false,
                                refinement: None,
                                error_ty: None,
                                span,
                            });
                        }
                    }
                    if let Expr::Ident(bsym) = self.out.arena.expr(*base) {
                        let bname = self.out.arena.text.resolve(*bsym);
                        if method == "Init"
                            && (self.region_cols_map.contains_key(bname)
                                || self.mangled_origins.contains_key(bname))
                        {
                            return Some(simple(bname));
                        }
                        if matches!(method, "Spawn" | "SpawnDefault") {
                            if let Some(rty) = env.locals.get(bname) {
                                return Some(TypeRef {
                                    name: "Id".to_string(),
                                    unit: Some(rty.name.clone()),
                                    optional: false,
                                    refinement: None,
                                    error_ty: None,
                                    span,
                                });
                            }
                        }
                        if matches!(method, "TrySpawn" | "TrySpawnDefault") {
                            if let Some(rty) = env.locals.get(bname) {
                                return Some(TypeRef {
                                    name: "Id".to_string(),
                                    unit: Some(rty.name.clone()),
                                    optional: true,
                                    refinement: None,
                                    error_ty: None,
                                    span,
                                });
                            }
                        }
                        if method == "AcquireOwned" {
                            if let Some(rty) = env.locals.get(bname) {
                                return Some(TypeRef {
                                    name: "OwnedId".to_string(),
                                    unit: Some(rty.name.clone()),
                                    optional: false,
                                    refinement: None,
                                    error_ty: None,
                                    span,
                                });
                            }
                        }
                        if method == "TryAcquireOwned" {
                            if let Some(rty) = env.locals.get(bname) {
                                return Some(TypeRef {
                                    name: "OwnedId".to_string(),
                                    unit: Some(rty.name.clone()),
                                    optional: true,
                                    refinement: None,
                                    error_ty: None,
                                    span,
                                });
                            }
                        }
                    }
                    None
                }
                _ => None,
            },
            Expr::NumericConversion { method, target, .. } => {
                let tname = self.out.arena.text.resolve(*target);
                let mname = self.out.arena.text.resolve(*method);
                Some(TypeRef {
                    name: tname.to_string(),
                    unit: None,
                    optional: mname == "TryTo",
                    refinement: None,
                    error_ty: None,
                    span,
                })
            }
            _ => None,
        }
    }
}

fn split_generic_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth: u32 = 0;
    for ch in raw.chars() {
        match ch {
            '<' | '(' => {
                depth += 1;
                cur.push(ch);
            }
            '>' | ')' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                let trimmed = cur.trim();
                if !trimmed.is_empty() {
                    args.push(trimmed.to_string());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        args.push(trimmed.to_string());
    }
    args
}

fn substitute_consts_in_pred(pred: &str, consts: &BTreeMap<String, i128>) -> String {
    if consts.is_empty() {
        return pred.to_string();
    }
    let mut diags = DiagnosticBag::new();
    let Some((src, root)) = dekker_front::parser::parse_standalone_expr(pred, &mut diags) else {
        return pred.to_string();
    };
    if diags.has_errors() {
        return pred.to_string();
    }
    fn subst_expr(
        id: ExprId,
        src: &AstArena,
        dst: &mut AstArena,
        consts: &BTreeMap<String, i128>,
    ) -> ExprId {
        let sp = src.expr_span(id);
        match src.expr(id) {
            Expr::Ident(sym) => {
                let name = src.text.resolve(*sym);
                if let Some(&v) = consts.get(name) {
                    if v < 0 {
                        let lit = dst.alloc_expr(Expr::IntLit(v.unsigned_abs().to_string()), sp);
                        dst.alloc_expr(
                            Expr::Unary {
                                op: UnaryOp::Neg,
                                rhs: lit,
                            },
                            sp,
                        )
                    } else {
                        dst.alloc_expr(Expr::IntLit(v.to_string()), sp)
                    }
                } else {
                    let s = dst.text.intern(name);
                    dst.alloc_expr(Expr::Ident(s), sp)
                }
            }
            Expr::Grouped(i) => {
                let ni = subst_expr(*i, src, dst, consts);
                dst.alloc_expr(Expr::Grouped(ni), sp)
            }
            Expr::Unary { op, rhs } => {
                let nr = subst_expr(*rhs, src, dst, consts);
                dst.alloc_expr(Expr::Unary { op: *op, rhs: nr }, sp)
            }
            Expr::Binary { op, lhs, rhs } => {
                let nl = subst_expr(*lhs, src, dst, consts);
                let nr = subst_expr(*rhs, src, dst, consts);
                dst.alloc_expr(
                    Expr::Binary {
                        op: *op,
                        lhs: nl,
                        rhs: nr,
                    },
                    sp,
                )
            }
            Expr::Field { base, field } => {
                let nb = subst_expr(*base, src, dst, consts);
                let nf = dst.text.intern(src.text.resolve(*field));
                dst.alloc_expr(
                    Expr::Field {
                        base: nb,
                        field: nf,
                    },
                    sp,
                )
            }
            Expr::OptionalField { base, field } => {
                let nb = subst_expr(*base, src, dst, consts);
                let nf = dst.text.intern(src.text.resolve(*field));
                dst.alloc_expr(
                    Expr::OptionalField {
                        base: nb,
                        field: nf,
                    },
                    sp,
                )
            }
            Expr::IntLit(s) => dst.alloc_expr(Expr::IntLit(s.clone()), sp),
            Expr::FloatLit(s) => dst.alloc_expr(Expr::FloatLit(s.clone()), sp),
            Expr::BoolLit(b) => dst.alloc_expr(Expr::BoolLit(*b), sp),
            Expr::CharLit(b, raw) => dst.alloc_expr(Expr::CharLit(*b, raw.clone()), sp),
            _ => dst.alloc_expr(Expr::NoneLit, sp),
        }
    }
    let mut dst = AstArena::new();
    let nr = subst_expr(root, &src, &mut dst, consts);
    dekker_front::ast::format_expr_canonical(&dst, nr)
}

fn parse_type_ref_str(raw: &str, span: Span) -> TypeRef {
    if let Some(parsed) = dekker_front::parser::parse_standalone_type(raw, span) {
        return parsed;
    }
    TypeRef {
        name: raw.trim().to_string(),
        unit: None,
        optional: false,
        refinement: None,
        error_ty: None,
        span,
    }
}

fn parse_int_literal_str(raw: &str) -> Option<i128> {
    let clean = raw.trim().replace('_', "");
    let (neg, body) = match clean.strip_prefix('-') {
        Some(rest) => (true, rest.trim()),
        None => (false, clean.as_str()),
    };
    let mag = if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        i128::try_from(u128::from_str_radix(hex, 16).ok()?).ok()?
    } else if let Some(bin) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
        i128::try_from(u128::from_str_radix(bin, 2).ok()?).ok()?
    } else {
        body.parse::<i128>().ok()?
    };
    if neg {
        mag.checked_neg()
    } else {
        Some(mag)
    }
}

fn sanitize_type_for_mangle(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '_' => out.push(ch),
            '?' => out.push_str("_Opt"),
            '!' => out.push_str("_Res_"),
            '<' | '.' => out.push('_'),
            ',' => out.push_str("__"),
            '>' | ' ' => {}
            '-' => out.push_str("neg"),
            _ => out.push('_'),
        }
    }
    out
}

fn mangle_name(base: &str, args: &[MonoArg]) -> String {
    let mut out = base.to_string();
    for arg in args {
        out.push_str("__");
        match arg {
            MonoArg::Type(t) => out.push_str(&sanitize_type_for_mangle(t)),
            MonoArg::Const(v) => {
                if *v < 0 {
                    out.push_str("neg");
                    out.push_str(&v.unsigned_abs().to_string());
                } else {
                    out.push_str(&v.to_string());
                }
            }
        }
    }
    out
}

fn topo_sort_structs(structs: &mut Vec<StructDecl>) {
    if structs.len() <= 1 {
        return;
    }
    let idx_by_name: BTreeMap<String, usize> = structs
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.clone(), i))
        .collect();
    let mut visited = vec![false; structs.len()];
    let mut active = vec![false; structs.len()];
    let mut order = Vec::with_capacity(structs.len());

    fn dfs(
        i: usize,
        structs: &[StructDecl],
        idx_by_name: &BTreeMap<String, usize>,
        visited: &mut [bool],
        active: &mut [bool],
        order: &mut Vec<usize>,
    ) {
        if visited[i] || active[i] {
            return;
        }
        active[i] = true;
        for f in &structs[i].fields {
            if let Some(&dep) = idx_by_name.get(&f.ty.name) {
                if dep != i {
                    dfs(dep, structs, idx_by_name, visited, active, order);
                }
            }
        }
        active[i] = false;
        visited[i] = true;
        order.push(i);
    }

    for i in 0..structs.len() {
        dfs(
            i,
            structs,
            &idx_by_name,
            &mut visited,
            &mut active,
            &mut order,
        );
    }
    let old = std::mem::take(structs);
    let mut slots: Vec<Option<StructDecl>> = old.into_iter().map(Some).collect();
    for i in order {
        if let Some(s) = slots[i].take() {
            structs.push(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::fmt::format_source;
    use crate::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    #[test]
    fn monomorphizes_generic_structs_regions_const_generics_and_formats_idempotently() {
        let src = r#"namespace Test.Mono;

const u32 RingCap = 16;

struct Pair<T, U> {
    T First;
    U Second;
}

struct Holder {
    Pair<u32, i32> Entry;
}

region Ring<T, const N>[N] {
    T Value;
}

Pair<U, T> Swap<T, U>(Pair<T, U> p) {
    return Pair<U, T> { First = p.Second, Second = p.First };
}

u32 CapOf<const N>() {
    return N;
}

u32 UseRing<T, const N>(Ring<T, N> r, T val) {
    var id = r.Spawn();
    if (r.TryGet(id, out var s)) {
        s.Value = val;
    }
    r.Destroy(id);
    return N;
}

void Main() {
    Pair<u32, i32> p = { First = 10, Second = -3 };
    Holder h = { Entry = p };
    var sw = Swap(h.Entry);
    using var ring = Ring<u32, RingCap>.Init();
    u32 cap = UseRing(ring, sw.Second) + CapOf<4>();
    Print(cap);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("mono.dk"));
        let mono = dir
            .mono_module
            .as_ref()
            .expect("expected monomorphized module");
        assert!(mono.structs.iter().any(|s| s.name == "Pair__u32__i32"));
        assert!(mono.structs.iter().any(|s| s.name == "Pair__i32__u32"));
        assert!(mono
            .regions
            .iter()
            .any(|r| r.name == "Ring__u32__16" && r.capacity == 16));
        assert!(mono.functions.iter().any(|f| f.name == "Swap__u32__i32"));
        assert!(mono.functions.iter().any(|f| f.name == "CapOf__4"));
        assert!(mono.functions.iter().any(|f| f.name == "UseRing__u32__16"));

        let pair_pos = mono
            .structs
            .iter()
            .position(|s| s.name == "Pair__u32__i32")
            .unwrap();
        let holder_pos = mono
            .structs
            .iter()
            .position(|s| s.name == "Holder")
            .unwrap();
        assert!(
            pair_pos < holder_pos,
            "Pair__u32__i32 must precede Holder for C11"
        );

        let formatted = format_source(src).expect("format generic module");
        assert!(formatted.contains("struct Pair<T, U> {"));
        assert!(formatted.contains("region Ring<T, const N>[N] {"));
        assert!(formatted.contains("Pair<U, T> Swap<T, U>(Pair<T, U> p) {"));
        assert_eq!(
            format_source(&formatted).expect("reformat generic module"),
            formatted
        );
    }

    #[test]
    fn rejects_generic_arity_zero_capacity_and_cyclic_generics() {
        let bad_arity = r#"namespace Bad.Arity;
struct Pair<T, U> { T A; U B; }
void Main() {
    Pair<u32> p = Pair<u32> { A = 1 };
    Print(p.A);
}
"#;
        let mut d1 = DiagnosticBag::new();
        let m1 = parse_module(bad_arity, &mut d1);
        lower_to_dir(&m1, &mut d1);
        assert!(
            d1.items().iter().any(|d| d.code == "DK-E304"),
            "{}",
            d1.to_human("bad_arity.dk")
        );

        let bad_cap = r#"namespace Bad.Cap;
region Ring<T, const N>[N] { T V; }
void Main() {
    using var r = Ring<u32, 0>.Init();
    Print(r.LiveCount);
}
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(bad_cap, &mut d2);
        lower_to_dir(&m2, &mut d2);
        assert!(
            d2.items().iter().any(|d| d.code == "DK-E303"),
            "{}",
            d2.to_human("bad_cap.dk")
        );

        let cyclic = r#"namespace Bad.Cyclic;
struct Box<T> { Box<Pair<T, T>> Inner; }
struct Pair<A, B> { A X; B Y; }
void Main() {
    Box<u32> b = Box<u32> { .. };
    Print(1);
}
"#;
        let mut d3 = DiagnosticBag::new();
        let m3 = parse_module(cyclic, &mut d3);
        lower_to_dir(&m3, &mut d3);
        assert!(
            d3.items().iter().any(|d| d.code == "DK-E303"),
            "{}",
            d3.to_human("cyclic.dk")
        );
    }

    #[test]
    fn monomorphizes_generic_region_try_spawn_as_optional_id() {
        let src = r#"namespace Test.MonoTrySpawn;

[StrictEpoch]
region Ring<T, const N>[N] {
    T Value;
}

T Identity<T>(T v) {
    return v;
}

u32 TryPush<T, const N>(Ring<T, N> r, T val) {
    var maybe = r.TrySpawn();
    var echoed = Identity(maybe);
    if (echoed is some var id) {
        if (r.TryGet(id, out var s)) {
            s.Value = val;
        }
        r.Destroy(id);
    }
    return r.RetiredCount;
}

void Main() {
    using var ring = Ring<u32, 8>.Init();
    var opt = Identity(ring.TrySpawnDefault());
    if (opt is some var id) {
        ring.Destroy(id);
    }
    u32 retired = TryPush(ring, 42);
    Print(retired);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("mono_try_spawn.dk")
        );
        let mono = dir
            .mono_module
            .as_ref()
            .expect("expected monomorphized module");
        assert!(mono
            .regions
            .iter()
            .any(|r| r.name == "Ring__u32__8" && r.capacity == 8));
        assert!(dir
            .regions
            .iter()
            .any(|r| r.name == "Ring__u32__8" && r.is_strict_epoch));
        assert!(mono.functions.iter().any(|f| f.name == "TryPush__u32__8"));
        assert!(mono
            .functions
            .iter()
            .any(|f| f.name == "Identity__Id_Ring__u32__8_Opt"));
    }

    #[test]
    fn monomorphizes_owned_region_cyclic_island_and_region_wrapper() {
        let src = r#"namespace Test.MonoOwnedRegion;

const u32 IslandCap = 64;

columns NodeCols {
    u32 Value;
    Id<Self>? Next;
}

region TemplateReg[32] {
    u32 Label;
    u64 Score;
}

OwnedRegion<NodeCols, IslandCap> BuildCycle() {
    var g = OwnedRegion<NodeCols, 64>.Init();
    var a = g.Spawn();
    var b = g.Spawn();
    g[a].Value = 10;
    g[b].Value = 20;
    g[a].Next = b;
    g[b].Next = a;
    return move g;
}

u32 ReadNode(in OwnedRegion<NodeCols, 64> g, Id<OwnedRegion<NodeCols, 64>> id) {
    if (g.TryGet(id, out var e)) {
        return e.Value;
    }
    return 0;
}

void Main() {
    using var island = BuildCycle();
    var root = island.Spawn();
    island[root].Value = 42;
    Print(ReadNode(island, root));
    using var wrapped = OwnedRegion<TemplateReg>.Init();
    var tid = wrapped.Spawn();
    wrapped[tid].Label = 9;
    wrapped[tid].Score = 100;
    Print(wrapped[tid].Label);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        assert!(
            !diags.has_errors(),
            "{}",
            diags.to_human("mono_owned_region.dk")
        );
        let mono = dir
            .mono_module
            .as_ref()
            .expect("expected monomorphized module for OwnedRegion");
        let node_reg = mono
            .regions
            .iter()
            .find(|r| r.name == "OwnedRegion__NodeCols__64")
            .expect("expected synthesized OwnedRegion__NodeCols__64");
        assert_eq!(node_reg.capacity, 64);
        assert!(node_reg.attrs.iter().any(|a| a.name == "OwnedIsland"));
        assert!(
            node_reg.members.iter().any(|m| matches!(
                m,
                dekker_front::ast::RegionMember::Column(col)
                    if col.name == "Next"
                        && col.ty.name == "Id"
                        && col.ty.unit.as_deref() == Some("OwnedRegion__NodeCols__64")
                        && col.ty.optional
            )),
            "expected cyclic `Id<OwnedRegion__NodeCols__64>? Next` column"
        );
        assert!(dir
            .regions
            .iter()
            .any(|r| r.name == "OwnedRegion__NodeCols__64"
                && r.is_owned_island
                && r.capacity == 64));

        let wrap_reg = mono
            .regions
            .iter()
            .find(|r| r.name == "OwnedRegion__TemplateReg")
            .expect("expected synthesized OwnedRegion__TemplateReg");
        assert_eq!(wrap_reg.capacity, 32);
        assert!(wrap_reg.attrs.iter().any(|a| a.name == "OwnedIsland"));
    }

    #[test]
    fn monomorphizes_typed_contracts_loop_contracts_and_ghost_items() {
        use super::monomorphize_module;
        use dekker_front::ast::{format_expr_canonical, FnBody, RegionMember, Stmt};

        let src = r#"namespace Test.MonoP31;

region Ring<T, const N>[N] {
    T Val;
    ghost u64 GhostEpoch;
}

ghost u32 SpecCap<const N>(u32 x)
    requires(x <= N)
    ensures(result <= N) {
    return x;
}

u32 CountUp<T, const N>(Ring<T, N> r, u32 limit)
    requires(limit <= N => limit < N + 1)
    ensures(result <= N && result >= old(limit))
    decreases(N, limit) {
    ghost u32 g = N;
    u32 i = 0;
    while (i < limit)
        invariant(i <= N)
        decreases(limit - i) {
        ghost {
            g = SpecCap<N>(i);
        }
        i += 1;
    }
    return i;
}

void Main() {
    using var ring = Ring<u32, 8>.Init();
    u32 n = CountUp(ring, 4);
    Print(n);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("mono_p31.dk"));

        let mono = monomorphize_module(&module, &mut diags)
            .expect("expected monomorphized module for generic contracts & ghost items");
        assert!(!diags.has_errors(), "{}", diags.to_human("mono_p31.dk"));

        let ring = mono
            .regions
            .iter()
            .find(|r| r.name == "Ring__u32__8")
            .expect("Ring__u32__8");
        assert!(ring.members.iter().any(|m| matches!(
            m,
            RegionMember::Column(c) if c.name == "GhostEpoch" && c.is_ghost
        )));
        assert!(ring.members.iter().any(|m| matches!(
            m,
            RegionMember::Column(c) if c.name == "Val" && !c.is_ghost
        )));

        let spec_fn = mono
            .functions
            .iter()
            .find(|f| f.name == "SpecCap__8")
            .expect("SpecCap__8");
        assert!(spec_fn.is_ghost);
        assert_eq!(spec_fn.contracts.len(), 2);
        assert_eq!(spec_fn.contracts[0].expr_text, "x <= 8");
        assert_eq!(
            format_expr_canonical(&mono.arena, spec_fn.contracts[0].expr.unwrap()),
            "x <= 8"
        );
        assert_eq!(spec_fn.contracts[1].expr_text, "result <= 8");

        let count_fn = mono
            .functions
            .iter()
            .find(|f| f.name == "CountUp__u32__8")
            .expect("CountUp__u32__8");
        assert!(!count_fn.is_ghost);
        assert_eq!(count_fn.contracts.len(), 3);
        assert_eq!(
            count_fn.contracts[0].expr_text,
            "limit <= 8 => limit < 8 + 1"
        );
        assert_eq!(
            format_expr_canonical(&mono.arena, count_fn.contracts[0].expr.unwrap()),
            "limit <= 8 => limit < 8 + 1"
        );
        assert_eq!(
            count_fn.contracts[1].expr_text,
            "result <= 8 && result >= old(limit)"
        );
        assert_eq!(count_fn.contracts[2].expr_text, "8, limit");
        assert_eq!(
            format_expr_canonical(&mono.arena, count_fn.contracts[2].expr.unwrap()),
            "8"
        );
        assert_eq!(count_fn.contracts[2].extra_exprs.len(), 1);
        assert_eq!(
            format_expr_canonical(&mono.arena, count_fn.contracts[2].extra_exprs[0]),
            "limit"
        );

        let FnBody::Block(stmts) = &count_fn.body else {
            panic!("expected CountUp__u32__8 body");
        };
        assert!(mono.arena.ghost_stmts.contains(&stmts[0]));
        let while_id = stmts[2];
        let loop_cs = mono
            .arena
            .loop_contracts
            .get(&while_id)
            .expect("monomorphized loop contracts");
        assert_eq!(loop_cs.len(), 2);
        assert_eq!(loop_cs[0].expr_text, "i <= 8");
        assert_eq!(
            format_expr_canonical(&mono.arena, loop_cs[0].expr.unwrap()),
            "i <= 8"
        );
        assert_eq!(loop_cs[1].expr_text, "limit - i");
        let Stmt::While {
            body: while_body, ..
        } = mono.arena.stmt(while_id)
        else {
            panic!("expected while stmt");
        };
        let Stmt::GhostBlock(ghost_body) = mono.arena.stmt(while_body[0]) else {
            panic!("expected ghost block inside while");
        };
        let Stmt::Assign { value, .. } = mono.arena.stmt(ghost_body[0]) else {
            panic!("expected assignment in ghost block");
        };
        assert_eq!(format_expr_canonical(&mono.arena, *value), "SpecCap__8(i)");
    }

    #[test]
    fn substitutes_const_generic_in_method_call_while_preserving_region_column_agg() {
        use super::monomorphize_module;
        use dekker_front::ast::{format_expr_canonical, FnBody, Stmt};

        let src = r#"namespace Test.MonoMethodArg;

interface Bound {
    u32 Max(u32 limit);
}

struct Meter {
    u32 Cap;
}

region Ledger[16] {
    u64 Balance;
}

implement Bound for Meter {
    u32 Max(u32 limit) {
        if (self.Cap > limit) {
            return self.Cap;
        }
        return limit;
    }
}

u32 Check<const N>(Ledger r, Meter obj)
    ensures(r.Sum(Balance) == old(r.Sum(Balance))) {
    return obj.Max(N);
}

void Main() {
    using var r = Ledger.Init();
    Meter m = Meter { Cap = 4 };
    u32 v = Check<16>(r, m);
    Print(v);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("mono_method.dk"));

        let mono = monomorphize_module(&module, &mut diags).expect("expected monomorphized module");
        assert!(!diags.has_errors(), "{}", diags.to_human("mono_method.dk"));

        let check_fn = mono
            .functions
            .iter()
            .find(|f| f.name == "Check__16")
            .expect("Check__16");
        assert_eq!(
            check_fn.contracts[0].expr_text,
            "r.Sum(Balance) == old(r.Sum(Balance))"
        );
        assert_eq!(
            format_expr_canonical(&mono.arena, check_fn.contracts[0].expr.unwrap()),
            "r.Sum(Balance) == old(r.Sum(Balance))"
        );
        let FnBody::Block(stmts) = &check_fn.body else {
            panic!("expected Check__16 body");
        };
        let Stmt::Return(Some(ret_expr)) = mono.arena.stmt(stmts[0]) else {
            panic!("expected return stmt");
        };
        assert_eq!(format_expr_canonical(&mono.arena, *ret_expr), "obj.Max(16)");
    }
}
