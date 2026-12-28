use std::collections::{BTreeMap, BTreeSet};

use primary_ir::{
    AccessPath, ArithMode, BinOp, ColumnAccessKind, FnDecl, GuardCmp, LinkWidth, MustGuard,
    PassMode, PathStep, PrimaryExpr, PrimaryModule, PrimaryStmt, PrimaryType, ScalarType,
    VerifiedModule,
};

use crate::runtime_hdr::emit_primary_runtime_header;

#[derive(Default)]
struct CompositeCollector {
    options: BTreeMap<String, PrimaryType>,
    results: BTreeMap<String, (PrimaryType, PrimaryType)>,
    slabs: BTreeMap<String, (String, u32)>,
    pools64: BTreeMap<String, (String, u32)>,
    pools32: BTreeMap<String, (String, u32)>,
    sealed_pools: BTreeMap<String, (String, u32)>,
}

impl CompositeCollector {
    fn visit_type(&mut self, ty: &PrimaryType) {
        match ty {
            PrimaryType::Secret(inner)
            | PrimaryType::Slice(inner)
            | PrimaryType::Borrowed { inner, .. } => self.visit_type(inner),
            PrimaryType::Option(inner) => {
                self.visit_type(inner);
                if !inner.uses_zero_niche_option() {
                    let key = mangle_type(ty);
                    self.options.insert(key, (**inner).clone());
                }
            }
            PrimaryType::Result { ok, err } => {
                self.visit_type(ok);
                self.visit_type(err);
                let key = mangle_type(ty);
                self.results.insert(key, ((**ok).clone(), (**err).clone()));
            }
            PrimaryType::ColumnarSlab {
                schema, capacity, ..
            } => {
                let key = format!("PkrSlab_{}_{}", schema, capacity);
                self.slabs.insert(key, (schema.clone(), *capacity));
            }
            PrimaryType::GenPool {
                schema,
                width,
                capacity,
                ..
            } => match width {
                LinkWidth::Bits64 => {
                    let key = format!("PkrPool64_{}_{}", schema, capacity);
                    self.pools64.insert(key, (schema.clone(), *capacity));
                }
                LinkWidth::Bits32 => {
                    let key = format!("PkrPool32_{}_{}", schema, capacity);
                    self.pools32.insert(key, (schema.clone(), *capacity));
                }
            },
            PrimaryType::SealedPool {
                schema,
                pow2_capacity,
                ..
            } => {
                let key = format!("PkrSealedPool_{}_{}", schema, pow2_capacity);
                self.sealed_pools
                    .insert(key, (schema.clone(), *pow2_capacity));
            }
            _ => {}
        }
    }
}

pub fn mangle_type(ty: &PrimaryType) -> String {
    match ty {
        PrimaryType::Unit => "unit".to_owned(),
        PrimaryType::Scalar { scalar, .. } => scalar.as_str().to_owned(),
        PrimaryType::Secret(inner) => mangle_type(inner),
        PrimaryType::Option(inner) => {
            if inner.uses_zero_niche_option() {
                mangle_type(inner)
            } else {
                format!("PkrOpt_{}", mangle_type(inner))
            }
        }
        PrimaryType::Result { ok, err } => {
            format!("PkrRes_{}__{}", mangle_type(ok), mangle_type(err))
        }
        PrimaryType::Schema { name, .. } => format!("PkrSchema_{name}"),
        PrimaryType::Variant { name } => format!("PkrVariant_{name}"),
        PrimaryType::Slice(inner) => format!("PkrSlice_{}", mangle_type(inner)),
        PrimaryType::ColumnarSlab {
            schema, capacity, ..
        } => format!("PkrSlab_{schema}_{capacity}"),
        PrimaryType::GenPool {
            schema,
            width,
            capacity,
            ..
        } => match width {
            LinkWidth::Bits64 => format!("PkrPool64_{schema}_{capacity}"),
            LinkWidth::Bits32 => format!("PkrPool32_{schema}_{capacity}"),
        },
        PrimaryType::GenLink { width, .. } => match width {
            LinkWidth::Bits64 => "link64".to_owned(),
            LinkWidth::Bits32 => "link32".to_owned(),
        },
        PrimaryType::SealedPool {
            schema,
            pow2_capacity,
            ..
        } => format!("PkrSealedPool_{schema}_{pow2_capacity}"),
        PrimaryType::SealedCoord { .. } => "coord32".to_owned(),
        PrimaryType::ScratchArena { max_bytes } => format!("PkrScratch_{max_bytes}"),
        PrimaryType::Borrowed { inner, .. } => mangle_type(inner),
    }
}

pub fn c11_type_name(ty: &PrimaryType) -> String {
    match ty {
        PrimaryType::Unit => "PkrUnit".to_owned(),
        PrimaryType::Scalar { scalar, .. } => scalar.c11_type().to_owned(),
        PrimaryType::Secret(inner) => c11_type_name(inner),
        PrimaryType::GenLink {
            width: LinkWidth::Bits64,
            ..
        } => "PkrLink64".to_owned(),
        PrimaryType::GenLink {
            width: LinkWidth::Bits32,
            ..
        } => "PkrLink32".to_owned(),
        PrimaryType::SealedCoord { .. } => "PkrCoord32".to_owned(),
        PrimaryType::Option(inner) if inner.uses_zero_niche_option() => c11_type_name(inner),
        _ => mangle_type(ty),
    }
}

fn c11_fn_return_type(ty: &PrimaryType) -> String {
    if *ty == PrimaryType::Unit {
        "void".to_owned()
    } else {
        c11_type_name(ty)
    }
}

fn is_by_ptr_param(mode: PassMode, ty: &PrimaryType) -> bool {
    match ty {
        PrimaryType::ColumnarSlab { .. }
        | PrimaryType::GenPool { .. }
        | PrimaryType::SealedPool { .. } => true,
        PrimaryType::Schema { .. } | PrimaryType::Variant { .. } => {
            matches!(mode, PassMode::In | PassMode::InOut)
        }
        _ => mode == PassMode::InOut,
    }
}

/// Emits deterministic Stage-A freestanding C11 module referencing `#include "primary_runtime.h"`.
pub fn emit_c11_module(verified: &VerifiedModule) -> String {
    emit_c11_internal(verified, false)
}

/// Emits a single self-contained freestanding C11 translation unit inlining `primary_runtime.h`.
pub fn emit_standalone_c11(verified: &VerifiedModule) -> String {
    emit_c11_internal(verified, true)
}

