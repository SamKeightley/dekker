//! Synthesis hole (`?` / `todo`) inspector for `--hole-json`.

use crate::ast::{
    Arg, ArmBody, Block, ContractClause, ElseBranch, Expr, ExprKind, Module, Pattern, PatternKind,
    Stmt, TopDecl, VerifyStmt,
};
use crate::diag::HoleInfo;
use std::collections::BTreeMap;

#[must_use]
pub fn collect_holes(module: &Module) -> Vec<HoleInfo> {
    let mut ctx = HoleWalkCtx {
        holes: Vec::new(),
        enclosing_fn: String::new(),
        fn_ret_type: "Unit".to_owned(),
        active_caps: Vec::new(),
        contracts: Vec::new(),
        locals: BTreeMap::new(),
    };

    for decl in &module.decls {
        match decl {
            TopDecl::Const(c) => {
                ctx.enclosing_fn = format!("const {}", c.name);
                ctx.fn_ret_type = c.ty.to_string();
                ctx.active_caps.clear();
                ctx.contracts.clear();
                ctx.locals.clear();
                let exp = c.ty.to_string();
                ctx.walk_expr(&c.value, Some(&exp));
            }
            TopDecl::Fn(f) => {
                ctx.enclosing_fn = f.name.clone();
                ctx.fn_ret_type = f
                    .ret
                    .as_ref()
                    .map_or_else(|| "Unit".to_owned(), ToString::to_string);
                ctx.active_caps = f
                    .effects
                    .as_ref()
                    .map(|es| es.iter().map(ToString::to_string).collect())
                    .unwrap_or_default();
                ctx.contracts = f
                    .contracts
                    .iter()
                    .map(|c| match c {
                        ContractClause::Requires(e, _) => format!("requires {e}"),
                        ContractClause::Ensures(e, _) => format!("ensures {e}"),
                    })
                    .collect();
                ctx.locals.clear();
                for p in &f.params {
                    ctx.locals.insert(p.name.clone(), p.ty.to_string());
                }
                ctx.walk_block(&f.body);
            }
            TopDecl::Law(law) => {
                for clause in &law.clauses {
                    ctx.enclosing_fn = format!("law {}", law.name);
                    ctx.fn_ret_type = "Unit".to_owned();
                    ctx.active_caps.clear();
                    ctx.contracts.clear();
                    if let Some(w) = &clause.where_clause {
                        ctx.contracts.push(format!("where {w}"));
                    }
                    ctx.locals.clear();
                    for qp in &clause.params {
                        ctx.locals.insert(qp.name.clone(), qp.ty.to_string());
                    }
                    ctx.walk_block(&clause.body);
                }
            }
            TopDecl::Verify(v) => {
                ctx.enclosing_fn = format!("verify {}", v.name);
                ctx.fn_ret_type = "Unit".to_owned();
                ctx.active_caps.clear();
                ctx.contracts.clear();
                ctx.locals.clear();
                for vs in &v.stmts {
                    if let VerifyStmt::Stmt(s) = vs {
                        ctx.walk_stmt(s);
                    }
                }
            }
            _ => {}
        }
    }

    ctx.holes
}

struct HoleWalkCtx {
    holes: Vec<HoleInfo>,
    enclosing_fn: String,
    fn_ret_type: String,
    active_caps: Vec<String>,
    contracts: Vec<String>,
    locals: BTreeMap<String, String>,
}

impl HoleWalkCtx {
    fn walk_block(&mut self, block: &Block) {
        let saved = self.locals.clone();
        for s in &block.stmts {
            self.walk_stmt(s);
        }
        self.locals = saved;
    }

    fn bind_pattern(&mut self, pat: &Pattern, ty_str: &str) {
        match &pat.kind {
            PatternKind::Bind(name) => {
                self.locals.insert(name.clone(), ty_str.to_owned());
            }
            PatternKind::Ok(p) | PatternKind::Err(p) | PatternKind::Some(p) => {
                self.bind_pattern(p, "<unwrapped>");
            }
            PatternKind::Tuple(ps) | PatternKind::Variant { args: ps, .. } => {
                for p in ps {
                    self.bind_pattern(p, "<elem>");
                }
            }
            _ => {}
        }
    }

