use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{
    ArithMode, BinOp, FnDecl, MustGuard, PrimaryExpr, PrimaryModule, PrimaryStmt,
};
use crate::diag::{DiagCode, PrimaryDiag};
use crate::types::{AccessPath, LinkWidth, PassMode, PathStep, PrimaryType, ScalarType, UnitVec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnAccessKind {
    ReadOnlyConstRestrict,
    ReadWriteRestrict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamRestrictCert {
    pub param_name: String,
    pub is_restrict_ptr: bool,
    pub is_const_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestrictProof {
    pub fn_name: String,
    pub params: BTreeMap<String, ParamRestrictCert>,
    /// `(slab_var, column_name) -> ColumnAccessKind`
    pub column_certs: BTreeMap<(String, String), ColumnAccessKind>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedModule {
    pub module: PrimaryModule,
    pub inferred_caps: BTreeMap<String, BTreeSet<String>>,
    pub restrict_proofs: BTreeMap<String, RestrictProof>,
    pub estimated_stack_bytes: BTreeMap<String, u32>,
}

#[derive(Debug, Clone)]
struct LocalBinding {
    ty: PrimaryType,
    mutable: bool,
    is_iso: bool,
    scope_depth: usize,
}

#[derive(Debug, Clone)]
struct LivePoolInfo {
    schema: String,
    brand: String,
    width: Option<LinkWidth>,
    mask: Option<u32>,
    is_sealed: bool,
    is_mutable: bool,
    scope_depth: usize,
}

#[derive(Debug, Clone)]
struct CheckedExpr {
    ty: PrimaryType,
    path: Option<AccessPath>,
    explicit_mode: Option<PassMode>,
}

/// Pre-codegen constitutional gate enforcing all 12 Freeze 0.2 / Dekker / Verid laws.
pub fn verify_primary_module(module: &PrimaryModule) -> Result<VerifiedModule, Vec<PrimaryDiag>> {
    let mut diags = Vec::new();

    // 1. Structural first-class storage escape checks (`E_SECOND_CLASS_ESCAPE`).
    for s in module.schemas.values() {
        for (fname, fty) in &s.fields {
            if fty.contains_second_class_escape() {
                diags.push(PrimaryDiag::new(
                    DiagCode::SecondClassEscape,
                    None,
                    1,
                    format!(
                        "second-class borrow or ScratchArena cannot be stored in schema field '{}.{}'",
                        s.name, fname
                    ),
                ));
            }
        }
    }
    for v in module.variants.values() {
        for (cname, payload) in &v.cases {
            if let Some(pty) = payload {
                if pty.contains_second_class_escape() {
                    diags.push(PrimaryDiag::new(
                        DiagCode::SecondClassEscape,
                        None,
                        1,
                        format!(
                            "second-class borrow or ScratchArena cannot be stored in variant '{}.{}'",
                            v.name, cname
                        ),
                    ));
                }
            }
        }
    }

    for f in module.functions.values() {
        if f.ret_ty.contains_second_class_escape() {
            diags.push(PrimaryDiag::new(
                DiagCode::SecondClassEscape,
                Some(&f.name),
                f.line,
                format!(
                    "function '{}' cannot return a second-class borrow or ScratchArena",
                    f.name
                ),
            ));
        }
        for p in &f.params {
            match &p.ty {
                PrimaryType::Option(inner)
                | PrimaryType::Slice(inner)
                | PrimaryType::Secret(inner)
                    if inner.contains_second_class_escape() =>
                {
                    diags.push(PrimaryDiag::new(
                        DiagCode::SecondClassEscape,
                        Some(&f.name),
                        f.line,
                        format!(
                            "parameter '{}' in '{}' nests a second-class borrow inside a container",
                            p.name, f.name
                        ),
                    ));
                }
                PrimaryType::Result { ok, err }
                    if ok.contains_second_class_escape() || err.contains_second_class_escape() =>
                {
                    diags.push(PrimaryDiag::new(
                        DiagCode::SecondClassEscape,
                        Some(&f.name),
                        f.line,
                        format!(
                            "parameter '{}' in '{}' nests a second-class borrow inside Result",
                            p.name, f.name
                        ),
                    ));
                }
                _ => {}
            }
        }
    }

    if !diags.is_empty() {
        return Err(diags);
    }

    // 2. Per-function intra-procedural verification + footprint & stack estimation.
    let mut direct_caps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut call_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut local_stack_bytes: BTreeMap<String, u32> = BTreeMap::new();
    let mut restrict_proofs: BTreeMap<String, RestrictProof> = BTreeMap::new();
    let mut has_unbounded_loop: BTreeSet<String> = BTreeSet::new();

    for f in module.functions.values() {
        let mut ctx = FnVerifier::new(module, f);
        ctx.check_stmts(&f.body);
        if !ctx.diags.is_empty() {
            diags.extend(ctx.diags);
        } else {
            if ctx.saw_unbounded_while {
                has_unbounded_loop.insert(f.name.clone());
            }
            direct_caps.insert(f.name.clone(), ctx.used_effects.clone());
            call_edges.insert(f.name.clone(), ctx.callees.clone());
            local_stack_bytes.insert(f.name.clone(), ctx.stack_bytes);
            restrict_proofs.insert(f.name.clone(), ctx.build_restrict_proof());
        }
    }

    if !diags.is_empty() {
        return Err(diags);
    }

    // 3. Transitive capability & stack frame fixed-point propagation.
    let mut inferred_caps = direct_caps;
    let mut estimated_stack_bytes = local_stack_bytes.clone();
    let fn_names: Vec<String> = module.functions.keys().cloned().collect();

    // Bounded fixed-point iteration (`<= |V|` steps prevents cycles from diverging).
    for _ in 0..=fn_names.len() {
        let mut changed = false;
        for name in &fn_names {
            let callees = call_edges.get(name).cloned().unwrap_or_default();
            let mut add_caps = BTreeSet::new();
            let mut max_callee_stack = 0u32;
            for c in &callees {
                if let Some(cf) = module.functions.get(c) {
                    if let Some(exp) = &cf.using_caps {
                        add_caps.extend(exp.iter().cloned());
                    }
                    if let Some(inf) = inferred_caps.get(c) {
                        add_caps.extend(inf.iter().cloned());
                    }
                }
                if let Some(&cs) = estimated_stack_bytes.get(c) {
                    if cs > max_callee_stack {
                        max_callee_stack = cs;
                    }
                }
            }
            let entry = inferred_caps.entry(name.clone()).or_default();
            let prev_len = entry.len();
            entry.extend(add_caps);
            if entry.len() > prev_len {
                changed = true;
            }

            let own = local_stack_bytes.get(name).copied().unwrap_or(0);
            let next_stack = own.saturating_add(max_callee_stack);
            let prev_stack = estimated_stack_bytes.get(name).copied().unwrap_or(0);
            if next_stack > prev_stack {
                estimated_stack_bytes.insert(name.clone(), next_stack);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // 4. OCap capability escalation (`E_CAP_ESCALATION`) & ISR budget/effect rules (`E_ISR_VIOLATION`).
    for f in module.functions.values() {
        let used = inferred_caps.get(&f.name).cloned().unwrap_or_default();

        if let (Some(fn_caps), Some(mod_ceiling)) = (&f.using_caps, &module.module_ceiling_caps) {
            if let Some(excess) = fn_caps.difference(mod_ceiling).next() {
                diags.push(PrimaryDiag::new(
                    DiagCode::CapEscalation,
                    Some(&f.name),
                    f.line,
                    format!(
                        "function '{}' declares capability '{}' outside module ceiling",
                        f.name, excess
                    ),
                ));
            }
        }

        let allowed = f
            .using_caps
            .clone()
            .or_else(|| module.module_ceiling_caps.clone())
            .unwrap_or_default();
        if let Some(ungranted) = used.difference(&allowed).next() {
            diags.push(PrimaryDiag::new(
                DiagCode::CapEscalation,
                Some(&f.name),
                f.line,
                format!(
                    "function '{}' invokes ungranted capability '{}'",
                    f.name, ungranted
                ),
            ));
        }

        if let Some(max_isr_bytes) = f.isr_max_stack_bytes {
            let total_stack = estimated_stack_bytes.get(&f.name).copied().unwrap_or(0);
            if total_stack > max_isr_bytes {
                diags.push(PrimaryDiag::new(
                    DiagCode::IsrViolation,
                    Some(&f.name),
                    f.line,
                    format!(
                        "@isr function '{}' estimated stack {}B exceeds max_stack_bytes {}B",
                        f.name, total_stack, max_isr_bytes
                    ),
                ));
            }
            if has_unbounded_loop.contains(&f.name) {
                diags.push(PrimaryDiag::new(
                    DiagCode::IsrViolation,
                    Some(&f.name),
                    f.line,
                    format!(
                        "@isr function '{}' contains an unbounded while loop (max_iters == 0)",
                        f.name
                    ),
                ));
            }
            for cap in &used {
                let is_safe = module
                    .effects
                    .get(cap)
                    .map(|e| e.is_isr_safe && e.is_tail_resumptive)
                    .unwrap_or(false);
                if !is_safe {
                    diags.push(PrimaryDiag::new(
                        DiagCode::IsrViolation,
                        Some(&f.name),
                        f.line,
                        format!(
                            "@isr function '{}' invokes non-ISR-safe capability '{}'",
                            f.name, cap
                        ),
                    ));
                }
            }
        }
    }

    if !diags.is_empty() {
        return Err(diags);
    }

    Ok(VerifiedModule {
        module: module.clone(),
        inferred_caps,
        restrict_proofs,
        estimated_stack_bytes,
    })
}

struct FnVerifier<'a> {
    module: &'a PrimaryModule,
    func: &'a FnDecl,
    scope_depth: usize,
    locals: BTreeMap<String, LocalBinding>,
    consumed_iso: BTreeSet<String>,
    loop_iso_floor: Option<usize>,
    live_pools: BTreeMap<String, LivePoolInfo>,
    live_brands: BTreeMap<String, String>,
    existential_brands: BTreeMap<String, usize>,
    observed_col_reads: BTreeSet<(String, String)>,
    observed_col_writes: BTreeSet<(String, String)>,
    used_effects: BTreeSet<String>,
    callees: BTreeSet<String>,
    stack_bytes: u32,
    saw_unbounded_while: bool,
    diags: Vec<PrimaryDiag>,
}

impl<'a> FnVerifier<'a> {
    fn new(module: &'a PrimaryModule, func: &'a FnDecl) -> Self {
        let mut locals = BTreeMap::new();
        let mut live_pools = BTreeMap::new();
        let mut live_brands = BTreeMap::new();
        let mut stack_bytes = 16u32; // base frame prologue

        for p in &func.params {
            let is_mut = p.mode.is_mutable_binding();
            let is_iso = p.mode == PassMode::Iso;
            let effective_ty = if p.mode == PassMode::Secret && !p.ty.is_secret() {
                PrimaryType::Secret(Box::new(p.ty.clone()))
            } else {
                p.ty.clone()
            };

            // Parameters passed by pointer (`ColumnarSlab`, `GenPool`, `SealedPool`, `In`, `InOut`) take 8B on stack.
            let param_frame_bytes = match &effective_ty {
                PrimaryType::ColumnarSlab { .. }
                | PrimaryType::GenPool { .. }
                | PrimaryType::SealedPool { .. } => 8,
                _ if p.mode.is_second_class_borrow() => 8,
                _ => effective_ty.approx_stack_bytes(),
            };
            stack_bytes = stack_bytes.saturating_add(param_frame_bytes);

            match &effective_ty {
                PrimaryType::GenPool {
                    schema,
                    brand,
                    width,
                    ..
                } => {
                    live_pools.insert(
                        p.name.clone(),
                        LivePoolInfo {
                            schema: schema.clone(),
                            brand: brand.clone(),
                            width: Some(*width),
                            mask: None,
                            is_sealed: false,
                            is_mutable: is_mut,
                            scope_depth: 1,
                        },
                    );
                    live_brands.insert(brand.clone(), p.name.clone());
                }
                PrimaryType::SealedPool {
                    schema,
                    brand,
                    pow2_capacity,
                } => {
                    live_pools.insert(
                        p.name.clone(),
                        LivePoolInfo {
                            schema: schema.clone(),
                            brand: brand.clone(),
                            width: None,
                            mask: Some(pow2_capacity.saturating_sub(1)),
                            is_sealed: true,
                            is_mutable: is_mut,
                            scope_depth: 1,
                        },
                    );
                    live_brands.insert(brand.clone(), p.name.clone());
                }
                _ => {}
            }

            locals.insert(
                p.name.clone(),
                LocalBinding {
                    ty: effective_ty,
                    mutable: is_mut,
                    is_iso,
                    scope_depth: 1,
                },
            );
        }

        Self {
            module,
            func,
            scope_depth: 1,
            locals,
            consumed_iso: BTreeSet::new(),
            loop_iso_floor: None,
            live_pools,
            live_brands,
            existential_brands: BTreeMap::new(),
            observed_col_reads: BTreeSet::new(),
            observed_col_writes: BTreeSet::new(),
            used_effects: BTreeSet::new(),
            callees: BTreeSet::new(),
            stack_bytes,
            saw_unbounded_while: false,
            diags: Vec::new(),
        }
    }

    fn err(&mut self, code: DiagCode, line: u32, msg: impl Into<String>) {
        self.diags
            .push(PrimaryDiag::new(code, Some(&self.func.name), line, msg));
    }

    fn build_restrict_proof(&self) -> RestrictProof {
        let mut params = BTreeMap::new();
        let mut column_certs = BTreeMap::new();

        for p in &self.func.params {
            let is_ptr_like = matches!(
                p.ty,
                PrimaryType::ColumnarSlab { .. }
                    | PrimaryType::GenPool { .. }
                    | PrimaryType::SealedPool { .. }
                    | PrimaryType::Slice(_)
            ) || p.mode.is_second_class_borrow()
                || p.mode == PassMode::Iso;
            params.insert(
                p.name.clone(),
                ParamRestrictCert {
                    param_name: p.name.clone(),
                    is_restrict_ptr: is_ptr_like,
                    is_const_target: matches!(p.mode, PassMode::Val | PassMode::In | PassMode::Secret),
                },
            );

            if let PrimaryType::ColumnarSlab { schema, .. } = &p.ty {
                if let Some(sdecl) = self.module.schemas.get(schema) {
                    let fp = self.func.column_footprints.get(&p.name);
                    for col in sdecl.fields.keys() {
                        let written = if let Some(footprint) = fp {
                            footprint.writes.contains(col)
                        } else {
                            self.observed_col_writes
                                .contains(&(p.name.clone(), col.clone()))
                        };
                        let read = if let Some(footprint) = fp {
                            footprint.reads.contains(col)
                        } else {
                            self.observed_col_reads
                                .contains(&(p.name.clone(), col.clone()))
                        };
                        if written {
                            column_certs.insert(
                                (p.name.clone(), col.clone()),
                                ColumnAccessKind::ReadWriteRestrict,
                            );
                        } else if read || matches!(p.mode, PassMode::In | PassMode::Val) {
                            column_certs.insert(
                                (p.name.clone(), col.clone()),
                                ColumnAccessKind::ReadOnlyConstRestrict,
                            );
                        }
                    }
                }
            }
        }

        RestrictProof {
            fn_name: self.func.name.clone(),
            params,
            column_certs,
        }
    }

    fn check_no_brand_escape(&mut self, ty: &PrimaryType, target_depth: usize, line: u32, ctx: &str) {
        let mut brands = BTreeSet::new();
        ty.collect_brands(&mut brands);
        for b in brands {
            if let Some(&minted_depth) = self.existential_brands.get(b) {
                if target_depth < minted_depth {
                    self.err(
                        DiagCode::BrandEscape,
                        line,
                        format!(
                            "existential pool brand '{}' cannot escape scope via {}",
                            b, ctx
                        ),
                    );
                }
            }
        }
    }

    fn verify_assignable(
        &mut self,
        target: &PrimaryType,
        actual: &PrimaryType,
        line: u32,
        ctx: &str,
    ) {
        if actual.is_secret() && !target.is_secret() {
            self.err(
                DiagCode::SecretBranch,
                line,
                format!(
                    "Secret<T> value cannot flow into public type without DeclassifySecret in {}",
                    ctx
                ),
            );
            return;
        }
        if let (PrimaryType::Secret(t_in), PrimaryType::Secret(a_in)) = (target, actual) {
            self.verify_assignable(t_in, a_in, line, ctx);
            return;
        }

        if target.is_handle_or_opt_handle() {
            if actual.is_numeric_scalar() || !actual.is_handle_or_opt_handle() {
                self.err(
                    DiagCode::LinkForgery,
                    line,
                    format!("cannot forge handle from non-handle expression in {}", ctx),
                );
                return;
            }
            if let (Some((ts, tb)), Some((as_, ab))) =
                (target.handle_brand(), actual.handle_brand())
            {
                if (!tb.is_empty() && !ab.is_empty() && tb != ab) || (!ts.is_empty() && !as_.is_empty() && ts != as_) {
                    self.err(
                        DiagCode::BrandMismatch,
                        line,
                        format!(
                            "handle brand/schema mismatch in {}: expected '{}@{}', got '{}@{}'",
                            ctx, ts, tb, as_, ab
                        ),
                    );
                }
            }
            return;
        }

        match (target, actual) {
            (
                PrimaryType::Scalar {
                    scalar: s1,
                    units: u1,
                },
                PrimaryType::Scalar {
                    scalar: s2,
                    units: u2,
                },
            ) => {
                if u1 != u2 {
                    self.err(
                        DiagCode::UnitMismatch,
                        line,
                        format!("physical unit mismatch in {}: {} vs {}", ctx, u1, u2),
                    );
                } else if s1 != s2 {
                    self.err(
                        DiagCode::ImmutMutation,
                        line,
                        format!(
                            "scalar type mismatch in {}: {} vs {}",
                            ctx,
                            s1.as_str(),
                            s2.as_str()
                        ),
                    );
                }
            }
            (PrimaryType::Option(t_in), PrimaryType::Option(a_in)) => {
                self.verify_assignable(t_in, a_in, line, ctx);
            }
            (
                PrimaryType::Result { ok: o1, err: e1 },
                PrimaryType::Result { ok: o2, err: e2 },
            ) => {
                self.verify_assignable(o1, o2, line, ctx);
                self.verify_assignable(e1, e2, line, ctx);
            }
            (
                PrimaryType::Schema {
                    name: n1,
                    brand: b1,
                    state: st1,
                },
                PrimaryType::Schema {
                    name: n2,
                    brand: b2,
                    state: st2,
                },
            ) => {
                if n1 != n2 || (st1.is_some() && st2.is_some() && st1 != st2) {
                    self.err(
                        DiagCode::ImmutMutation,
                        line,
                        format!("schema/typestate mismatch in {}: {:?} vs {:?}", ctx, target, actual),
                    );
                }
                if let (Some(tb), Some(ab)) = (b1, b2) {
                    if !tb.is_empty() && !ab.is_empty() && tb != ab {
                        self.err(
                            DiagCode::BrandMismatch,
                            line,
                            format!("schema brand mismatch in {}: '{}' vs '{}'", ctx, tb, ab),
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn consume_iso(&mut self, name: &str, line: u32) {
        if let Some(lb) = self.locals.get(name) {
            if !lb.is_iso {
                return;
            }
            let lb_depth = lb.scope_depth;
            if self.consumed_iso.contains(name) {
                self.err(
                    DiagCode::UseAfterMove,
                    line,
                    format!("affine 'iso' binding '{}' used after move", name),
                );
                return;
            }
            if let Some(floor) = self.loop_iso_floor {
                if lb_depth <= floor {
                    self.err(
                        DiagCode::UseAfterMove,
                        line,
                        format!(
                            "outer affine 'iso' binding '{}' cannot be consumed inside a loop",
                            name
                        ),
                    );
                    return;
                }
            }
            self.consumed_iso.insert(name.to_owned());
        }
    }

    fn lookup_live_local(&mut self, name: &str, line: u32) -> Option<LocalBinding> {
        if self.consumed_iso.contains(name) {
            self.err(
                DiagCode::UseAfterMove,
                line,
                format!("affine 'iso' binding '{}' accessed after consumption", name),
            );
            return None;
        }
        if let Some(lb) = self.locals.get(name) {
            Some(lb.clone())
        } else {
            self.err(
                DiagCode::ImmutMutation,
                line,
                format!("undeclared variable '{}'", name),
            );
            None
        }
    }

    fn resolve_schema_field_ty(
        &self,
        schema_name: &str,
        field: &str,
        brand_sub: Option<&str>,
    ) -> Option<PrimaryType> {
        let sdecl = self.module.schemas.get(schema_name)?;
        let fty = sdecl.fields.get(field)?.clone();
        if let (Some(bparam), Some(actual_b)) = (&sdecl.brand_param, brand_sub) {
            Some(substitute_brand(&fty, bparam, actual_b))
        } else {
            Some(fty)
        }
    }

    fn resolve_path_ty(&self, base_ty: &PrimaryType, steps: &[PathStep]) -> PrimaryType {
        let mut cur = base_ty.clone();
        for step in steps {
            match (step, &cur) {
                (
                    PathStep::Field(f),
                    PrimaryType::Schema {
                        name, brand, ..
                    },
                ) => {
                    if let Some(fty) =
                        self.resolve_schema_field_ty(name, f, brand.as_deref())
                    {
                        cur = fty;
                    }
                }
                (
                    PathStep::Column(c),
                    PrimaryType::ColumnarSlab { schema, .. },
                ) => {
                    if let Some(fty) = self.resolve_schema_field_ty(schema, c, None) {
                        cur = fty;
                    }
                }
                _ => {}
            }
        }
        cur
    }

    fn resolve_slab_schema(&mut self, slab: &str, need_write: bool, column: &str, line: u32) -> Option<String> {
        if let Some(lb) = self.locals.get(slab).cloned() {
            if need_write && !lb.mutable {
                self.err(
                    DiagCode::ImmutMutation,
                    line,
                    format!("cannot mutate column '{}.{}' through read-only binding", slab, column),
                );
            }
            if let Some(fp) = self.func.column_footprints.get(slab) {
                if need_write && !fp.writes.contains(column) {
                    self.err(
                        DiagCode::ImmutMutation,
                        line,
                        format!(
                            "column '{}.{}' is not declared in function's write footprint",
                            slab, column
                        ),
                    );
                } else if !need_write && !fp.reads.contains(column) && !fp.writes.contains(column) {
                    self.err(
                        DiagCode::ImmutMutation,
                        line,
                        format!(
                            "column '{}.{}' is not declared in function's read/write footprint",
                            slab, column
                        ),
                    );
                }
            }
            if let PrimaryType::ColumnarSlab { schema, .. } = lb.ty {
                return Some(schema);
            }
        } else if let Some(sdecl) = self.module.slabs.get(slab) {
            return Some(sdecl.schema.clone());
        }
        self.err(
            DiagCode::ImmutMutation,
            line,
            format!("unknown ColumnarSlab '{}'", slab),
        );
        None
    }

    fn check_stmts(&mut self, stmts: &[PrimaryStmt]) {
        for s in stmts {
            self.check_stmt(s);
        }
    }

    fn check_stmt(&mut self, stmt: &PrimaryStmt) {
        match stmt {
            PrimaryStmt::Let {
                name,
                mutable,
                ty,
                init,
                line,
            } => {
                if let Some(ann) = ty {
                    if ann.contains_second_class_escape() {
                        self.err(
                            DiagCode::SecondClassEscape,
                            *line,
                            format!(
                                "local '{}' cannot store second-class borrow or ScratchArena",
                                name
                            ),
                        );
                    }
                }
                let rhs = self.check_expr(init);
                if rhs.ty.contains_second_class_escape() {
                    self.err(
                        DiagCode::SecondClassEscape,
                        *line,
                        format!(
                            "local '{}' cannot bind escaping second-class borrow or ScratchArena",
                            name
                        ),
                    );
                }
                if let Some(ann) = ty {
                    self.verify_assignable(ann, &rhs.ty, *line, &format!("let '{}'", name));
                }
                if rhs.explicit_mode == Some(PassMode::Iso) {
                    if let Some(p) = &rhs.path {
                        if p.steps.is_empty() {
                            self.consume_iso(&p.root, *line);
                        }
                    }
                }
                let final_ty = ty.clone().unwrap_or(rhs.ty);
                self.stack_bytes = self
                    .stack_bytes
                    .saturating_add(final_ty.approx_stack_bytes());
                let is_iso = rhs.explicit_mode == Some(PassMode::Iso);
                self.locals.insert(
                    name.clone(),
                    LocalBinding {
                        ty: final_ty,
                        mutable: *mutable,
                        is_iso,
                        scope_depth: self.scope_depth,
                    },
                );
            }
            PrimaryStmt::Assign { target, rhs, line } => {
                if let Some(lb) = self.lookup_live_local(&target.root, *line) {
                    if !lb.mutable {
                        self.err(
                            DiagCode::ImmutMutation,
                            *line,
                            format!("cannot mutate immutable binding '{}'", target.root),
                        );
                    }
                    let target_ty = self.resolve_path_ty(&lb.ty, &target.steps);
                    let r = self.check_expr(rhs);
                    self.verify_assignable(&target_ty, &r.ty, *line, "assignment");
                    self.check_no_brand_escape(
                        &r.ty,
                        lb.scope_depth,
                        *line,
                        "outer variable assignment",
                    );
                }
            }
            PrimaryStmt::ColumnWrite {
                slab,
                column,
                index,
                rhs,
                line,
            } => {
                let idx_checked = self.check_expr(index);
                if idx_checked.ty.is_secret() {
                    self.err(
                        DiagCode::SecretBranch,
                        *line,
                        "ColumnWrite index cannot depend on Secret<T>",
                    );
                }
                let rhs_checked = self.check_expr(rhs);
                self.observed_col_writes
                    .insert((slab.clone(), column.clone()));
                if let Some(schema) = self.resolve_slab_schema(slab, true, column, *line) {
                    if let Some(col_ty) = self.resolve_schema_field_ty(&schema, column, None) {
                        self.verify_assignable(&col_ty, &rhs_checked.ty, *line, "ColumnWrite");
                    } else {
                        self.err(
                            DiagCode::ImmutMutation,
                            *line,
                            format!("unknown column '{}' on schema '{}'", column, schema),
                        );
                    }
                }
            }
            PrimaryStmt::PoolDestroy { pool, link, line } => {
                let h = self.check_expr(link);
                if !h.ty.is_handle_or_opt_handle() {
                    self.err(
                        DiagCode::LinkForgery,
                        *line,
                        "PoolDestroy requires a branded GenLink handle",
                    );
                    return;
                }
                let Some(pinfo) = self.live_pools.get(pool).cloned() else {
                    self.err(
                        DiagCode::DeadPoolDeref,
                        *line,
                        format!("pool '{}' is not live in scope", pool),
                    );
                    return;
                };
                if pinfo.is_sealed {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("SealedPool '{}' does not permit destroy", pool),
                    );
                }
                if !pinfo.is_mutable {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("cannot destroy slot in read-only pool '{}'", pool),
                    );
                }
                if let Some((_, hb)) = h.ty.handle_brand() {
                    if hb != pinfo.brand {
                        self.err(
                            DiagCode::BrandMismatch,
                            *line,
                            format!(
                                "PoolDestroy brand mismatch: pool '{}' has '{}', link has '{}'",
                                pool, pinfo.brand, hb
                            ),
                        );
                    }
                }
            }
            PrimaryStmt::LinkStore {
                pool,
                link,
                field,
                rhs,
                line,
            } => {
                let h = self.check_expr(link);
                let r = self.check_expr(rhs);
                let Some((h_schema, h_brand)) = h
                    .ty
                    .handle_brand()
                    .map(|(s, b)| (s.to_owned(), b.to_owned()))
                else {
                    self.err(
                        DiagCode::LinkForgery,
                        *line,
                        "LinkStore ('~>') requires a branded GenLink handle",
                    );
                    return;
                };
                let Some(pinfo) = self.live_pools.get(pool).cloned() else {
                    self.err(
                        DiagCode::DeadPoolDeref,
                        *line,
                        format!("pool '{}' for brand '{}' is not live", pool, h_brand),
                    );
                    return;
                };
                if pinfo.brand != h_brand {
                    self.err(
                        DiagCode::BrandMismatch,
                        *line,
                        format!(
                            "LinkStore brand mismatch: pool '{}' expects '{}', got '{}'",
                            pool, pinfo.brand, h_brand
                        ),
                    );
                }
                if !pinfo.is_mutable {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("cannot mutate through Link when pool '{}' is read-only", pool),
                    );
                }
                if let Some(fty) = self.resolve_schema_field_ty(&h_schema, field, Some(&h_brand)) {
                    self.verify_assignable(&fty, &r.ty, *line, "LinkStore");
                    self.check_no_brand_escape(&r.ty, pinfo.scope_depth, *line, "LinkStore");
                }
            }
            PrimaryStmt::GenPoolScope {
                pool_name,
                schema,
                brand,
                width,
                capacity,
                body,
                line: _,
            } => {
                let saved_locals = self.locals.clone();
                self.scope_depth += 1;
                let depth = self.scope_depth;
                let pool_ty = PrimaryType::GenPool {
                    schema: schema.clone(),
                    brand: brand.clone(),
                    width: *width,
                    capacity: *capacity,
                };
                self.stack_bytes = self
                    .stack_bytes
                    .saturating_add(pool_ty.approx_stack_bytes());
                self.existential_brands.insert(brand.clone(), depth);
                self.live_pools.insert(
                    pool_name.clone(),
                    LivePoolInfo {
                        schema: schema.clone(),
                        brand: brand.clone(),
                        width: Some(*width),
                        mask: None,
                        is_sealed: false,
                        is_mutable: true,
                        scope_depth: depth,
                    },
                );
                self.live_brands.insert(brand.clone(), pool_name.clone());
                self.locals.insert(
                    pool_name.clone(),
                    LocalBinding {
                        ty: pool_ty,
                        mutable: true,
                        is_iso: false,
                        scope_depth: depth,
                    },
                );

                self.check_stmts(body);

                self.live_pools.remove(pool_name);
                self.live_brands.remove(brand);
                self.existential_brands.remove(brand);
                self.locals = saved_locals;
                self.scope_depth -= 1;
            }
            PrimaryStmt::SealedPoolScope {
                pool_name,
                schema,
                brand,
                pow2_capacity,
                body,
                line,
            } => {
                if !pow2_capacity.is_power_of_two() {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!(
                            "SealedPool '{}' capacity {} must be a power of two",
                            pool_name, pow2_capacity
                        ),
                    );
                }
                let saved_locals = self.locals.clone();
                self.scope_depth += 1;
                let depth = self.scope_depth;
                let pool_ty = PrimaryType::SealedPool {
                    schema: schema.clone(),
                    brand: brand.clone(),
                    pow2_capacity: *pow2_capacity,
                };
                self.stack_bytes = self
                    .stack_bytes
                    .saturating_add(pool_ty.approx_stack_bytes());
                self.existential_brands.insert(brand.clone(), depth);
                self.live_pools.insert(
                    pool_name.clone(),
                    LivePoolInfo {
                        schema: schema.clone(),
                        brand: brand.clone(),
                        width: None,
                        mask: Some(pow2_capacity.saturating_sub(1)),
                        is_sealed: true,
                        is_mutable: true,
                        scope_depth: depth,
                    },
                );
                self.live_brands.insert(brand.clone(), pool_name.clone());
                self.locals.insert(
                    pool_name.clone(),
                    LocalBinding {
                        ty: pool_ty,
                        mutable: true,
                        is_iso: false,
                        scope_depth: depth,
                    },
                );

                self.check_stmts(body);

                self.live_pools.remove(pool_name);
                self.live_brands.remove(brand);
                self.existential_brands.remove(brand);
                self.locals = saved_locals;
                self.scope_depth -= 1;
            }
            PrimaryStmt::ScratchScope {
                arena_name: _,
                max_bytes,
                body,
                line: _,
            } => {
                let saved_locals = self.locals.clone();
                self.scope_depth += 1;
                self.stack_bytes = self.stack_bytes.saturating_add(*max_bytes);
                self.check_stmts(body);
                self.locals = saved_locals;
                self.scope_depth -= 1;
            }
            PrimaryStmt::Must(MustGuard {
                lhs,
                cmp: _,
                rhs,
                line,
            }) => {
                let l = self.check_expr(lhs);
                let r = self.check_expr(rhs);
                if l.ty.is_secret() || r.ty.is_secret() {
                    self.err(
                        DiagCode::SecretBranch,
                        *line,
                        "MustGuard predicate cannot inspect Secret<T> values",
                    );
                }
                self.verify_assignable(&l.ty, &r.ty, *line, "must guard");
            }
            PrimaryStmt::If {
                cond,
                then_body,
                else_body,
                line,
            } => {
                let c = self.check_expr(cond);
                if c.ty.is_secret() {
                    self.err(
                        DiagCode::SecretBranch,
                        *line,
                        "branch condition cannot depend on Secret<T>; use CtSelect",
                    );
                }
                let saved_locals = self.locals.clone();
                let pre_iso = self.consumed_iso.clone();
                self.scope_depth += 1;
                self.check_stmts(then_body);
                let then_iso = self.consumed_iso.clone();

                self.locals = saved_locals.clone();
                self.consumed_iso = pre_iso;
                self.check_stmts(else_body);
                let else_iso = self.consumed_iso.clone();

                self.locals = saved_locals;
                self.consumed_iso = then_iso.union(&else_iso).cloned().collect();
                self.scope_depth -= 1;
            }
            PrimaryStmt::ForRange {
                var,
                start,
                end,
                is_columnar_simd: _,
                body,
                line,
            } => {
                let s = self.check_expr(start);
                let e = self.check_expr(end);
                if s.ty.is_secret() || e.ty.is_secret() {
                    self.err(
                        DiagCode::SecretBranch,
                        *line,
                        "loop bounds cannot depend on Secret<T>",
                    );
                }
                let saved_locals = self.locals.clone();
                let prev_floor = self.loop_iso_floor;
                self.loop_iso_floor = Some(self.scope_depth);
                self.scope_depth += 1;
                self.stack_bytes = self.stack_bytes.saturating_add(8);
                self.locals.insert(
                    var.clone(),
                    LocalBinding {
                        ty: s.ty,
                        mutable: false,
                        is_iso: false,
                        scope_depth: self.scope_depth,
                    },
                );
                self.check_stmts(body);
                self.scope_depth -= 1;
                self.loop_iso_floor = prev_floor;
                self.locals = saved_locals;
            }
            PrimaryStmt::While {
                cond,
                max_iters,
                body,
                line,
            } => {
                if *max_iters == 0 {
                    self.saw_unbounded_while = true;
                }
                let c = self.check_expr(cond);
                if c.ty.is_secret() {
                    self.err(
                        DiagCode::SecretBranch,
                        *line,
                        "while condition cannot depend on Secret<T>",
                    );
                }
                let saved_locals = self.locals.clone();
                let prev_floor = self.loop_iso_floor;
                self.loop_iso_floor = Some(self.scope_depth);
                self.scope_depth += 1;
                self.check_stmts(body);
                self.scope_depth -= 1;
                self.loop_iso_floor = prev_floor;
                self.locals = saved_locals;
            }
            PrimaryStmt::Zeroize { var, line } => {
                if let Some(lb) = self.lookup_live_local(var, *line) {
                    if !lb.mutable && !lb.ty.is_secret() {
                        self.err(
                            DiagCode::ImmutMutation,
                            *line,
                            format!("Zeroize requires mutable or Secret<T> binding '{}'", var),
                        );
                    }
                }
            }
            PrimaryStmt::ExprStmt(e) => {
                let _ = self.check_expr(e);
            }
            PrimaryStmt::Return { value, line } => {
                if let Some(v) = value {
                    let c = self.check_expr(v);
                    self.verify_assignable(&self.func.ret_ty.clone(), &c.ty, *line, "return");
                    self.check_no_brand_escape(&c.ty, 0, *line, "return");
                } else if self.func.ret_ty != PrimaryType::Unit {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("function '{}' must return a value", self.func.name),
                    );
                }
            }
        }
    }

    fn check_expr(&mut self, expr: &PrimaryExpr) -> CheckedExpr {
        match expr {
            PrimaryExpr::BoolLit { .. } => CheckedExpr {
                ty: PrimaryType::bool_ty(),
                path: None,
                explicit_mode: None,
            },
            PrimaryExpr::IntLit {
                scalar, units, ..
            } => CheckedExpr {
                ty: PrimaryType::Scalar {
                    scalar: *scalar,
                    units: units.clone(),
                },
                path: None,
                explicit_mode: None,
            },
            PrimaryExpr::FloatLit {
                scalar, units, ..
            } => CheckedExpr {
                ty: PrimaryType::Scalar {
                    scalar: *scalar,
                    units: units.clone(),
                },
                path: None,
                explicit_mode: None,
            },
            PrimaryExpr::Var {
                path,
                pass_mode,
                line,
            } => {
                if let Some(lb) = self.lookup_live_local(&path.root, *line) {
                    if *pass_mode == Some(PassMode::InOut) && !lb.mutable {
                        self.err(
                            DiagCode::ImmutMutation,
                            *line,
                            format!("cannot take 'inout' borrow of immutable '{}'", path.root),
                        );
                    }
                    let ty = self.resolve_path_ty(&lb.ty, &path.steps);
                    CheckedExpr {
                        ty,
                        path: Some(path.clone()),
                        explicit_mode: *pass_mode,
                    }
                } else {
                    CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    }
                }
            }
            PrimaryExpr::RawLinkForge {
                target_ty, line, ..
            } => {
                self.err(
                    DiagCode::LinkForgery,
                    *line,
                    "raw integer-to-handle forgery is forbidden",
                );
                CheckedExpr {
                    ty: target_ty.clone(),
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::Binary {
                op,
                mode,
                lhs,
                rhs,
                line,
            } => {
                let l = self.check_expr(lhs);
                let r = self.check_expr(rhs);
                let either_secret = l.ty.is_secret() || r.ty.is_secret();
                if either_secret {
                    if *op == BinOp::Div {
                        self.err(
                            DiagCode::SecretBranch,
                            *line,
                            "hardware division on Secret<T> violates constant-time execution",
                        );
                    }
                    if op.is_comparison() {
                        self.err(
                            DiagCode::SecretBranch,
                            *line,
                            "relational comparison on Secret<T> violates constant-time execution; use CtEq",
                        );
                    }
                    if *mode == ArithMode::CheckedTrap {
                        self.err(
                            DiagCode::SecretBranch,
                            *line,
                            "CheckedTrap arithmetic on Secret<T> leaks overflow via trap; use Wrapping",
                        );
                    }
                }

                let l_inner = l.ty.unwrap_secret().unwrap_or(&l.ty);
                let r_inner = r.ty.unwrap_secret().unwrap_or(&r.ty);
                let res_inner = match (l_inner, r_inner) {
                    (
                        PrimaryType::Scalar {
                            scalar: s1,
                            units: u1,
                        },
                        PrimaryType::Scalar {
                            scalar: s2,
                            units: u2,
                        },
                    ) => {
                        if s1 != s2 {
                            self.err(
                                DiagCode::ImmutMutation,
                                *line,
                                format!("binary operand scalar mismatch: {} vs {}", s1.as_str(), s2.as_str()),
                            );
                        }
                        if op.is_comparison() {
                            if u1 != u2 {
                                self.err(
                                    DiagCode::UnitMismatch,
                                    *line,
                                    format!("comparison unit mismatch: {} vs {}", u1, u2),
                                );
                            }
                            PrimaryType::bool_ty()
                        } else if *op == BinOp::Mul {
                            PrimaryType::Scalar {
                                scalar: *s1,
                                units: u1.combine(u2, 1),
                            }
                        } else if *op == BinOp::Div {
                            PrimaryType::Scalar {
                                scalar: *s1,
                                units: u1.combine(u2, -1),
                            }
                        } else {
                            if u1 != u2 {
                                self.err(
                                    DiagCode::UnitMismatch,
                                    *line,
                                    format!("additive/bitwise unit mismatch: {} vs {}", u1, u2),
                                );
                            }
                            PrimaryType::Scalar {
                                scalar: *s1,
                                units: u1.clone(),
                            }
                        }
                    }
                    _ => l_inner.clone(),
                };

                let final_ty = if either_secret {
                    PrimaryType::Secret(Box::new(res_inner))
                } else {
                    res_inner
                };
                CheckedExpr {
                    ty: final_ty,
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::Fma { a, b, c, line } => {
                let ca = self.check_expr(a);
                let cb = self.check_expr(b);
                let cc = self.check_expr(c);
                if let (
                    PrimaryType::Scalar {
                        scalar: sa,
                        units: ua,
                    },
                    PrimaryType::Scalar {
                        scalar: sb,
                        units: ub,
                    },
                    PrimaryType::Scalar {
                        scalar: sc,
                        units: uc,
                    },
                ) = (&ca.ty, &cb.ty, &cc.ty)
                {
                    let prod_u = ua.combine(ub, 1);
                    if &prod_u != uc || sa != sb || sb != sc {
                        self.err(
                            DiagCode::UnitMismatch,
                            *line,
                            format!("FMA unit/type mismatch: ({} * {}) vs {}", ua, ub, uc),
                        );
                    }
                }
                CheckedExpr {
                    ty: cc.ty,
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::CtEq { lhs, rhs, line } => {
                let l = self.check_expr(lhs);
                let r = self.check_expr(rhs);
                let li = l.ty.unwrap_secret().unwrap_or(&l.ty).clone();
                let ri = r.ty.unwrap_secret().unwrap_or(&r.ty).clone();
                self.verify_assignable(&li, &ri, *line, "CtEq");
                CheckedExpr {
                    ty: PrimaryType::Secret(Box::new(PrimaryType::bool_ty())),
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::CtSelect {
                cond_secret,
                if_true,
                if_false,
                line,
            } => {
                let _c = self.check_expr(cond_secret);
                let t = self.check_expr(if_true);
                let f = self.check_expr(if_false);
                let ti = t.ty.unwrap_secret().unwrap_or(&t.ty).clone();
                let fi = f.ty.unwrap_secret().unwrap_or(&f.ty).clone();
                self.verify_assignable(&ti, &fi, *line, "CtSelect");
                let out_ty = PrimaryType::Secret(Box::new(ti));
                CheckedExpr {
                    ty: out_ty,
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::WrapSecret { inner, .. } => {
                let c = self.check_expr(inner);
                let ty = if c.ty.is_secret() {
                    c.ty
                } else {
                    PrimaryType::Secret(Box::new(c.ty))
                };
                CheckedExpr {
                    ty,
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::DeclassifySecret { inner, .. } => {
                let c = self.check_expr(inner);
                let ty = c.ty.unwrap_secret().cloned().unwrap_or(c.ty);
                CheckedExpr {
                    ty,
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::Some { inner, .. } => {
                let c = self.check_expr(inner);
                CheckedExpr {
                    ty: PrimaryType::Option(Box::new(c.ty)),
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::NoneLit { inner_ty, .. } => CheckedExpr {
                ty: PrimaryType::Option(Box::new(inner_ty.clone())),
                path: None,
                explicit_mode: None,
            },
            PrimaryExpr::IsSome { expr, .. } => {
                let _ = self.check_expr(expr);
                CheckedExpr {
                    ty: PrimaryType::bool_ty(),
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::UnwrapOr {
                opt,
                fallback,
                line,
            } => {
                let o = self.check_expr(opt);
                let fb = self.check_expr(fallback);
                if let PrimaryType::Option(inner) = o.ty {
                    self.verify_assignable(&inner, &fb.ty, *line, "UnwrapOr");
                    CheckedExpr {
                        ty: *inner,
                        path: None,
                        explicit_mode: None,
                    }
                } else {
                    CheckedExpr {
                        ty: fb.ty,
                        path: None,
                        explicit_mode: None,
                    }
                }
            }
            PrimaryExpr::OkVal { val, err_ty, .. } => {
                let v = self.check_expr(val);
                CheckedExpr {
                    ty: PrimaryType::Result {
                        ok: Box::new(v.ty),
                        err: Box::new(err_ty.clone()),
                    },
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::ErrVal { err, ok_ty, .. } => {
                let e = self.check_expr(err);
                CheckedExpr {
                    ty: PrimaryType::Result {
                        ok: Box::new(ok_ty.clone()),
                        err: Box::new(e.ty),
                    },
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::TryPropagate { res, line } => {
                let r = self.check_expr(res);
                if let PrimaryType::Result { ok, err } = r.ty {
                    if let PrimaryType::Result {
                        ok: _,
                        err: fn_err,
                    } = &self.func.ret_ty.clone()
                    {
                        self.verify_assignable(fn_err, &err, *line, "'?' error propagation");
                        self.check_no_brand_escape(&err, 0, *line, "'?' error propagation");
                    } else {
                        self.err(
                            DiagCode::ImmutMutation,
                            *line,
                            "'?' operator requires enclosing function to return Result<T, E>",
                        );
                    }
                    CheckedExpr {
                        ty: *ok,
                        path: None,
                        explicit_mode: None,
                    }
                } else {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        "'?' operator requires Result<T, E> operand",
                    );
                    CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    }
                }
            }
            PrimaryExpr::SchemaInit {
                schema,
                brand,
                state,
                fields,
                line,
            } => {
                for (fname, fexpr) in fields {
                    let actual = self.check_expr(fexpr);
                    if let Some(expected) =
                        self.resolve_schema_field_ty(schema, fname, brand.as_deref())
                    {
                        self.verify_assignable(
                            &expected,
                            &actual.ty,
                            *line,
                            &format!("SchemaInit '{}.{}'", schema, fname),
                        );
                    }
                }
                CheckedExpr {
                    ty: PrimaryType::Schema {
                        name: schema.clone(),
                        brand: brand.clone(),
                        state: state.clone(),
                    },
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::VariantInit {
                variant,
                case_name,
                payload,
                line,
            } => {
                if let Some(p) = payload {
                    let actual = self.check_expr(p);
                    if let Some(vdecl) = self.module.variants.get(variant) {
                        if let Some(Some(expected)) = vdecl.cases.get(case_name).cloned() {
                            self.verify_assignable(&expected, &actual.ty, *line, "VariantInit");
                        }
                    }
                }
                CheckedExpr {
                    ty: PrimaryType::Variant {
                        name: variant.clone(),
                    },
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::ColumnRead {
                slab,
                column,
                index,
                line,
            } => {
                let idx_checked = self.check_expr(index);
                if idx_checked.ty.is_secret() {
                    self.err(
                        DiagCode::SecretBranch,
                        *line,
                        "ColumnRead index cannot depend on Secret<T>",
                    );
                }
                self.observed_col_reads
                    .insert((slab.clone(), column.clone()));
                if let Some(schema) = self.resolve_slab_schema(slab, false, column, *line) {
                    if let Some(fty) = self.resolve_schema_field_ty(&schema, column, None) {
                        return CheckedExpr {
                            ty: fty,
                            path: None,
                            explicit_mode: None,
                        };
                    }
                }
                CheckedExpr {
                    ty: PrimaryType::scalar(ScalarType::I64),
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::PoolMint { pool, init, line } => {
                let init_c = self.check_expr(init);
                let Some(pinfo) = self.live_pools.get(pool).cloned() else {
                    self.err(
                        DiagCode::DeadPoolDeref,
                        *line,
                        format!("pool '{}' is not live for PoolMint", pool),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                if !pinfo.is_mutable {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("cannot mint into read-only pool '{}'", pool),
                    );
                }
                let expected = PrimaryType::Schema {
                    name: pinfo.schema.clone(),
                    brand: Some(pinfo.brand.clone()),
                    state: None,
                };
                self.verify_assignable(&expected, &init_c.ty, *line, "PoolMint");
                CheckedExpr {
                    ty: PrimaryType::GenLink {
                        schema: pinfo.schema,
                        brand: pinfo.brand,
                        width: pinfo.width.unwrap_or(LinkWidth::Bits64),
                    },
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::PoolGet {
                pool,
                link,
                field,
                line,
            } => {
                let h = self.check_expr(link);
                let Some((h_schema, h_brand)) = h
                    .ty
                    .handle_brand()
                    .map(|(s, b)| (s.to_owned(), b.to_owned()))
                else {
                    self.err(
                        DiagCode::LinkForgery,
                        *line,
                        "PoolGet requires a branded GenLink",
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                let Some(pinfo) = self.live_pools.get(pool).cloned() else {
                    self.err(
                        DiagCode::DeadPoolDeref,
                        *line,
                        format!("pool '{}' is not live for PoolGet", pool),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                if pinfo.brand != h_brand {
                    self.err(
                        DiagCode::BrandMismatch,
                        *line,
                        format!(
                            "PoolGet brand mismatch: pool '{}' expects '{}', got '{}'",
                            pool, pinfo.brand, h_brand
                        ),
                    );
                }
                let fty = self
                    .resolve_schema_field_ty(&h_schema, field, Some(&h_brand))
                    .unwrap_or_else(PrimaryType::u64_ty);
                CheckedExpr {
                    ty: PrimaryType::Option(Box::new(fty)),
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::LinkDeref {
                pool,
                link,
                field,
                line,
            } => {
                let h = self.check_expr(link);
                let Some((h_schema, h_brand)) = h
                    .ty
                    .handle_brand()
                    .map(|(s, b)| (s.to_owned(), b.to_owned()))
                else {
                    self.err(
                        DiagCode::LinkForgery,
                        *line,
                        "LinkDeref ('~>') requires a branded GenLink",
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                let Some(pinfo) = self.live_pools.get(pool).cloned() else {
                    self.err(
                        DiagCode::DeadPoolDeref,
                        *line,
                        format!("pool '{}' for brand '{}' is not live", pool, h_brand),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                if pinfo.brand != h_brand {
                    self.err(
                        DiagCode::BrandMismatch,
                        *line,
                        format!(
                            "LinkDeref brand mismatch: pool '{}' expects '{}', got '{}'",
                            pool, pinfo.brand, h_brand
                        ),
                    );
                }
                let fty = self
                    .resolve_schema_field_ty(&h_schema, field, Some(&h_brand))
                    .unwrap_or_else(PrimaryType::u64_ty);
                CheckedExpr {
                    ty: fty,
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::SealedMint { pool, init, line } => {
                let init_c = self.check_expr(init);
                let Some(pinfo) = self.live_pools.get(pool).cloned() else {
                    self.err(
                        DiagCode::DeadPoolDeref,
                        *line,
                        format!("SealedPool '{}' is not live", pool),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                if !pinfo.is_mutable {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("cannot mint into read-only SealedPool '{}'", pool),
                    );
                }
                let expected = PrimaryType::Schema {
                    name: pinfo.schema.clone(),
                    brand: Some(pinfo.brand.clone()),
                    state: None,
                };
                self.verify_assignable(&expected, &init_c.ty, *line, "SealedMint");
                CheckedExpr {
                    ty: PrimaryType::SealedCoord {
                        schema: pinfo.schema,
                        brand: pinfo.brand,
                        mask: pinfo.mask.unwrap_or(0),
                    },
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::SealedRead {
                pool,
                coord,
                field,
                line,
            } => {
                let c = self.check_expr(coord);
                let Some((c_schema, c_brand)) = c
                    .ty
                    .handle_brand()
                    .map(|(s, b)| (s.to_owned(), b.to_owned()))
                else {
                    self.err(
                        DiagCode::LinkForgery,
                        *line,
                        "SealedRead requires a branded SealedCoord",
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                let Some(pinfo) = self.live_pools.get(pool).cloned() else {
                    self.err(
                        DiagCode::DeadPoolDeref,
                        *line,
                        format!("SealedPool '{}' is not live", pool),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                if pinfo.brand != c_brand {
                    self.err(
                        DiagCode::BrandMismatch,
                        *line,
                        format!(
                            "SealedRead brand mismatch: pool '{}' expects '{}', got '{}'",
                            pool, pinfo.brand, c_brand
                        ),
                    );
                }
                let fty = self
                    .resolve_schema_field_ty(&c_schema, field, Some(&c_brand))
                    .unwrap_or_else(PrimaryType::u64_ty);
                CheckedExpr {
                    ty: fty,
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::MorphState {
                base_var,
                next_state,
                updated_fields,
                line,
            } => {
                let Some(lb) = self.lookup_live_local(base_var, *line) else {
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                if !lb.is_iso {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("MorphState requires affine 'iso' binding '{}'", base_var),
                    );
                }
                for fexpr in updated_fields.values() {
                    let _ = self.check_expr(fexpr);
                }
                self.consume_iso(base_var, *line);
                let out_ty = match lb.ty {
                    PrimaryType::Schema { name, brand, .. } => PrimaryType::Schema {
                        name,
                        brand,
                        state: Some(next_state.clone()),
                    },
                    other => other,
                };
                CheckedExpr {
                    ty: out_ty,
                    path: None,
                    explicit_mode: Some(PassMode::Iso),
                }
            }
            PrimaryExpr::Call { callee, args, line } => {
                self.callees.insert(callee.clone());
                let mut checked_args = Vec::with_capacity(args.len());
                for a in args {
                    checked_args.push(self.check_expr(a));
                }
                let Some(target_fn) = self.module.functions.get(callee) else {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!("call to undeclared function '{}'", callee),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                if checked_args.len() != target_fn.params.len() {
                    self.err(
                        DiagCode::ImmutMutation,
                        *line,
                        format!(
                            "arity mismatch calling '{}': expected {}, got {}",
                            callee,
                            target_fn.params.len(),
                            checked_args.len()
                        ),
                    );
                    return CheckedExpr {
                        ty: target_fn.ret_ty.clone(),
                        path: None,
                        explicit_mode: None,
                    };
                }

                // Disjoint syntactic access-path borrow check (`E_ALIAS_OVERLAP`).
                for i in 0..checked_args.len() {
                    for j in (i + 1)..checked_args.len() {
                        let p_i = &target_fn.params[i];
                        let p_j = &target_fn.params[j];
                        if p_i.mode.requires_exclusive_access()
                            || p_j.mode.requires_exclusive_access()
                        {
                            if let (Some(pi), Some(pj)) =
                                (&checked_args[i].path, &checked_args[j].path)
                            {
                                if pi.overlaps(pj) && !disjoint_slab_footprints(target_fn, &p_i.name, &p_j.name) {
                                    self.err(
                                        DiagCode::AliasOverlap,
                                        *line,
                                        format!(
                                            "overlapping access paths '{}' and '{}' in call to '{}'",
                                            pi.root, pj.root, callee
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }

                for (p, ca) in target_fn.params.iter().zip(checked_args.iter()) {
                    let expected = if p.mode == PassMode::Secret && !p.ty.is_secret() {
                        PrimaryType::Secret(Box::new(p.ty.clone()))
                    } else {
                        p.ty.clone()
                    };
                    self.verify_assignable(&expected, &ca.ty, *line, &format!("call '{}'", callee));
                    if p.mode == PassMode::Iso || ca.explicit_mode == Some(PassMode::Iso) {
                        if let Some(path) = &ca.path {
                            if path.steps.is_empty() {
                                self.consume_iso(&path.root, *line);
                            }
                        }
                    }
                }

                CheckedExpr {
                    ty: target_fn.ret_ty.clone(),
                    path: None,
                    explicit_mode: None,
                }
            }
            PrimaryExpr::EffectCall {
                effect,
                op,
                args,
                line,
            } => {
                self.used_effects.insert(effect.clone());
                let mut checked_args = Vec::with_capacity(args.len());
                for a in args {
                    checked_args.push(self.check_expr(a));
                }
                let Some(eff_decl) = self.module.effects.get(effect) else {
                    self.err(
                        DiagCode::CapEscalation,
                        *line,
                        format!("undeclared EffectInterface '{}'", effect),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                let Some(op_decl) = eff_decl.ops.get(op) else {
                    self.err(
                        DiagCode::CapEscalation,
                        *line,
                        format!("unknown op '{}.{}'", effect, op),
                    );
                    return CheckedExpr {
                        ty: PrimaryType::Unit,
                        path: None,
                        explicit_mode: None,
                    };
                };
                let ret_ty = op_decl.ret.clone();
                let expected_params = op_decl.params.clone();
                if checked_args.len() == expected_params.len() {
                    for (exp, act) in expected_params.iter().zip(checked_args.iter()) {
                        if act.ty.is_secret() && !exp.is_secret() {
                            self.err(
                                DiagCode::SecretBranch,
                                *line,
                                format!("cannot leak Secret<T> argument into effect '{}.{}'", effect, op),
                            );
                        } else {
                            self.verify_assignable(exp, &act.ty, *line, "EffectCall");
                        }
                    }
                }
                CheckedExpr {
                    ty: ret_ty,
                    path: None,
                    explicit_mode: None,
                }
            }
        }
    }
}

fn disjoint_slab_footprints(func: &FnDecl, p1: &str, p2: &str) -> bool {
    let (Some(f1), Some(f2)) = (
        func.column_footprints.get(p1),
        func.column_footprints.get(p2),
    ) else {
        return false;
    };
    if f1.mutates_layout || f2.mutates_layout {
        return false;
    }
    let w1_overlaps = f1.writes.intersection(&f2.writes).next().is_some()
        || f1.writes.intersection(&f2.reads).next().is_some();
    let w2_overlaps = f2.writes.intersection(&f1.reads).next().is_some();
    !w1_overlaps && !w2_overlaps
}

fn substitute_brand(ty: &PrimaryType, param: &str, actual: &str) -> PrimaryType {
    match ty {
        PrimaryType::GenLink {
            schema,
            brand,
            width,
        } => PrimaryType::GenLink {
            schema: schema.clone(),
            brand: if brand == param {
                actual.to_owned()
            } else {
                brand.clone()
            },
            width: *width,
        },
        PrimaryType::SealedCoord {
            schema,
            brand,
            mask,
        } => PrimaryType::SealedCoord {
            schema: schema.clone(),
            brand: if brand == param {
                actual.to_owned()
            } else {
                brand.clone()
            },
            mask: *mask,
        },
        PrimaryType::Option(inner) => {
            PrimaryType::Option(Box::new(substitute_brand(inner, param, actual)))
        }
        PrimaryType::Schema {
            name,
            brand: Some(b),
            state,
        } if b == param => PrimaryType::Schema {
            name: name.clone(),
            brand: Some(actual.to_owned()),
            state: state.clone(),
        },
        _ => ty.clone(),
    }
}

impl UnitVec {
    pub fn assert_dimensionless(&self) -> bool {
        self.0.is_empty()
    }
}