fn emit_c11_internal(verified: &VerifiedModule, inline_runtime: bool) -> String {
    let m = &verified.module;
    let mut out = String::new();
    out.push_str(&format!(
        "/* Generated by primary-c11 | module={} | dialect={} | profile={} */\n",
        m.name,
        m.dialect.as_str(),
        m.profile.as_str()
    ));
    if inline_runtime {
        out.push_str(emit_primary_runtime_header());
        out.push('\n');
    } else {
        out.push_str("#include \"primary_runtime.h\"\n\n");
    }

    // Collect all composite types across schemas, slabs, and functions.
    let mut collector = CompositeCollector::default();
    for s in m.schemas.values() {
        for fty in s.fields.values() {
            collector.visit_type(fty);
        }
    }
    for v in m.variants.values() {
        for pty in v.cases.values().flatten() {
            collector.visit_type(pty);
        }
    }
    for sl in m.slabs.values() {
        collector.visit_type(&PrimaryType::ColumnarSlab {
            name: sl.name.clone(),
            schema: sl.schema.clone(),
            capacity: sl.capacity,
        });
    }
    for f in m.functions.values() {
        collector.visit_type(&f.ret_ty);
        for p in &f.params {
            collector.visit_type(&p.ty);
        }
        collect_stmt_types(m, f, &f.body, &mut collector);
    }

    // 1. Custom @tail effect vtables (if not one of the 5 standard runtime vtables).
    let builtin_effects: BTreeSet<&str> = ["Clock", "Mmio", "Net", "Store", "Telemetry"]
        .into_iter()
        .collect();
    for (ename, eff) in &m.effects {
        if builtin_effects.contains(ename.as_str()) {
            continue;
        }
        out.push_str("typedef struct {\n");
        for (op_name, op) in &eff.ops {
            let mut params = vec!["void* ctx".to_owned()];
            for (idx, pty) in op.params.iter().enumerate() {
                params.push(format!("{} arg_{}", c11_type_name(pty), idx));
            }
            out.push_str(&format!(
                "    {} (*{})({});\n",
                c11_fn_return_type(&op.ret),
                op_name,
                params.join(", ")
            ));
        }
        out.push_str("    void* ctx;\n");
        out.push_str(&format!("}} PkrEffectVTable_{};\n\n", ename));
    }

    // 2. Scalar Option structs (before Schemas in case a Schema embeds Option<Scalar>).
    let mut emitted_options = BTreeSet::new();
    for (opt_name, inner) in &collector.options {
        if matches!(inner, PrimaryType::Scalar { .. } | PrimaryType::Secret(_)) {
            out.push_str(&format!(
                "typedef struct {{ bool is_some; {} val; }} {};\n",
                c11_type_name(inner),
                opt_name
            ));
            emitted_options.insert(opt_name.clone());
        }
    }
    if !emitted_options.is_empty() {
        out.push('\n');
    }

    // 3. Schema product structs.
    for s in m.schemas.values() {
        out.push_str("typedef struct {\n");
        if s.fields.is_empty() {
            out.push_str("    PkrUnit _empty;\n");
        } else {
            for (fname, fty) in &s.fields {
                out.push_str(&format!("    {} {};\n", c11_type_name(fty), fname));
            }
        }
        out.push_str(&format!("}} PkrSchema_{};\n\n", s.name));
    }

    // 4. Variant tagged union structs.
    for v in m.variants.values() {
        out.push_str("typedef struct {\n    uint32_t tag;\n    union {\n        PkrUnit _none;\n");
        for (cname, payload) in &v.cases {
            if let Some(pty) = payload {
                out.push_str(&format!("        {} {};\n", c11_type_name(pty), cname));
            }
        }
        out.push_str(&format!("    }} u;\n}} PkrVariant_{};\n\n", v.name));
    }

    // 5. Remaining Option<T> and plain C11 tagged Result<T, E> (`T ! E`) structs.
    for (opt_name, inner) in &collector.options {
        if !emitted_options.contains(opt_name) {
            out.push_str(&format!(
                "typedef struct {{ bool is_some; {} val; }} {};\n",
                c11_type_name(inner),
                opt_name
            ));
        }
    }
    for (res_name, (ok_ty, err_ty)) in &collector.results {
        out.push_str(&format!(
            "typedef struct {{ bool is_err; union {{ {} ok; {} err; }} u; }} {};\n",
            c11_type_name(ok_ty),
            c11_type_name(err_ty),
            res_name
        ));
    }
    if !collector.results.is_empty() || collector.options.len() > emitted_options.len() {
        out.push('\n');
    }

    // 6. 64-Byte aligned SoA ColumnarSlabs + Generational Pools + SealedPools.
    for (slab_c_name, (schema_name, cap)) in &collector.slabs {
        out.push_str("typedef struct {\n");
        if let Some(sdecl) = m.schemas.get(schema_name) {
            for (fname, fty) in &sdecl.fields {
                out.push_str(&format!(
                    "    PKR_ALIGNAS(64) {} col_{}[{}];\n",
                    c11_type_name(fty),
                    fname,
                    cap
                ));
            }
        } else {
            out.push_str("    PkrUnit _empty;\n");
        }
        out.push_str(&format!("}} {};\n\n", slab_c_name));
    }

    for (pool_name, (schema_name, cap)) in &collector.pools64 {
        out.push_str(&format!(
            "typedef struct {{\n    uint32_t gens[{cap}];\n    bool live[{cap}];\n    PkrSchema_{schema_name} slots[{cap}];\n}} {pool_name};\n\n"
        ));
    }
    for (pool_name, (schema_name, cap)) in &collector.pools32 {
        out.push_str(&format!(
            "typedef struct {{\n    uint16_t gens[{cap}];\n    bool live[{cap}];\n    PkrSchema_{schema_name} slots[{cap}];\n}} {pool_name};\n\n"
        ));
    }
    for (pool_name, (schema_name, cap)) in &collector.sealed_pools {
        out.push_str(&format!(
            "typedef struct {{\n    uint32_t count;\n    PkrSchema_{schema_name} slots[{cap}];\n}} {pool_name};\n\n"
        ));
    }

    // 7. Forward function prototypes (deterministic alphabetical order).
    for f in m.functions.values() {
        out.push_str(&emit_fn_signature(verified, f));
        out.push_str(";\n");
    }
    if !m.functions.is_empty() {
        out.push('\n');
    }

    // 8. Full function bodies.
    for f in m.functions.values() {
        let mut fn_em = FnEmitter::new(verified, f);
        out.push_str(&fn_em.emit_function());
        out.push('\n');
    }

    out
}

fn emit_fn_signature(verified: &VerifiedModule, f: &FnDecl) -> String {
    let mut params = Vec::new();
    let rp = verified.restrict_proofs.get(&f.name);
    for p in &f.params {
        let base_c = c11_type_name(&p.ty);
        let cert = rp.and_then(|r| r.params.get(&p.name));
        let restrict_kw = if cert.map(|c| c.is_restrict_ptr).unwrap_or(false) {
            " PKR_RESTRICT"
        } else {
            ""
        };
        if is_by_ptr_param(p.mode, &p.ty) {
            let const_kw = if matches!(p.mode, PassMode::In | PassMode::Val) {
                "const "
            } else {
                ""
            };
            params.push(format!("{}{}*{} {}", const_kw, base_c, restrict_kw, p.name));
        } else {
            let const_kw = if !p.mode.is_mutable_binding() {
                "const "
            } else {
                ""
            };
            params.push(format!("{}{} {}", const_kw, base_c, p.name));
        }
    }

    if let Some(caps) = verified.inferred_caps.get(&f.name) {
        for cap in caps {
            params.push(format!(
                "const PkrEffectVTable_{}* PKR_RESTRICT eff_{}",
                cap, cap
            ));
        }
    }

    let param_str = if params.is_empty() {
        "void".to_owned()
    } else {
        params.join(", ")
    };
    format!("{} pkr_fn_{}({})", c11_fn_return_type(&f.ret_ty), f.name, param_str)
}

#[derive(Clone)]
struct VarInfo {
    ty: PrimaryType,
    is_ptr: bool,
}

#[derive(Clone)]
struct PoolInfo {
    schema: String,
    width: Option<LinkWidth>,
    capacity: u32,
    is_ptr: bool,
}

struct FnEmitter<'a> {
    verified: &'a VerifiedModule,
    func: &'a FnDecl,
    vars: BTreeMap<String, VarInfo>,
    pools: BTreeMap<String, PoolInfo>,
    bound_col_ptrs: BTreeSet<(String, String)>,
    tmp_counter: u32,
}

impl<'a> FnEmitter<'a> {
    fn new(verified: &'a VerifiedModule, func: &'a FnDecl) -> Self {
        let mut vars = BTreeMap::new();
        let mut pools = BTreeMap::new();
        for p in &func.params {
            let is_ptr = is_by_ptr_param(p.mode, &p.ty);
            let eff_ty = if p.mode == PassMode::Secret && !p.ty.is_secret() {
                PrimaryType::Secret(Box::new(p.ty.clone()))
            } else {
                p.ty.clone()
            };
            match &eff_ty {
                PrimaryType::GenPool {
                    schema,
                    width,
                    capacity,
                    ..
                } => {
                    pools.insert(
                        p.name.clone(),
                        PoolInfo {
                            schema: schema.clone(),
                            width: Some(*width),
                            capacity: *capacity,
                            is_ptr,
                        },
                    );
                }
                PrimaryType::SealedPool {
                    schema,
                    pow2_capacity,
                    ..
                } => {
                    pools.insert(
                        p.name.clone(),
                        PoolInfo {
                            schema: schema.clone(),
                            width: None,
                            capacity: *pow2_capacity,
                            is_ptr,
                        },
                    );
                }
                _ => {}
            }
            vars.insert(
                p.name.clone(),
                VarInfo {
                    ty: eff_ty,
                    is_ptr,
                },
            );
        }
        Self {
            verified,
            func,
            vars,
            pools,
            bound_col_ptrs: BTreeSet::new(),
            tmp_counter: 0,
        }
    }

    fn fresh_tmp(&mut self, prefix: &str) -> String {
        let id = self.tmp_counter;
        self.tmp_counter += 1;
        format!("_pkr_{prefix}_{id}")
    }

