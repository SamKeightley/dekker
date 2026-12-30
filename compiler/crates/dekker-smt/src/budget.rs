//! Deterministic static memory estimates for a module.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::refinement::unwrap_alias_type_ref;
use dekker_dir::{DirModule, DirRegion};
use dekker_front::ast::{Expr, ExprId, FnBody, Module, Stmt, StmtId, SyntaxStyle, TypeRef};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryBudgetReport {
    pub peak_stack_bytes: u64,
    pub peak_stack_fn: Option<String>,
    pub max_stack_limit: Option<u32>,
    pub max_memory_limit: Option<u64>,
    pub has_recursion: bool,
    pub recursive_functions: Vec<String>,
    pub total_region_bytes: u64,
    pub total_scratch_arena_bytes: u64,
    pub peak_scratch_arena_bytes: u64,
    pub total_channel_vm_bytes: u64,
    pub overlay_saved_bytes: u64,
    pub total_memory_bytes: u64,
    pub unbounded_resizable_regions: Vec<String>,
    pub unbounded_scratch_sites: Vec<String>,
}

pub fn compute_memory_budget(module: &Module, dir: &DirModule) -> MemoryBudgetReport {
    let module = dir.mono_module.as_ref().unwrap_or(module);
    analyze(module, dir).report
}

fn build_stack_budget_smt2(chain: &[String], frames: &BTreeMap<String, u64>, limit: u32) -> String {
    let mut smt2 = String::from(
        "; Dekker VC: Static worst-case stack budget proof (`MaxStackBytes`)\n(set-logic QF_LIA)\n",
    );
    let _ = writeln!(smt2, "(declare-const max_stack Int)");
    let _ = writeln!(smt2, "(assert (= max_stack {limit}))");
    if chain.is_empty() {
        smt2.push_str("(declare-const frame_0 Int)\n");
        smt2.push_str("(assert (= frame_0 0))\n");
        smt2.push_str("(assert (> frame_0 max_stack))\n(check-sat)\n");
        return smt2;
    }
    let mut vars = Vec::with_capacity(chain.len());
    for (idx, name) in chain.iter().enumerate() {
        let size = frames.get(name).copied().unwrap_or(0);
        let var = format!("frame_{idx}");
        let _ = writeln!(smt2, "; frame `{name}` = {size} bytes");
        let _ = writeln!(smt2, "(declare-const {var} Int)");
        let _ = writeln!(smt2, "(assert (= {var} {size}))");
        vars.push(var);
    }
    let sum_expr = if vars.len() == 1 {
        vars[0].clone()
    } else {
        format!("(+ {})", vars.join(" "))
    };
    let _ = writeln!(smt2, "(assert (> {sum_expr} max_stack))");
    smt2.push_str("(check-sat)\n");
    smt2
}

fn build_memory_budget_smt2(
    peak_stack: u64,
    region_bytes: u64,
    overlay_saved: u64,
    peak_scratch: u64,
    channel_bytes: u64,
    limit: u64,
) -> String {
    let mut smt2 = String::from(
        "; Dekker VC: Static WCMC memory budget proof (`MaxMemoryBytes`)\n(set-logic QF_LIA)\n",
    );
    smt2.push_str("(declare-const peak_stack Int)\n");
    smt2.push_str("(declare-const region_bytes Int)\n");
    smt2.push_str("(declare-const overlay_saved Int)\n");
    smt2.push_str("(declare-const peak_scratch Int)\n");
    smt2.push_str("(declare-const channel_bytes Int)\n");
    smt2.push_str("(declare-const max_mem Int)\n");
    let _ = writeln!(smt2, "(assert (= peak_stack {peak_stack}))");
    let _ = writeln!(smt2, "(assert (= region_bytes {region_bytes}))");
    let _ = writeln!(smt2, "(assert (= overlay_saved {overlay_saved}))");
    let _ = writeln!(smt2, "(assert (= peak_scratch {peak_scratch}))");
    let _ = writeln!(smt2, "(assert (= channel_bytes {channel_bytes}))");
    let _ = writeln!(smt2, "(assert (= max_mem {limit}))");
    smt2.push_str(
        "(assert (> (- (+ peak_stack region_bytes peak_scratch channel_bytes) overlay_saved) max_mem))\n",
    );
    smt2.push_str("(check-sat)\n");
    smt2
}

pub(crate) fn verify_memory_budgets(
    module: &Module,
    dir: &DirModule,
    solver: crate::SolverCtx<'_>,
    mode: crate::VerifyMode,
    obligations: &mut Vec<crate::ProofObligation>,
) {
    if dir.policy.max_stack_bytes.is_none() && dir.policy.max_memory_bytes.is_none() {
        return;
    }
    let analysis = analyze(module, dir);

    if let Some(limit) = dir.policy.max_stack_bytes {
        let (bytes, chain) = if analysis.report.has_recursion {
            analysis
                .frames
                .iter()
                .max_by_key(|(_, size)| *size)
                .map_or((0, Vec::new()), |(name, size)| (*size, vec![name.clone()]))
        } else {
            (
                analysis.report.peak_stack_bytes,
                analysis.peak_chain.clone(),
            )
        };
        let smt2 = build_stack_budget_smt2(&chain, &analysis.frames, limit);
        let description = format!(
            "{}: {} bytes (MaxStackBytes = {}){}",
            if analysis.report.has_recursion {
                "largest individual frame"
            } else {
                "call chain"
            },
            bytes,
            limit,
            if chain.is_empty() {
                String::new()
            } else {
                format!(": {}", chain.join(" -> "))
            }
        );
        let fail_msg = format!(
            "stack budget exceeded: {} bytes > MaxStackBytes = {}{}",
            bytes,
            limit,
            if chain.is_empty() {
                String::new()
            } else {
                format!(" ({})", chain.join(" -> "))
            }
        );
        let (raw_status, solver_name, cex) =
            crate::solve_or_builtin(&smt2, bytes <= u64::from(limit), solver, || fail_msg);
        let status = if mode == crate::VerifyMode::Dev
            && raw_status == crate::ProofStatus::Failed
            && solver.mode != crate::SolverMode::Z3Missing
            && solver.max_solver_ms != Some(0)
        {
            crate::ProofStatus::CheckedTrap
        } else {
            raw_status
        };
        crate::push_obligation(
            obligations,
            chain
                .first()
                .cloned()
                .unwrap_or_else(|| module.namespace.clone()),
            "stack_budget".to_string(),
            description,
            smt2,
            status,
            solver_name,
            cex,
        );
    }

    if let Some(limit) = dir.policy.max_memory_bytes {
        let subject = if module.namespace.is_empty() {
            "module".to_string()
        } else {
            module.namespace.clone()
        };
        if analysis.report.has_recursion
            || !analysis.report.unbounded_resizable_regions.is_empty()
            || !analysis.report.unbounded_scratch_sites.is_empty()
        {
            let smt2 = "; Dekker VC: Static WCMC memory budget fail-closed check (`MaxMemoryBytes`)\n(set-logic QF_LIA)\n(declare-const unbounded_memory Bool)\n(assert unbounded_memory)\n(check-sat)\n".to_string();
            let mut reasons = Vec::new();
            if analysis.report.has_recursion {
                reasons.push(format!(
                    "recursive functions [{}]",
                    analysis.report.recursive_functions.join(", ")
                ));
            }
            if !analysis.report.unbounded_resizable_regions.is_empty() {
                reasons.push(format!(
                    "unbounded [Resizable] regions [{}]",
                    analysis.report.unbounded_resizable_regions.join(", ")
                ));
            }
            if !analysis.report.unbounded_scratch_sites.is_empty() {
                reasons.push(format!(
                    "unbounded Arena.Scratch allocations in [{}]",
                    analysis.report.unbounded_scratch_sites.join(", ")
                ));
            }
            let reason = format!(
                "WCMC memory budget failed closed (MaxMemoryBytes = {limit}): {} prevent a finite static upper bound",
                reasons.join(" and ")
            );
            let (raw_status, solver_name, raw_cex) =
                crate::solve_or_builtin(&smt2, false, solver, || reason.clone());
            // Fail-closed invariant: recursion, unbounded `[Resizable]`, or dynamic `Arena.Scratch` can never prove `MaxMemoryBytes`.
            let enforced = if raw_status == crate::ProofStatus::Proven {
                crate::ProofStatus::Failed
            } else {
                raw_status
            };
            let status = if mode == crate::VerifyMode::Dev
                && enforced == crate::ProofStatus::Failed
                && solver.mode != crate::SolverMode::Z3Missing
                && solver.max_solver_ms != Some(0)
            {
                crate::ProofStatus::CheckedTrap
            } else {
                enforced
            };
            let cex = match raw_cex {
                Some(existing)
                    if existing.contains("WCMC memory budget failed closed")
                        || solver.mode == crate::SolverMode::Z3Missing
                        || solver.max_solver_ms == Some(0) =>
                {
                    Some(existing)
                }
                Some(existing) => Some(format!("{reason}; {existing}")),
                None => Some(reason.clone()),
            };
            crate::push_obligation(
                obligations,
                subject,
                "memory_budget".to_string(),
                reason,
                smt2,
                status,
                solver_name,
                cex,
            );
        } else {
            let peak_stack = analysis.report.peak_stack_bytes;
            let region_bytes = analysis.wcmc_region_bytes;
            let overlay_saved = analysis.report.overlay_saved_bytes.min(region_bytes);
            let peak_scratch = analysis.report.peak_scratch_arena_bytes;
            let channel_bytes = analysis.report.total_channel_vm_bytes;
            let wcmc_bytes = peak_stack
                .saturating_add(region_bytes.saturating_sub(overlay_saved))
                .saturating_add(peak_scratch)
                .saturating_add(channel_bytes);
            let smt2 = build_memory_budget_smt2(
                peak_stack,
                region_bytes,
                overlay_saved,
                peak_scratch,
                channel_bytes,
                limit,
            );
            let breakdown = format!(
                "stack={peak_stack}, regions={region_bytes}, overlay_saved={overlay_saved}, scratch={peak_scratch}, channels={channel_bytes}, total={wcmc_bytes} > MaxMemoryBytes={limit}"
            );
            let description = format!(
                "WCMC static memory: {wcmc_bytes} bytes (MaxMemoryBytes = {limit}) [stack={peak_stack}, regions={region_bytes}, overlay_saved={overlay_saved}, scratch={peak_scratch}, channels={channel_bytes}]"
            );
            let (raw_status, solver_name, raw_cex) =
                crate::solve_or_builtin(&smt2, wcmc_bytes <= limit, solver, || breakdown.clone());
            let status = if mode == crate::VerifyMode::Dev
                && raw_status == crate::ProofStatus::Failed
                && solver.mode != crate::SolverMode::Z3Missing
                && solver.max_solver_ms != Some(0)
            {
                crate::ProofStatus::CheckedTrap
            } else {
                raw_status
            };
            let cex = if matches!(
                status,
                crate::ProofStatus::Failed | crate::ProofStatus::CheckedTrap
            ) {
                match raw_cex {
                    Some(existing)
                        if existing.contains("MaxMemoryBytes=")
                            || solver.mode == crate::SolverMode::Z3Missing
                            || solver.max_solver_ms == Some(0) =>
                    {
                        Some(existing)
                    }
                    Some(existing) => Some(format!("{breakdown}; {existing}")),
                    None => Some(breakdown),
                }
            } else {
                raw_cex
            };
            crate::push_obligation(
                obligations,
                subject,
                "memory_budget".to_string(),
                description,
                smt2,
                status,
                solver_name,
                cex,
            );
        }
    }
}

pub(crate) struct Analysis {
    pub report: MemoryBudgetReport,
    pub peak_chain: Vec<String>,
    pub frames: BTreeMap<String, u64>,
    pub wcmc_region_bytes: u64,
}

fn align(value: u64, alignment: u64) -> u64 {
    value.saturating_add(alignment - 1) / alignment * alignment
}

fn next_pow2_min16(value: u64) -> u64 {
    let cap_limit = 1u64 << 30;
    let mut p = 16u64;
    while p < value && p < cap_limit {
        p <<= 1;
    }
    p
}

fn type_size(
    ty: &TypeRef,
    module: &Module,
    dir: &DirModule,
    visiting: &mut BTreeSet<String>,
) -> u64 {
    let base = match ty.name.as_str() {
        "void" | "unit" => 0,
        "bool" | "i8" | "u8" | "byte" => 1,
        "i16" | "u16" => 2,
        "i32" | "u32" | "f32" | "Id" | "ProvenId" | "TextId" => 4,
        "i64" | "u64" | "f64" | "usize" | "isize" | "Link" | "SliceRange" => 8,
        "Text" | "Slice" | "ChunkRange" => 16,
        "SliceBuilder" => 24,
        "Channel" => 320,
        "ChunkPool" => dekker_dir::DK_REGION_STRUCT_BYTES.saturating_add(8),
        "Region" | "Arena" => 32,
        name if dir.region_index.contains_key(name) => 32,
        name if dir.struct_index.contains_key(name) && visiting.insert(name.to_string()) => {
            let size = module.structs[dir.struct_index[name]]
                .fields
                .iter()
                .fold(0u64, |sum, field| {
                    sum.saturating_add(type_size(&field.ty, module, dir, visiting))
                });
            visiting.remove(name);
            align(size, 8)
        }
        name if dir.enum_index.contains_key(name) => {
            match module.enums[dir.enum_index[name]].backing_ty.as_deref() {
                Some("i8" | "u8") => 1,
                Some("i16" | "u16") => 2,
                Some("i64" | "u64") => 8,
                _ => 4,
            }
        }
        _ => 32,
    };
    let optional = if ty.optional { 8 } else { 0 };
    let error = ty.error_ty.as_ref().map_or(0, |err| {
        type_size(err, module, dir, visiting).saturating_add(8)
    });
    base.saturating_add(optional).saturating_add(error)
}

fn size_of(ty: &TypeRef, module: &Module, dir: &DirModule) -> u64 {
    type_size(ty, module, dir, &mut BTreeSet::new())
}