    fn walk_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let { pat, ty, init, .. } => {
                let exp = ty.as_ref().map(ToString::to_string);
                self.walk_expr(init, exp.as_deref());
                let t_str = exp.unwrap_or_else(|| "<inferred>".to_owned());
                self.bind_pattern(pat, &t_str);
            }
            Stmt::Mut { name, ty, init, .. } => {
                let exp = ty.as_ref().map(ToString::to_string);
                self.walk_expr(init, exp.as_deref());
                let t_str = exp.unwrap_or_else(|| "<inferred>".to_owned());
                self.locals.insert(name.clone(), format!("mut {t_str}"));
            }
            Stmt::Set { target, value, .. } => {
                self.walk_expr(target, None);
                self.walk_expr(value, None);
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                ..
            } => {
                self.walk_expr(cond, Some("bool"));
                self.walk_block(then_block);
                if let Some(eb) = else_branch {
                    match eb {
                        ElseBranch::ElseIf(s) => self.walk_stmt(s),
                        ElseBranch::Block(b) => self.walk_block(b),
                    }
                }
            }
            Stmt::While {
                cond,
                invariants,
                body,
                ..
            } => {
                self.walk_expr(cond, Some("bool"));
                let saved_contracts = self.contracts.clone();
                for inv in invariants {
                    self.walk_expr(inv, Some("bool"));
                    self.contracts.push(format!("invariant {inv}"));
                }
                self.walk_block(body);
                self.contracts = saved_contracts;
            }
            Stmt::For {
                pat,
                iter,
                range,
                body,
                ..
            } => {
                self.walk_expr(iter, None);
                if let Some((_, hi)) = range {
                    self.walk_expr(hi, None);
                }
                let saved = self.locals.clone();
                self.bind_pattern(pat, "<iter_item>");
                self.walk_block(body);
                self.locals = saved;
            }
            Stmt::ParallelFor(inner, _) => self.walk_stmt(inner),
            Stmt::ParallelBlock(b, _) | Stmt::Nursery { body: b, .. } | Stmt::Defer { body: b, .. } => {
                self.walk_block(b);
            }
            Stmt::Spawn { expr, .. } | Stmt::Expr(expr) => {
                self.walk_expr(expr, None);
            }
            Stmt::Simulate {
                args, arms, body, ..
            } => {
                for a in args {
                    self.walk_arg(a);
                }
                let saved_caps = self.active_caps.clone();
                for arm in arms {
                    if let Some(eff) = arm.effect_op.first() {
                        let tag = format!("Simulated({eff})");
                        if !self.active_caps.contains(&tag) {
                            self.active_caps.push(tag);
                        }
                    }
                    let saved_locals = self.locals.clone();
                    for p in &arm.params {
                        self.locals.insert(p.clone(), "<sim_arg>".to_owned());
                    }
                    self.walk_arm_body(&arm.body, None);
                    self.locals = saved_locals;
                }
                self.walk_block(body);
                self.active_caps = saved_caps;
            }
            Stmt::Return { value: Some(e), .. } => {
                let ret = self.fn_ret_type.clone();
                self.walk_expr(e, Some(&ret));
            }
            Stmt::Return { value: None, .. } | Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::Assert { cond, .. } => {
                self.walk_expr(cond, Some("bool"));
            }
        }
    }

    fn walk_arm_body(&mut self, body: &ArmBody, expected: Option<&str>) {
        match body {
            ArmBody::Block(b) => self.walk_block(b),
            ArmBody::Expr(e) => self.walk_expr(e, expected),
            ArmBody::Return(Some(e), _) => {
                let ret = self.fn_ret_type.clone();
                self.walk_expr(e, Some(&ret));
            }
            ArmBody::Return(None, _) | ArmBody::Break(_) | ArmBody::Continue(_) => {}
            ArmBody::Set { target, value, .. } => {
                self.walk_expr(target, None);
                self.walk_expr(value, None);
            }
        }
    }

    fn walk_arg(&mut self, arg: &Arg) {
        match arg {
            Arg::Named { value, .. } | Arg::Positional(value) => self.walk_expr(value, None),
        }
    }

    fn walk_expr(&mut self, expr: &Expr, expected: Option<&str>) {
        match &expr.kind {
            ExprKind::Hole { kind, label } => {
                let locals_in_scope: Vec<String> = self
                    .locals
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect();
                self.holes.push(HoleInfo {
                    file: expr.span.file.clone(),
                    line: expr.span.line,
                    col: expr.span.col,
                    kind: kind.clone(),
                    label: label.clone(),
                    enclosing_fn: self.enclosing_fn.clone(),
                    expected_type: expected.unwrap_or("<inferred>").to_owned(),
                    active_capabilities: self.active_caps.clone(),
                    contracts: self.contracts.clone(),
                    locals_in_scope,
                });
            }
            ExprKind::Ok(inner) | ExprKind::Err(inner) | ExprKind::Some(inner) | ExprKind::Try(inner) => {
                self.walk_expr(inner, expected);
            }
            ExprKind::AnonRecord(fields) => {
                for f in fields {
                    self.walk_expr(&f.value, None);
                }
            }
            ExprKind::TypedRecord { target, fields } => {
                self.walk_expr(target, None);
                for f in fields {
                    self.walk_expr(&f.value, None);
                }
            }
            ExprKind::Tuple(es) | ExprKind::List(es) => {
                for e in es {
                    self.walk_expr(e, None);
                }
            }
            ExprKind::Lambda { params, body } => {
                let saved = self.locals.clone();
                for p in params {
                    let t = p
                        .ty
                        .as_ref()
                        .map_or_else(|| "<lambda_param>".to_owned(), ToString::to_string);
                    self.locals.insert(p.name.clone(), t);
                }
                self.walk_arm_body(body, None);
                self.locals = saved;
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(scrutinee, None);
                for arm in arms {
                    let saved = self.locals.clone();
                    self.bind_pattern(&arm.pat, "<matched>");
                    if let Some(g) = &arm.guard {
                        self.walk_expr(g, Some("bool"));
                    }
                    self.walk_arm_body(&arm.body, expected);
                    self.locals = saved;
                }
            }
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::Field { base: inner, .. }
            | ExprKind::OptChain { base: inner, .. } => {
                self.walk_expr(inner, None);
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.walk_expr(lhs, None);
                self.walk_expr(rhs, None);
            }
            ExprKind::Index { base, index, range } => {
                self.walk_expr(base, None);
                self.walk_expr(index, None);
                if let Some((_, hi)) = range {
                    self.walk_expr(hi, None);
                }
            }
            ExprKind::Call { callee, args } => {
                self.walk_expr(callee, None);
                for a in args {
                    self.walk_arg(a);
                }
            }
            ExprKind::Ident(_)
            | ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::StrLit(_)
            | ExprKind::CharLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::NoneLit
            | ExprKind::UnitLit => {}
        }
    }
}