    fn emit_function(&mut self) -> String {
        let mut body = String::new();
        body.push_str(&emit_fn_signature(self.verified, self.func));
        body.push_str(" {\n");

        // Silence unused parameters cleanly under `-Wextra -Werror`.
        for p in &self.func.params {
            body.push_str(&format!("    (void){};\n", p.name));
        }
        if let Some(caps) = self.verified.inferred_caps.get(&self.func.name) {
            for cap in caps {
                body.push_str(&format!("    (void)eff_{};\n", cap));
            }
        }

        // Emit RestrictProof-certified local SoA column pointers!
        if let Some(rp) = self.verified.restrict_proofs.get(&self.func.name) {
            for ((slab, col), access) in &rp.column_certs {
                if let Some(vinfo) = self.vars.get(slab) {
                    if let PrimaryType::ColumnarSlab { schema, .. } = &vinfo.ty {
                        if let Some(fty) = self
                            .verified
                            .module
                            .schemas
                            .get(schema)
                            .and_then(|s| s.fields.get(col))
                        {
                            let col_c_ty = c11_type_name(fty);
                            let const_q = match access {
                                ColumnAccessKind::ReadOnlyConstRestrict => "const ",
                                ColumnAccessKind::ReadWriteRestrict => "",
                            };
                            let sep = if vinfo.is_ptr { "->" } else { "." };
                            let ptr_name = format!("pkr_col_{}_{}", slab, col);
                            body.push_str(&format!(
                                "    {}{}* PKR_RESTRICT {} = {}{}col_{};\n    (void){};\n",
                                const_q, col_c_ty, ptr_name, slab, sep, col, ptr_name
                            ));
                            self.bound_col_ptrs.insert((slab.clone(), col.clone()));
                        }
                    }
                }
            }
        }

        self.emit_stmts(&self.func.body, 1, &mut body);
        body.push_str("}\n");
        body
    }

    fn emit_stmts(&mut self, stmts: &[PrimaryStmt], indent: usize, out: &mut String) {
        for s in stmts {
            self.emit_stmt(s, indent, out);
        }
    }

    fn pad(indent: usize) -> String {
        "    ".repeat(indent)
    }