fn scratch_bytes_with_env(
    module: &Module,
    const_env: &BTreeMap<String, dekker_dir::comptime::ConstValue>,
    id: ExprId,
) -> Option<u64> {
    let arena = &module.arena;
    match arena.expr(id) {
        Expr::Grouped(inner) => scratch_bytes_with_env(module, const_env, *inner),
        Expr::IntLit(raw) => {
            let raw = raw.replace('_', "");
            if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
                u64::from_str_radix(hex, 16).ok()
            } else if let Some(binary) = raw.strip_prefix("0b").or_else(|| raw.strip_prefix("0B")) {
                u64::from_str_radix(binary, 2).ok()
            } else {
                raw.parse().ok()
            }
        }
        Expr::Field { base, field } => {
            let multiplier: u64 = match arena.text.resolve(*field) {
                "KB" => 1024,
                "MB" => 1024 * 1024,
                _ => return None,
            };
            Some(scratch_bytes_with_env(module, const_env, *base)?.saturating_mul(multiplier))
        }
        _ => {
            if let Ok(dekker_dir::comptime::ConstValue::Int(val)) =
                dekker_dir::comptime::evaluate_expr(module, id, const_env)
            {
                return u64::try_from(val).ok();
            }
            if let Expr::Binary { op, lhs, rhs } = arena.expr(id) {
                let l = scratch_bytes_with_env(module, const_env, *lhs)?;
                let r = scratch_bytes_with_env(module, const_env, *rhs)?;
                return match op {
                    dekker_front::ast::BinaryOp::Add => l.checked_add(r),
                    dekker_front::ast::BinaryOp::Sub => l.checked_sub(r),
                    dekker_front::ast::BinaryOp::Mul => l.checked_mul(r),
                    dekker_front::ast::BinaryOp::Div if r != 0 => Some(l / r),
                    _ => None,
                };
            }
            None
        }
    }
}

fn scratch_bytes_with_dir(module: &Module, dir: &DirModule, id: ExprId) -> Option<u64> {
    scratch_bytes_with_env(module, &dir.const_values, id)
}

fn is_scratch(module: &Module, callee: ExprId) -> bool {
    let arena = &module.arena;
    matches!(arena.expr(callee), Expr::Field { base, field }
        if arena.text.resolve(*field) == "Scratch"
        && matches!(arena.expr(*base), Expr::Ident(name) if arena.text.resolve(*name) == "Arena"))
}

struct Walker<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    names: &'a BTreeSet<String>,
    calls: BTreeSet<String>,
    local_bytes: u64,
}

impl Walker<'_> {
    fn expr(&mut self, id: ExprId) {
        let arena = &self.module.arena;
        match arena.expr(id) {
            Expr::Call { callee, args } => {
                match arena.expr(*callee) {
                    Expr::Ident(name) => {
                        let name = arena.text.resolve(*name);
                        if self.names.contains(name) {
                            self.calls.insert(name.to_string());
                        }
                    }
                    Expr::Field { base, field } => {
                        let method = arena.text.resolve(*field);
                        if let Expr::Ident(ty) = arena.expr(*base) {
                            let name = format!("{}.{}", arena.text.resolve(*ty), method);
                            if self.names.contains(&name) {
                                self.calls.insert(name);
                            }
                        }
                        for name in self.names {
                            if name.rsplit_once('.').is_some_and(|(_, m)| m == method) {
                                self.calls.insert(name.clone());
                            }
                        }
                    }
                    _ => {}
                }
                self.expr(*callee);
                for &arg in args {
                    self.expr(arg);
                }
            }
            Expr::Field { base, .. } | Expr::OptionalField { base, .. } => self.expr(*base),
            Expr::NumericConversion { receiver, .. } => self.expr(*receiver),
            Expr::BitIndex { base, bit } => {
                self.expr(*base);
                self.expr(*bit);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.expr(*base);
                self.expr(*hi);
                self.expr(*lo);
            }
            Expr::Grouped(inner)
            | Expr::Ref(inner)
            | Expr::Move(inner)
            | Expr::Try(inner)
            | Expr::ErrVal(inner)
            | Expr::Unary { rhs: inner, .. } => self.expr(*inner),
            Expr::Binary { lhs, rhs, .. } => {
                self.expr(*lhs);
                self.expr(*rhs);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, value) in fields {
                    self.expr(value);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.expr(*scrutinee);
                for arm in arms {
                    if let dekker_front::ast::SwitchPattern::Expr(pattern) = arm.pattern {
                        self.expr(pattern);
                    }
                    self.expr(arm.value);
                }
            }
            Expr::IsPattern { scrutinee, .. } => self.expr(*scrutinee),
            Expr::Query { source, stages } => {
                self.expr(*source);
                for stage in stages {
                    if let Some(rhs) = stage.rhs_region {
                        self.expr(rhs);
                    }
                    self.expr(stage.lambda_body);
                }
            }
            Expr::InterpStr(parts) => {
                for part in parts {
                    if let dekker_front::ast::InterpPart::Expr(e) = part {
                        self.expr(*e);
                    }
                }
            }
            Expr::Lambda { body, .. } => match body {
                dekker_front::ast::LambdaBody::Expr(e) => self.expr(*e),
                dekker_front::ast::LambdaBody::Block(stmts) => self.stmts(stmts),
            },
            Expr::OkVal(Some(inner)) => self.expr(*inner),
            _ => {}
        }
    }

    fn stmts(&mut self, stmts: &[StmtId]) {
        for &id in stmts {
            self.stmt(id);
        }
    }

    fn stmt(&mut self, id: StmtId) {
        if self.module.arena.ghost_stmts.contains(&id) {
            return;
        }
        match self.module.arena.stmt(id) {
            Stmt::VarDecl { ty, init, .. } => {
                let size = if let Some(&promo_kind) = self.dir.stack_promoted_locals.get(&id) {
                    dekker_dir::extract_region_init_name(*init, &self.module.arena)
                        .and_then(|reg_name| self.dir.region_index.get(reg_name))
                        .map_or_else(
                            || {
                                ty.as_ref().map_or_else(
                                    || self.inferred_size(*init),
                                    |ty| size_of(ty, self.module, self.dir),
                                )
                            },
                            |&r_idx| {
                                dekker_dir::stack_promoted_region_bytes(
                                    self.module,
                                    self.dir,
                                    &self.dir.regions[r_idx],
                                    promo_kind,
                                )
                                .max(8)
                            },
                        )
                } else {
                    ty.as_ref().map_or_else(
                        || self.inferred_size(*init),
                        |ty| size_of(ty, self.module, self.dir),
                    )
                };
                self.local_bytes = self.local_bytes.saturating_add(size);
                self.expr(*init);
            }
            Stmt::Assign { target, value, .. } => {
                self.expr(*target);
                self.expr(*value);
            }
            Stmt::ExprStmt(expr) | Stmt::Return(Some(expr)) => self.expr(*expr),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.expr(*cond);
                self.stmts(then_body);
                self.stmts(else_body);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                let size = self.inferred_size(*init);
                self.local_bytes = self.local_bytes.saturating_add(size);
                self.expr(*init);
                self.stmts(body);
                self.stmts(else_body);
            }
            Stmt::Switch { scrutinee, arms } => {
                self.expr(*scrutinee);
                for arm in arms {
                    if let dekker_front::ast::SwitchPattern::Expr(pattern) = arm.pattern {
                        self.expr(pattern);
                    }
                    self.stmts(&arm.body);
                }
            }
            Stmt::While { cond, body } => {
                self.expr(*cond);
                self.stmts(body);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(init) = init {
                    self.stmt(*init);
                }
                if let Some(cond) = cond {
                    self.expr(*cond);
                }
                if let Some(step) = step {
                    self.stmt(*step);
                }
                self.stmts(body);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                self.local_bytes = self.local_bytes.saturating_add(24);
                self.expr(*start);
                self.expr(*end);
                self.stmts(body);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => self.stmts(body),
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                self.local_bytes = self.local_bytes.saturating_add(32);
                self.expr(*region_expr);
                self.stmts(body);
            }
            Stmt::Snapshot { region_expr, body } => {
                // `DkRegionSnapshot` frame footprint on the stack (64 bytes).
                self.local_bytes = self.local_bytes.saturating_add(64);
                self.expr(*region_expr);
                self.stmts(body);
            }
            Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }

    fn inferred_size(&self, id: ExprId) -> u64 {
        let arena = &self.module.arena;
        match arena.expr(id) {
            Expr::BoolLit(_) => 1,
            Expr::IntLit(_) | Expr::FloatLit(_) | Expr::CharLit(..) => 8,
            Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
                self.inferred_size(*inner)
            }
            Expr::StructLit { ty_name, .. } => {
                let name = ty_name
                    .map(|s| arena.text.resolve(s))
                    .or_else(|| self.dir.resolved_struct_lits.get(&id).map(String::as_str));
                name.and_then(|n| self.dir.struct_index.get(n))
                    .map_or(32, |&idx| {
                        align(
                            self.module.structs[idx].fields.iter().fold(0u64, |n, f| {
                                n.saturating_add(size_of(&f.ty, self.module, self.dir))
                            }),
                            8,
                        )
                    })
            }
            Expr::Switch { .. } => self
                .dir
                .expr_types
                .get(&id)
                .map_or(32, |ty| size_of(ty, self.module, self.dir)),
            Expr::Call { callee, .. } => {
                if let Some(ty) = self.dir.expr_types.get(&id) {
                    if matches!(
                        ty.name.as_str(),
                        "ChunkPool" | "ChunkRange" | "SliceBuilder" | "Channel"
                    ) {
                        return size_of(ty, self.module, self.dir);
                    }
                }
                match arena.expr(*callee) {
                    Expr::Ident(name) => {
                        if let Some(f) = self
                            .module
                            .functions
                            .iter()
                            .find(|f| f.name == arena.text.resolve(*name))
                        {
                            return size_of(&f.ret_ty, self.module, self.dir);
                        }
                    }
                    Expr::Field { base, field } if arena.text.resolve(*field) == "Init" => {
                        if let Expr::GenericInst { name, .. } = arena.expr(*base) {
                            match arena.text.resolve(*name) {
                                "ChunkPool" => {
                                    return dekker_dir::DK_REGION_STRUCT_BYTES.saturating_add(8);
                                }
                                "SliceBuilder" => return 24,
                                "Channel" => return 320,
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                32
            }
            _ => 32,
        }
    }
}

fn tarjan_scc(adj: &[Vec<usize>]) -> (Vec<Vec<usize>>, Vec<usize>) {
    let n = adj.len();
    let mut index_counter = 0usize;
    let mut indices = vec![None; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut tarjan_stack = Vec::with_capacity(n);
    let mut call_stack: Vec<(usize, usize)> = Vec::new();
    let mut sccs: Vec<Vec<usize>> = Vec::new();
    let mut scc_of = vec![0usize; n];

    for start in 0..n {
        if indices[start].is_some() {
            continue;
        }
        indices[start] = Some(index_counter);
        lowlink[start] = index_counter;
        index_counter += 1;
        tarjan_stack.push(start);
        on_stack[start] = true;
        call_stack.push((start, 0));

        while let Some((u, edge_pos)) = call_stack.last_mut() {
            let u = *u;
            if *edge_pos < adj[u].len() {
                let v = adj[u][*edge_pos];
                *edge_pos += 1;
                if indices[v].is_none() {
                    indices[v] = Some(index_counter);
                    lowlink[v] = index_counter;
                    index_counter += 1;
                    tarjan_stack.push(v);
                    on_stack[v] = true;
                    call_stack.push((v, 0));
                } else if on_stack[v] {
                    let v_idx = indices[v].unwrap();
                    if v_idx < lowlink[u] {
                        lowlink[u] = v_idx;
                    }
                }
            } else {
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    if lowlink[u] < lowlink[parent] {
                        lowlink[parent] = lowlink[u];
                    }
                }
                if lowlink[u] == indices[u].unwrap() {
                    let scc_id = sccs.len();
                    let mut component = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack[w] = false;
                        scc_of[w] = scc_id;
                        component.push(w);
                        if w == u {
                            break;
                        }
                    }
                    component.sort_unstable();
                    sccs.push(component);
                }
            }
        }
    }

    (sccs, scc_of)
}

fn region_bytes_for_capacity(
    region: &DirRegion,
    capacity: u64,
    module: &Module,
    dir: &DirModule,
) -> u64 {
    // M15: `derived` virtual columns (`physical_index.is_none()`) occupy 0 bytes of RAM.
    // M9:  `[BitPacked]` 1-bit bool columns occupy `ceil(capacity / 64) * 8` bytes;
    //      non-fused `[PackedBits(W)]` columns occupy `ceil(capacity * W / 64) * 8` bytes.
    // M16: `[Compressed]` columns occupy `ceil(capacity / 64) * 528` bytes (`sizeof(DkForBlock64)`).
    // M24: `[FuseBits]` columns share one 64-bit word per `FusedWordGroup` (`capacity * 8` bytes once per group).
    let mut fused_groups_tmr: BTreeMap<&str, bool> = BTreeMap::new();
    for group in &region.fused_word_groups {
        fused_groups_tmr.insert(group.name.as_str(), region.is_tmr);
    }
    let mut column_bytes = 0u64;
    for col in region.physical_columns() {
        let tmr_mult = if col.is_tmr { 3u64 } else { 1u64 };
        if let Some(slot) = &col.fuse_group {
            let entry = fused_groups_tmr
                .entry(slot.group.as_str())
                .or_insert(region.is_tmr);
            *entry |= col.is_tmr;
        } else if col.is_bitpacked {
            let bits_bytes = capacity.div_ceil(64).saturating_mul(8);
            column_bytes = column_bytes.saturating_add(bits_bytes.saturating_mul(tmr_mult));
        } else if let Some(w) = col.packed_bits {
            let packed_bytes = capacity
                .saturating_mul(u64::from(w))
                .div_ceil(64)
                .saturating_mul(8);
            column_bytes = column_bytes.saturating_add(packed_bytes.saturating_mul(tmr_mult));
        } else if col.compress_mode.is_some() {
            let block_bytes = capacity.div_ceil(64).saturating_mul(528);
            column_bytes = column_bytes.saturating_add(block_bytes.saturating_mul(tmr_mult));
        } else {
            let elem_bytes = size_of(&col.ty, module, dir);
            column_bytes = column_bytes
                .saturating_add(capacity.saturating_mul(elem_bytes).saturating_mul(tmr_mult));
        }
    }
    for &is_tmr in fused_groups_tmr.values() {
        let tmr_mult = if is_tmr { 3u64 } else { 1u64 };
        column_bytes =
            column_bytes.saturating_add(capacity.saturating_mul(8).saturating_mul(tmr_mult));
    }
    let metadata = capacity
        .saturating_mul(2)
        .saturating_add(capacity.div_ceil(64).saturating_mul(16));
    let intern_bytes = if region.is_interned {
        // M14 `DkRegionInternIndex`: 64-byte header + next_pow2(cap * 2) * 16-byte buckets.
        let bcap = next_pow2_min16(capacity.saturating_mul(2));
        64u64.saturating_add(bcap.saturating_mul(16))
    } else {
        0
    };
    let delta_bytes = if region.is_append_delta {
        // M18 `DkRegionDeltaOverlay`: 64-byte header + aligned bucket table + max_d * stride.
        let cap_u32 = u32::try_from(capacity).unwrap_or(u32::MAX);
        let raw_d = u64::from(region.delta_capacity.unwrap_or_else(|| cap_u32.min(256)));
        let max_d = if raw_d == 0 { 16 } else { raw_d };
        let bcap = next_pow2_min16(max_d.saturating_mul(2));
        let max_elem = region
            .physical_columns()
            .map(|c| size_of(&c.ty, module, dir))
            .max()
            .unwrap_or(8)
            .max(8);
        let stride = align(max_elem, 8);
        let ent_bytes = align(bcap.saturating_mul(16), 64);
        64u64
            .saturating_add(ent_bytes)
            .saturating_add(max_d.saturating_mul(stride))
    } else {
        0
    };
    column_bytes
        .saturating_add(metadata)
        .saturating_add(intern_bytes)
        .saturating_add(delta_bytes)
}

const DEFAULT_BCK_COLUMNAR_CAP: u64 = dekker_dir::DEFAULT_BCK_POOL_CAP as u64;

struct ScratchWalker<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    names: &'a BTreeSet<String>,
    name_to_idx: &'a BTreeMap<&'a str, usize>,
    scc_of: &'a [usize],
    best_scratch: &'a [u64],
    current_scc: Option<usize>,
    const_env: BTreeMap<String, dekker_dir::comptime::ConstValue>,
    local_peak: u64,
    has_unbounded_scratch: bool,
}