    fn emit_stmt(&mut self, stmt: &PrimaryStmt, indent: usize, out: &mut String) {
        let pad = Self::pad(indent);
        match stmt {
            PrimaryStmt::Let {
                name,
                mutable,
                ty,
                init,
                ..
            } => {
                let mut pre = String::new();
                let (val_str, inferred_ty) = self.emit_expr(init, indent, &mut pre);
                out.push_str(&pre);
                let final_ty = ty.clone().unwrap_or(inferred_ty);
                let const_kw = if *mutable || final_ty.is_secret() {
                    ""
                } else {
                    "const "
                };
                out.push_str(&format!(
                    "{pad}{}{} {} = {};\n{pad}(void){};\n",
                    const_kw,
                    c11_type_name(&final_ty),
                    name,
                    val_str,
                    name
                ));
                self.vars.insert(
                    name.clone(),
                    VarInfo {
                        ty: final_ty,
                        is_ptr: false,
                    },
                );
            }
            PrimaryStmt::Assign { target, rhs, .. } => {
                let mut pre = String::new();
                let (rhs_str, _) = self.emit_expr(rhs, indent, &mut pre);
                out.push_str(&pre);
                let lhs_str = self.format_access_path(target);
                out.push_str(&format!("{pad}{lhs_str} = {rhs_str};\n"));
            }
            PrimaryStmt::ColumnWrite {
                slab,
                column,
                index,
                rhs,
                ..
            } => {
                let mut pre = String::new();
                let (idx_str, _) = self.emit_expr(index, indent, &mut pre);
                let (rhs_str, _) = self.emit_expr(rhs, indent, &mut pre);
                out.push_str(&pre);
                if self
                    .bound_col_ptrs
                    .contains(&(slab.clone(), column.clone()))
                {
                    out.push_str(&format!(
                        "{pad}pkr_col_{slab}_{column}[{idx_str}] = {rhs_str};\n"
                    ));
                } else {
                    let is_ptr = self.vars.get(slab).map(|v| v.is_ptr).unwrap_or(false);
                    let sep = if is_ptr { "->" } else { "." };
                    out.push_str(&format!(
                        "{pad}{slab}{sep}col_{column}[{idx_str}] = {rhs_str};\n"
                    ));
                }
            }
            PrimaryStmt::PoolDestroy { pool, link, line } => {
                let mut pre = String::new();
                let (link_str, _) = self.emit_expr(link, indent, &mut pre);
                out.push_str(&pre);
                if let Some(pinfo) = self.pools.get(pool).cloned() {
                    let sep = if pinfo.is_ptr { "->" } else { "." };
                    let fn_name = match pinfo.width.unwrap_or(LinkWidth::Bits64) {
                        LinkWidth::Bits64 => "pkr_pool_destroy",
                        LinkWidth::Bits32 => "pkr_pool32_destroy",
                    };
                    out.push_str(&format!(
                        "{pad}{fn_name}({pool}{sep}gens, {pool}{sep}live, {}U, {link_str}, {line}U);\n",
                        pinfo.capacity
                    ));
                }
            }
            PrimaryStmt::LinkStore {
                pool,
                link,
                field,
                rhs,
                line,
            } => {
                let mut pre = String::new();
                let (link_str, _) = self.emit_expr(link, indent, &mut pre);
                let (rhs_str, _) = self.emit_expr(rhs, indent, &mut pre);
                out.push_str(&pre);
                if let Some(pinfo) = self.pools.get(pool).cloned() {
                    let sep = if pinfo.is_ptr { "->" } else { "." };
                    let fn_name = match pinfo.width.unwrap_or(LinkWidth::Bits64) {
                        LinkWidth::Bits64 => "pkr_pool_deref_trap",
                        LinkWidth::Bits32 => "pkr_pool32_deref_trap",
                    };
                    let schema_c = format!("PkrSchema_{}", pinfo.schema);
                    out.push_str(&format!(
                        "{pad}(({schema_c}*){fn_name}({pool}{sep}gens, {pool}{sep}live, {}U, {pool}{sep}slots, sizeof({schema_c}), {link_str}, {line}U))->{field} = {rhs_str};\n",
                        pinfo.capacity
                    ));
                }
            }
            PrimaryStmt::GenPoolScope {
                pool_name,
                schema,
                brand,
                width,
                capacity,
                body,
                ..
            } => {
                let pool_ty = PrimaryType::GenPool {
                    schema: schema.clone(),
                    brand: brand.clone(),
                    width: *width,
                    capacity: *capacity,
                };
                let pool_c = c11_type_name(&pool_ty);
                let init_fn = match width {
                    LinkWidth::Bits64 => "pkr_pool_init",
                    LinkWidth::Bits32 => "pkr_pool32_init",
                };
                out.push_str(&format!("{pad}{{\n"));
                let ipad = Self::pad(indent + 1);
                out.push_str(&format!(
                    "{ipad}{pool_c} {pool_name};\n{ipad}{init_fn}({pool_name}.gens, {pool_name}.live, {capacity}U);\n"
                ));
                let saved_vars = self.vars.clone();
                let saved_pools = self.pools.clone();
                self.vars.insert(
                    pool_name.clone(),
                    VarInfo {
                        ty: pool_ty,
                        is_ptr: false,
                    },
                );
                self.pools.insert(
                    pool_name.clone(),
                    PoolInfo {
                        schema: schema.clone(),
                        width: Some(*width),
                        capacity: *capacity,
                        is_ptr: false,
                    },
                );
                self.emit_stmts(body, indent + 1, out);
                self.vars = saved_vars;
                self.pools = saved_pools;
                out.push_str(&format!("{pad}}}\n"));
            }
            PrimaryStmt::SealedPoolScope {
                pool_name,
                schema,
                brand,
                pow2_capacity,
                body,
                ..
            } => {
                let pool_ty = PrimaryType::SealedPool {
                    schema: schema.clone(),
                    brand: brand.clone(),
                    pow2_capacity: *pow2_capacity,
                };
                let pool_c = c11_type_name(&pool_ty);
                out.push_str(&format!("{pad}{{\n"));
                let ipad = Self::pad(indent + 1);
                out.push_str(&format!(
                    "{ipad}{pool_c} {pool_name};\n{ipad}{pool_name}.count = 0U;\n"
                ));
                let saved_vars = self.vars.clone();
                let saved_pools = self.pools.clone();
                self.vars.insert(
                    pool_name.clone(),
                    VarInfo {
                        ty: pool_ty,
                        is_ptr: false,
                    },
                );
                self.pools.insert(
                    pool_name.clone(),
                    PoolInfo {
                        schema: schema.clone(),
                        width: None,
                        capacity: *pow2_capacity,
                        is_ptr: false,
                    },
                );
                self.emit_stmts(body, indent + 1, out);
                self.vars = saved_vars;
                self.pools = saved_pools;
                out.push_str(&format!("{pad}}}\n"));
            }
            PrimaryStmt::ScratchScope {
                arena_name,
                max_bytes,
                body,
                ..
            } => {
                out.push_str(&format!("{pad}{{\n"));
                let ipad = Self::pad(indent + 1);
                out.push_str(&format!(
                    "{ipad}PKR_ALIGNAS(64) uint8_t {arena_name}_buf[{max_bytes}];\n{ipad}(void){arena_name}_buf;\n"
                ));
                let saved_vars = self.vars.clone();
                self.emit_stmts(body, indent + 1, out);
                self.vars = saved_vars;
                out.push_str(&format!("{pad}}}\n"));
            }
            PrimaryStmt::Must(MustGuard {
                lhs,
                cmp,
                rhs,
                line,
            }) => {
                let mut pre = String::new();
                let (l_str, _) = self.emit_expr(lhs, indent, &mut pre);
                let (r_str, _) = self.emit_expr(rhs, indent, &mut pre);
                out.push_str(&pre);
                let op = match cmp {
                    GuardCmp::Eq => "==",
                    GuardCmp::Ne => "!=",
                    GuardCmp::Lt => "<",
                    GuardCmp::Le => "<=",
                    GuardCmp::Gt => ">",
                    GuardCmp::Ge => ">=",
                };
                out.push_str(&format!(
                    "{pad}if (!({l_str} {op} {r_str})) {{ pkr_trap(\"E_MUST_GUARD\", {line}U); }}\n"
                ));
            }
            PrimaryStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let mut pre = String::new();
                let (c_str, _) = self.emit_expr(cond, indent, &mut pre);
                out.push_str(&pre);
                out.push_str(&format!("{pad}if ({c_str}) {{\n"));
                let saved = self.vars.clone();
                self.emit_stmts(then_body, indent + 1, out);
                self.vars = saved.clone();
                if else_body.is_empty() {
                    out.push_str(&format!("{pad}}}\n"));
                } else {
                    out.push_str(&format!("{pad}}} else {{\n"));
                    self.emit_stmts(else_body, indent + 1, out);
                    self.vars = saved;
                    out.push_str(&format!("{pad}}}\n"));
                }
            }
            PrimaryStmt::ForRange {
                var,
                start,
                end,
                is_columnar_simd: _,
                body,
                ..
            } => {
                let mut pre = String::new();
                let (s_str, s_ty) = self.emit_expr(start, indent, &mut pre);
                let (e_str, _) = self.emit_expr(end, indent, &mut pre);
                out.push_str(&pre);
                let idx_c = c11_type_name(&s_ty);
                let end_tmp = self.fresh_tmp("end");
                out.push_str(&format!("{pad}{{\n"));
                let ipad = Self::pad(indent + 1);
                out.push_str(&format!(
                    "{ipad}const {idx_c} {end_tmp} = {e_str};\n{ipad}{idx_c} {var} = {s_str};\n{ipad}for (; {var} < {end_tmp}; ++{var}) {{\n"
                ));
                let saved = self.vars.clone();
                self.vars.insert(
                    var.clone(),
                    VarInfo {
                        ty: s_ty,
                        is_ptr: false,
                    },
                );
                self.emit_stmts(body, indent + 2, out);
                self.vars = saved;
                out.push_str(&format!("{ipad}}}\n{pad}}}\n"));
            }
            PrimaryStmt::While {
                cond,
                max_iters,
                body,
                line,
            } => {
                let guard_tmp = self.fresh_tmp("wstep");
                out.push_str(&format!("{pad}{{\n"));
                let ipad = Self::pad(indent + 1);
                if *max_iters > 0 {
                    out.push_str(&format!("{ipad}uint32_t {guard_tmp} = 0U;\n"));
                }
                out.push_str(&format!("{ipad}for (;;) {{\n"));
                let mut pre = String::new();
                let (c_str, _) = self.emit_expr(cond, indent + 2, &mut pre);
                out.push_str(&pre);
                let bpad = Self::pad(indent + 2);
                out.push_str(&format!("{bpad}if (!({c_str})) {{ break; }}\n"));
                if *max_iters > 0 {
                    out.push_str(&format!(
                        "{bpad}if ({guard_tmp} >= {max_iters}U) {{ pkr_trap(\"E_LOOP_BUDGET\", {line}U); }}\n{bpad}++{guard_tmp};\n"
                    ));
                }
                let saved = self.vars.clone();
                self.emit_stmts(body, indent + 2, out);
                self.vars = saved;
                out.push_str(&format!("{ipad}}}\n{pad}}}\n"));
            }
            PrimaryStmt::Zeroize { var, .. } => {
                if let Some(vinfo) = self.vars.get(var) {
                    let target_ptr = if vinfo.is_ptr {
                        var.clone()
                    } else {
                        format!("&{var}")
                    };
                    out.push_str(&format!(
                        "{pad}pkr_secure_zeroize((void*)({target_ptr}), sizeof({}));\n",
                        c11_type_name(&vinfo.ty)
                    ));
                }
            }
            PrimaryStmt::ExprStmt(e) => {
                let mut pre = String::new();
                let (e_str, e_ty) = self.emit_expr(e, indent, &mut pre);
                out.push_str(&pre);
                if e_ty == PrimaryType::Unit {
                    out.push_str(&format!("{pad}{e_str};\n"));
                } else {
                    out.push_str(&format!("{pad}(void)({e_str});\n"));
                }
            }
            PrimaryStmt::Return { value, .. } => {
                if let Some(v) = value {
                    let mut pre = String::new();
                    let (v_str, _) = self.emit_expr(v, indent, &mut pre);
                    out.push_str(&pre);
                    out.push_str(&format!("{pad}return {v_str};\n"));
                } else {
                    out.push_str(&format!("{pad}return;\n"));
                }
            }
        }
    }

    fn format_access_path(&self, path: &AccessPath) -> String {
        let is_ptr = self
            .vars
            .get(&path.root)
            .map(|v| v.is_ptr)
            .unwrap_or(false);
        if path.steps.is_empty() {
            if is_ptr {
                format!("(*{})", path.root)
            } else {
                path.root.clone()
            }
        } else {
            let mut s = path.root.clone();
            for (idx, step) in path.steps.iter().enumerate() {
                let sep = if idx == 0 && is_ptr { "->" } else { "." };
                match step {
                    PathStep::Field(f) => s.push_str(&format!("{sep}{f}")),
                    PathStep::Column(c) => s.push_str(&format!("{sep}col_{c}")),
                    PathStep::WildcardIndex => s.push_str("[0]"),
                }
            }
            s
        }
    }

    fn resolve_var_type(&self, path: &AccessPath) -> PrimaryType {
        let Some(vinfo) = self.vars.get(&path.root) else {
            return PrimaryType::Unit;
        };
        let mut cur = vinfo.ty.clone();
        for step in &path.steps {
            if let (PathStep::Field(f), PrimaryType::Schema { name, .. }) = (step, &cur) {
                if let Some(fty) = self
                    .verified
                    .module
                    .schemas
                    .get(name)
                    .and_then(|s| s.fields.get(f))
                {
                    cur = fty.clone();
                }
            }
        }
        cur
    }

    fn emit_expr(
        &mut self,
        expr: &PrimaryExpr,
        indent: usize,
        pre: &mut String,
    ) -> (String, PrimaryType) {
        let pad = Self::pad(indent);
        match expr {
            PrimaryExpr::BoolLit { val, .. } => (
                if *val { "true" } else { "false" }.to_owned(),
                PrimaryType::bool_ty(),
            ),
            PrimaryExpr::IntLit {
                val,
                scalar,
                units,
                ..
            } => {
                let lit = format_c11_int_lit(*val, *scalar);
                (
                    lit,
                    PrimaryType::Scalar {
                        scalar: *scalar,
                        units: units.clone(),
                    },
                )
            }
            PrimaryExpr::FloatLit {
                bits,
                scalar,
                units,
                ..
            } => {
                let fval = f64::from_bits(*bits);
                let mut s = format!("{fval:?}");
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    s.push_str(".0");
                }
                if *scalar == ScalarType::F32 {
                    s.push('f');
                }
                (
                    s,
                    PrimaryType::Scalar {
                        scalar: *scalar,
                        units: units.clone(),
                    },
                )
            }
            PrimaryExpr::Var { path, .. } => {
                (self.format_access_path(path), self.resolve_var_type(path))
            }
            PrimaryExpr::RawLinkForge { target_ty, .. } => ("0ULL".to_owned(), target_ty.clone()),
            PrimaryExpr::Binary {
                op,
                mode,
                lhs,
                rhs,
                line,
            } => {
                let (l_s, l_ty) = self.emit_expr(lhs, indent, pre);
                let (r_s, r_ty) = self.emit_expr(rhs, indent, pre);
                let is_sec = l_ty.is_secret() || r_ty.is_secret();
                let li = l_ty.unwrap_secret().unwrap_or(&l_ty);
                let ri = r_ty.unwrap_secret().unwrap_or(&r_ty);

                let (c_expr, inner_ty) = emit_c11_binary(*op, *mode, &l_s, &r_s, li, ri, *line);
                let out_ty = if is_sec {
                    PrimaryType::Secret(Box::new(inner_ty))
                } else {
                    inner_ty
                };
                (c_expr, out_ty)
            }
            PrimaryExpr::Fma { a, b, c, .. } => {
                let (a_s, _) = self.emit_expr(a, indent, pre);
                let (b_s, _) = self.emit_expr(b, indent, pre);
                let (c_s, c_ty) = self.emit_expr(c, indent, pre);
                (format!("((({a_s}) * ({b_s})) + ({c_s}))"), c_ty)
            }
            PrimaryExpr::CtEq { lhs, rhs, .. } => {
                let (l_s, _) = self.emit_expr(lhs, indent, pre);
                let (r_s, _) = self.emit_expr(rhs, indent, pre);
                (
                    format!("(pkr_ct_eq_u64((uint64_t)({l_s}), (uint64_t)({r_s})) != 0ULL)"),
                    PrimaryType::Secret(Box::new(PrimaryType::bool_ty())),
                )
            }
            PrimaryExpr::CtSelect {
                cond_secret,
                if_true,
                if_false,
                ..
            } => {
                let (c_s, _) = self.emit_expr(cond_secret, indent, pre);
                let (t_s, t_ty) = self.emit_expr(if_true, indent, pre);
                let (f_s, _) = self.emit_expr(if_false, indent, pre);
                let inner = t_ty.unwrap_secret().cloned().unwrap_or(t_ty);
                let c_ty = c11_type_name(&inner);
                (
                    format!(
                        "(({c_ty})pkr_ct_select_u64((uint64_t)({c_s}), (uint64_t)({t_s}), (uint64_t)({f_s})))"
                    ),
                    PrimaryType::Secret(Box::new(inner)),
                )
            }
            PrimaryExpr::WrapSecret { inner, .. } => {
                let (s, t) = self.emit_expr(inner, indent, pre);
                let out = if t.is_secret() {
                    t
                } else {
                    PrimaryType::Secret(Box::new(t))
                };
                (format!("pkr_ct_barrier_u64((uint64_t)({s}))"), out)
            }
            PrimaryExpr::DeclassifySecret { inner, .. } => {
                let (s, t) = self.emit_expr(inner, indent, pre);
                let out = t.unwrap_secret().cloned().unwrap_or(t);
                (s, out)
            }
            PrimaryExpr::Some { inner, .. } => {
                let (s, inner_ty) = self.emit_expr(inner, indent, pre);
                let opt_ty = PrimaryType::Option(Box::new(inner_ty.clone()));
                if inner_ty.uses_zero_niche_option() {
                    (s, opt_ty)
                } else {
                    let opt_c = c11_type_name(&opt_ty);
                    (
                        format!("(({opt_c}){{ .is_some = true, .val = {s} }})"),
                        opt_ty,
                    )
                }
            }
            PrimaryExpr::NoneLit { inner_ty, .. } => {
                let opt_ty = PrimaryType::Option(Box::new(inner_ty.clone()));
                if inner_ty.uses_zero_niche_option() {
                    let zero = match inner_ty {
                        PrimaryType::GenLink {
                            width: LinkWidth::Bits64,
                            ..
                        } => "PKR_LINK64_NONE",
                        PrimaryType::GenLink {
                            width: LinkWidth::Bits32,
                            ..
                        } => "PKR_LINK32_NONE",
                        _ => "PKR_COORD32_NONE",
                    };
                    (zero.to_owned(), opt_ty)
                } else {
                    let opt_c = c11_type_name(&opt_ty);
                    (format!("(({opt_c}){{ .is_some = false }})"), opt_ty)
                }
            }
            PrimaryExpr::IsSome { expr, .. } => {
                let (s, o_ty) = self.emit_expr(expr, indent, pre);
                if let PrimaryType::Option(inner) = o_ty {
                    if inner.uses_zero_niche_option() {
                        (format!("(({s}) != 0U)"), PrimaryType::bool_ty())
                    } else {
                        (format!("(({s}).is_some)"), PrimaryType::bool_ty())
                    }
                } else {
                    ("false".to_owned(), PrimaryType::bool_ty())
                }
            }
            PrimaryExpr::UnwrapOr { opt, fallback, .. } => {
                let (o_s, o_ty) = self.emit_expr(opt, indent, pre);
                let (fb_s, fb_ty) = self.emit_expr(fallback, indent, pre);
                let tmp = self.fresh_tmp("opt");
                let opt_c = c11_type_name(&o_ty);
                pre.push_str(&format!("{pad}const {opt_c} {tmp} = {o_s};\n"));
                if let PrimaryType::Option(inner) = o_ty {
                    if inner.uses_zero_niche_option() {
                        (format!("(({tmp} != 0U) ? {tmp} : ({fb_s}))"), *inner)
                    } else {
                        (format!("(({tmp}.is_some) ? {tmp}.val : ({fb_s}))"), *inner)
                    }
                } else {
                    (fb_s, fb_ty)
                }
            }
            PrimaryExpr::OkVal { val, err_ty, .. } => {
                let (v_s, ok_ty) = self.emit_expr(val, indent, pre);
                let res_ty = PrimaryType::Result {
                    ok: Box::new(ok_ty),
                    err: Box::new(err_ty.clone()),
                };
                let res_c = c11_type_name(&res_ty);
                (
                    format!("(({res_c}){{ .is_err = false, .u = {{ .ok = {v_s} }} }})"),
                    res_ty,
                )
            }
            PrimaryExpr::ErrVal { err, ok_ty, .. } => {
                let (e_s, err_ty) = self.emit_expr(err, indent, pre);
                let res_ty = PrimaryType::Result {
                    ok: Box::new(ok_ty.clone()),
                    err: Box::new(err_ty),
                };
                let res_c = c11_type_name(&res_ty);
                (
                    format!("(({res_c}){{ .is_err = true, .u = {{ .err = {e_s} }} }})"),
                    res_ty,
                )
            }
            PrimaryExpr::TryPropagate { res, .. } => {
                let (r_s, r_ty) = self.emit_expr(res, indent, pre);
                let tmp = self.fresh_tmp("try");
                let res_c = c11_type_name(&r_ty);
                let fn_ret_c = c11_type_name(&self.func.ret_ty);
                pre.push_str(&format!(
                    "{pad}const {res_c} {tmp} = {r_s};\n{pad}if ({tmp}.is_err) {{ return ({fn_ret_c}){{ .is_err = true, .u = {{ .err = {tmp}.u.err }} }}; }}\n"
                ));
                let ok_ty = match r_ty {
                    PrimaryType::Result { ok, .. } => *ok,
                    other => other,
                };
                (format!("{tmp}.u.ok"), ok_ty)
            }
            PrimaryExpr::SchemaInit {
                schema,
                brand,
                state,
                fields,
                ..
            } => {
                let mut inits = Vec::new();
                for (fname, fexpr) in fields {
                    let (fs, _) = self.emit_expr(fexpr, indent, pre);
                    inits.push(format!(".{fname} = {fs}"));
                }
                let ty = PrimaryType::Schema {
                    name: schema.clone(),
                    brand: brand.clone(),
                    state: state.clone(),
                };
                let init_body = if inits.is_empty() {
                    "._empty = 0U".to_owned()
                } else {
                    inits.join(", ")
                };
                (
                    format!("((PkrSchema_{schema}){{ {init_body} }})"),
                    ty,
                )
            }
            PrimaryExpr::VariantInit {
                variant,
                case_name,
                payload,
                ..
            } => {
                let tag = self
                    .verified
                    .module
                    .variants
                    .get(variant)
                    .and_then(|v| v.cases.keys().position(|k| k == case_name))
                    .unwrap_or(0);
                let ty = PrimaryType::Variant {
                    name: variant.clone(),
                };
                if let Some(p) = payload {
                    let (ps, _) = self.emit_expr(p, indent, pre);
                    (
                        format!(
                            "((PkrVariant_{variant}){{ .tag = {tag}U, .u = {{ .{case_name} = {ps} }} }})"
                        ),
                        ty,
                    )
                } else {
                    (
                        format!(
                            "((PkrVariant_{variant}){{ .tag = {tag}U, .u = {{ ._none = 0U }} }})"
                        ),
                        ty,
                    )
                }
            }
            PrimaryExpr::ColumnRead {
                slab,
                column,
                index,
                ..
            } => {
                let (idx_s, _) = self.emit_expr(index, indent, pre);
                let schema_name = self
                    .vars
                    .get(slab)
                    .and_then(|v| match &v.ty {
                        PrimaryType::ColumnarSlab { schema, .. } => Some(schema.clone()),
                        _ => None,
                    })
                    .or_else(|| self.verified.module.slabs.get(slab).map(|s| s.schema.clone()))
                    .unwrap_or_default();
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&schema_name)
                    .and_then(|s| s.fields.get(column))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                if self
                    .bound_col_ptrs
                    .contains(&(slab.clone(), column.clone()))
                {
                    (format!("pkr_col_{slab}_{column}[{idx_s}]"), fty)
                } else {
                    let is_ptr = self.vars.get(slab).map(|v| v.is_ptr).unwrap_or(false);
                    let sep = if is_ptr { "->" } else { "." };
                    (format!("{slab}{sep}col_{column}[{idx_s}]"), fty)
                }
            }
            PrimaryExpr::PoolMint { pool, init, line } => {
                let (init_s, _) = self.emit_expr(init, indent, pre);
                let pinfo = self.pools.get(pool).cloned().expect("verified pool");
                let width = pinfo.width.unwrap_or(LinkWidth::Bits64);
                let init_tmp = self.fresh_tmp("mint_val");
                let schema_c = format!("PkrSchema_{}", pinfo.schema);
                pre.push_str(&format!("{pad}const {schema_c} {init_tmp} = {init_s};\n"));
                let sep = if pinfo.is_ptr { "->" } else { "." };
                let fn_name = match width {
                    LinkWidth::Bits64 => "pkr_pool_mint",
                    LinkWidth::Bits32 => "pkr_pool32_mint",
                };
                let link_ty = PrimaryType::GenLink {
                    schema: pinfo.schema.clone(),
                    brand: String::new(),
                    width,
                };
                (
                    format!(
                        "{fn_name}({pool}{sep}gens, {pool}{sep}live, {}U, {pool}{sep}slots, sizeof({schema_c}), &{init_tmp}, {line}U)",
                        pinfo.capacity
                    ),
                    link_ty,
                )
            }
            PrimaryExpr::PoolGet {
                pool,
                link,
                field,
                ..
            } => {
                let (link_s, _) = self.emit_expr(link, indent, pre);
                let pinfo = self.pools.get(pool).cloned().expect("verified pool");
                let width = pinfo.width.unwrap_or(LinkWidth::Bits64);
                let sep = if pinfo.is_ptr { "->" } else { "." };
                let fn_name = match width {
                    LinkWidth::Bits64 => "pkr_pool_get",
                    LinkWidth::Bits32 => "pkr_pool32_get",
                };
                let schema_c = format!("PkrSchema_{}", pinfo.schema);
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&pinfo.schema)
                    .and_then(|s| s.fields.get(field))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                let opt_ty = PrimaryType::Option(Box::new(fty.clone()));
                let ptr_tmp = self.fresh_tmp("pget");
                pre.push_str(&format!(
                    "{pad}const {schema_c}* const {ptr_tmp} = (const {schema_c}*){fn_name}({pool}{sep}gens, {pool}{sep}live, {}U, {pool}{sep}slots, sizeof({schema_c}), {link_s});\n",
                    pinfo.capacity
                ));
                if fty.uses_zero_niche_option() {
                    (
                        format!("(({ptr_tmp} != NULL) ? {ptr_tmp}->{field} : 0U)"),
                        opt_ty,
                    )
                } else {
                    let opt_c = c11_type_name(&opt_ty);
                    (
                        format!(
                            "(({ptr_tmp} != NULL) ? ({opt_c}){{ .is_some = true, .val = {ptr_tmp}->{field} }} : ({opt_c}){{ .is_some = false }})"
                        ),
                        opt_ty,
                    )
                }
            }
            PrimaryExpr::LinkDeref {
                pool,
                link,
                field,
                line,
            } => {
                let (link_s, _) = self.emit_expr(link, indent, pre);
                let pinfo = self.pools.get(pool).cloned().expect("verified pool");
                let width = pinfo.width.unwrap_or(LinkWidth::Bits64);
                let sep = if pinfo.is_ptr { "->" } else { "." };
                let fn_name = match width {
                    LinkWidth::Bits64 => "pkr_pool_deref_trap",
                    LinkWidth::Bits32 => "pkr_pool32_deref_trap",
                };
                let schema_c = format!("PkrSchema_{}", pinfo.schema);
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&pinfo.schema)
                    .and_then(|s| s.fields.get(field))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                (
                    format!(
                        "((const {schema_c}*){fn_name}({pool}{sep}gens, {pool}{sep}live, {}U, (void*){pool}{sep}slots, sizeof({schema_c}), {link_s}, {line}U))->{field}",
                        pinfo.capacity
                    ),
                    fty,
                )
            }
            PrimaryExpr::SealedMint { pool, init, line } => {
                let (init_s, _) = self.emit_expr(init, indent, pre);
                let pinfo = self.pools.get(pool).cloned().expect("verified sealed pool");
                let init_tmp = self.fresh_tmp("smint_val");
                let schema_c = format!("PkrSchema_{}", pinfo.schema);
                pre.push_str(&format!("{pad}const {schema_c} {init_tmp} = {init_s};\n"));
                let sep = if pinfo.is_ptr { "->" } else { "." };
                let coord_ty = PrimaryType::SealedCoord {
                    schema: pinfo.schema.clone(),
                    brand: String::new(),
                    mask: pinfo.capacity.saturating_sub(1),
                };
                (
                    format!(
                        "pkr_sealed_mint(&{pool}{sep}count, {}U, {pool}{sep}slots, sizeof({schema_c}), &{init_tmp}, {line}U)",
                        pinfo.capacity
                    ),
                    coord_ty,
                )
            }
            PrimaryExpr::SealedRead {
                pool,
                coord,
                field,
                line,
            } => {
                let (coord_s, _) = self.emit_expr(coord, indent, pre);
                let pinfo = self.pools.get(pool).cloned().expect("verified sealed pool");
                let sep = if pinfo.is_ptr { "->" } else { "." };
                let schema_c = format!("PkrSchema_{}", pinfo.schema);
                let mask = pinfo.capacity.saturating_sub(1);
                let fty = self
                    .verified
                    .module
                    .schemas
                    .get(&pinfo.schema)
                    .and_then(|s| s.fields.get(field))
                    .cloned()
                    .unwrap_or_else(PrimaryType::u64_ty);
                (
                    format!(
                        "((const {schema_c}*)pkr_sealed_read({pool}{sep}count, {mask}U, {pool}{sep}slots, sizeof({schema_c}), {coord_s}, {line}U))->{field}"
                    ),
                    fty,
                )
            }
            PrimaryExpr::MorphState {
                base_var,
                next_state,
                updated_fields,
                ..
            } => {
                let base_info = self.vars.get(base_var).cloned().expect("verified var");
                let tmp = self.fresh_tmp("morph");
                let c_ty = c11_type_name(&base_info.ty);
                let src = if base_info.is_ptr {
                    format!("(*{base_var})")
                } else {
                    base_var.clone()
                };
                pre.push_str(&format!("{pad}{c_ty} {tmp} = {src};\n"));
                for (fname, fexpr) in updated_fields {
                    let (fs, _) = self.emit_expr(fexpr, indent, pre);
                    pre.push_str(&format!("{pad}{tmp}.{fname} = {fs};\n"));
                }
                let out_ty = match base_info.ty {
                    PrimaryType::Schema { name, brand, .. } => PrimaryType::Schema {
                        name,
                        brand,
                        state: Some(next_state.clone()),
                    },
                    other => other,
                };
                (tmp, out_ty)
            }
            PrimaryExpr::Call { callee, args, .. } => {
                let target_fn = self
                    .verified
                    .module
                    .functions
                    .get(callee)
                    .expect("verified callee");
                let mut c_args = Vec::new();
                for (arg_expr, param) in args.iter().zip(target_fn.params.iter()) {
                    let callee_wants_ptr = is_by_ptr_param(param.mode, &param.ty);
                    if callee_wants_ptr {
                        if let PrimaryExpr::Var { path, .. } = arg_expr {
                            let caller_is_ptr = self
                                .vars
                                .get(&path.root)
                                .map(|v| v.is_ptr)
                                .unwrap_or(false);
                            if path.steps.is_empty() && caller_is_ptr {
                                c_args.push(path.root.clone());
                                continue;
                            }
                            let lv = self.format_access_path(path);
                            c_args.push(format!("&({lv})"));
                            continue;
                        }
                    }
                    let (as_str, _) = self.emit_expr(arg_expr, indent, pre);
                    c_args.push(as_str);
                }
                if let Some(callee_caps) = self.verified.inferred_caps.get(callee) {
                    for cap in callee_caps {
                        c_args.push(format!("eff_{cap}"));
                    }
                }
                (
                    format!("pkr_fn_{callee}({})", c_args.join(", ")),
                    target_fn.ret_ty.clone(),
                )
            }
            PrimaryExpr::EffectCall {
                effect, op, args, ..
            } => {
                let mut c_args = vec![format!("eff_{effect}->ctx")];
                for a in args {
                    let (as_str, _) = self.emit_expr(a, indent, pre);
                    c_args.push(as_str);
                }
                let ret_ty = self
                    .verified
                    .module
                    .effects
                    .get(effect)
                    .and_then(|e| e.ops.get(op))
                    .map(|o| o.ret.clone())
                    .unwrap_or(PrimaryType::Unit);
                (
                    format!("eff_{effect}->{op}({})", c_args.join(", ")),
                    ret_ty,
                )
            }
        }
    }
}

fn format_c11_int_lit(val: i64, scalar: ScalarType) -> String {
    match scalar {
        ScalarType::U64 => format!("{}ULL", val as u64),
        ScalarType::U32 => format!("{}U", val as u32),
        ScalarType::U16 => format!("((uint16_t){}U)", val as u16),
        ScalarType::U8 => format!("((uint8_t){}U)", val as u8),
        ScalarType::I64 => {
            if val == i64::MIN {
                "(-9223372036854775807LL - 1LL)".to_owned()
            } else {
                format!("{val}LL")
            }
        }
        ScalarType::I32 => {
            if val == i32::MIN as i64 {
                "(-2147483647 - 1)".to_owned()
            } else {
                format!("{}", val as i32)
            }
        }
        ScalarType::I16 => format!("((int16_t){})", val as i16),
        ScalarType::I8 => format!("((int8_t){})", val as i8),
        ScalarType::Bool => if val != 0 { "true" } else { "false" }.to_owned(),
        ScalarType::F32 => format!("{}.0f", val),
        ScalarType::F64 => format!("{}.0", val),
    }
}

fn emit_c11_binary(
    op: BinOp,
    mode: ArithMode,
    l: &str,
    r: &str,
    l_ty: &PrimaryType,
    _r_ty: &PrimaryType,
    line: u32,
) -> (String, PrimaryType) {
    if op.is_comparison() {
        let cop = match op {
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            _ => "==",
        };
        return (format!("(({l}) {cop} ({r}))"), PrimaryType::bool_ty());
    }

    let PrimaryType::Scalar { scalar, units } = l_ty else {
        return (format!("(({l}) + ({r}))"), l_ty.clone());
    };
    let out_ty = match op {
        BinOp::Mul => {
            if let PrimaryType::Scalar { units: u2, .. } = _r_ty {
                PrimaryType::Scalar {
                    scalar: *scalar,
                    units: units.combine(u2, 1),
                }
            } else {
                l_ty.clone()
            }
        }
        BinOp::Div => {
            if let PrimaryType::Scalar { units: u2, .. } = _r_ty {
                PrimaryType::Scalar {
                    scalar: *scalar,
                    units: units.combine(u2, -1),
                }
            } else {
                l_ty.clone()
            }
        }
        _ => l_ty.clone(),
    };

    if op.is_bitwise() {
        let bop = match op {
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            _ => "^",
        };
        return (format!("(({l}) {bop} ({r}))"), out_ty);
    }

    if scalar.is_float() {
        let fop = match op {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            _ => "+",
        };
        return (format!("(({l}) {fop} ({r}))"), out_ty);
    }

    match (scalar, mode, op) {
        (ScalarType::U64, ArithMode::CheckedTrap, BinOp::Add) => {
            (format!("pkr_add_u64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U64, ArithMode::CheckedTrap, BinOp::Sub) => {
            (format!("pkr_sub_u64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U64, ArithMode::CheckedTrap, BinOp::Mul) => {
            (format!("pkr_mul_u64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U64, _, BinOp::Div) => {
            (format!("pkr_div_u64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U64, ArithMode::Saturating, BinOp::Add) => {
            (format!("pkr_add_u64_sat({l}, {r})"), out_ty)
        }
        (ScalarType::U64, ArithMode::Saturating, BinOp::Sub) => {
            (format!("pkr_sub_u64_sat({l}, {r})"), out_ty)
        }
        (ScalarType::U64, ArithMode::Saturating, BinOp::Mul) => {
            (format!("pkr_mul_u64_sat({l}, {r})"), out_ty)
        }

        (ScalarType::U32, ArithMode::CheckedTrap, BinOp::Add) => {
            (format!("pkr_add_u32_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U32, ArithMode::CheckedTrap, BinOp::Sub) => {
            (format!("pkr_sub_u32_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U32, ArithMode::CheckedTrap, BinOp::Mul) => {
            (format!("pkr_mul_u32_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U32, _, BinOp::Div) => {
            (format!("pkr_div_u32_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::U32, ArithMode::Saturating, BinOp::Add) => {
            (format!("pkr_add_u32_sat({l}, {r})"), out_ty)
        }
        (ScalarType::U32, ArithMode::Saturating, BinOp::Sub) => {
            (format!("pkr_sub_u32_sat({l}, {r})"), out_ty)
        }

        (ScalarType::I64, ArithMode::CheckedTrap, BinOp::Add) => {
            (format!("pkr_add_i64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::I64, ArithMode::CheckedTrap, BinOp::Sub) => {
            (format!("pkr_sub_i64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::I64, ArithMode::CheckedTrap, BinOp::Mul) => {
            (format!("pkr_mul_i64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::I64, _, BinOp::Div) => {
            (format!("pkr_div_i64_checked({l}, {r}, {line}U)"), out_ty)
        }
        (ScalarType::I64, ArithMode::Saturating, BinOp::Add) => {
            (format!("pkr_add_i64_sat({l}, {r})"), out_ty)
        }
        (ScalarType::I64, ArithMode::Saturating, BinOp::Sub) => {
            (format!("pkr_sub_i64_sat({l}, {r})"), out_ty)
        }
        (ScalarType::I64, _, BinOp::Add) => (format!("pkr_add_i64_wrap({l}, {r})"), out_ty),
        (ScalarType::I64, _, BinOp::Sub) => (format!("pkr_sub_i64_wrap({l}, {r})"), out_ty),
        (ScalarType::I64, _, BinOp::Mul) => (format!("pkr_mul_i64_wrap({l}, {r})"), out_ty),

        (_, _, BinOp::Add) => (
            format!("(({})( (uint64_t)({l}) + (uint64_t)({r}) ))", scalar.c11_type()),
            out_ty,
        ),
        (_, _, BinOp::Sub) => (
            format!("(({})( (uint64_t)({l}) - (uint64_t)({r}) ))", scalar.c11_type()),
            out_ty,
        ),
        (_, _, BinOp::Mul) => (
            format!("(({})( (uint64_t)({l}) * (uint64_t)({r}) ))", scalar.c11_type()),
            out_ty,
        ),
        (_, _, BinOp::Div) => (format!("(({l}) / ({r}))"), out_ty),
        _ => (format!("(({l}) + ({r}))"), out_ty),
    }
}

fn collect_stmt_types(
    module: &PrimaryModule,
    func: &FnDecl,
    stmts: &[PrimaryStmt],
    col: &mut CompositeCollector,
) {
    let mut pool_schemas: BTreeMap<String, String> = BTreeMap::new();
    for p in &func.params {
        match &p.ty {
            PrimaryType::GenPool { schema, .. } | PrimaryType::SealedPool { schema, .. } => {
                pool_schemas.insert(p.name.clone(), schema.clone());
            }
            _ => {}
        }
    }
    collect_stmts_rec(module, stmts, &mut pool_schemas, col);
}

fn collect_stmts_rec(
    module: &PrimaryModule,
    stmts: &[PrimaryStmt],
    pool_schemas: &mut BTreeMap<String, String>,
    col: &mut CompositeCollector,
) {
    for s in stmts {
        match s {
            PrimaryStmt::Let { ty, init, .. } => {
                if let Some(t) = ty {
                    col.visit_type(t);
                }
                collect_expr_types(module, init, pool_schemas, col);
            }
            PrimaryStmt::Assign { rhs, .. } => collect_expr_types(module, rhs, pool_schemas, col),
            PrimaryStmt::ColumnWrite { index, rhs, .. } => {
                collect_expr_types(module, index, pool_schemas, col);
                collect_expr_types(module, rhs, pool_schemas, col);
            }
            PrimaryStmt::PoolDestroy { link, .. } => {
                collect_expr_types(module, link, pool_schemas, col);
            }
            PrimaryStmt::LinkStore { link, rhs, .. } => {
                collect_expr_types(module, link, pool_schemas, col);
                collect_expr_types(module, rhs, pool_schemas, col);
            }
            PrimaryStmt::GenPoolScope {
                pool_name,
                schema,
                brand,
                width,
                capacity,
                body,
                ..
            } => {
                col.visit_type(&PrimaryType::GenPool {
                    schema: schema.clone(),
                    brand: brand.clone(),
                    width: *width,
                    capacity: *capacity,
                });
                pool_schemas.insert(pool_name.clone(), schema.clone());
                collect_stmts_rec(module, body, pool_schemas, col);
            }
            PrimaryStmt::SealedPoolScope {
                pool_name,
                schema,
                brand,
                pow2_capacity,
                body,
                ..
            } => {
                col.visit_type(&PrimaryType::SealedPool {
                    schema: schema.clone(),
                    brand: brand.clone(),
                    pow2_capacity: *pow2_capacity,
                });
                pool_schemas.insert(pool_name.clone(), schema.clone());
                collect_stmts_rec(module, body, pool_schemas, col);
            }
            PrimaryStmt::ScratchScope { body, .. } => {
                collect_stmts_rec(module, body, pool_schemas, col);
            }
            PrimaryStmt::Must(MustGuard { lhs, rhs, .. }) => {
                collect_expr_types(module, lhs, pool_schemas, col);
                collect_expr_types(module, rhs, pool_schemas, col);
            }
            PrimaryStmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                collect_expr_types(module, cond, pool_schemas, col);
                collect_stmts_rec(module, then_body, pool_schemas, col);
                collect_stmts_rec(module, else_body, pool_schemas, col);
            }
            PrimaryStmt::ForRange {
                start, end, body, ..
            } => {
                collect_expr_types(module, start, pool_schemas, col);
                collect_expr_types(module, end, pool_schemas, col);
                collect_stmts_rec(module, body, pool_schemas, col);
            }
            PrimaryStmt::While { cond, body, .. } => {
                collect_expr_types(module, cond, pool_schemas, col);
                collect_stmts_rec(module, body, pool_schemas, col);
            }
            PrimaryStmt::Zeroize { .. } => {}
            PrimaryStmt::ExprStmt(e) => collect_expr_types(module, e, pool_schemas, col),
            PrimaryStmt::Return { value: Some(v), .. } => {
                collect_expr_types(module, v, pool_schemas, col);
            }
            PrimaryStmt::Return { value: None, .. } => {}
        }
    }
}

fn collect_expr_types(
    module: &PrimaryModule,
    expr: &PrimaryExpr,
    pool_schemas: &BTreeMap<String, String>,
    col: &mut CompositeCollector,
) {
    match expr {
        PrimaryExpr::NoneLit { inner_ty, .. } => {
            col.visit_type(&PrimaryType::Option(Box::new(inner_ty.clone())));
        }
        PrimaryExpr::Some { inner, .. } => {
            collect_expr_types(module, inner, pool_schemas, col);
            if let Some(t) = infer_simple_expr_ty(module, inner, pool_schemas) {
                col.visit_type(&PrimaryType::Option(Box::new(t)));
            }
        }
        PrimaryExpr::OkVal { val, err_ty, .. } => {
            collect_expr_types(module, val, pool_schemas, col);
            if let Some(ok_t) = infer_simple_expr_ty(module, val, pool_schemas) {
                col.visit_type(&PrimaryType::Result {
                    ok: Box::new(ok_t),
                    err: Box::new(err_ty.clone()),
                });
            }
        }
        PrimaryExpr::ErrVal { err, ok_ty, .. } => {
            collect_expr_types(module, err, pool_schemas, col);
            if let Some(err_t) = infer_simple_expr_ty(module, err, pool_schemas) {
                col.visit_type(&PrimaryType::Result {
                    ok: Box::new(ok_ty.clone()),
                    err: Box::new(err_t),
                });
            }
        }
        PrimaryExpr::PoolGet {
            pool, link, field, ..
        } => {
            collect_expr_types(module, link, pool_schemas, col);
            if let Some(sname) = pool_schemas.get(pool) {
                if let Some(fty) = module.schemas.get(sname).and_then(|s| s.fields.get(field)) {
                    col.visit_type(&PrimaryType::Option(Box::new(fty.clone())));
                }
            }
        }
        PrimaryExpr::Binary { lhs, rhs, .. }
        | PrimaryExpr::CtEq { lhs, rhs, .. }
        | PrimaryExpr::UnwrapOr {
            opt: lhs,
            fallback: rhs,
            ..
        } => {
            collect_expr_types(module, lhs, pool_schemas, col);
            collect_expr_types(module, rhs, pool_schemas, col);
        }
        PrimaryExpr::Fma { a, b, c, .. }
        | PrimaryExpr::CtSelect {
            cond_secret: a,
            if_true: b,
            if_false: c,
            ..
        } => {
            collect_expr_types(module, a, pool_schemas, col);
            collect_expr_types(module, b, pool_schemas, col);
            collect_expr_types(module, c, pool_schemas, col);
        }
        PrimaryExpr::WrapSecret { inner, .. }
        | PrimaryExpr::DeclassifySecret { inner, .. }
        | PrimaryExpr::IsSome { expr: inner, .. }
        | PrimaryExpr::TryPropagate { res: inner, .. }
        | PrimaryExpr::ColumnRead { index: inner, .. }
        | PrimaryExpr::PoolMint { init: inner, .. }
        | PrimaryExpr::LinkDeref { link: inner, .. }
        | PrimaryExpr::SealedMint { init: inner, .. }
        | PrimaryExpr::SealedRead { coord: inner, .. } => {
            collect_expr_types(module, inner, pool_schemas, col);
        }
        PrimaryExpr::SchemaInit { fields, .. }
        | PrimaryExpr::MorphState {
            updated_fields: fields,
            ..
        } => {
            for e in fields.values() {
                collect_expr_types(module, e, pool_schemas, col);
            }
        }
        PrimaryExpr::VariantInit {
            payload: Some(p), ..
        } => collect_expr_types(module, p, pool_schemas, col),
        PrimaryExpr::Call { callee, args, .. } => {
            if let Some(f) = module.functions.get(callee) {
                col.visit_type(&f.ret_ty);
            }
            for a in args {
                collect_expr_types(module, a, pool_schemas, col);
            }
        }
        PrimaryExpr::EffectCall { args, .. } => {
            for a in args {
                collect_expr_types(module, a, pool_schemas, col);
            }
        }
        _ => {}
    }
}

fn infer_simple_expr_ty(
    module: &PrimaryModule,
    expr: &PrimaryExpr,
    pool_schemas: &BTreeMap<String, String>,
) -> Option<PrimaryType> {
    match expr {
        PrimaryExpr::BoolLit { .. } => Some(PrimaryType::bool_ty()),
        PrimaryExpr::IntLit { scalar, units, .. } => Some(PrimaryType::Scalar {
            scalar: *scalar,
            units: units.clone(),
        }),
        PrimaryExpr::FloatLit { scalar, units, .. } => Some(PrimaryType::Scalar {
            scalar: *scalar,
            units: units.clone(),
        }),
        PrimaryExpr::SchemaInit {
            schema,
            brand,
            state,
            ..
        } => Some(PrimaryType::Schema {
            name: schema.clone(),
            brand: brand.clone(),
            state: state.clone(),
        }),
        PrimaryExpr::Call { callee, .. } => module.functions.get(callee).map(|f| f.ret_ty.clone()),
        PrimaryExpr::PoolGet { pool, field, .. } => {
            let sname = pool_schemas.get(pool)?;
            let fty = module.schemas.get(sname)?.fields.get(field)?.clone();
            Some(PrimaryType::Option(Box::new(fty)))
        }
        _ => None,
    }
}