impl ScratchWalker<'_> {
    fn columnar_new_scratch_bytes(
        &self,
        expr_id: ExprId,
        callee: ExprId,
        var_hint: Option<(StmtId, &TypeRef)>,
    ) -> Option<u64> {
        if self.module.syntax_style != SyntaxStyle::Clean {
            return None;
        }
        let arena = &self.module.arena;
        let mut cu = callee;
        while let Expr::Grouped(inner) = arena.expr(cu) {
            cu = *inner;
        }
        let (is_col_new, call_type_args): (bool, &[String]) = match arena.expr(cu) {
            Expr::GenericInst { name, type_args }
                if arena.text.resolve(*name) == "columnar_new" && type_args.len() < 2 =>
            {
                (true, type_args.as_slice())
            }
            Expr::Ident(name) if arena.text.resolve(*name) == "columnar_new" => (true, &[]),
            _ => (false, &[]),
        };
        if !is_col_new {
            return None;
        }
        let mut elem_ty_str: Option<String> = call_type_args.first().cloned();
        if let Some((sid, ty)) = var_hint {
            let base = unwrap_alias_type_ref(ty, &self.dir.type_aliases);
            if base.name == "Columnar" {
                let var_args = bck_type_args_for_var(sid, &base, self.module);
                if var_args.len() >= 2 {
                    let cap_raw = var_args[1].split('@').next().unwrap_or(&var_args[1]);
                    if parse_channel_cap(cap_raw, self.dir).is_some() {
                        return None;
                    }
                }
                if elem_ty_str.is_none() {
                    elem_ty_str = var_args.first().cloned();
                }
            }
        }
        if elem_ty_str.is_none() {
            if let Some(ty) = self.dir.expr_types.get(&expr_id) {
                let base = unwrap_alias_type_ref(ty, &self.dir.type_aliases);
                if base.name == "Columnar" {
                    if let Some(meta) = self
                        .module
                        .arena
                        .bck_type_meta_by_span
                        .get(&(base.span.start, base.span.end))
                    {
                        if let Some(first) = meta.type_args.first() {
                            elem_ty_str = Some(first.clone());
                        }
                    }
                    if elem_ty_str.is_none() {
                        if let Some(unit) = &base.unit {
                            if let Some(first) = unit.split(',').next().map(str::trim) {
                                if !first.is_empty() {
                                    elem_ty_str = Some(first.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        let elem_sz = elem_ty_str.as_deref().map_or(8u64, |ty_str| {
            bck_type_str_size(ty_str, self.module, self.dir, &mut BTreeSet::new()).max(1)
        });
        Some(align(
            DEFAULT_BCK_COLUMNAR_CAP
                .saturating_mul(elem_sz)
                .saturating_add(8),
            8,
        ))
    }

    fn direct_scratch_alloc(
        &mut self,
        id: ExprId,
        var_hint: Option<(StmtId, &TypeRef)>,
    ) -> Option<u64> {
        let arena = &self.module.arena;
        let mut cur = id;
        while let Expr::Grouped(inner) = arena.expr(cur) {
            cur = *inner;
        }
        if let Expr::Call { callee, args } = arena.expr(cur) {
            if is_scratch(self.module, *callee) {
                return match args
                    .first()
                    .and_then(|arg| scratch_bytes_with_env(self.module, &self.const_env, *arg))
                {
                    Some(bytes) => Some(bytes),
                    None => {
                        self.has_unbounded_scratch = true;
                        Some(0)
                    }
                };
            }
            if let Some(bytes) = self.columnar_new_scratch_bytes(cur, *callee, var_hint) {
                return Some(bytes);
            }
        }
        None
    }

    fn callee_peak_scratch(&self, callee: ExprId) -> u64 {
        let arena = &self.module.arena;
        let mut peak = 0u64;
        let mut consider = |name: &str| {
            if let Some(&v) = self.name_to_idx.get(name) {
                let next_c = self.scc_of[v];
                if self.current_scc != Some(next_c) {
                    peak = peak.max(self.best_scratch[next_c]);
                }
            }
        };
        match arena.expr(callee) {
            Expr::Ident(name) => {
                consider(arena.text.resolve(*name));
            }
            Expr::Field { base, field } => {
                let method = arena.text.resolve(*field);
                if let Expr::Ident(ty) = arena.expr(*base) {
                    let full = format!("{}.{}", arena.text.resolve(*ty), method);
                    consider(&full);
                }
                for name in self.names {
                    if name.rsplit_once('.').is_some_and(|(_, m)| m == method) {
                        consider(name);
                    }
                }
            }
            _ => {}
        }
        peak
    }

    fn expr(&mut self, id: ExprId, live: u64, ignore_top_scratch: bool) {
        let arena = &self.module.arena;
        match arena.expr(id) {
            Expr::Call { callee, args } => {
                if !ignore_top_scratch {
                    if is_scratch(self.module, *callee) {
                        match args.first().and_then(|arg| {
                            scratch_bytes_with_env(self.module, &self.const_env, *arg)
                        }) {
                            Some(bytes) => {
                                self.local_peak = self.local_peak.max(live.saturating_add(bytes));
                            }
                            None => {
                                self.has_unbounded_scratch = true;
                            }
                        }
                    } else if let Some(bytes) = self.columnar_new_scratch_bytes(id, *callee, None) {
                        self.local_peak = self.local_peak.max(live.saturating_add(bytes));
                    }
                }
                let callee_peak = self.callee_peak_scratch(*callee);
                if callee_peak > 0 {
                    self.local_peak = self.local_peak.max(live.saturating_add(callee_peak));
                }
                self.expr(*callee, live, false);
                for &arg in args {
                    self.expr(arg, live, false);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::NumericConversion { receiver: base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Try(base)
            | Expr::ErrVal(base)
            | Expr::OkVal(Some(base))
            | Expr::Unary { rhs: base, .. }
            | Expr::IsPattern {
                scrutinee: base, ..
            } => self.expr(*base, live, false),
            Expr::BitIndex { base, bit } => {
                self.expr(*base, live, false);
                self.expr(*bit, live, false);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.expr(*base, live, false);
                self.expr(*hi, live, false);
                self.expr(*lo, live, false);
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.expr(*lhs, live, false);
                self.expr(*rhs, live, false);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, value) in fields {
                    self.expr(value, live, false);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.expr(*scrutinee, live, false);
                for arm in arms {
                    if let dekker_front::ast::SwitchPattern::Expr(pattern) = arm.pattern {
                        self.expr(pattern, live, false);
                    }
                    self.expr(arm.value, live, false);
                }
            }
            Expr::Query { source, stages } => {
                self.expr(*source, live, false);
                for stage in stages {
                    if let Some(rhs) = stage.rhs_region {
                        self.expr(rhs, live, false);
                    }
                    self.expr(stage.lambda_body, live, false);
                }
            }
            Expr::InterpStr(parts) => {
                for part in parts {
                    if let dekker_front::ast::InterpPart::Expr(e) = part {
                        self.expr(*e, live, false);
                    }
                }
            }
            Expr::Lambda { params, body } => {
                let saved_env = self.const_env.clone();
                for p in params {
                    self.const_env
                        .remove(self.module.arena.text.resolve(p.name));
                }
                match body {
                    dekker_front::ast::LambdaBody::Expr(e) => self.expr(*e, live, false),
                    dekker_front::ast::LambdaBody::Block(stmts) => self.stmts(stmts, live),
                }
                self.const_env = saved_env;
            }
            _ => {}
        }
    }

    fn stmt_in_scope(&mut self, sid: StmtId, live: &mut u64) {
        if self.module.arena.ghost_stmts.contains(&sid) {
            return;
        }
        match self.module.arena.stmt(sid) {
            Stmt::VarDecl { name, ty, init, .. } => {
                let var_hint = ty.as_ref().map(|t| (sid, t));
                if let Some(bytes) = self.direct_scratch_alloc(*init, var_hint) {
                    self.expr(*init, *live, true);
                    *live = live.saturating_add(bytes);
                    self.local_peak = self.local_peak.max(*live);
                } else {
                    self.expr(*init, *live, false);
                }
                let vname = self.module.arena.text.resolve(*name).to_string();
                if let Some((cv, _)) = self.dir.local_const_values.get(&sid) {
                    self.const_env.insert(vname, *cv);
                } else {
                    self.const_env.remove(&vname);
                }
            }
            Stmt::Assign { target, value, .. } => {
                self.expr(*target, *live, false);
                self.expr(*value, *live, false);
            }
            Stmt::ExprStmt(expr) | Stmt::Return(Some(expr)) => {
                self.expr(*expr, *live, false);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.module.arena.comptime_if_stmts.contains(&sid) {
                    let selected = self
                        .dir
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(false);
                    self.stmts(if selected { then_body } else { else_body }, *live);
                } else {
                    self.expr(*cond, *live, false);
                    self.stmts(then_body, *live);
                    self.stmts(else_body, *live);
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let vname = self.module.arena.text.resolve(*var).to_string();
                let saved_env = self.const_env.clone();
                if let Some(bytes) = self.direct_scratch_alloc(*init, None) {
                    self.expr(*init, *live, true);
                    let with_live = live.saturating_add(bytes);
                    self.local_peak = self.local_peak.max(with_live);
                    self.const_env.remove(&vname);
                    self.stmts(body, with_live);
                } else {
                    self.expr(*init, *live, false);
                    self.const_env.remove(&vname);
                    self.stmts(body, *live);
                }
                self.const_env = saved_env;
                self.stmts(else_body, *live);
            }
            Stmt::Switch { scrutinee, arms } => {
                self.expr(*scrutinee, *live, false);
                for arm in arms {
                    if let dekker_front::ast::SwitchPattern::Expr(pattern) = arm.pattern {
                        self.expr(pattern, *live, false);
                    }
                    self.stmts(&arm.body, *live);
                }
            }
            Stmt::While { cond, body } => {
                self.expr(*cond, *live, false);
                self.stmts(body, *live);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let saved_env = self.const_env.clone();
                let mut for_live = *live;
                if let Some(init_stmt) = init {
                    self.stmt_in_scope(*init_stmt, &mut for_live);
                }
                if let Some(cond_expr) = cond {
                    self.expr(*cond_expr, for_live, false);
                }
                if let Some(step_stmt) = step {
                    self.stmts(&[*step_stmt], for_live);
                }
                self.stmts(body, for_live);
                self.const_env = saved_env;
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                self.expr(*start, *live, false);
                self.expr(*end, *live, false);
                let vname = self.module.arena.text.resolve(*var).to_string();
                let saved_env = self.const_env.clone();
                self.const_env.remove(&vname);
                self.stmts(body, *live);
                self.const_env = saved_env;
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                self.expr(*region_expr, *live, false);
                let vname = self.module.arena.text.resolve(*var).to_string();
                let saved_env = self.const_env.clone();
                self.const_env.remove(&vname);
                self.stmts(body, *live);
                self.const_env = saved_env;
            }
            Stmt::Snapshot { region_expr, body } => {
                self.expr(*region_expr, *live, false);
                self.stmts(body, *live);
            }
            Stmt::Defer { body } => {
                self.stmts(body, *live);
            }
            Stmt::Parallel(body) => {
                let mut branches_sum = 0u64;
                for &branch_sid in body {
                    if self.module.arena.ghost_stmts.contains(&branch_sid) {
                        continue;
                    }
                    let mut child = ScratchWalker {
                        module: self.module,
                        dir: self.dir,
                        names: self.names,
                        name_to_idx: self.name_to_idx,
                        scc_of: self.scc_of,
                        best_scratch: self.best_scratch,
                        current_scc: self.current_scc,
                        const_env: self.const_env.clone(),
                        local_peak: 0,
                        has_unbounded_scratch: false,
                    };
                    child.stmts(&[branch_sid], 0);
                    self.has_unbounded_scratch |= child.has_unbounded_scratch;
                    branches_sum = branches_sum.saturating_add(child.local_peak);
                }
                self.local_peak = self.local_peak.max(live.saturating_add(branches_sum));
            }
            Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }

    fn stmts(&mut self, stmts: &[StmtId], base_live: u64) {
        let saved_env = self.const_env.clone();
        let mut live = base_live;
        self.local_peak = self.local_peak.max(live);
        for &sid in stmts {
            self.stmt_in_scope(sid, &mut live);
        }
        self.const_env = saved_env;
    }
}

struct RegionInstanceWalker<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    names: &'a BTreeSet<String>,
    name_to_idx: &'a BTreeMap<&'a str, usize>,
    scc_of: &'a [usize],
    best_region_instances: &'a [BTreeMap<String, u64>],
    current_scc: Option<usize>,
    peak: BTreeMap<String, u64>,
}

impl RegionInstanceWalker<'_> {
    fn record_live(&mut self, live: &BTreeMap<String, u64>) {
        for (reg, &count) in live {
            let entry = self.peak.entry(reg.clone()).or_insert(0);
            *entry = (*entry).max(count);
        }
    }

    fn record_callee_instances(&mut self, callee: ExprId, live: &BTreeMap<String, u64>) {
        let arena = &self.module.arena;
        let mut callee_peak: BTreeMap<String, u64> = BTreeMap::new();
        let mut consider = |name: &str| {
            if let Some(&v) = self.name_to_idx.get(name) {
                let next_c = self.scc_of[v];
                if self.current_scc != Some(next_c) {
                    for (reg, &cnt) in &self.best_region_instances[next_c] {
                        let entry = callee_peak.entry(reg.clone()).or_insert(0);
                        *entry = (*entry).max(cnt);
                    }
                }
            }
        };
        match arena.expr(callee) {
            Expr::Ident(name) => consider(arena.text.resolve(*name)),
            Expr::Field { base, field } => {
                let method = arena.text.resolve(*field);
                if let Expr::Ident(ty) = arena.expr(*base) {
                    let full = format!("{}.{}", arena.text.resolve(*ty), method);
                    consider(&full);
                }
                for name in self.names {
                    if name.rsplit_once('.').is_some_and(|(_, m)| m == method) {
                        consider(name);
                    }
                }
            }
            _ => {}
        }
        for (reg, c_cnt) in callee_peak {
            let combined = live.get(&reg).copied().unwrap_or(0).saturating_add(c_cnt);
            let entry = self.peak.entry(reg).or_insert(0);
            *entry = (*entry).max(combined);
        }
    }

    fn expr(&mut self, id: ExprId, live: &BTreeMap<String, u64>, ignore_top_init: bool) {
        let arena = &self.module.arena;
        if !ignore_top_init {
            if let Some(reg_name) = dekker_dir::extract_region_init_name(id, arena) {
                if self.dir.region_index.contains_key(reg_name) {
                    let combined = live.get(reg_name).copied().unwrap_or(0).saturating_add(1);
                    let entry = self.peak.entry(reg_name.to_string()).or_insert(0);
                    *entry = (*entry).max(combined);
                    return;
                }
            }
        }
        match arena.expr(id) {
            Expr::Call { callee, args } => {
                self.record_callee_instances(*callee, live);
                self.expr(*callee, live, false);
                for &arg in args {
                    self.expr(arg, live, false);
                }
            }
            Expr::Field { base, .. }
            | Expr::OptionalField { base, .. }
            | Expr::NumericConversion { receiver: base, .. }
            | Expr::Grouped(base)
            | Expr::Ref(base)
            | Expr::Move(base)
            | Expr::Try(base)
            | Expr::ErrVal(base)
            | Expr::OkVal(Some(base))
            | Expr::Unary { rhs: base, .. }
            | Expr::IsPattern {
                scrutinee: base, ..
            } => self.expr(*base, live, false),
            Expr::BitIndex { base, bit } => {
                self.expr(*base, live, false);
                self.expr(*bit, live, false);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.expr(*base, live, false);
                self.expr(*hi, live, false);
                self.expr(*lo, live, false);
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.expr(*lhs, live, false);
                self.expr(*rhs, live, false);
            }
            Expr::StructLit { fields, .. } => {
                for &(_, value) in fields {
                    self.expr(value, live, false);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.expr(*scrutinee, live, false);
                for arm in arms {
                    if let dekker_front::ast::SwitchPattern::Expr(pattern) = arm.pattern {
                        self.expr(pattern, live, false);
                    }
                    self.expr(arm.value, live, false);
                }
            }
            Expr::Query { source, stages } => {
                self.expr(*source, live, false);
                for stage in stages {
                    if let Some(rhs) = stage.rhs_region {
                        self.expr(rhs, live, false);
                    }
                    self.expr(stage.lambda_body, live, false);
                }
            }
            Expr::InterpStr(parts) => {
                for part in parts {
                    if let dekker_front::ast::InterpPart::Expr(e) = part {
                        self.expr(*e, live, false);
                    }
                }
            }
            Expr::Lambda { body, .. } => match body {
                dekker_front::ast::LambdaBody::Expr(e) => self.expr(*e, live, false),
                dekker_front::ast::LambdaBody::Block(stmts) => self.stmts(stmts, live),
            },
            _ => {}
        }
    }

    fn stmts(&mut self, stmts: &[StmtId], base_live: &BTreeMap<String, u64>) {
        let mut live = base_live.clone();
        self.record_live(&live);
        for &sid in stmts {
            if self.module.arena.ghost_stmts.contains(&sid) {
                continue;
            }
            match self.module.arena.stmt(sid) {
                Stmt::VarDecl { init, .. } => {
                    if let Some(reg_name) =
                        dekker_dir::extract_region_init_name(*init, &self.module.arena)
                    {
                        if self.dir.region_index.contains_key(reg_name) {
                            self.expr(*init, &live, true);
                            if !self.dir.stack_promoted_locals.contains_key(&sid) {
                                let entry = live.entry(reg_name.to_string()).or_insert(0);
                                *entry = entry.saturating_add(1);
                                self.record_live(&live);
                            }
                            continue;
                        }
                    }
                    self.expr(*init, &live, false);
                }
                Stmt::Assign { target, value, .. } => {
                    self.expr(*target, &live, false);
                    self.expr(*value, &live, false);
                }
                Stmt::ExprStmt(expr) | Stmt::Return(Some(expr)) => {
                    self.expr(*expr, &live, false);
                }
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                } => {
                    if self.module.arena.comptime_if_stmts.contains(&sid) {
                        let selected = self
                            .dir
                            .comptime_branches
                            .get(&sid)
                            .copied()
                            .unwrap_or(false);
                        self.stmts(if selected { then_body } else { else_body }, &live);
                    } else {
                        self.expr(*cond, &live, false);
                        self.stmts(then_body, &live);
                        self.stmts(else_body, &live);
                    }
                }
                Stmt::With {
                    init,
                    body,
                    else_body,
                    ..
                } => {
                    if let Some(reg_name) =
                        dekker_dir::extract_region_init_name(*init, &self.module.arena)
                    {
                        if self.dir.region_index.contains_key(reg_name) {
                            self.expr(*init, &live, true);
                            let mut with_live = live.clone();
                            let entry = with_live.entry(reg_name.to_string()).or_insert(0);
                            *entry = entry.saturating_add(1);
                            self.record_live(&with_live);
                            self.stmts(body, &with_live);
                            self.stmts(else_body, &live);
                            continue;
                        }
                    }
                    self.expr(*init, &live, false);
                    self.stmts(body, &live);
                    self.stmts(else_body, &live);
                }
                Stmt::Switch { scrutinee, arms } => {
                    self.expr(*scrutinee, &live, false);
                    for arm in arms {
                        if let dekker_front::ast::SwitchPattern::Expr(pattern) = arm.pattern {
                            self.expr(pattern, &live, false);
                        }
                        self.stmts(&arm.body, &live);
                    }
                }
                Stmt::While { cond, body } => {
                    self.expr(*cond, &live, false);
                    self.stmts(body, &live);
                }
                Stmt::For {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    let mut for_live = live.clone();
                    if let Some(init_stmt) = init {
                        if let Stmt::VarDecl { init: init_e, .. } =
                            self.module.arena.stmt(*init_stmt)
                        {
                            if let Some(reg_name) =
                                dekker_dir::extract_region_init_name(*init_e, &self.module.arena)
                            {
                                if self.dir.region_index.contains_key(reg_name)
                                    && !self.dir.stack_promoted_locals.contains_key(init_stmt)
                                {
                                    self.expr(*init_e, &for_live, true);
                                    let entry = for_live.entry(reg_name.to_string()).or_insert(0);
                                    *entry = entry.saturating_add(1);
                                    self.record_live(&for_live);
                                } else {
                                    self.expr(*init_e, &for_live, false);
                                }
                            } else {
                                self.stmts(&[*init_stmt], &for_live);
                            }
                        } else {
                            self.stmts(&[*init_stmt], &for_live);
                        }
                    }
                    if let Some(cond_expr) = cond {
                        self.expr(*cond_expr, &for_live, false);
                    }
                    if let Some(step_stmt) = step {
                        self.stmts(&[*step_stmt], &for_live);
                    }
                    self.stmts(body, &for_live);
                }
                Stmt::ForRange {
                    start, end, body, ..
                } => {
                    self.expr(*start, &live, false);
                    self.expr(*end, &live, false);
                    self.stmts(body, &live);
                }
                Stmt::Foreach {
                    region_expr, body, ..
                }
                | Stmt::Snapshot { region_expr, body } => {
                    self.expr(*region_expr, &live, false);
                    self.stmts(body, &live);
                }
                Stmt::Defer { body } => {
                    self.stmts(body, &live);
                }
                Stmt::Parallel(body) => {
                    let mut branches_sum: BTreeMap<String, u64> = BTreeMap::new();
                    for &branch_sid in body {
                        if self.module.arena.ghost_stmts.contains(&branch_sid) {
                            continue;
                        }
                        let mut child = RegionInstanceWalker {
                            module: self.module,
                            dir: self.dir,
                            names: self.names,
                            name_to_idx: self.name_to_idx,
                            scc_of: self.scc_of,
                            best_region_instances: self.best_region_instances,
                            current_scc: self.current_scc,
                            peak: BTreeMap::new(),
                        };
                        let empty = BTreeMap::new();
                        child.stmts(&[branch_sid], &empty);
                        for (reg, cnt) in child.peak {
                            let entry = branches_sum.entry(reg).or_insert(0);
                            *entry = entry.saturating_add(cnt);
                        }
                    }
                    for (reg, sum_cnt) in branches_sum {
                        let combined = live.get(&reg).copied().unwrap_or(0).saturating_add(sum_cnt);
                        let entry = self.peak.entry(reg).or_insert(0);
                        *entry = (*entry).max(combined);
                    }
                }
                Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
            }
        }
    }
}

fn bck_type_str_size(
    raw: &str,
    module: &Module,
    dir: &DirModule,
    visiting: &mut BTreeSet<String>,
) -> u64 {
    let mut s = raw.trim();
    while let Some(rest) = s
        .strip_prefix("iso ")
        .or_else(|| s.strip_prefix("mut "))
        .or_else(|| s.strip_prefix("val "))
        .or_else(|| s.strip_prefix("secret "))
    {
        s = rest.trim();
    }
    let head = s
        .split(|c: char| c.is_ascii_whitespace() || c == '@' || c == '[' || c == '?')
        .next()
        .unwrap_or("")
        .trim();
    match head {
        "unit" | "void" => 0,
        "bool" | "i8" | "u8" | "byte" => 1,
        "i16" | "u16" => 2,
        "i32" | "u32" | "f32" => 4,
        "i64" | "u64" | "f64" | "usize" | "isize" | "Link" => 8,
        "Text" | "Slice" => 16,
        name if dir.struct_index.contains_key(name) && visiting.insert(name.to_string()) => {
            let sum = module.structs[dir.struct_index[name]]
                .fields
                .iter()
                .fold(0u64, |acc, field| {
                    acc.saturating_add(type_size(&field.ty, module, dir, visiting))
                });
            visiting.remove(name);
            align(sum, 8).max(8)
        }
        name if dir.enum_index.contains_key(name) => {
            match module.enums[dir.enum_index[name]].backing_ty.as_deref() {
                Some("i8" | "u8") => 1,
                Some("i16" | "u16") => 2,
                Some("i64" | "u64") => 8,
                _ => 4,
            }
        }
        name => {
            if let Some(alias) = module.type_aliases.iter().find(|a| a.name == name) {
                if visiting.insert(name.to_string()) {
                    let sz = type_size(&alias.base_ty, module, dir, visiting);
                    visiting.remove(name);
                    return sz;
                }
            }
            8
        }
    }
}

fn bck_type_args_for_var<'a>(sid: StmtId, ty: &'a TypeRef, module: &'a Module) -> Vec<String> {
    if let Some(meta) = module.arena.bck_local_meta.get(&sid) {
        if !meta.type_args.is_empty() {
            return meta.type_args.clone();
        }
    }
    if let Some(meta) = module
        .arena
        .bck_type_meta_by_span
        .get(&(ty.span.start, ty.span.end))
    {
        if !meta.type_args.is_empty() {
            return meta.type_args.clone();
        }
    }
    if let Some(unit) = &ty.unit {
        return unit.split(',').map(|p| p.trim().to_string()).collect();
    }
    Vec::new()
}

fn bck_fixed_slab_and_ring_for_vardecl(
    sid: StmtId,
    ty: Option<&TypeRef>,
    init: ExprId,
    module: &Module,
    dir: &DirModule,
) -> (u64, u64) {
    let arena = &module.arena;
    let mut cur = init;
    while let Expr::Grouped(inner) = arena.expr(cur) {
        cur = *inner;
    }
    let init_is_columnar_new = if let Expr::Call { callee, .. } = arena.expr(cur) {
        let mut cu = *callee;
        while let Expr::Grouped(inner) = arena.expr(cu) {
            cu = *inner;
        }
        matches!(
            arena.expr(cu),
            Expr::GenericInst { name, type_args }
                if arena.text.resolve(*name) == "columnar_new" && type_args.len() < 2
        ) || matches!(
            arena.expr(cu),
            Expr::Ident(name) if arena.text.resolve(*name) == "columnar_new"
        )
    } else {
        false
    };
    if let Some(t) = ty {
        let base = unwrap_alias_type_ref(t, &dir.type_aliases);
        let args = bck_type_args_for_var(sid, &base, module);
        if !args.is_empty() {
            let cap_opt = if args.len() >= 2 {
                let cap_raw = args[1].split('@').next().unwrap_or(&args[1]);
                parse_channel_cap(cap_raw, dir)
            } else if matches!(
                base.name.as_str(),
                "SpscRing" | "topology" | "Topology" | "SealedPool"
            ) || (base.name == "Columnar" && !init_is_columnar_new)
            {
                Some(DEFAULT_BCK_COLUMNAR_CAP)
            } else {
                None
            };
            if let Some(cap) = cap_opt {
                let elem_sz = bck_type_str_size(&args[0], module, dir, &mut BTreeSet::new()).max(1);
                match base.name.as_str() {
                    "SpscRing" => {
                        let bytes = align(cap.saturating_mul(elem_sz).saturating_add(24), 8);
                        return (0, bytes);
                    }
                    "Columnar" => {
                        let bytes = align(cap.saturating_mul(elem_sz).saturating_add(8), 8);
                        return (bytes, 0);
                    }
                    "topology" | "Topology" | "SealedPool" => {
                        let bytes = align(
                            cap.saturating_mul(elem_sz.saturating_add(5))
                                .saturating_add(4),
                            8,
                        );
                        return (bytes, 0);
                    }
                    _ => {}
                }
            }
        }
    }
    if let Expr::Call { callee, .. } = arena.expr(cur) {
        let mut cu = *callee;
        while let Expr::Grouped(inner) = arena.expr(cu) {
            cu = *inner;
        }
        if let Expr::GenericInst { name, type_args } = arena.expr(cu) {
            if !type_args.is_empty() {
                let gname = arena.text.resolve(*name);
                let cap_opt = if type_args.len() >= 2 {
                    let cap_raw = type_args[1].split('@').next().unwrap_or(&type_args[1]);
                    parse_channel_cap(cap_raw, dir)
                } else if matches!(
                    gname,
                    "spsc_ring"
                        | "spsc_ring_new"
                        | "spsc_new"
                        | "ring_new"
                        | "SpscRing"
                        | "columnar_fixed"
                        | "topology"
                        | "Topology"
                        | "topology_new"
                        | "pool"
                        | "pool_new"
                        | "sealed_pool"
                ) {
                    Some(DEFAULT_BCK_COLUMNAR_CAP)
                } else {
                    None
                };
                if let Some(cap) = cap_opt {
                    let elem_sz =
                        bck_type_str_size(&type_args[0], module, dir, &mut BTreeSet::new()).max(1);
                    match gname {
                        "spsc_ring" | "spsc_ring_new" | "spsc_new" | "ring_new" | "SpscRing" => {
                            let bytes = align(cap.saturating_mul(elem_sz).saturating_add(24), 8);
                            return (0, bytes);
                        }
                        "columnar_fixed" | "columnar_new" => {
                            let bytes = align(cap.saturating_mul(elem_sz).saturating_add(8), 8);
                            return (bytes, 0);
                        }
                        "topology" | "Topology" | "topology_new" | "pool" | "pool_new"
                        | "sealed_pool" => {
                            let bytes = align(
                                cap.saturating_mul(elem_sz.saturating_add(5))
                                    .saturating_add(4),
                                8,
                            );
                            return (bytes, 0);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    (0, 0)
}

fn scan_stmts_for_bck_slabs(stmts: &[StmtId], module: &Module, dir: &DirModule) -> (u64, u64) {
    let arena = &module.arena;
    let mut slabs = 0u64;
    let mut rings = 0u64;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, init, .. } => {
                let (s, r) =
                    bck_fixed_slab_and_ring_for_vardecl(sid, ty.as_ref(), *init, module, dir);
                slabs = slabs.saturating_add(s);
                rings = rings.saturating_add(r);
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = dir.comptime_branches.get(&sid).copied().unwrap_or(false);
                    let (s, r) = scan_stmts_for_bck_slabs(
                        if selected { then_body } else { else_body },
                        module,
                        dir,
                    );
                    slabs = slabs.saturating_add(s);
                    rings = rings.saturating_add(r);
                } else {
                    let (s1, r1) = scan_stmts_for_bck_slabs(then_body, module, dir);
                    let (s2, r2) = scan_stmts_for_bck_slabs(else_body, module, dir);
                    slabs = slabs.saturating_add(s1).saturating_add(s2);
                    rings = rings.saturating_add(r1).saturating_add(r2);
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                let (s1, r1) = scan_stmts_for_bck_slabs(body, module, dir);
                let (s2, r2) = scan_stmts_for_bck_slabs(else_body, module, dir);
                slabs = slabs.saturating_add(s1).saturating_add(s2);
                rings = rings.saturating_add(r1).saturating_add(r2);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    let (s, r) = scan_stmts_for_bck_slabs(&arm.body, module, dir);
                    slabs = slabs.saturating_add(s);
                    rings = rings.saturating_add(r);
                }
            }
            Stmt::For { init, body, .. } => {
                if let Some(i) = init {
                    let (s, r) = scan_stmts_for_bck_slabs(&[*i], module, dir);
                    slabs = slabs.saturating_add(s);
                    rings = rings.saturating_add(r);
                }
                let (s, r) = scan_stmts_for_bck_slabs(body, module, dir);
                slabs = slabs.saturating_add(s);
                rings = rings.saturating_add(r);
            }
            Stmt::While { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body) => {
                let (s, r) = scan_stmts_for_bck_slabs(body, module, dir);
                slabs = slabs.saturating_add(s);
                rings = rings.saturating_add(r);
            }
            Stmt::GhostBlock(_)
            | Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Return(_)
            | Stmt::Break
            | Stmt::Continue => {}
        }
    }
    (slabs, rings)
}

fn collect_bck_slab_and_ring_bytes(module: &Module, dir: &DirModule) -> (u64, u64) {
    if module.syntax_style != SyntaxStyle::Clean {
        return (0, 0);
    }
    let mut slabs = 0u64;
    let mut rings = 0u64;
    for func in module.functions.iter().chain(module.lattices.iter()) {
        if func.is_ghost {
            continue;
        }
        if let FnBody::Block(stmts) = &func.body {
            let (s, r) = scan_stmts_for_bck_slabs(stmts, module, dir);
            slabs = slabs.saturating_add(s);
            rings = rings.saturating_add(r);
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            if let FnBody::Block(stmts) = &method.body {
                let (s, r) = scan_stmts_for_bck_slabs(stmts, module, dir);
                slabs = slabs.saturating_add(s);
                rings = rings.saturating_add(r);
            }
        }
    }
    for pipe in &module.pipelines {
        let (s, r) = scan_stmts_for_bck_slabs(&pipe.steps, module, dir);
        slabs = slabs.saturating_add(s);
        rings = rings.saturating_add(r);
    }
    if !module.top_stmts.is_empty() {
        let (s, r) = scan_stmts_for_bck_slabs(&module.top_stmts, module, dir);
        slabs = slabs.saturating_add(s);
        rings = rings.saturating_add(r);
    }
    (slabs, rings)
}

pub(crate) fn analyze(module: &Module, dir: &DirModule) -> Analysis {
    let functions: BTreeMap<String, _> = module
        .functions
        .iter()
        .filter(|f| !f.is_ghost)
        .map(|f| (f.name.clone(), f))
        .chain(module.implements.iter().flat_map(|imp| {
            imp.methods
                .iter()
                .filter(|f| !f.is_ghost)
                .map(move |f| (format!("{}.{}", imp.target_ty, f.name), f))
        }))
        .collect();
    let names = functions.keys().cloned().collect();
    let mut frames = BTreeMap::new();
    let mut edges = BTreeMap::new();
    for (name, func) in &functions {
        let mut walker = Walker {
            module,
            dir,
            names: &names,
            calls: BTreeSet::new(),
            local_bytes: 0,
        };
        if let FnBody::Block(body) = &func.body {
            walker.stmts(body);
        }
        let params = func
            .params
            .iter()
            .fold(0u64, |n, p| n.saturating_add(size_of(&p.ty, module, dir)));
        frames.insert(
            name.clone(),
            align(
                64u64
                    .saturating_add(params)
                    .saturating_add(walker.local_bytes),
                16,
            ),
        );
        edges.insert(name.clone(), walker.calls);
    }

    let node_names: Vec<String> = functions.keys().cloned().collect();
    let name_to_idx: BTreeMap<&str, usize> = node_names
        .iter()
        .enumerate()
        .map(|(idx, name)| (name.as_str(), idx))
        .collect();
    let adj: Vec<Vec<usize>> = node_names
        .iter()
        .map(|name| {
            edges[name]
                .iter()
                .filter_map(|callee| name_to_idx.get(callee.as_str()).copied())
                .collect()
        })
        .collect();

    let (sccs, scc_of) = tarjan_scc(&adj);
    let mut recursive = BTreeSet::new();
    for component in &sccs {
        if component.len() > 1 {
            for &u in component {
                recursive.insert(node_names[u].clone());
            }
        } else if let Some(&u) = component.first() {
            if adj[u].binary_search(&u).is_ok() {
                recursive.insert(node_names[u].clone());
            }
        }
    }

    let scc_count = sccs.len();
    let scc_weight: Vec<u64> = sccs
        .iter()
        .map(|component| {
            component
                .iter()
                .fold(0u64, |acc, &u| acc.saturating_add(frames[&node_names[u]]))
        })
        .collect();
    let mut dag_edges: Vec<Vec<usize>> = vec![Vec::new(); scc_count];
    for (u, callees) in adj.iter().enumerate() {
        let cu = scc_of[u];
        for &v in callees {
            let cv = scc_of[v];
            if cu != cv {
                dag_edges[cu].push(cv);
            }
        }
    }
    for edges_out in &mut dag_edges {
        edges_out.sort_unstable_by_key(|&next_c| sccs[next_c][0]);
        edges_out.dedup();
    }

    // Tarjan's algorithm emits SCCs in reverse topological order (sinks first),
    // so every condensation edge `c -> next_c` satisfies `next_c < c`.
    let mut best_cost = vec![0u64; scc_count];
    let mut best_next: Vec<Option<usize>> = vec![None; scc_count];
    for c in 0..scc_count {
        let mut child_cost = 0u64;
        let mut child_next = None;
        for &next_c in &dag_edges[c] {
            if best_cost[next_c] > child_cost {
                child_cost = best_cost[next_c];
                child_next = Some(next_c);
            }
        }
        best_cost[c] = scc_weight[c].saturating_add(child_cost);
        best_next[c] = child_next;
    }

    // Call-DAG reverse-topological DP for lexical nested `Arena.Scratch`, `.bck` scratch
    // allocations, concurrent `parallel { ... }` blocks, and simultaneous live `Region.Init()` instances.
    let mut best_scratch = vec![0u64; scc_count];
    let mut best_region_instances: Vec<BTreeMap<String, u64>> = vec![BTreeMap::new(); scc_count];
    let mut unbounded_scratch_set: BTreeSet<String> = BTreeSet::new();
    for c in 0..scc_count {
        let component = &sccs[c];
        let mut scc_scratch_sum = 0u64;
        let mut scc_region_sum: BTreeMap<String, u64> = BTreeMap::new();
        for &u in component {
            let uname = &node_names[u];
            let func = functions[uname];
            let mut const_env = dir.const_values.clone();
            for p in &func.params {
                const_env.remove(&p.name);
            }
            let mut sw = ScratchWalker {
                module,
                dir,
                names: &names,
                name_to_idx: &name_to_idx,
                scc_of: &scc_of,
                best_scratch: &best_scratch,
                current_scc: Some(c),
                const_env,
                local_peak: 0,
                has_unbounded_scratch: false,
            };
            let mut rw = RegionInstanceWalker {
                module,
                dir,
                names: &names,
                name_to_idx: &name_to_idx,
                scc_of: &scc_of,
                best_region_instances: &best_region_instances,
                current_scc: Some(c),
                peak: BTreeMap::new(),
            };
            if let FnBody::Block(body) = &func.body {
                sw.stmts(body, 0);
                let empty = BTreeMap::new();
                rw.stmts(body, &empty);
            }
            if module.syntax_style == SyntaxStyle::Clean {
                if let Some(ms) = module
                    .arena
                    .bck_fn_meta
                    .get(uname)
                    .and_then(|m| m.max_scratch)
                {
                    sw.local_peak = sw.local_peak.max(ms);
                }
            }
            if sw.has_unbounded_scratch {
                unbounded_scratch_set.insert(uname.clone());
            }
            if component.len() == 1 {
                scc_scratch_sum = sw.local_peak;
                scc_region_sum = rw.peak;
            } else {
                scc_scratch_sum = scc_scratch_sum.saturating_add(sw.local_peak);
                for (reg, cnt) in rw.peak {
                    let entry = scc_region_sum.entry(reg).or_insert(0);
                    *entry = entry.saturating_add(cnt);
                }
            }
        }
        best_scratch[c] = scc_scratch_sum;
        best_region_instances[c] = scc_region_sum;
    }

    let mut peak_scratch_arena_bytes = best_scratch.iter().copied().max().unwrap_or(0);
    let mut max_region_instances: BTreeMap<String, u64> = BTreeMap::new();
    for map in &best_region_instances {
        for (reg, &cnt) in map {
            let entry = max_region_instances.entry(reg.clone()).or_insert(0);
            *entry = (*entry).max(cnt);
        }
    }
    for pipe in &module.pipelines {
        let mut const_env = dir.const_values.clone();
        for p in &pipe.params {
            const_env.remove(&p.name);
        }
        let mut sw = ScratchWalker {
            module,
            dir,
            names: &names,
            name_to_idx: &name_to_idx,
            scc_of: &scc_of,
            best_scratch: &best_scratch,
            current_scc: None,
            const_env,
            local_peak: 0,
            has_unbounded_scratch: false,
        };
        sw.stmts(&pipe.steps, 0);
        peak_scratch_arena_bytes = peak_scratch_arena_bytes.max(sw.local_peak);
        if sw.has_unbounded_scratch {
            unbounded_scratch_set.insert(pipe.name.clone());
        }
        let mut rw = RegionInstanceWalker {
            module,
            dir,
            names: &names,
            name_to_idx: &name_to_idx,
            scc_of: &scc_of,
            best_region_instances: &best_region_instances,
            current_scc: None,
            peak: BTreeMap::new(),
        };
        let empty = BTreeMap::new();
        rw.stmts(&pipe.steps, &empty);
        for (reg, cnt) in rw.peak {
            let entry = max_region_instances.entry(reg).or_insert(0);
            *entry = (*entry).max(cnt);
        }
    }
    if !module.top_stmts.is_empty() {
        let mut sw = ScratchWalker {
            module,
            dir,
            names: &names,
            name_to_idx: &name_to_idx,
            scc_of: &scc_of,
            best_scratch: &best_scratch,
            current_scc: None,
            const_env: dir.const_values.clone(),
            local_peak: 0,
            has_unbounded_scratch: false,
        };
        sw.stmts(&module.top_stmts, 0);
        peak_scratch_arena_bytes = peak_scratch_arena_bytes.max(sw.local_peak);
        if sw.has_unbounded_scratch {
            unbounded_scratch_set.insert(if module.namespace.is_empty() {
                "module".to_string()
            } else {
                module.namespace.clone()
            });
        }
        let mut rw = RegionInstanceWalker {
            module,
            dir,
            names: &names,
            name_to_idx: &name_to_idx,
            scc_of: &scc_of,
            best_region_instances: &best_region_instances,
            current_scc: None,
            peak: BTreeMap::new(),
        };
        let empty = BTreeMap::new();
        rw.stmts(&module.top_stmts, &empty);
        for (reg, cnt) in rw.peak {
            let entry = max_region_instances.entry(reg).or_insert(0);
            *entry = (*entry).max(cnt);
        }
    }

    let mut scc_order: Vec<usize> = (0..scc_count).collect();
    scc_order.sort_unstable_by_key(|&c| sccs[c][0]);
    let mut best_total = 0u64;
    let mut best_start = None;
    for c in scc_order {
        if best_cost[c] > best_total {
            best_total = best_cost[c];
            best_start = Some(c);
        }
    }
    let mut peak_chain = Vec::new();
    let mut cur = best_start;
    while let Some(c) = cur {
        for &u in &sccs[c] {
            peak_chain.push(node_names[u].clone());
        }
        cur = best_next[c];
    }
    let best = (best_total, peak_chain);
    let (promoted_inits, non_promoted_inits) = collect_region_init_usage(module, dir);
    let mut unbounded_resizable_set = BTreeSet::new();
    let mut dir_region_bytes = 0u64;
    let mut dir_wcmc_region_bytes = 0u64;
    for region in &dir.regions {
        if region.is_resizable && region.resizable_max_capacity.is_none() {
            unbounded_resizable_set.insert(region.name.clone());
        }
        if !region.is_static
            && promoted_inits.contains(&region.name)
            && !non_promoted_inits.contains(&region.name)
        {
            continue;
        }
        let base_cap = u64::from(region.capacity);
        let wcmc_cap = if region.is_resizable {
            u64::from(
                region
                    .resizable_max_capacity
                    .unwrap_or(region.capacity)
                    .max(region.capacity),
            )
        } else {
            base_cap
        };
        let instances = if region.is_static {
            1
        } else {
            max_region_instances
                .get(&region.name)
                .copied()
                .unwrap_or(0)
                .max(1)
        };
        dir_region_bytes = dir_region_bytes
            .saturating_add(region_bytes_for_capacity(region, base_cap, module, dir));
        dir_wcmc_region_bytes = dir_wcmc_region_bytes.saturating_add(
            region_bytes_for_capacity(region, wcmc_cap, module, dir).saturating_mul(instances),
        );
    }
    let (bck_slab_bytes, bck_spsc_ring_bytes) = collect_bck_slab_and_ring_bytes(module, dir);
    let total_region_bytes = dir_region_bytes.saturating_add(bck_slab_bytes);
    let wcmc_region_bytes = dir_wcmc_region_bytes.saturating_add(bck_slab_bytes);
    let total_scratch_arena_bytes = module.arena.exprs.iter().fold(0u64, |sum, expr| {
        if let Expr::Call { callee, args } = expr {
            if is_scratch(module, *callee) {
                return sum.saturating_add(
                    args.first()
                        .and_then(|id| scratch_bytes_with_dir(module, dir, *id))
                        .unwrap_or(0),
                );
            }
        }
        sum
    });
    let total_channel_vm_bytes =
        collect_channel_vm_bytes(module, dir).saturating_add(bck_spsc_ring_bytes);
    let overlay_saved_bytes = dir.pipelines.iter().fold(0u64, |sum, pipe| {
        pipe.overlay_groups
            .iter()
            .fold(sum, |acc, g| acc.saturating_add(g.saved_bytes))
    });
    let total_memory_bytes = best
        .0
        .saturating_add(total_region_bytes)
        .saturating_add(total_scratch_arena_bytes)
        .saturating_add(total_channel_vm_bytes);
    Analysis {
        report: MemoryBudgetReport {
            peak_stack_bytes: best.0,
            peak_stack_fn: best.1.first().cloned(),
            max_stack_limit: dir.policy.max_stack_bytes,
            max_memory_limit: dir.policy.max_memory_bytes,
            has_recursion: !recursive.is_empty(),
            recursive_functions: recursive.into_iter().collect(),
            total_region_bytes,
            total_scratch_arena_bytes,
            peak_scratch_arena_bytes,
            total_channel_vm_bytes,
            overlay_saved_bytes,
            total_memory_bytes,
            unbounded_resizable_regions: unbounded_resizable_set.into_iter().collect(),
            unbounded_scratch_sites: unbounded_scratch_set.into_iter().collect(),
        },
        peak_chain: best.1,
        frames,
        wcmc_region_bytes,
    }
}

fn parse_channel_cap(raw: &str, dir: &DirModule) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed.replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        if let Ok(v) = u64::from_str_radix(hex, 16) {
            return Some(v);
        }
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        if let Ok(v) = u64::from_str_radix(bin, 2) {
            return Some(v);
        }
    } else if let Ok(v) = clean.parse::<u64>() {
        return Some(v);
    }
    match dir.const_values.get(trimmed) {
        Some(dekker_dir::comptime::ConstValue::Int(n)) if *n > 0 => u64::try_from(*n).ok(),
        _ => None,
    }
}

fn extract_channel_init_cap(id: ExprId, module: &Module, dir: &DirModule) -> Option<u64> {
    let arena = &module.arena;
    let mut cur = id;
    while let Expr::Grouped(inner) = arena.expr(cur) {
        cur = *inner;
    }
    if let Some(ty) = dir.expr_types.get(&cur) {
        let base = unwrap_alias_type_ref(ty, &dir.type_aliases);
        if let Some((_, raw_cap)) = base.split_channel() {
            if let Some(cap) = parse_channel_cap(raw_cap, dir) {
                return Some(cap);
            }
        }
    }
    if let Expr::Call { callee, .. } = arena.expr(cur) {
        let mut cu = *callee;
        while let Expr::Grouped(inner) = arena.expr(cu) {
            cu = *inner;
        }
        if let Expr::Field { base, field } = arena.expr(cu) {
            if arena.text.resolve(*field) == "Init" {
                let mut bu = *base;
                while let Expr::Grouped(inner) = arena.expr(bu) {
                    bu = *inner;
                }
                if let Expr::GenericInst { name, type_args } = arena.expr(bu) {
                    if arena.text.resolve(*name) == "Channel" && type_args.len() >= 2 {
                        return parse_channel_cap(&type_args[1], dir);
                    }
                }
                if let Expr::Ident(alias_sym) = arena.expr(bu) {
                    let alias_name = arena.text.resolve(*alias_sym);
                    if let Some(alias) = module.type_aliases.iter().find(|a| a.name == alias_name) {
                        let resolved = unwrap_alias_type_ref(&alias.base_ty, &dir.type_aliases);
                        if let Some((_, raw_cap)) = resolved.split_channel() {
                            return parse_channel_cap(raw_cap, dir);
                        }
                    }
                }
            }
        }
    }
    None
}

fn channel_vm_reservation_bytes(cap: u64) -> u64 {
    if cap == 0 {
        return 0;
    }
    (2u64 * 4096u64).saturating_add(align(cap.saturating_mul(64), 4096))
}

fn scan_stmts_for_channel_vm_bytes(stmts: &[StmtId], module: &Module, dir: &DirModule) -> u64 {
    let arena = &module.arena;
    let mut total = 0u64;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, init, .. } => {
                let cap = ty
                    .as_ref()
                    .and_then(|t| {
                        let base = unwrap_alias_type_ref(t, &dir.type_aliases);
                        base.split_channel()
                            .and_then(|(_, raw)| parse_channel_cap(raw, dir))
                    })
                    .or_else(|| extract_channel_init_cap(*init, module, dir));
                if let Some(c) = cap {
                    total = total.saturating_add(channel_vm_reservation_bytes(c));
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = dir.comptime_branches.get(&sid).copied().unwrap_or(false);
                    total = total.saturating_add(scan_stmts_for_channel_vm_bytes(
                        if selected { then_body } else { else_body },
                        module,
                        dir,
                    ));
                } else {
                    total = total
                        .saturating_add(scan_stmts_for_channel_vm_bytes(then_body, module, dir));
                    total = total
                        .saturating_add(scan_stmts_for_channel_vm_bytes(else_body, module, dir));
                }
            }
            Stmt::With {
                body, else_body, ..
            } => {
                total = total.saturating_add(scan_stmts_for_channel_vm_bytes(body, module, dir));
                total =
                    total.saturating_add(scan_stmts_for_channel_vm_bytes(else_body, module, dir));
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    total = total
                        .saturating_add(scan_stmts_for_channel_vm_bytes(&arm.body, module, dir));
                }
            }
            Stmt::For { init, body, .. } => {
                if let Some(i) = init {
                    total =
                        total.saturating_add(scan_stmts_for_channel_vm_bytes(&[*i], module, dir));
                }
                total = total.saturating_add(scan_stmts_for_channel_vm_bytes(body, module, dir));
            }
            Stmt::While { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body) => {
                total = total.saturating_add(scan_stmts_for_channel_vm_bytes(body, module, dir));
            }
            Stmt::GhostBlock(_)
            | Stmt::Assign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Return(_)
            | Stmt::Break
            | Stmt::Continue => {}
        }
    }
    total
}

fn collect_channel_vm_bytes(module: &Module, dir: &DirModule) -> u64 {
    let mut total = 0u64;
    for func in module.functions.iter().chain(module.lattices.iter()) {
        if func.is_ghost {
            continue;
        }
        if let FnBody::Block(stmts) = &func.body {
            total = total.saturating_add(scan_stmts_for_channel_vm_bytes(stmts, module, dir));
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            if let FnBody::Block(stmts) = &method.body {
                total = total.saturating_add(scan_stmts_for_channel_vm_bytes(stmts, module, dir));
            }
        }
    }
    for pipe in &module.pipelines {
        total = total.saturating_add(scan_stmts_for_channel_vm_bytes(&pipe.steps, module, dir));
    }
    total
}

fn collect_region_init_usage(
    module: &Module,
    dir: &DirModule,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut promoted = BTreeSet::new();
    let mut non_promoted = BTreeSet::new();
    for func in module.functions.iter().chain(module.lattices.iter()) {
        if func.is_ghost {
            continue;
        }
        if let FnBody::Block(stmts) = &func.body {
            scan_stmts_for_region_inits(stmts, module, dir, &mut promoted, &mut non_promoted);
        }
    }
    for imp in &module.implements {
        for method in &imp.methods {
            if method.is_ghost {
                continue;
            }
            if let FnBody::Block(stmts) = &method.body {
                scan_stmts_for_region_inits(stmts, module, dir, &mut promoted, &mut non_promoted);
            }
        }
    }
    for pipe in &module.pipelines {
        scan_stmts_for_region_inits(&pipe.steps, module, dir, &mut promoted, &mut non_promoted);
    }
    (promoted, non_promoted)
}

fn scan_stmts_for_region_inits(
    stmts: &[StmtId],
    module: &Module,
    dir: &DirModule,
    promoted: &mut BTreeSet<String>,
    non_promoted: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => {
                if let Some(reg_name) = dekker_dir::extract_region_init_name(*init, arena) {
                    if dir.region_index.contains_key(reg_name) {
                        if dir.stack_promoted_locals.contains_key(&sid) {
                            promoted.insert(reg_name.to_string());
                        } else {
                            non_promoted.insert(reg_name.to_string());
                        }
                        continue;
                    }
                }
                scan_expr_for_non_promoted_inits(*init, module, dir, non_promoted);
            }
            Stmt::Assign { target, value, .. } => {
                scan_expr_for_non_promoted_inits(*target, module, dir, non_promoted);
                scan_expr_for_non_promoted_inits(*value, module, dir, non_promoted);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                scan_expr_for_non_promoted_inits(*e, module, dir, non_promoted);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let selected = dir.comptime_branches.get(&sid).copied().unwrap_or(false);
                    scan_stmts_for_region_inits(
                        if selected { then_body } else { else_body },
                        module,
                        dir,
                        promoted,
                        non_promoted,
                    );
                } else {
                    scan_expr_for_non_promoted_inits(*cond, module, dir, non_promoted);
                    scan_stmts_for_region_inits(then_body, module, dir, promoted, non_promoted);
                    scan_stmts_for_region_inits(else_body, module, dir, promoted, non_promoted);
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                scan_expr_for_non_promoted_inits(*init, module, dir, non_promoted);
                scan_stmts_for_region_inits(body, module, dir, promoted, non_promoted);
                scan_stmts_for_region_inits(else_body, module, dir, promoted, non_promoted);
            }
            Stmt::Switch { scrutinee, arms } => {
                scan_expr_for_non_promoted_inits(*scrutinee, module, dir, non_promoted);
                for arm in arms {
                    if let dekker_front::ast::SwitchPattern::Expr(p) = arm.pattern {
                        scan_expr_for_non_promoted_inits(p, module, dir, non_promoted);
                    }
                    scan_stmts_for_region_inits(&arm.body, module, dir, promoted, non_promoted);
                }
            }
            Stmt::While { cond, body } => {
                scan_expr_for_non_promoted_inits(*cond, module, dir, non_promoted);
                scan_stmts_for_region_inits(body, module, dir, promoted, non_promoted);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    scan_stmts_for_region_inits(&[*i], module, dir, promoted, non_promoted);
                }
                if let Some(c) = cond {
                    scan_expr_for_non_promoted_inits(*c, module, dir, non_promoted);
                }
                if let Some(s) = step {
                    scan_stmts_for_region_inits(&[*s], module, dir, promoted, non_promoted);
                }
                scan_stmts_for_region_inits(body, module, dir, promoted, non_promoted);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                scan_expr_for_non_promoted_inits(*start, module, dir, non_promoted);
                scan_expr_for_non_promoted_inits(*end, module, dir, non_promoted);
                scan_stmts_for_region_inits(body, module, dir, promoted, non_promoted);
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                scan_expr_for_non_promoted_inits(*region_expr, module, dir, non_promoted);
                scan_stmts_for_region_inits(body, module, dir, promoted, non_promoted);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                scan_stmts_for_region_inits(body, module, dir, promoted, non_promoted);
            }
            Stmt::GhostBlock(_) | Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }
}

fn scan_expr_for_non_promoted_inits(
    id: ExprId,
    module: &Module,
    dir: &DirModule,
    non_promoted: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    if let Some(reg_name) = dekker_dir::extract_region_init_name(id, arena) {
        if dir.region_index.contains_key(reg_name) {
            non_promoted.insert(reg_name.to_string());
            return;
        }
    }
    match arena.expr(id) {
        Expr::Call { callee, args } => {
            scan_expr_for_non_promoted_inits(*callee, module, dir, non_promoted);
            for &arg in args {
                scan_expr_for_non_promoted_inits(arg, module, dir, non_promoted);
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::Try(base)
        | Expr::ErrVal(base)
        | Expr::OkVal(Some(base))
        | Expr::Unary { rhs: base, .. }
        | Expr::IsPattern {
            scrutinee: base, ..
        } => scan_expr_for_non_promoted_inits(*base, module, dir, non_promoted),
        Expr::BitIndex { base, bit } => {
            scan_expr_for_non_promoted_inits(*base, module, dir, non_promoted);
            scan_expr_for_non_promoted_inits(*bit, module, dir, non_promoted);
        }
        Expr::BitSlice { base, hi, lo } => {
            scan_expr_for_non_promoted_inits(*base, module, dir, non_promoted);
            scan_expr_for_non_promoted_inits(*hi, module, dir, non_promoted);
            scan_expr_for_non_promoted_inits(*lo, module, dir, non_promoted);
        }
        Expr::Binary { lhs, rhs, .. } => {
            scan_expr_for_non_promoted_inits(*lhs, module, dir, non_promoted);
            scan_expr_for_non_promoted_inits(*rhs, module, dir, non_promoted);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                scan_expr_for_non_promoted_inits(v, module, dir, non_promoted);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            scan_expr_for_non_promoted_inits(*scrutinee, module, dir, non_promoted);
            for arm in arms {
                if let dekker_front::ast::SwitchPattern::Expr(p) = arm.pattern {
                    scan_expr_for_non_promoted_inits(p, module, dir, non_promoted);
                }
                scan_expr_for_non_promoted_inits(arm.value, module, dir, non_promoted);
            }
        }
        Expr::Query { source, stages } => {
            scan_expr_for_non_promoted_inits(*source, module, dir, non_promoted);
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    scan_expr_for_non_promoted_inits(rhs, module, dir, non_promoted);
                }
                scan_expr_for_non_promoted_inits(st.lambda_body, module, dir, non_promoted);
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    scan_expr_for_non_promoted_inits(*e, module, dir, non_promoted);
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            dekker_front::ast::LambdaBody::Expr(e) => {
                scan_expr_for_non_promoted_inits(*e, module, dir, non_promoted);
            }
            dekker_front::ast::LambdaBody::Block(stmts) => {
                let mut ignored_promoted = BTreeSet::new();
                scan_stmts_for_region_inits(
                    stmts,
                    module,
                    dir,
                    &mut ignored_promoted,
                    non_promoted,
                );
                non_promoted.extend(ignored_promoted);
            }
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_dir::lower_to_dir;
    use dekker_front::{diag::DiagnosticBag, parser::parse_module};

    fn budget(source: &str) -> MemoryBudgetReport {
        let mut diagnostics = DiagnosticBag::new();
        let module = parse_module(source, &mut diagnostics);
        let dir = lower_to_dir(&module, &mut diagnostics);
        assert!(
            !diagnostics.has_errors(),
            "{}",
            diagnostics.to_human("budget.dk")
        );
        compute_memory_budget(&module, &dir)
    }

    #[test]
    fn stack_sizes_and_mutual_recursion_are_deterministic() {
        let report = budget(
            r#"
namespace Budget.Test;
struct Pair { u64 x; u8 y; }
void Leaf(Pair p) { u64 a = 0; }
void Middle() { Leaf(Pair { x = 0, y = 0 }); }
void Root() { Middle(); }
"#,
        );
        assert_eq!(report.peak_stack_bytes, 224);
        assert_eq!(report.peak_stack_fn.as_deref(), Some("Root"));
        assert!(!report.has_recursion);

        let report = budget(
            r#"
namespace Budget.Test;
void A() { B(); }
void B() { A(); }
void Caller() { A(); }
"#,
        );
        assert!(report.has_recursion);
        assert_eq!(report.recursive_functions, ["A", "B"]);
        assert_eq!(report.peak_stack_bytes, 192);
    }

    #[test]
    fn tmr_columns_metadata_and_scratch_are_counted() {
        let report = budget(
            r#"
namespace Budget.Test;
[Tmr] region Data[65] { u32 Value; u8 Flag; }
void Main() { using var scratch = Arena.Scratch(64.KB); }
"#,
        );
        assert_eq!(
            report.total_region_bytes,
            65 * (4 + 1) * 3 + 65 * 2 + 2 * 16
        );
        assert_eq!(report.total_scratch_arena_bytes, 65_536);
        assert_eq!(
            report.total_memory_bytes,
            report.peak_stack_bytes + report.total_region_bytes + 65_536
        );
    }

    #[test]
    fn diamond_dag_into_cycle_and_recursive_clique_are_polynomial() {
        use std::fmt::Write;
        use std::time::{Duration, Instant};

        // 35-function diamond DAG leading into a self-recursive cycle:
        // F0 -> F1, F2; F1 -> F2, F3; ...; F32 -> F33, Cycle; F33 -> Cycle; Cycle -> Cycle
        let mut dag_src = String::from("namespace Budget.Diamond;\n");
        for i in 0..32 {
            let _ = writeln!(dag_src, "void F{i}() {{ F{}(); F{}(); }}", i + 1, i + 2);
        }
        dag_src.push_str("void F32() { F33(); Cycle(); }\n");
        dag_src.push_str("void F33() { Cycle(); }\n");
        dag_src.push_str("void Cycle() { Cycle(); }\n");

        let mut diags = DiagnosticBag::new();
        let dag_mod = parse_module(&dag_src, &mut diags);
        let dag_dir = lower_to_dir(&dag_mod, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("diamond.dk"));

        let t0 = Instant::now();
        let dag_analysis = analyze(&dag_mod, &dag_dir);
        let dag_elapsed = t0.elapsed();
        assert!(
            dag_elapsed < Duration::from_millis(100),
            "diamond DAG analysis took too long: {dag_elapsed:?}"
        );
        assert!(dag_analysis.report.has_recursion);
        assert_eq!(dag_analysis.report.recursive_functions, ["Cycle"]);
        assert_eq!(dag_analysis.report.peak_stack_bytes, 35 * 64);
        assert_eq!(dag_analysis.report.peak_stack_fn.as_deref(), Some("F0"));

        // 20-function mutual-recursion clique (previously O(20!) simple paths)
        let mut clique_src = String::from("namespace Budget.Clique;\n");
        for i in 0..20 {
            let _ = write!(clique_src, "void C{i}() {{ ");
            for j in 0..20 {
                let _ = write!(clique_src, "C{j}(); ");
            }
            clique_src.push_str("}\n");
        }

        let mut diags = DiagnosticBag::new();
        let clique_mod = parse_module(&clique_src, &mut diags);
        let clique_dir = lower_to_dir(&clique_mod, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("clique.dk"));

        let t1 = Instant::now();
        let clique_analysis = analyze(&clique_mod, &clique_dir);
        let clique_elapsed = t1.elapsed();
        assert!(
            clique_elapsed < Duration::from_millis(100),
            "mutual-recursion clique analysis took too long: {clique_elapsed:?}"
        );
        assert!(clique_analysis.report.has_recursion);
        assert_eq!(clique_analysis.report.recursive_functions.len(), 20);
        assert_eq!(clique_analysis.report.peak_stack_bytes, 20 * 64);
    }

    #[test]
    fn stack_promoted_locals_account_for_m13_bytes_and_avoid_vm_double_count() {
        // StackArrays: align_up(8 + align_up(16 * 8, 8), 64) = 192 B + 32 inferred `id` + 64 base = 288.
        let arr_report = budget(
            r#"
namespace Budget.M13Arrays;
region SmallMono[16] { u64 Value; }
void Main() {
    using var s = SmallMono.Init();
    var id = s.SpawnDefault();
    s[id].Value = 42;
}
"#,
        );
        assert_eq!(arr_report.peak_stack_bytes, 288);
        assert_eq!(arr_report.total_region_bytes, 0);
        assert_eq!(arr_report.total_memory_bytes, 288);

        // StackDkRegion (non-linear): 3840 (DkRegion) + 384 (meta) + align_up(64 * 8, 64) (512) = 4736 B
        // + 32 inferred `id` + 64 base = 4832.
        let dk_report = budget(
            r#"
namespace Budget.M13DkRegion;
region SmallDyn[16] { u64 Value; }
void Main() {
    using var s = SmallDyn.Init();
    var id = s.SpawnDefault();
    s.Destroy(id);
}
"#,
        );
        assert_eq!(dk_report.peak_stack_bytes, 4832);
        assert_eq!(dk_report.total_region_bytes, 0);
        assert_eq!(dk_report.total_memory_bytes, 4832);

        // MaxStackBytes = 2048 must prevent promoting 4736 B StackDkRegion so budget stays sound.
        let capped_report = budget(
            r#"
[ModulePolicy(MaxStackBytes = 2048)]
namespace Budget.M13Capped;
region SmallDyn[16] { u64 Value; }
void Main() {
    using var s = SmallDyn.Init();
    var id = s.SpawnDefault();
    s.Destroy(id);
}
"#,
        );
        assert_eq!(capped_report.peak_stack_bytes, 128);
        assert!(capped_report.total_region_bytes > 0);

        // Non-promoted (cap > 64): only 32-byte handle on stack, VM bytes counted in total_region_bytes.
        let vm_report = budget(
            r#"
namespace Budget.M13Vm;
region Large[128] { u64 Value; }
void Main() {
    using var r = Large.Init();
    Print(r.LiveCount);
}
"#,
        );
        assert_eq!(vm_report.peak_stack_bytes, 96);
        assert!(vm_report.total_region_bytes > 0);
    }

    #[test]
    fn derived_columns_contribute_zero_bytes_to_region_budget() {
        let base_report = budget(
            r#"
namespace Budget.DerivedBase;
region Items[64] {
    u64 Price;
    u64 Qty;
}
void Main() {}
"#,
        );
        let derived_report = budget(
            r#"
namespace Budget.DerivedWithVirtual;
region Items[64] {
    u64 Price;
    u64 Qty;
    derived u64 Total = Price * Qty;
    derived bool Expensive = Total > 100;
}
void Main() {}
"#,
        );
        let expected_bytes = 64 * (8 + 8) + 64 * 2 + 16;
        assert_eq!(base_report.total_region_bytes, expected_bytes);
        assert_eq!(
            derived_report.total_region_bytes, base_report.total_region_bytes,
            "M15 derived virtual columns must contribute 0 bytes to region memory budget"
        );

        let tmr_derived = budget(
            r#"
namespace Budget.TmrDerived;
[Tmr]
region Telemetry[64] {
    u32 Raw;
    derived u32 Doubled = Raw + Raw;
}
void Main() {}
"#,
        );
        assert_eq!(
            tmr_derived.total_region_bytes,
            64 * 4 * 3 + 64 * 2 + 16,
            "derived column on [Tmr] region must contribute 0 bytes"
        );
    }

    #[test]
    fn snapshot_stack_and_p26_types_and_overlays_are_accounted() {
        let mut parse_diags = DiagnosticBag::new();
        let snap_src = r#"
namespace Budget.SnapshotStack;
[Snapshot]
region Accounts[128] { u64 Balance; }
void NoSnap(Accounts a) { u64 x = 1; }
void WithSnap(Accounts a) {
    snapshot (a) {
        u64 x = 1;
    }
}
"#;
        let snap_mod = parse_module(snap_src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "{}",
            parse_diags.to_human("snap.dk")
        );
        let mut lower_diags = DiagnosticBag::new();
        let snap_dir = lower_to_dir(&snap_mod, &mut lower_diags);
        let snap_analysis = analyze(&snap_mod, &snap_dir);
        assert_eq!(
            snap_analysis.frames["WithSnap"] - snap_analysis.frames["NoSnap"],
            64,
            "Stmt::Snapshot must account for 64 bytes of DkRegionSnapshot on stack"
        );

        // Verify ChunkRange (16 B), SliceBuilder (24 B), and ChunkPool (DK_REGION_STRUCT_BYTES + 8)
        let dummy_src = r#"
namespace Budget.P26Types;
region Items[128] { u64 Val; }
void Main() {}
"#;
        let mut d2 = DiagnosticBag::new();
        let m2 = parse_module(dummy_src, &mut d2);
        let dir2 = lower_to_dir(&m2, &mut d2);
        let mk_ty = |name: &str| TypeRef {
            name: name.to_string(),
            unit: Some("Items".to_string()),
            optional: false,
            refinement: None,
            error_ty: None,
            span: dekker_front::diag::Span {
                start: 0,
                end: 0,
                line: 1,
                col: 1,
            },
        };
        assert_eq!(size_of(&mk_ty("ChunkRange"), &m2, &dir2), 16);
        assert_eq!(size_of(&mk_ty("SliceBuilder"), &m2, &dir2), 24);
        assert_eq!(
            size_of(&mk_ty("ChunkPool"), &m2, &dir2),
            dekker_dir::DK_REGION_STRUCT_BYTES + 8
        );

        // Verify [Interned] hash index and [AppendDelta] overlay VM bytes
        let intern_report = budget(
            r#"
namespace Budget.InternedVm;
[Interned]
region Symbols[64] { u64 Hash; }
void Main() {}
"#,
        );
        // Base slab: 64*8 + 64*2 + 16 = 656; Interned index: 64 + next_pow2(128)*16 = 64 + 2048 = 2112.
        assert_eq!(intern_report.total_region_bytes, 656 + 64 + 128 * 16);

        let delta_report = budget(
            r#"
namespace Budget.AppendDeltaVm;
[AppendDelta(32)]
region Ledger[64] { u64 Balance; }
void Main() {}
"#,
        );
        // Base slab: 656; Delta overlay: 64 + align(64*16, 64) + 32*8 = 64 + 1024 + 256 = 1344.
        assert_eq!(delta_report.total_region_bytes, 656 + 64 + 1024 + 256);
    }

    #[test]
    fn p27_bitpacked_fused_compressed_and_overlay_budget_accounting() {
        use dekker_dir::{CompressMode, FusedBitSlot, FusedWordGroup, OverlayAliasGroup};

        // 1. M9 1-bit bool (`[BitPacked]`): exact 8x reduction vs 1-byte bool array.
        let mut d_plain = DiagnosticBag::new();
        let m_plain = parse_module(
            r#"
namespace Budget.M9Plain;
region Flags[128] { bool Active; }
void Main() {}
"#,
            &mut d_plain,
        );
        let dir_plain = lower_to_dir(&m_plain, &mut d_plain);
        assert!(!d_plain.has_errors(), "{}", d_plain.to_human("plain.dk"));
        let plain_rep = compute_memory_budget(&m_plain, &dir_plain);
        let meta_128 = 128 * 2 + 128u64.div_ceil(64) * 16;
        assert_eq!(plain_rep.total_region_bytes, 128 + meta_128);

        let mut d_bp = DiagnosticBag::new();
        let m_bp = parse_module(
            r#"
namespace Budget.M9BitPacked;
region Flags[128] { [BitPacked] bool Active; }
void Main() {}
"#,
            &mut d_bp,
        );
        let mut dir_bp = lower_to_dir(&m_bp, &mut d_bp);
        assert!(!d_bp.has_errors(), "{}", d_bp.to_human("bp.dk"));
        dir_bp.regions[0].columns[0].is_bitpacked = true;
        let bp_rep = compute_memory_budget(&m_bp, &dir_bp);
        let plain_col_bytes = plain_rep.total_region_bytes - meta_128;
        let bp_col_bytes = bp_rep.total_region_bytes - meta_128;
        assert_eq!(bp_col_bytes, 16, "ceil(128 / 64) * 8 = 16 bytes");
        assert_eq!(plain_col_bytes, bp_col_bytes * 8, "exact 8x reduction");

        // 1b. M9 sub-word `[PackedBits(10)]`: exact runtime `ceil(capacity * 10 / 64) * 8` bytes.
        let mut d_pb = DiagnosticBag::new();
        let m_pb = parse_module(
            r#"
namespace Budget.M9PackedBits10;
region Codes[100] { [PackedBits(10)] u32 Code; }
void Main() {}
"#,
            &mut d_pb,
        );
        let dir_pb = lower_to_dir(&m_pb, &mut d_pb);
        assert!(!d_pb.has_errors(), "{}", d_pb.to_human("pb10.dk"));
        let pb_rep = compute_memory_budget(&m_pb, &dir_pb);
        let meta_100 = 100 * 2 + 100u64.div_ceil(64) * 16;
        // ceil(100 * 10 / 64) * 8 = ceil(1000 / 64) * 8 = 16 * 8 = 128 bytes (vs 400 bytes raw u32).
        assert_eq!(
            pb_rep.total_region_bytes,
            128 + meta_100,
            "[PackedBits(10)] on cap=100 must charge ceil(100 * 10 / 64) * 8 = 128 bytes"
        );

        // 2. M24 `[FuseBits]`: charge `capacity * 8` ONCE per FusedWordGroup (not per member).
        let mut d_fuse = DiagnosticBag::new();
        let m_fuse = parse_module(
            r#"
namespace Budget.M24Fused;
region Entities[64] {
    [FuseBits(Meta), PackedBits(4)] u32 Kind;
    [FuseBits(Meta), PackedBits(8)] u32 Team;
    [FuseBits(Meta), PackedBits(4)] u32 Flags;
}
void Main() {}
"#,
            &mut d_fuse,
        );
        let mut dir_fuse = lower_to_dir(&m_fuse, &mut d_fuse);
        assert!(!d_fuse.has_errors(), "{}", d_fuse.to_human("fuse.dk"));
        if dir_fuse.regions[0].fused_word_groups.is_empty() {
            dir_fuse.regions[0].columns[0].fuse_group = Some(FusedBitSlot {
                group: "Meta".to_string(),
                word_phys_idx: 0,
                bit_offset: 0,
                bit_width: 4,
            });
            dir_fuse.regions[0].columns[1].fuse_group = Some(FusedBitSlot {
                group: "Meta".to_string(),
                word_phys_idx: 0,
                bit_offset: 4,
                bit_width: 8,
            });
            dir_fuse.regions[0].columns[2].fuse_group = Some(FusedBitSlot {
                group: "Meta".to_string(),
                word_phys_idx: 0,
                bit_offset: 12,
                bit_width: 4,
            });
            dir_fuse.regions[0].fused_word_groups.push(FusedWordGroup {
                name: "Meta".to_string(),
                phys_col_idx: 0,
                total_bits: 16,
                members: vec!["Kind".to_string(), "Team".to_string(), "Flags".to_string()],
            });
        }
        let fuse_rep = compute_memory_budget(&m_fuse, &dir_fuse);
        let meta_64 = 64 * 2 + 16;
        assert_eq!(
            fuse_rep.total_region_bytes,
            64 * 8 + meta_64,
            "3 fused columns in 1 group must charge capacity * 8 bytes once"
        );

        // 3. M16 `[Compressed]`: charge `ceil(capacity / 64) * 528` bytes deterministically.
        let mut d_cmp = DiagnosticBag::new();
        let m_cmp = parse_module(
            r#"
namespace Budget.M16Compressed;
region Telemetry[65] { [Compressed] u64 Timestamp; }
void Main() {}
"#,
            &mut d_cmp,
        );
        let mut dir_cmp = lower_to_dir(&m_cmp, &mut d_cmp);
        assert!(!d_cmp.has_errors(), "{}", d_cmp.to_human("cmp.dk"));
        if dir_cmp.regions[0].columns[0].compress_mode.is_none() {
            dir_cmp.regions[0].columns[0].compress_mode = Some(CompressMode::Auto);
        }
        let cmp_rep = compute_memory_budget(&m_cmp, &dir_cmp);
        let meta_65 = 65 * 2 + 65u64.div_ceil(64) * 16;
        assert_eq!(
            cmp_rep.total_region_bytes,
            2 * 528 + meta_65,
            "ceil(65 / 64) * 528 = 1056 bytes"
        );

        // 4. M8 `overlay_saved_bytes`: sums `g.saved_bytes` across `dir.pipelines`.
        let mut d_ov = DiagnosticBag::new();
        let m_ov = parse_module(
            r#"
namespace Budget.M8Overlay;
region Work[64] {
    [Scratch] u64 TmpA;
    [Scratch] u64 TmpB;
}
void S1(Work w) { foreach (var e in w) { e.TmpA = 1; } }
void S2(Work w) { foreach (var e in w) { e.TmpB = 2; } }
pipeline Run(Work w) {
    S1(w);
    S2(w);
}
"#,
            &mut d_ov,
        );
        let mut dir_ov = lower_to_dir(&m_ov, &mut d_ov);
        assert!(!d_ov.has_errors(), "{}", d_ov.to_human("ov.dk"));
        dir_ov.pipelines[0].overlay_groups = vec![
            OverlayAliasGroup {
                group_id: 0,
                members: vec![
                    ("Work".to_string(), "TmpA".to_string(), 0, 0, 512),
                    ("Work".to_string(), "TmpB".to_string(), 1, 1, 512),
                ],
                shared_bytes: 512,
                saved_bytes: 512,
            },
            OverlayAliasGroup {
                group_id: 1,
                members: vec![
                    ("Work".to_string(), "TmpA".to_string(), 0, 0, 1024),
                    ("Work".to_string(), "TmpB".to_string(), 2, 2, 1024),
                ],
                shared_bytes: 1024,
                saved_bytes: 1024,
            },
        ];
        let ov_rep = compute_memory_budget(&m_ov, &dir_ov);
        assert_eq!(ov_rep.overlay_saved_bytes, 1536);
    }

    #[test]
    fn p29_channel_stack_and_vm_ring_budget_accounting() {
        let rep64 = budget(
            r#"
namespace Budget.Channel64;
region Jobs[128] { u64 Cost; }
void Main() {
    using var ch = Channel<OwnedId<Jobs>, 64>.Init();
}
"#,
        );
        // Frame: align(64 base + 320 DkIdChannel, 16) = 384 bytes.
        assert_eq!(rep64.peak_stack_bytes, 384);
        // Channel VM ring: 2 * 4096 + align_up(64 * 64, 4096) = 8192 + 4096 = 12288 bytes.
        assert_eq!(
            rep64.total_memory_bytes,
            rep64.peak_stack_bytes + rep64.total_region_bytes + 12_288
        );

        let rep128 = budget(
            r#"
namespace Budget.Channel128;
region Jobs[128] { u64 Cost; }
void Main() {
    using var ch = Channel<OwnedId<Jobs>, 128>.Init();
}
"#,
        );
        // Channel VM ring: 2 * 4096 + align_up(128 * 64, 4096) = 8192 + 8192 = 16384 bytes.
        assert_eq!(rep128.peak_stack_bytes, 384);
        assert_eq!(
            rep128.total_memory_bytes,
            rep128.peak_stack_bytes + rep128.total_region_bytes + 16_384
        );
    }

    #[test]
    fn p31_ghost_columns_locals_blocks_and_functions_contribute_zero_budget() {
        let base_report = budget(
            r#"
[ModulePolicy(MaxStackBytes = 128)]
namespace Budget.GhostBase;
region Ledger[64] {
    u64 Balance;
}
void Main(u64 x) {
    u64 local = x;
}
"#,
        );
        let ghost_report = budget(
            r#"
[ModulePolicy(MaxStackBytes = 128)]
namespace Budget.GhostWithZeroCost;
region Ledger[64] {
    u64 Balance;
    ghost u64 AuditShadow;
    ghost u64 AuditEpoch;
}
ghost u64 HeavyGhost(u64 a, u64 b, u64 c, u64 d) {
    u64 t1 = a + b;
    u64 t2 = c + d;
    return t1 + t2;
}
ghost u64 GhostRecurse(u64 n) {
    if (n == 0) {
        return 0;
    }
    return GhostRecurse(n - 1);
}
void Main(u64 x) {
    u64 local = x;
    ghost u64 shadow = local;
    ghost {
        u64 extra1 = HeavyGhost(local, shadow, 1, 2);
        u64 extra2 = GhostRecurse(local);
        shadow = extra1 + extra2;
    }
}
"#,
        );
        assert_eq!(
            ghost_report.peak_stack_bytes, base_report.peak_stack_bytes,
            "ghost functions, locals, and blocks must contribute 0 bytes to MaxStackBytes"
        );
        assert_eq!(
            ghost_report.total_region_bytes, base_report.total_region_bytes,
            "ghost columns must contribute 0 bytes to region memory"
        );
        assert_eq!(
            ghost_report.total_memory_bytes, base_report.total_memory_bytes,
            "ghost declarations must contribute 0 bytes to MaxMemoryBytes"
        );
        assert!(
            !ghost_report.has_recursion,
            "ghost recursion must not affect runtime recursion budget"
        );
    }
}
