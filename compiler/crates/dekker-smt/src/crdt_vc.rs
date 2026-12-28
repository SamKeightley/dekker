#![forbid(unsafe_code)]

//! P2.9 Shard E (`dekker-smt`):
//! - `F22` CRDT Semilattice Verification Conditions (`crdt_vc`)
//!
//! Generates fail-closed SMT-LIB2 proof obligations for user-defined `lattice` join
//! functions and `[Replicated]` region `lattice(...)` columns:
//! - `crdt_idempotence`: `join(x, x) == x`
//! - `crdt_commutativity`: `join(x, y) == join(y, x)`
//! - `crdt_associativity`: `join(join(x, y), z) == join(x, join(y, z))`

use std::collections::BTreeMap;
use std::fmt::Write;

use dekker_dir::comptime::ConstValue;
use dekker_dir::refinement::unwrap_alias_type_ref;
use dekker_dir::{DirColumn, DirModule, DirRegion};
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, Expr, ExprId, FnBody, FnDecl, LatticeColSpec, Module, ParamMode,
    Stmt, StmtId, SwitchPattern, TypeRef, UnaryOp,
};

use crate::{
    integer_literal, integer_range, push_obligation, sanitize_smt_comment, smt_integer,
    solve_or_builtin, verify_function, ProofObligation, ProofStatus, SolverCtx, VerifyMode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LatDomain {
    Bool,
    Int {
        signed: bool,
        bits: u8,
        lo: i128,
        hi: i128,
    },
}

fn packed_bit_bounds(width: u8, signed: bool) -> Option<(i128, i128)> {
    if width == 0 || width > 64 {
        return None;
    }
    if signed {
        let half = 1i128 << (width - 1);
        Some((-half, half - 1))
    } else if width == 64 {
        Some((0, i128::from(u64::MAX)))
    } else {
        Some((0, (1i128 << width) - 1))
    }
}

fn domain_of_type_ref(ty: &TypeRef, packed_bits: Option<u8>, dir: &DirModule) -> Option<LatDomain> {
    let base = unwrap_alias_type_ref(ty, &dir.type_aliases);
    if base.optional || base.error_ty.is_some() || base.unit.is_some() {
        return None;
    }
    if base.name == "bool" {
        return Some(LatDomain::Bool);
    }
    let (bits, signed) = match base.name.as_str() {
        "u8" | "byte" => (8u8, false),
        "u16" => (16, false),
        "u32" => (32, false),
        "u64" => (64, false),
        "i8" => (8, true),
        "i16" => (16, true),
        "i32" => (32, true),
        "i64" => (64, true),
        _ => return None,
    };
    let (mut lo, mut hi) = integer_range(&base.name)?;
    let mut eff_bits = bits;
    if let Some(w) = packed_bits {
        if w > 0 && w < bits {
            let (plo, phi) = packed_bit_bounds(w, signed)?;
            lo = lo.max(plo);
            hi = hi.min(phi);
            eff_bits = w;
        }
    }
    Some(LatDomain::Int {
        signed,
        bits: eff_bits,
        lo,
        hi,
    })
}

fn validate_lattice_fn_domain(lat: &FnDecl, dir: &DirModule) -> Option<LatDomain> {
    if !lat.type_params.is_empty()
        || !lat.generic_params.is_empty()
        || !lat.effects.is_empty()
        || lat.params.len() != 2
    {
        return None;
    }
    if !lat
        .params
        .iter()
        .all(|p| matches!(p.mode, ParamMode::Default | ParamMode::In))
    {
        return None;
    }
    let ret = domain_of_type_ref(&lat.ret_ty, None, dir)?;
    let p0 = domain_of_type_ref(&lat.params[0].ty, None, dir)?;
    let p1 = domain_of_type_ref(&lat.params[1].ty, None, dir)?;
    (ret == p0 && ret == p1).then_some(ret)
}

#[derive(Debug, Clone)]
enum SymVal {
    Bool(SymBool),
    IntLit(i128),
    Var(String),
    Neg(Box<SymVal>),
    Bin {
        op: BinaryOp,
        lhs: Box<SymVal>,
        rhs: Box<SymVal>,
    },
    BitSlice {
        base: Box<SymVal>,
        hi: u32,
        lo: u32,
    },
    Ite {
        cond: Box<SymBool>,
        then_v: Box<SymVal>,
        else_v: Box<SymVal>,
    },
}

#[derive(Debug, Clone)]
enum SymBool {
    Const(bool),
    Var(String),
    Not(Box<SymBool>),
    And(Box<SymBool>, Box<SymBool>),
    Or(Box<SymBool>, Box<SymBool>),
    EqBool(Box<SymBool>, Box<SymBool>),
    BitTest {
        base: Box<SymVal>,
        bit: u32,
    },
    Cmp {
        op: BinaryOp,
        lhs: Box<SymVal>,
        rhs: Box<SymVal>,
    },
    Ite {
        cond: Box<SymBool>,
        then_b: Box<SymBool>,
        else_b: Box<SymBool>,
    },
}

fn sym_and(a: SymBool, b: SymBool) -> SymBool {
    match (&a, &b) {
        (SymBool::Const(false), _) | (_, SymBool::Const(false)) => SymBool::Const(false),
        (SymBool::Const(true), _) => b,
        (_, SymBool::Const(true)) => a,
        _ => SymBool::And(Box::new(a), Box::new(b)),
    }
}

fn sym_not(a: SymBool) -> SymBool {
    match a {
        SymBool::Const(b) => SymBool::Const(!b),
        SymBool::Not(inner) => *inner,
        other => SymBool::Not(Box::new(other)),
    }
}

fn sym_bool_ite(c: SymBool, t: SymBool, e: SymBool) -> SymBool {
    match c {
        SymBool::Const(true) => t,
        SymBool::Const(false) => e,
        other => SymBool::Ite {
            cond: Box::new(other),
            then_b: Box::new(t),
            else_b: Box::new(e),
        },
    }
}

fn sym_val_ite(c: SymBool, t: SymVal, e: SymVal) -> SymVal {
    match c {
        SymBool::Const(true) => t,
        SymBool::Const(false) => e,
        other => match (t, e) {
            (SymVal::Bool(tb), SymVal::Bool(eb)) => SymVal::Bool(sym_bool_ite(other, tb, eb)),
            (tv, ev) => SymVal::Ite {
                cond: Box::new(other),
                then_v: Box::new(tv),
                else_v: Box::new(ev),
            },
        },
    }
}

fn subst_val(val: &SymVal, binds: &BTreeMap<String, SymVal>) -> SymVal {
    match val {
        SymVal::Bool(b) => SymVal::Bool(subst_bool(b, binds)),
        SymVal::IntLit(n) => SymVal::IntLit(*n),
        SymVal::Var(name) => binds
            .get(name)
            .cloned()
            .unwrap_or_else(|| SymVal::Var(name.clone())),
        SymVal::Neg(x) => SymVal::Neg(Box::new(subst_val(x, binds))),
        SymVal::Bin { op, lhs, rhs } => SymVal::Bin {
            op: *op,
            lhs: Box::new(subst_val(lhs, binds)),
            rhs: Box::new(subst_val(rhs, binds)),
        },
        SymVal::BitSlice { base, hi, lo } => SymVal::BitSlice {
            base: Box::new(subst_val(base, binds)),
            hi: *hi,
            lo: *lo,
        },
        SymVal::Ite {
            cond,
            then_v,
            else_v,
        } => sym_val_ite(
            subst_bool(cond, binds),
            subst_val(then_v, binds),
            subst_val(else_v, binds),
        ),
    }
}

fn subst_bool(b: &SymBool, binds: &BTreeMap<String, SymVal>) -> SymBool {
    match b {
        SymBool::Const(v) => SymBool::Const(*v),
        SymBool::Var(name) => match binds.get(name) {
            Some(SymVal::Bool(sb)) => sb.clone(),
            _ => SymBool::Var(name.clone()),
        },
        SymBool::Not(x) => sym_not(subst_bool(x, binds)),
        SymBool::And(a, c) => sym_and(subst_bool(a, binds), subst_bool(c, binds)),
        SymBool::Or(a, c) => SymBool::Or(
            Box::new(subst_bool(a, binds)),
            Box::new(subst_bool(c, binds)),
        ),
        SymBool::EqBool(a, c) => SymBool::EqBool(
            Box::new(subst_bool(a, binds)),
            Box::new(subst_bool(c, binds)),
        ),
        SymBool::BitTest { base, bit } => SymBool::BitTest {
            base: Box::new(subst_val(base, binds)),
            bit: *bit,
        },
        SymBool::Cmp { op, lhs, rhs } => SymBool::Cmp {
            op: *op,
            lhs: Box::new(subst_val(lhs, binds)),
            rhs: Box::new(subst_val(rhs, binds)),
        },
        SymBool::Ite {
            cond,
            then_b,
            else_b,
        } => sym_bool_ite(
            subst_bool(cond, binds),
            subst_bool(then_b, binds),
            subst_bool(else_b, binds),
        ),
    }
}

#[derive(Debug, Clone)]
struct SymExecState {
    returned: Option<SymBool>,
    ret_val: Option<SymVal>,
    env: BTreeMap<String, SymVal>,
}

struct LowerJoinCtx<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    domain: LatDomain,
    depth: u32,
}

const MAX_INLINE_DEPTH: u32 = 4;

fn lower_lattice_fn_template(
    lat: &FnDecl,
    domain: LatDomain,
    module: &Module,
    dir: &DirModule,
    depth: u32,
) -> Option<SymVal> {
    if depth > MAX_INLINE_DEPTH {
        return None;
    }
    let FnBody::Block(stmts) = &lat.body else {
        return None;
    };
    if lat.params.len() != 2 {
        return None;
    }
    let mut env = BTreeMap::new();
    for (k, cv) in &dir.const_values {
        match cv {
            ConstValue::Int(n) => {
                env.insert(k.clone(), SymVal::IntLit(*n));
            }
            ConstValue::Bool(b) => {
                env.insert(k.clone(), SymVal::Bool(SymBool::Const(*b)));
            }
        }
    }
    let p0_sym = match domain {
        LatDomain::Bool => SymVal::Bool(SymBool::Var("__p0".to_string())),
        LatDomain::Int { .. } => SymVal::Var("__p0".to_string()),
    };
    let p1_sym = match domain {
        LatDomain::Bool => SymVal::Bool(SymBool::Var("__p1".to_string())),
        LatDomain::Int { .. } => SymVal::Var("__p1".to_string()),
    };
    env.insert(lat.params[0].name.clone(), p0_sym);
    env.insert(lat.params[1].name.clone(), p1_sym);

    let ctx = LowerJoinCtx {
        module,
        dir,
        domain,
        depth,
    };
    let mut state = SymExecState {
        returned: None,
        ret_val: None,
        env,
    };
    exec_sym_stmts(stmts, &ctx, &mut state)?;
    match (state.returned, state.ret_val) {
        (Some(SymBool::Const(true)), Some(v)) => Some(v),
        _ => None,
    }
}

fn unwrap_grouped_expr(arena: &AstArena, mut id: ExprId) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(id) {
        id = *inner;
    }
    id
}

fn exec_sym_stmts(
    stmts: &[StmtId],
    ctx: &LowerJoinCtx<'_>,
    state: &mut SymExecState,
) -> Option<()> {
    let arena = &ctx.module.arena;
    // Track outer bindings shadowed by block-local `Stmt::VarDecl` declarations so
    // inner-scope shadowing never leaks out into enclosing scopes or `merge_branch_states`.
    let mut saved_outer: BTreeMap<String, Option<SymVal>> = BTreeMap::new();
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        if matches!(state.returned, Some(SymBool::Const(true))) {
            break;
        }
        match arena.stmt(sid) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl { name, init, .. } => {
                let v = if let Some((cv, _)) = ctx.dir.local_const_values.get(&sid) {
                    match cv {
                        ConstValue::Int(n) => SymVal::IntLit(*n),
                        ConstValue::Bool(b) => SymVal::Bool(SymBool::Const(*b)),
                    }
                } else {
                    eval_sym_expr(*init, ctx, &state.env)?
                };
                let vname = arena.text.resolve(*name).to_string();
                saved_outer
                    .entry(vname.clone())
                    .or_insert_with(|| state.env.get(&vname).cloned());
                if let Some(already) = &state.returned {
                    if let Some(prev) = state.env.get(&vname).cloned() {
                        state
                            .env
                            .insert(vname, sym_val_ite(already.clone(), prev, v));
                    } else {
                        state.env.insert(vname, v);
                    }
                } else {
                    state.env.insert(vname, v);
                }
            }
            Stmt::Assign { target, op, value } => {
                let tu = unwrap_grouped_expr(arena, *target);
                let Expr::Ident(sym) = arena.expr(tu) else {
                    return None;
                };
                let vname = arena.text.resolve(*sym).to_string();
                let rhs = eval_sym_expr(*value, ctx, &state.env)?;
                let next_val = match op {
                    AssignOp::Assign => rhs,
                    AssignOp::AddAssign => {
                        let cur = state.env.get(&vname)?.clone();
                        SymVal::Bin {
                            op: BinaryOp::Add,
                            lhs: Box::new(cur),
                            rhs: Box::new(rhs),
                        }
                    }
                    AssignOp::SubAssign => {
                        let cur = state.env.get(&vname)?.clone();
                        SymVal::Bin {
                            op: BinaryOp::Sub,
                            lhs: Box::new(cur),
                            rhs: Box::new(rhs),
                        }
                    }
                    AssignOp::MulAssign => {
                        let cur = state.env.get(&vname)?.clone();
                        SymVal::Bin {
                            op: BinaryOp::Mul,
                            lhs: Box::new(cur),
                            rhs: Box::new(rhs),
                        }
                    }
                    AssignOp::DivAssign => return None,
                };
                if let Some(already) = &state.returned {
                    let prev = state.env.get(&vname)?.clone();
                    state
                        .env
                        .insert(vname, sym_val_ite(already.clone(), prev, next_val));
                } else {
                    state.env.insert(vname, next_val);
                }
            }
            Stmt::Return(Some(expr)) => {
                let v = eval_sym_expr(*expr, ctx, &state.env)?;
                match (&state.returned, &state.ret_val) {
                    (None, _) => {
                        state.returned = Some(SymBool::Const(true));
                        state.ret_val = Some(v);
                    }
                    (Some(already), Some(prev)) => {
                        state.ret_val = Some(sym_val_ite(already.clone(), prev.clone(), v));
                        state.returned = Some(SymBool::Const(true));
                    }
                    _ => return None,
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if arena.comptime_if_stmts.contains(&sid) {
                    let branch = if ctx
                        .dir
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(false)
                    {
                        then_body
                    } else {
                        else_body
                    };
                    exec_sym_stmts(branch, ctx, state)?;
                } else {
                    let c = eval_sym_bool(*cond, ctx, &state.env)?;
                    let mut then_state = state.clone();
                    exec_sym_stmts(then_body, ctx, &mut then_state)?;
                    let mut else_state = state.clone();
                    exec_sym_stmts(else_body, ctx, &mut else_state)?;
                    *state = merge_branch_states(state, &c, then_state, else_state)?;
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                let scrut = eval_sym_expr(*scrutinee, ctx, &state.env)?;
                let mut merged = exec_switch_arms(&scrut, arms, 0, ctx, state)?;
                std::mem::swap(state, &mut merged);
            }
            _ => return None,
        }
    }
    for (vname, prev) in saved_outer {
        match prev {
            Some(outer_val) => {
                state.env.insert(vname, outer_val);
            }
            None => {
                state.env.remove(&vname);
            }
        }
    }
    Some(())
}

fn merge_branch_states(
    outer: &SymExecState,
    cond: &SymBool,
    then_state: SymExecState,
    else_state: SymExecState,
) -> Option<SymExecState> {
    let mut merged_env = BTreeMap::new();
    for k in outer.env.keys() {
        let tv = then_state.env.get(k)?.clone();
        let ev = else_state.env.get(k)?.clone();
        merged_env.insert(k.clone(), sym_val_ite(cond.clone(), tv, ev));
    }

    let (returned, ret_val) = match (
        (then_state.returned, then_state.ret_val),
        (else_state.returned, else_state.ret_val),
    ) {
        ((None, _), (None, _)) => (None, None),
        ((Some(tr), Some(tv)), (None, _)) => (Some(sym_and(cond.clone(), tr)), Some(tv)),
        ((None, _), (Some(er), Some(ev))) => (Some(sym_and(sym_not(cond.clone()), er)), Some(ev)),
        ((Some(tr), Some(tv)), (Some(er), Some(ev))) => {
            let r = sym_bool_ite(cond.clone(), tr.clone(), er);
            let v = sym_val_ite(sym_and(cond.clone(), tr), tv, ev);
            (Some(r), Some(v))
        }
        _ => return None,
    };

    Some(SymExecState {
        returned,
        ret_val,
        env: merged_env,
    })
}

fn exec_switch_arms(
    scrut: &SymVal,
    arms: &[dekker_front::ast::SwitchArm],
    idx: usize,
    ctx: &LowerJoinCtx<'_>,
    base_state: &SymExecState,
) -> Option<SymExecState> {
    if idx >= arms.len() {
        return Some(base_state.clone());
    }
    let arm = &arms[idx];
    match arm.pattern {
        SwitchPattern::Default => {
            let mut arm_state = base_state.clone();
            exec_sym_stmts(&arm.body, ctx, &mut arm_state)?;
            Some(arm_state)
        }
        SwitchPattern::Expr(pat_expr) => {
            let pat_val = eval_sym_expr(pat_expr, ctx, &base_state.env)?;
            let cond = sym_eq_vals(scrut.clone(), pat_val)?;
            let mut then_state = base_state.clone();
            exec_sym_stmts(&arm.body, ctx, &mut then_state)?;
            let else_state = exec_switch_arms(scrut, arms, idx + 1, ctx, base_state)?;
            merge_branch_states(base_state, &cond, then_state, else_state)
        }
        _ => None,
    }
}

fn sym_eq_vals(a: SymVal, b: SymVal) -> Option<SymBool> {
    match (a, b) {
        (SymVal::Bool(ba), SymVal::Bool(bb)) => Some(SymBool::EqBool(Box::new(ba), Box::new(bb))),
        (va, vb) => Some(SymBool::Cmp {
            op: BinaryOp::Eq,
            lhs: Box::new(va),
            rhs: Box::new(vb),
        }),
    }
}

fn eval_sym_bool(
    expr_id: ExprId,
    ctx: &LowerJoinCtx<'_>,
    env: &BTreeMap<String, SymVal>,
) -> Option<SymBool> {
    match eval_sym_expr(expr_id, ctx, env)? {
        SymVal::Bool(b) => Some(b),
        _ => None,
    }
}

fn eval_sym_expr(
    expr_id: ExprId,
    ctx: &LowerJoinCtx<'_>,
    env: &BTreeMap<String, SymVal>,
) -> Option<SymVal> {
    let arena = &ctx.module.arena;
    if let Some(n) = integer_literal(expr_id, arena) {
        return Some(SymVal::IntLit(n));
    }
    match arena.expr(expr_id) {
        Expr::BoolLit(b) => Some(SymVal::Bool(SymBool::Const(*b))),
        Expr::CharLit(b, _) => Some(SymVal::IntLit(i128::from(*b))),
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            env.get(name).cloned()
        }
        Expr::Grouped(inner) => eval_sym_expr(*inner, ctx, env),
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => {
            let m = arena.text.resolve(*method);
            let t = arena.text.resolve(*target);
            if !matches!(m, "To" | "ProvenTo") {
                return None;
            }
            let target_ty = TypeRef {
                name: t.to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span: arena.expr_span(expr_id),
            };
            let target_dom = domain_of_type_ref(&target_ty, None, ctx.dir)?;
            if target_dom != ctx.domain {
                return None;
            }
            eval_sym_expr(*receiver, ctx, env)
        }
        Expr::BitIndex { base, bit } => {
            let b_val = eval_sym_expr(*base, ctx, env)?;
            let k = u32::try_from(integer_literal(*bit, arena)?).ok()?;
            let LatDomain::Int {
                signed: false,
                bits,
                ..
            } = ctx.domain
            else {
                return None;
            };
            if k >= u32::from(bits) {
                return None;
            }
            Some(SymVal::Bool(SymBool::BitTest {
                base: Box::new(b_val),
                bit: k,
            }))
        }
        Expr::BitSlice { base, hi, lo } => {
            let b_val = eval_sym_expr(*base, ctx, env)?;
            let hi_u = u32::try_from(integer_literal(*hi, arena)?).ok()?;
            let lo_u = u32::try_from(integer_literal(*lo, arena)?).ok()?;
            let LatDomain::Int {
                signed: false,
                bits,
                ..
            } = ctx.domain
            else {
                return None;
            };
            if hi_u < lo_u || hi_u >= u32::from(bits) {
                return None;
            }
            Some(SymVal::BitSlice {
                base: Box::new(b_val),
                hi: hi_u,
                lo: lo_u,
            })
        }
        Expr::Unary { op, rhs } => {
            let r = eval_sym_expr(*rhs, ctx, env)?;
            match op {
                UnaryOp::Neg => match r {
                    SymVal::Bool(_) => None,
                    other => Some(SymVal::Neg(Box::new(other))),
                },
                UnaryOp::Not => match r {
                    SymVal::Bool(b) => Some(SymVal::Bool(sym_not(b))),
                    _ => None,
                },
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let l = eval_sym_expr(*lhs, ctx, env)?;
            let r = eval_sym_expr(*rhs, ctx, env)?;
            match op {
                BinaryOp::And => match (l, r) {
                    (SymVal::Bool(la), SymVal::Bool(rb)) => Some(SymVal::Bool(sym_and(la, rb))),
                    _ => None,
                },
                BinaryOp::Or => match (l, r) {
                    (SymVal::Bool(la), SymVal::Bool(rb)) => {
                        Some(SymVal::Bool(SymBool::Or(Box::new(la), Box::new(rb))))
                    }
                    _ => None,
                },
                BinaryOp::Eq | BinaryOp::Ne => {
                    let eq = sym_eq_vals(l, r)?;
                    Some(SymVal::Bool(if *op == BinaryOp::Eq {
                        eq
                    } else {
                        sym_not(eq)
                    }))
                }
                BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => match (&l, &r) {
                    (SymVal::Bool(_), _) | (_, SymVal::Bool(_)) => None,
                    _ => Some(SymVal::Bool(SymBool::Cmp {
                        op: *op,
                        lhs: Box::new(l),
                        rhs: Box::new(r),
                    })),
                },
                BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::AddWrap
                | BinaryOp::SubWrap
                | BinaryOp::MulWrap
                | BinaryOp::AddSat
                | BinaryOp::SubSat
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr => match (l, r) {
                    (SymVal::Bool(la), SymVal::Bool(rb)) => match op {
                        BinaryOp::BitAnd => Some(SymVal::Bool(sym_and(la, rb))),
                        BinaryOp::BitOr => {
                            Some(SymVal::Bool(SymBool::Or(Box::new(la), Box::new(rb))))
                        }
                        BinaryOp::BitXor => Some(SymVal::Bool(sym_not(SymBool::EqBool(
                            Box::new(la),
                            Box::new(rb),
                        )))),
                        _ => None,
                    },
                    (SymVal::Bool(_), _) | (_, SymVal::Bool(_)) => None,
                    (lv, rv) => {
                        if matches!(op, BinaryOp::Shl | BinaryOp::Shr)
                            && !matches!(rv, SymVal::IntLit(_))
                        {
                            return None;
                        }
                        Some(SymVal::Bin {
                            op: *op,
                            lhs: Box::new(lv),
                            rhs: Box::new(rv),
                        })
                    }
                },
                BinaryOp::MulSat
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::Coalesce
                | BinaryOp::Implies => None,
            }
        }
        Expr::Switch { scrutinee, arms } => {
            let scrut = eval_sym_expr(*scrutinee, ctx, env)?;
            eval_switch_expr_arms(&scrut, arms, 0, ctx, env)
        }
        Expr::Call { callee, args } => {
            if args.len() != 2 {
                return None;
            }
            let cu = unwrap_grouped_expr(arena, *callee);
            let Expr::Ident(sym) = arena.expr(cu) else {
                return None;
            };
            let cname = arena.text.resolve(*sym);
            let target_fn = ctx
                .module
                .lattices
                .iter()
                .chain(ctx.module.functions.iter())
                .find(|f| f.name == cname)?;
            let callee_dom = validate_lattice_fn_domain(target_fn, ctx.dir)?;
            if callee_dom != ctx.domain {
                return None;
            }
            let a0 = eval_sym_expr(args[0], ctx, env)?;
            let a1 = eval_sym_expr(args[1], ctx, env)?;
            let inner = lower_lattice_fn_template(
                target_fn,
                callee_dom,
                ctx.module,
                ctx.dir,
                ctx.depth + 1,
            )?;
            let mut binds = BTreeMap::new();
            binds.insert("__p0".to_string(), a0);
            binds.insert("__p1".to_string(), a1);
            Some(subst_val(&inner, &binds))
        }
        _ => None,
    }
}

fn eval_switch_expr_arms(
    scrut: &SymVal,
    arms: &[dekker_front::ast::SwitchExprArm],
    idx: usize,
    ctx: &LowerJoinCtx<'_>,
    env: &BTreeMap<String, SymVal>,
) -> Option<SymVal> {
    let arm = arms.get(idx)?;
    match arm.pattern {
        SwitchPattern::Default => eval_sym_expr(arm.value, ctx, env),
        SwitchPattern::Expr(pat_expr) => {
            let pat_val = eval_sym_expr(pat_expr, ctx, env)?;
            let cond = sym_eq_vals(scrut.clone(), pat_val)?;
            let then_v = eval_sym_expr(arm.value, ctx, env)?;
            let else_v = eval_switch_expr_arms(scrut, arms, idx + 1, ctx, env)?;
            Some(sym_val_ite(cond, then_v, else_v))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Backend Selection: Pure Bool vs QF_LIA vs QF_BV
// ---------------------------------------------------------------------------

fn val_is_lia_compatible(val: &SymVal) -> bool {
    match val {
        SymVal::Bool(b) => bool_is_lia_compatible(b),
        SymVal::IntLit(_) | SymVal::Var(_) => true,
        SymVal::Neg(x) => val_is_lia_compatible(x),
        SymVal::BitSlice { .. } => false,
        SymVal::Bin { op, lhs, rhs } => match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::AddSat | BinaryOp::SubSat => {
                val_is_lia_compatible(lhs) && val_is_lia_compatible(rhs)
            }
            BinaryOp::Mul => {
                (matches!(**lhs, SymVal::IntLit(_)) || matches!(**rhs, SymVal::IntLit(_)))
                    && val_is_lia_compatible(lhs)
                    && val_is_lia_compatible(rhs)
            }
            _ => false,
        },
        SymVal::Ite {
            cond,
            then_v,
            else_v,
        } => {
            bool_is_lia_compatible(cond)
                && val_is_lia_compatible(then_v)
                && val_is_lia_compatible(else_v)
        }
    }
}

fn bool_is_lia_compatible(b: &SymBool) -> bool {
    match b {
        SymBool::Const(_) | SymBool::Var(_) => true,
        SymBool::Not(x) => bool_is_lia_compatible(x),
        SymBool::And(a, c) | SymBool::Or(a, c) | SymBool::EqBool(a, c) => {
            bool_is_lia_compatible(a) && bool_is_lia_compatible(c)
        }
        SymBool::BitTest { .. } => false,
        SymBool::Cmp { lhs, rhs, .. } => val_is_lia_compatible(lhs) && val_is_lia_compatible(rhs),
        SymBool::Ite {
            cond,
            then_b,
            else_b,
        } => {
            bool_is_lia_compatible(cond)
                && bool_is_lia_compatible(then_b)
                && bool_is_lia_compatible(else_b)
        }
    }
}

struct LiaBuilder {
    in_lo: i128,
    in_hi: i128,
    sat_lo: i128,
    sat_hi: i128,
    decls: Vec<String>,
    asserts: Vec<String>,
    next_tmp: usize,
}

impl LiaBuilder {
    fn new(lo: i128, hi: i128) -> Self {
        Self::with_sat_bounds(lo, hi, lo, hi)
    }

    fn with_sat_bounds(in_lo: i128, in_hi: i128, sat_lo: i128, sat_hi: i128) -> Self {
        Self {
            in_lo,
            in_hi,
            sat_lo,
            sat_hi,
            decls: Vec::new(),
            asserts: Vec::new(),
            next_tmp: 0,
        }
    }

    fn fresh_int(&mut self, prefix: &str) -> String {
        let name = format!("__{prefix}_{}", self.next_tmp);
        self.next_tmp += 1;
        self.decls.push(format!("(declare-const {name} Int)"));
        name
    }

    fn declare_bounded_input(&mut self, name: &str) {
        self.decls.push(format!("(declare-const {name} Int)"));
        self.asserts.push(format!(
            "(assert (and (<= {} {name}) (<= {name} {})))",
            smt_integer(self.in_lo),
            smt_integer(self.in_hi)
        ));
    }

    fn emit_val(&mut self, val: &SymVal) -> Option<String> {
        match val {
            SymVal::IntLit(n) => Some(smt_integer(*n)),
            SymVal::Var(v) => Some(v.clone()),
            SymVal::Neg(x) => {
                let inner = self.emit_val(x)?;
                Some(format!("(- {inner})"))
            }
            SymVal::Bin { op, lhs, rhs } => {
                let l = self.emit_val(lhs)?;
                let r = self.emit_val(rhs)?;
                match op {
                    BinaryOp::Add => Some(format!("(+ {l} {r})")),
                    BinaryOp::Sub => Some(format!("(- {l} {r})")),
                    BinaryOp::Mul => Some(format!("(* {l} {r})")),
                    BinaryOp::AddSat => {
                        let sum = format!("(+ {l} {r})");
                        let hi_s = smt_integer(self.sat_hi);
                        let lo_s = smt_integer(self.sat_lo);
                        let tmp = self.fresh_int("sat_add");
                        self.asserts.push(format!(
                            "(assert (ite (> {sum} {hi_s}) (= {tmp} {hi_s}) (ite (< {sum} {lo_s}) (= {tmp} {lo_s}) (= {tmp} {sum}))))"
                        ));
                        Some(tmp)
                    }
                    BinaryOp::SubSat => {
                        let diff = format!("(- {l} {r})");
                        let hi_s = smt_integer(self.sat_hi);
                        let lo_s = smt_integer(self.sat_lo);
                        let tmp = self.fresh_int("sat_sub");
                        self.asserts.push(format!(
                            "(assert (ite (> {diff} {hi_s}) (= {tmp} {hi_s}) (ite (< {diff} {lo_s}) (= {tmp} {lo_s}) (= {tmp} {diff}))))"
                        ));
                        Some(tmp)
                    }
                    _ => None,
                }
            }
            SymVal::Ite {
                cond,
                then_v,
                else_v,
            } => {
                let c = self.emit_bool(cond)?;
                let t = self.emit_val(then_v)?;
                let e = self.emit_val(else_v)?;
                let tmp = self.fresh_int("ite");
                self.asserts
                    .push(format!("(assert (ite {c} (= {tmp} {t}) (= {tmp} {e})))"));
                Some(tmp)
            }
            SymVal::Bool(_) | SymVal::BitSlice { .. } => None,
        }
    }

    fn emit_bool(&mut self, b: &SymBool) -> Option<String> {
        match b {
            SymBool::Const(true) => Some("true".to_string()),
            SymBool::Const(false) => Some("false".to_string()),
            SymBool::Var(v) => Some(v.clone()),
            SymBool::Not(x) => Some(format!("(not {})", self.emit_bool(x)?)),
            SymBool::And(a, c) => Some(format!(
                "(and {} {})",
                self.emit_bool(a)?,
                self.emit_bool(c)?
            )),
            SymBool::Or(a, c) => Some(format!(
                "(or {} {})",
                self.emit_bool(a)?,
                self.emit_bool(c)?
            )),
            SymBool::EqBool(a, c) => {
                Some(format!("(= {} {})", self.emit_bool(a)?, self.emit_bool(c)?))
            }
            SymBool::Cmp { op, lhs, rhs } => {
                let l = self.emit_val(lhs)?;
                let r = self.emit_val(rhs)?;
                let sym = match op {
                    BinaryOp::Eq => "=",
                    BinaryOp::Ne => return Some(format!("(not (= {l} {r}))")),
                    BinaryOp::Lt => "<",
                    BinaryOp::Le => "<=",
                    BinaryOp::Gt => ">",
                    BinaryOp::Ge => ">=",
                    _ => return None,
                };
                Some(format!("({sym} {l} {r})"))
            }
            SymBool::Ite {
                cond,
                then_b,
                else_b,
            } => Some(format!(
                "(ite {} {} {})",
                self.emit_bool(cond)?,
                self.emit_bool(then_b)?,
                self.emit_bool(else_b)?
            )),
            SymBool::BitTest { .. } => None,
        }
    }

    fn emit_join_app(
        &mut self,
        template: &SymVal,
        a_var: &str,
        b_var: &str,
        out_var: &str,
    ) -> Option<()> {
        let mut binds = BTreeMap::new();
        binds.insert("__p0".to_string(), SymVal::Var(a_var.to_string()));
        binds.insert("__p1".to_string(), SymVal::Var(b_var.to_string()));
        let inst = subst_val(template, &binds);
        let term = self.emit_val(&inst)?;
        self.decls.push(format!("(declare-const {out_var} Int)"));
        self.asserts.push(format!("(assert (= {out_var} {term}))"));
        Some(())
    }

    fn finish(self, header: &str, refute_assert: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "{header}");
        out.push_str("(set-logic QF_LIA)\n");
        for d in self.decls {
            let _ = writeln!(out, "{d}");
        }
        for a in self.asserts {
            let _ = writeln!(out, "{a}");
        }
        let _ = writeln!(out, "{refute_assert}");
        out.push_str("(check-sat)\n");
        out
    }
}

struct BvBuilder {
    width: u32,
    signed: bool,
    decls: Vec<String>,
    asserts: Vec<String>,
    next_tmp: usize,
}

impl BvBuilder {
    fn new(width: u32, signed: bool) -> Self {
        Self {
            width,
            signed,
            decls: Vec::new(),
            asserts: Vec::new(),
            next_tmp: 0,
        }
    }

    fn declare_input(&mut self, name: &str) {
        self.decls
            .push(format!("(declare-const {name} (_ BitVec {}))", self.width));
    }

    fn bv_const(&self, val: i128) -> String {
        let mask: u128 = if self.width >= 128 {
            u128::MAX
        } else {
            (1u128 << self.width) - 1
        };
        let bits = (val as u128) & mask;
        format!("(_ bv{bits} {})", self.width)
    }

    fn signed_bias_expr(&self, term: &str) -> String {
        let sign_bit = 1u128 << (self.width - 1);
        format!("(bvxor {term} (_ bv{sign_bit} {}))", self.width)
    }

    fn emit_val(&mut self, val: &SymVal) -> Option<String> {
        match val {
            SymVal::IntLit(n) => Some(self.bv_const(*n)),
            SymVal::Var(v) => Some(v.clone()),
            SymVal::Neg(x) => Some(format!("(bvneg {})", self.emit_val(x)?)),
            SymVal::BitSlice { base, hi, lo } => {
                let b = self.emit_val(base)?;
                let slice_w = hi.checked_sub(*lo)?.checked_add(1)?;
                if slice_w > self.width {
                    return None;
                }
                let extracted = format!("((_ extract {hi} {lo}) {b})");
                if slice_w == self.width {
                    Some(extracted)
                } else {
                    Some(format!(
                        "((_ zero_extend {}) {extracted})",
                        self.width - slice_w
                    ))
                }
            }
            SymVal::Bin { op, lhs, rhs } => {
                if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                    let l = self.emit_val(lhs)?;
                    let SymVal::IntLit(raw_k) = **rhs else {
                        return None;
                    };
                    let k = u32::try_from(raw_k).ok()?;
                    if k >= self.width {
                        return None;
                    }
                    if k == 0 {
                        return Some(l);
                    }
                    return match op {
                        BinaryOp::Shl => {
                            let hi = self.width - 1 - k;
                            Some(format!("(concat ((_ extract {hi} 0) {l}) (_ bv0 {k}))"))
                        }
                        BinaryOp::Shr => {
                            let hi = self.width - 1;
                            let ext = if self.signed {
                                "sign_extend"
                            } else {
                                "zero_extend"
                            };
                            Some(format!("((_ {ext} {k}) ((_ extract {hi} {k}) {l}))"))
                        }
                        _ => None,
                    };
                }
                let l = self.emit_val(lhs)?;
                let r = self.emit_val(rhs)?;
                match op {
                    BinaryOp::Add | BinaryOp::AddWrap => Some(format!("(bvadd {l} {r})")),
                    BinaryOp::Sub | BinaryOp::SubWrap => Some(format!("(bvsub {l} {r})")),
                    BinaryOp::Mul | BinaryOp::MulWrap => Some(format!("(bvmul {l} {r})")),
                    BinaryOp::BitAnd => Some(format!("(bvand {l} {r})")),
                    BinaryOp::BitOr => Some(format!("(bvor {l} {r})")),
                    BinaryOp::BitXor => Some(format!("(bvxor {l} {r})")),
                    BinaryOp::AddSat if !self.signed => {
                        let ext_l = format!("((_ zero_extend 1) {l})");
                        let ext_r = format!("((_ zero_extend 1) {r})");
                        let sum = format!("(bvadd {ext_l} {ext_r})");
                        let max_bv = self.bv_const(((1i128 << self.width) - 1).max(0));
                        let hi = self.width;
                        let lo_top = self.width - 1;
                        Some(format!(
                            "(ite (= ((_ extract {hi} {hi}) {sum}) #b1) {max_bv} ((_ extract {lo_top} 0) {sum}))"
                        ))
                    }
                    BinaryOp::SubSat if !self.signed => {
                        let zero = self.bv_const(0);
                        Some(format!("(ite (bvuge {l} {r}) (bvsub {l} {r}) {zero})"))
                    }
                    _ => None,
                }
            }
            SymVal::Ite {
                cond,
                then_v,
                else_v,
            } => {
                let c = self.emit_bool(cond)?;
                let t = self.emit_val(then_v)?;
                let e = self.emit_val(else_v)?;
                let tmp = format!("__bv_ite_{}", self.next_tmp);
                self.next_tmp += 1;
                self.decls
                    .push(format!("(declare-const {tmp} (_ BitVec {}))", self.width));
                self.asserts
                    .push(format!("(assert (= {tmp} (ite {c} {t} {e})))"));
                Some(tmp)
            }
            SymVal::Bool(_) => None,
        }
    }

    fn emit_bool(&mut self, b: &SymBool) -> Option<String> {
        match b {
            SymBool::Const(true) => Some("true".to_string()),
            SymBool::Const(false) => Some("false".to_string()),
            SymBool::Var(v) => Some(v.clone()),
            SymBool::Not(x) => Some(format!("(not {})", self.emit_bool(x)?)),
            SymBool::And(a, c) => Some(format!(
                "(and {} {})",
                self.emit_bool(a)?,
                self.emit_bool(c)?
            )),
            SymBool::Or(a, c) => Some(format!(
                "(or {} {})",
                self.emit_bool(a)?,
                self.emit_bool(c)?
            )),
            SymBool::EqBool(a, c) => {
                Some(format!("(= {} {})", self.emit_bool(a)?, self.emit_bool(c)?))
            }
            SymBool::BitTest { base, bit } => {
                let bv = self.emit_val(base)?;
                Some(format!("(= ((_ extract {bit} {bit}) {bv}) #b1)"))
            }
            SymBool::Cmp { op, lhs, rhs } => {
                let l = self.emit_val(lhs)?;
                let r = self.emit_val(rhs)?;
                match op {
                    BinaryOp::Eq => Some(format!("(= {l} {r})")),
                    BinaryOp::Ne => Some(format!("(not (= {l} {r}))")),
                    BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                        let (cl, cr) = if self.signed {
                            (self.signed_bias_expr(&l), self.signed_bias_expr(&r))
                        } else {
                            (l, r)
                        };
                        let bop = match op {
                            BinaryOp::Lt => "bvult",
                            BinaryOp::Le => "bvule",
                            BinaryOp::Gt => "bvugt",
                            BinaryOp::Ge => "bvuge",
                            _ => unreachable!(),
                        };
                        Some(format!("({bop} {cl} {cr})"))
                    }
                    _ => None,
                }
            }
            SymBool::Ite {
                cond,
                then_b,
                else_b,
            } => Some(format!(
                "(ite {} {} {})",
                self.emit_bool(cond)?,
                self.emit_bool(then_b)?,
                self.emit_bool(else_b)?
            )),
        }
    }

    fn emit_join_app(
        &mut self,
        template: &SymVal,
        a_var: &str,
        b_var: &str,
        out_var: &str,
    ) -> Option<()> {
        let mut binds = BTreeMap::new();
        binds.insert("__p0".to_string(), SymVal::Var(a_var.to_string()));
        binds.insert("__p1".to_string(), SymVal::Var(b_var.to_string()));
        let inst = subst_val(template, &binds);
        let term = self.emit_val(&inst)?;
        self.decls.push(format!(
            "(declare-const {out_var} (_ BitVec {}))",
            self.width
        ));
        self.asserts.push(format!("(assert (= {out_var} {term}))"));
        Some(())
    }

    fn finish(self, header: &str, refute_assert: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "{header}");
        out.push_str("(set-logic QF_BV)\n");
        for d in self.decls {
            let _ = writeln!(out, "{d}");
        }
        for a in self.asserts {
            let _ = writeln!(out, "{a}");
        }
        let _ = writeln!(out, "{refute_assert}");
        out.push_str("(check-sat)\n");
        out
    }
}

fn emit_pure_bool_expr(b: &SymBool) -> Option<String> {
    match b {
        SymBool::Const(true) => Some("true".to_string()),
        SymBool::Const(false) => Some("false".to_string()),
        SymBool::Var(v) => Some(v.clone()),
        SymBool::Not(x) => Some(format!("(not {})", emit_pure_bool_expr(x)?)),
        SymBool::And(a, c) => Some(format!(
            "(and {} {})",
            emit_pure_bool_expr(a)?,
            emit_pure_bool_expr(c)?
        )),
        SymBool::Or(a, c) => Some(format!(
            "(or {} {})",
            emit_pure_bool_expr(a)?,
            emit_pure_bool_expr(c)?
        )),
        SymBool::EqBool(a, c) => Some(format!(
            "(= {} {})",
            emit_pure_bool_expr(a)?,
            emit_pure_bool_expr(c)?
        )),
        SymBool::Ite {
            cond,
            then_b,
            else_b,
        } => Some(format!(
            "(ite {} {} {})",
            emit_pure_bool_expr(cond)?,
            emit_pure_bool_expr(then_b)?,
            emit_pure_bool_expr(else_b)?
        )),
        SymBool::BitTest { .. } | SymBool::Cmp { .. } => None,
    }
}

fn build_three_law_scripts(
    subject: &str,
    template: &SymVal,
    domain: LatDomain,
) -> Option<(String, String, String)> {
    let clean_subj = sanitize_smt_comment(subject);
    match domain {
        LatDomain::Bool => {
            let apply_bool = |a: &str, b: &str| -> Option<String> {
                let mut binds = BTreeMap::new();
                binds.insert(
                    "__p0".to_string(),
                    SymVal::Bool(SymBool::Var(a.to_string())),
                );
                binds.insert(
                    "__p1".to_string(),
                    SymVal::Bool(SymBool::Var(b.to_string())),
                );
                let SymVal::Bool(sb) = subst_val(template, &binds) else {
                    return None;
                };
                emit_pure_bool_expr(&sb)
            };
            let j_xx = apply_bool("x", "x")?;
            let idem = format!(
                "; CRDT Idempotence: {clean_subj}\n(set-logic QF_LIA)\n(declare-const x Bool)\n(assert (not (= {j_xx} x)))\n(check-sat)\n"
            );

            let j_xy = apply_bool("x", "y")?;
            let j_yx = apply_bool("y", "x")?;
            let comm = format!(
                "; CRDT Commutativity: {clean_subj}\n(set-logic QF_LIA)\n(declare-const x Bool)\n(declare-const y Bool)\n(assert (not (= {j_xy} {j_yx})))\n(check-sat)\n"
            );

            let j_xy_z = apply_bool("xy", "z")?;
            let j_yz = apply_bool("y", "z")?;
            let j_x_yz = apply_bool("x", "yz")?;
            let assoc = format!(
                "; CRDT Associativity: {clean_subj}\n(set-logic QF_LIA)\n(declare-const x Bool)\n(declare-const y Bool)\n(declare-const z Bool)\n(declare-const xy Bool)\n(declare-const yz Bool)\n(assert (= xy {j_xy}))\n(assert (= yz {j_yz}))\n(assert (not (= {j_xy_z} {j_x_yz})))\n(check-sat)\n"
            );
            Some((idem, comm, assoc))
        }
        LatDomain::Int {
            signed,
            bits,
            lo,
            hi,
        } => {
            if val_is_lia_compatible(template) {
                let mut b1 = LiaBuilder::new(lo, hi);
                b1.declare_bounded_input("x");
                b1.emit_join_app(template, "x", "x", "j_xx")?;
                let idem = b1.finish(
                    &format!("; CRDT Idempotence: {clean_subj}"),
                    "(assert (not (= j_xx x)))",
                );

                let mut b2 = LiaBuilder::new(lo, hi);
                b2.declare_bounded_input("x");
                b2.declare_bounded_input("y");
                b2.emit_join_app(template, "x", "y", "j_xy")?;
                b2.emit_join_app(template, "y", "x", "j_yx")?;
                let comm = b2.finish(
                    &format!("; CRDT Commutativity: {clean_subj}"),
                    "(assert (not (= j_xy j_yx)))",
                );

                let mut b3 = LiaBuilder::new(lo, hi);
                b3.declare_bounded_input("x");
                b3.declare_bounded_input("y");
                b3.declare_bounded_input("z");
                b3.emit_join_app(template, "x", "y", "xy")?;
                b3.emit_join_app(template, "xy", "z", "lhs")?;
                b3.emit_join_app(template, "y", "z", "yz")?;
                b3.emit_join_app(template, "x", "yz", "rhs")?;
                let assoc = b3.finish(
                    &format!("; CRDT Associativity: {clean_subj}"),
                    "(assert (not (= lhs rhs)))",
                );
                Some((idem, comm, assoc))
            } else {
                let w = u32::from(bits);
                let mut b1 = BvBuilder::new(w, signed);
                b1.declare_input("x");
                b1.emit_join_app(template, "x", "x", "j_xx")?;
                let idem = b1.finish(
                    &format!("; CRDT Idempotence: {clean_subj}"),
                    "(assert (not (= j_xx x)))",
                );

                let mut b2 = BvBuilder::new(w, signed);
                b2.declare_input("x");
                b2.declare_input("y");
                b2.emit_join_app(template, "x", "y", "j_xy")?;
                b2.emit_join_app(template, "y", "x", "j_yx")?;
                let comm = b2.finish(
                    &format!("; CRDT Commutativity: {clean_subj}"),
                    "(assert (not (= j_xy j_yx)))",
                );

                let mut b3 = BvBuilder::new(w, signed);
                b3.declare_input("x");
                b3.declare_input("y");
                b3.declare_input("z");
                b3.emit_join_app(template, "x", "y", "xy")?;
                b3.emit_join_app(template, "xy", "z", "lhs")?;
                b3.emit_join_app(template, "y", "z", "yz")?;
                b3.emit_join_app(template, "x", "yz", "rhs")?;
                let assoc = b3.finish(
                    &format!("; CRDT Associativity: {clean_subj}"),
                    "(assert (not (= lhs rhs)))",
                );
                Some((idem, comm, assoc))
            }
        }
    }
}

fn emit_three_law_obligations(
    subject: &str,
    label: &str,
    scripts: Option<(String, String, String)>,
    fail_closed_status: ProofStatus,
    fail_reason: &str,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) -> bool {
    let laws = [
        (
            "crdt_idempotence",
            format!("{label} join-semilattice idempotence (`join(x, x) == x`)"),
            format!("{label} violates CRDT idempotence (`join(x, x) != x`)"),
        ),
        (
            "crdt_commutativity",
            format!("{label} join-semilattice commutativity (`join(x, y) == join(y, x)`)"),
            format!("{label} violates CRDT commutativity (`join(x, y) != join(y, x)`)"),
        ),
        (
            "crdt_associativity",
            format!(
                "{label} join-semilattice associativity (`join(join(x, y), z) == join(x, join(y, z))`)"
            ),
            format!(
                "{label} violates CRDT associativity (`join(join(x, y), z) != join(x, join(y, z))`)"
            ),
        ),
    ];

    let Some((s_idem, s_comm, s_assoc)) = scripts else {
        let clean = sanitize_smt_comment(subject);
        for (kind, desc, _) in &laws {
            let smt2 = format!(
                "; Fail-closed CRDT VC ({kind}) for `{clean}`\n(set-logic QF_LIA)\n(declare-const unsupported Bool)\n(assert unsupported)\n(check-sat)\n"
            );
            push_obligation(
                obligations,
                subject.to_string(),
                (*kind).to_string(),
                desc.clone(),
                smt2,
                fail_closed_status,
                "dekker_smt_builtin".to_string(),
                Some(fail_reason.to_string()),
            );
        }
        return false;
    };

    let mut all_ok = true;
    for ((kind, desc, cex_msg), smt2) in laws.into_iter().zip([s_idem, s_comm, s_assoc]) {
        let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || cex_msg.clone());
        if status != ProofStatus::Proven {
            all_ok = false;
        }
        push_obligation(
            obligations,
            subject.to_string(),
            kind.to_string(),
            desc,
            smt2,
            status,
            solver_name,
            cex,
        );
    }
    all_ok
}

fn builtin_template_for_kind(kind: &str, domain: LatDomain) -> Option<SymVal> {
    match kind {
        "Max" => match domain {
            LatDomain::Int { .. } => {
                let p0 = SymVal::Var("__p0".to_string());
                let p1 = SymVal::Var("__p1".to_string());
                Some(SymVal::Ite {
                    cond: Box::new(SymBool::Cmp {
                        op: BinaryOp::Ge,
                        lhs: Box::new(p0.clone()),
                        rhs: Box::new(p1.clone()),
                    }),
                    then_v: Box::new(p0),
                    else_v: Box::new(p1),
                })
            }
            LatDomain::Bool => None,
        },
        "GCounter" => match domain {
            LatDomain::Int { signed: false, .. } => {
                let p0 = SymVal::Var("__p0".to_string());
                let p1 = SymVal::Var("__p1".to_string());
                Some(SymVal::Ite {
                    cond: Box::new(SymBool::Cmp {
                        op: BinaryOp::Ge,
                        lhs: Box::new(p0.clone()),
                        rhs: Box::new(p1.clone()),
                    }),
                    then_v: Box::new(p0),
                    else_v: Box::new(p1),
                })
            }
            _ => None,
        },
        "Min" => match domain {
            LatDomain::Int { .. } => {
                let p0 = SymVal::Var("__p0".to_string());
                let p1 = SymVal::Var("__p1".to_string());
                Some(SymVal::Ite {
                    cond: Box::new(SymBool::Cmp {
                        op: BinaryOp::Le,
                        lhs: Box::new(p0.clone()),
                        rhs: Box::new(p1.clone()),
                    }),
                    then_v: Box::new(p0),
                    else_v: Box::new(p1),
                })
            }
            LatDomain::Bool => None,
        },
        "BitOr" | "ORSet" | "OrSet" => match domain {
            LatDomain::Bool => Some(SymVal::Bool(SymBool::Or(
                Box::new(SymBool::Var("__p0".to_string())),
                Box::new(SymBool::Var("__p1".to_string())),
            ))),
            LatDomain::Int { signed: false, .. } => Some(SymVal::Bin {
                op: BinaryOp::BitOr,
                lhs: Box::new(SymVal::Var("__p0".to_string())),
                rhs: Box::new(SymVal::Var("__p1".to_string())),
            }),
            _ => None,
        },
        "BitAnd" => match domain {
            LatDomain::Bool => Some(SymVal::Bool(SymBool::And(
                Box::new(SymBool::Var("__p0".to_string())),
                Box::new(SymBool::Var("__p1".to_string())),
            ))),
            LatDomain::Int { signed: false, .. } => Some(SymVal::Bin {
                op: BinaryOp::BitAnd,
                lhs: Box::new(SymVal::Var("__p0".to_string())),
                rhs: Box::new(SymVal::Var("__p1".to_string())),
            }),
            _ => None,
        },
        _ => None,
    }
}

fn column_unsigned_hi(col: &DirColumn, dir: &DirModule) -> Option<i128> {
    if col.physical_index.is_none() || col.is_virtual() {
        return None;
    }
    match domain_of_type_ref(&col.ty, col.packed_bits, dir)? {
        LatDomain::Int {
            signed: false, hi, ..
        } => Some(hi),
        _ => None,
    }
}

fn build_lww_scripts(
    subject: &str,
    region: &DirRegion,
    col: &DirColumn,
    spec: &LatticeColSpec,
    dir: &DirModule,
) -> Option<(String, String, String)> {
    let mut clock_col_name: Option<&str> = None;
    let mut replica_col_name: Option<&str> = None;
    for arg in &spec.args {
        match arg.key.as_deref() {
            Some("clock") => {
                if clock_col_name.replace(arg.value.trim()).is_some() {
                    return None;
                }
            }
            Some("replica") => {
                if replica_col_name.replace(arg.value.trim()).is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let clk_name = clock_col_name?;
    if clk_name == col.name {
        return None;
    }
    let clk_col = region.columns.iter().find(|c| c.name == clk_name)?;
    let clk_hi_val = column_unsigned_hi(clk_col, dir)?;
    let clk_hi = smt_integer(clk_hi_val);

    let rep_hi_val_opt = if let Some(rname) = replica_col_name {
        if rname == col.name || rname == clk_name {
            return None;
        }
        let r_col = region.columns.iter().find(|c| c.name == rname)?;
        Some(column_unsigned_hi(r_col, dir)?)
    } else {
        None
    };

    // When `replica` is present, lexicographic `(clock, replica)` on `[0..=c_hi] x [0..=r_hi]`
    // is strictly order-isomorphic to a single integer timestamp `t = clock * (r_hi + 1) + replica`,
    // eliminating nested disjunctions inside every `ite` while preserving exact total-order semantics.
    let total_ts_hi_opt: Option<Option<String>> = rep_hi_val_opt.map(|r_hi_val| {
        let total_hi = r_hi_val
            .checked_add(1)
            .and_then(|radix| clk_hi_val.checked_mul(radix))
            .and_then(|base| base.checked_add(r_hi_val));
        total_hi.map(smt_integer)
    });

    let val_bounds: Option<(String, String)> =
        match domain_of_type_ref(&col.ty, col.packed_bits, dir) {
            Some(LatDomain::Bool) => Some(("0".to_string(), "1".to_string())),
            Some(LatDomain::Int { lo, hi, .. }) => Some((smt_integer(lo), smt_integer(hi))),
            None => None,
        };

    let clean = sanitize_smt_comment(subject);
    let decl_state = |out: &mut String, tag: &str| {
        if let Some(ref ts_hi_opt) = total_ts_hi_opt {
            let _ = writeln!(out, "(declare-const t_{tag} Int)");
            if let Some(ref ts_hi) = ts_hi_opt {
                let _ = writeln!(out, "(assert (and (<= 0 t_{tag}) (<= t_{tag} {ts_hi})))");
            } else {
                let _ = writeln!(out, "(assert (<= 0 t_{tag}))");
            }
        } else {
            let _ = writeln!(out, "(declare-const c_{tag} Int)");
            let _ = writeln!(out, "(assert (and (<= 0 c_{tag}) (<= c_{tag} {clk_hi})))");
        }
        let _ = writeln!(out, "(declare-const v_{tag} Int)");
        if let Some((ref vlo, ref vhi)) = val_bounds {
            let _ = writeln!(out, "(assert (and (<= {vlo} v_{tag}) (<= v_{tag} {vhi})))");
        }
    };
    let decl_out_state = |out: &mut String, tag: &str| {
        if total_ts_hi_opt.is_some() {
            let _ = writeln!(out, "(declare-const t_{tag} Int)");
        } else {
            let _ = writeln!(out, "(declare-const c_{tag} Int)");
        }
        let _ = writeln!(out, "(declare-const v_{tag} Int)");
    };
    let assert_unique_ts = |out: &mut String, a: &str, b: &str| {
        if total_ts_hi_opt.is_some() {
            let _ = writeln!(out, "(assert (=> (= t_{a} t_{b}) (= v_{a} v_{b})))");
        }
    };
    let emit_merge = |out: &mut String, a: &str, b: &str, m: &str| {
        decl_out_state(out, m);
        if total_ts_hi_opt.is_some() {
            let _ = writeln!(
                out,
                "(assert (ite (> t_{b} t_{a}) (and (= t_{m} t_{b}) (= v_{m} v_{b})) (and (= t_{m} t_{a}) (= v_{m} v_{a}))))"
            );
        } else {
            let _ = writeln!(
                out,
                "(assert (ite (or (> c_{b} c_{a}) (and (= c_{b} c_{a}) (> v_{b} v_{a}))) (and (= c_{m} c_{b}) (= v_{m} v_{b})) (and (= c_{m} c_{a}) (= v_{m} v_{a}))))"
            );
        }
    };
    let eq_states = |a: &str, b: &str| -> String {
        if total_ts_hi_opt.is_some() {
            format!("(and (= t_{a} t_{b}) (= v_{a} v_{b}))")
        } else {
            format!("(and (= c_{a} c_{b}) (= v_{a} v_{b}))")
        }
    };

    // 1. Idempotence
    let mut idem = format!("; CRDT LWW Idempotence: {clean}\n(set-logic QF_LIA)\n");
    decl_state(&mut idem, "x");
    emit_merge(&mut idem, "x", "x", "xx");
    let _ = writeln!(idem, "(assert (not {}))", eq_states("xx", "x"));
    idem.push_str("(check-sat)\n");

    // 2. Commutativity
    let mut comm = format!("; CRDT LWW Commutativity: {clean}\n(set-logic QF_LIA)\n");
    decl_state(&mut comm, "x");
    decl_state(&mut comm, "y");
    assert_unique_ts(&mut comm, "x", "y");
    emit_merge(&mut comm, "x", "y", "xy");
    emit_merge(&mut comm, "y", "x", "yx");
    let _ = writeln!(comm, "(assert (not {}))", eq_states("xy", "yx"));
    comm.push_str("(check-sat)\n");

    // 3. Associativity
    let mut assoc = format!("; CRDT LWW Associativity: {clean}\n(set-logic QF_LIA)\n");
    decl_state(&mut assoc, "x");
    decl_state(&mut assoc, "y");
    decl_state(&mut assoc, "z");
    assert_unique_ts(&mut assoc, "x", "y");
    assert_unique_ts(&mut assoc, "x", "z");
    assert_unique_ts(&mut assoc, "y", "z");
    emit_merge(&mut assoc, "x", "y", "xy");
    emit_merge(&mut assoc, "xy", "z", "lhs");
    emit_merge(&mut assoc, "y", "z", "yz");
    emit_merge(&mut assoc, "x", "yz", "rhs");
    let _ = writeln!(assoc, "(assert (not {}))", eq_states("lhs", "rhs"));
    assoc.push_str("(check-sat)\n");

    Some((idem, comm, assoc))
}

#[allow(clippy::too_many_arguments)]
fn verify_packed_custom_closure(
    subject: &str,
    lat: &FnDecl,
    col_domain: LatDomain,
    lat_domain: LatDomain,
    module: &Module,
    dir: &DirModule,
    mode: VerifyMode,
    solver: SolverCtx<'_>,
    obligations: &mut Vec<ProofObligation>,
) -> bool {
    let (
        LatDomain::Int {
            lo: in_lo,
            hi: in_hi,
            ..
        },
        LatDomain::Int {
            lo: sat_lo,
            hi: sat_hi,
            ..
        },
    ) = (col_domain, lat_domain)
    else {
        return true;
    };
    let fail_status = match mode {
        VerifyMode::Dev => ProofStatus::Unimplemented,
        VerifyMode::Release => ProofStatus::Failed,
    };
    // Lower the lattice body under its backing integer domain (`lat_domain`), NOT the narrow
    // `[PackedBits(W)]` input domain, so saturating/wrapping arithmetic matches runtime width.
    let Some(template) = lower_lattice_fn_template(lat, lat_domain, module, dir, 0) else {
        return false;
    };
    if !val_is_lia_compatible(&template) {
        let clean = sanitize_smt_comment(subject);
        let smt2 = format!(
            "; Fail-closed PackedBits CRDT closure for `{clean}`\n(set-logic QF_LIA)\n(declare-const unsupported Bool)\n(assert unsupported)\n(check-sat)\n"
        );
        push_obligation(
            obligations,
            subject.to_string(),
            "crdt_packed_range".to_string(),
            format!(
                "`{subject}` `[PackedBits]` custom `lattice({})` range closure",
                lat.name
            ),
            smt2,
            fail_status,
            "dekker_smt_builtin".to_string(),
            Some(format!(
                "cannot prove `[PackedBits]` closure for non-linear custom lattice `{}`",
                lat.name
            )),
        );
        return false;
    }

    let mut builder = LiaBuilder::with_sat_bounds(in_lo, in_hi, sat_lo, sat_hi);
    builder.declare_bounded_input("x");
    builder.declare_bounded_input("y");
    let Some(()) = builder.emit_join_app(&template, "x", "y", "j_xy") else {
        return false;
    };
    let smt2 = builder.finish(
        &format!(
            "; CRDT PackedBits Range Closure: {}",
            sanitize_smt_comment(subject)
        ),
        &format!(
            "(assert (or (< j_xy {}) (> j_xy {})))",
            smt_integer(in_lo),
            smt_integer(in_hi)
        ),
    );
    let (status, solver_name, cex) = solve_or_builtin(&smt2, false, solver, || {
        format!(
            "custom `lattice({})` on `{subject}` can produce value outside `[PackedBits]` range `[{in_lo}, {in_hi}]`",
            lat.name
        )
    });
    push_obligation(
        obligations,
        subject.to_string(),
        "crdt_packed_range".to_string(),
        format!(
            "`{subject}` `[PackedBits]` custom `lattice({})` range closure (`[{in_lo}, {in_hi}]`)",
            lat.name
        ),
        smt2,
        status,
        solver_name,
        cex,
    );
    status == ProofStatus::Proven
}

pub(crate) fn verify_crdt_lattices(
    module: &Module,
    dir: &DirModule,
    solver: SolverCtx<'_>,
    mode: VerifyMode,
    fn_proven: &mut BTreeMap<String, bool>,
    obligations: &mut Vec<ProofObligation>,
) {
    let module = dir.mono_module.as_ref().unwrap_or(module);
    let unsupported_status = match mode {
        VerifyMode::Dev => ProofStatus::Unimplemented,
        VerifyMode::Release => ProofStatus::Failed,
    };

    // 1. Verify every top-level `lattice` join function: body safety + 3 join-semilattice laws.
    let mut custom_lat_templates: BTreeMap<String, (LatDomain, Option<SymVal>)> = BTreeMap::new();
    for lat in &module.lattices {
        let start_len = obligations.len();
        verify_function(lat, &lat.name, None, module, dir, solver, mode, obligations);

        if matches!(lat.body, FnBody::Todo) {
            fn_proven.insert(lat.name.clone(), false);
            continue;
        }

        if let Some(domain) = validate_lattice_fn_domain(lat, dir) {
            let template = lower_lattice_fn_template(lat, domain, module, dir, 0);
            let scripts = template
                .as_ref()
                .and_then(|tpl| build_three_law_scripts(&lat.name, tpl, domain));
            let _ = emit_three_law_obligations(
                &lat.name,
                &format!("custom `lattice` `{}`", lat.name),
                scripts,
                unsupported_status,
                &format!(
                    "custom `lattice` `{}` uses construct outside decidable QF_LIA/QF_BV CRDT fragment",
                    lat.name
                ),
                solver,
                obligations,
            );
            custom_lat_templates.insert(lat.name.clone(), (domain, template));
        } else {
            let _ = emit_three_law_obligations(
                &lat.name,
                &format!("custom `lattice` `{}`", lat.name),
                None,
                ProofStatus::Failed,
                &format!(
                    "custom `lattice` `{}` does not have a valid binary scalar signature `(T a, T b) -> T`",
                    lat.name
                ),
                solver,
                obligations,
            );
        }

        let any_bad = obligations[start_len..]
            .iter()
            .any(|o| !matches!(o.status, ProofStatus::Proven));
        fn_proven.insert(lat.name.clone(), !any_bad);
    }

    // 2. Verify every `[Replicated]` region `lattice(...)` column.
    for region in &dir.regions {
        if !region.is_replicated {
            continue;
        }
        let mut region_ok = true;
        for col in &region.columns {
            if col.is_virtual() || col.is_synthesized_grad_for.is_some() {
                continue;
            }
            let Some(spec) = &col.lattice_spec else {
                continue;
            };
            let subject = format!("{}.{}", region.name, col.name);
            let label = format!("`{}` (`lattice({})`)", subject, spec.kind);

            match spec.kind.as_str() {
                "LWW" | "Lww" => {
                    let scripts = build_lww_scripts(&subject, region, col, spec, dir);
                    let ok = emit_three_law_obligations(
                        &subject,
                        &label,
                        scripts,
                        ProofStatus::Failed,
                        &format!(
                            "invalid `LWW` clock/replica metadata configuration on `{subject}`"
                        ),
                        solver,
                        obligations,
                    );
                    if !ok {
                        region_ok = false;
                    }
                }
                "Max" | "Min" | "GCounter" | "BitOr" | "BitAnd" | "ORSet" | "OrSet" => {
                    let scripts = if spec.args.is_empty() {
                        domain_of_type_ref(&col.ty, col.packed_bits, dir)
                            .and_then(|dom| {
                                builtin_template_for_kind(&spec.kind, dom).map(|tpl| (dom, tpl))
                            })
                            .and_then(|(dom, tpl)| build_three_law_scripts(&subject, &tpl, dom))
                    } else {
                        None
                    };
                    let ok = emit_three_law_obligations(
                        &subject,
                        &label,
                        scripts,
                        ProofStatus::Failed,
                        &format!(
                            "column `{subject}` type `{}` is incompatible with built-in `lattice({})`",
                            col.ty.format_dekker(),
                            spec.kind
                        ),
                        solver,
                        obligations,
                    );
                    if !ok {
                        region_ok = false;
                    }
                }
                custom_name => {
                    let lat_ok = fn_proven.get(custom_name).copied().unwrap_or(false);
                    if !lat_ok {
                        region_ok = false;
                    }
                    if let Some(lat_decl) = module.lattices.iter().find(|l| l.name == custom_name) {
                        if let (Some(col_dom), Some(&(lat_dom, _))) = (
                            domain_of_type_ref(&col.ty, col.packed_bits, dir),
                            custom_lat_templates.get(custom_name),
                        ) {
                            let natural_col_dom = domain_of_type_ref(&col.ty, None, dir);
                            if natural_col_dom != Some(lat_dom) {
                                let ok = emit_three_law_obligations(
                                    &subject,
                                    &label,
                                    None,
                                    ProofStatus::Failed,
                                    &format!(
                                        "column `{subject}` type `{}` does not match custom `lattice` `{custom_name}`",
                                        col.ty.format_dekker()
                                    ),
                                    solver,
                                    obligations,
                                );
                                if !ok {
                                    region_ok = false;
                                }
                            } else if col.packed_bits.is_some()
                                && col_dom != lat_dom
                                && !verify_packed_custom_closure(
                                    &subject,
                                    lat_decl,
                                    col_dom,
                                    lat_dom,
                                    module,
                                    dir,
                                    mode,
                                    solver,
                                    obligations,
                                )
                            {
                                region_ok = false;
                            }
                        } else {
                            region_ok = false;
                        }
                    } else {
                        let ok = emit_three_law_obligations(
                            &subject,
                            &label,
                            None,
                            ProofStatus::Failed,
                            &format!("unknown `lattice({custom_name})` on `{subject}`"),
                            solver,
                            obligations,
                        );
                        if !ok {
                            region_ok = false;
                        }
                    }
                }
            }
        }
        fn_proven.entry(region.name.clone()).or_insert(region_ok);
    }
}

#[cfg(test)]
mod tests {
    use crate::{verify_module_with_mode, ProofStatus, SolverBackend, VerifyMode};
    use dekker_dir::lower_to_dir;
    use dekker_front::diag::DiagnosticBag;
    use dekker_front::parser::parse_module;

    fn prove_src(src: &str, mode: VerifyMode) -> crate::VerificationReport {
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        let dir = lower_to_dir(&module, &mut diags);
        verify_module_with_mode(&module, &dir, SolverBackend::Builtin, mode)
    }

    #[test]
    fn f22_proves_custom_lia_bv_bool_and_builtin_lww_crdt_semilattices() {
        let src = r#"
namespace Test.CrdtProofOk;

pub lattice u64 MaxU64(u64 a, u64 b) {
    if (a >= b) {
        return a;
    }
    return b;
}

pub lattice u32 BitSetUnion(u32 a, u32 b) {
    return a | b;
}

pub lattice bool AnyTrue(bool a, bool b) {
    return a || b;
}

[Replicated]
pub region NodeState[64] {
    lattice(GCounter) u64 Requests;
    lattice(Min) i32 MinLatency;
    lattice(ORSet) u64 TagMask;
    lattice(MaxU64) u64 PeakLoad;
    lattice(BitSetUnion) u32 Features;
    lattice(AnyTrue) bool Poisoned;
    lattice(LWW, clock = Ts, replica = ReplicaId) i64 ConfigVal;
    lattice(LWW, clock = Ts) u64 SimpleLww;
    u64 Ts;
    u32 ReplicaId;
}

claim "CRDT custom and region lattices converge" {
    verify static_proof(MaxU64);
    verify static_proof(BitSetUnion);
    verify static_proof(AnyTrue);
    verify static_proof(NodeState);
}
"#;
        let report = prove_src(src, VerifyMode::Release);
        assert_eq!(
            report.overall_status(),
            "VERIFIED",
            "expected VERIFIED report:\n{}",
            report.to_human("crdt_ok.dk")
        );

        for subj in [
            "MaxU64",
            "BitSetUnion",
            "AnyTrue",
            "NodeState.Requests",
            "NodeState.MinLatency",
            "NodeState.TagMask",
            "NodeState.ConfigVal",
            "NodeState.SimpleLww",
        ] {
            for law in [
                "crdt_idempotence",
                "crdt_commutativity",
                "crdt_associativity",
            ] {
                assert!(
                    report.obligations.iter().any(|o| o.subject == subj
                        && o.kind == law
                        && o.status == ProofStatus::Proven),
                    "missing PROVEN ({subj} :: {law}) in:\n{}",
                    report.to_human("crdt_ok.dk")
                );
            }
        }
    }

    #[test]
    fn f22_refutes_non_idempotent_non_commutative_and_non_associative_lattices() {
        let src = r#"
namespace Test.CrdtProofFail;

lattice u64 BadWrapSum(u64 a, u64 b) {
    return a +% b;
}

lattice u64 FirstWins(u64 a, u64 b) {
    return a;
}

lattice u64 NonAssoc(u64 a, u64 b) {
    if (a == b) {
        return a;
    }
    if (a > b) {
        return a - 1;
    }
    return b - 1;
}

claim "BadWrapSum cannot prove" {
    verify static_proof(BadWrapSum);
}
"#;
        let report = prove_src(src, VerifyMode::Release);
        assert_eq!(report.overall_status(), "FAILED");

        let idem_fail = report
            .obligations
            .iter()
            .find(|o| o.subject == "BadWrapSum" && o.kind == "crdt_idempotence")
            .expect("BadWrapSum idempotence VC");
        assert_eq!(idem_fail.status, ProofStatus::Failed);
        assert!(
            idem_fail
                .counterexample
                .as_deref()
                .is_some_and(|c| c.contains("witness:")),
            "expected counterexample witness on BadWrapSum, got: {:?}",
            idem_fail.counterexample
        );

        let comm_fail = report
            .obligations
            .iter()
            .find(|o| o.subject == "FirstWins" && o.kind == "crdt_commutativity")
            .expect("FirstWins commutativity VC");
        assert_eq!(comm_fail.status, ProofStatus::Failed);
        assert!(comm_fail
            .counterexample
            .as_deref()
            .is_some_and(|c| c.contains("witness:")));

        let assoc_fail = report
            .obligations
            .iter()
            .find(|o| o.subject == "NonAssoc" && o.kind == "crdt_associativity")
            .expect("NonAssoc associativity VC");
        assert_eq!(assoc_fail.status, ProofStatus::Failed);
        assert!(assoc_fail
            .counterexample
            .as_deref()
            .is_some_and(|c| c.contains("witness:")));

        let claim_fail = report
            .obligations
            .iter()
            .find(|o| o.subject == "BadWrapSum" && o.kind == "static_proof_claim")
            .expect("BadWrapSum static_proof_claim");
        assert_eq!(claim_fail.status, ProofStatus::Failed);
    }

    #[test]
    fn f22_fails_closed_on_unsupported_loop_inside_custom_lattice() {
        let src = r#"
namespace Test.CrdtFailClosed;

lattice u64 LoopLat(u64 a, u64 b) {
    u64 cur = a;
    while (cur < b) {
        cur = cur +% 1;
    }
    return cur;
}
"#;
        let dev_rep = prove_src(src, VerifyMode::Dev);
        assert!(dev_rep.obligations.iter().any(|o| o.subject == "LoopLat"
            && o.kind == "crdt_idempotence"
            && o.status == ProofStatus::Unimplemented));

        let rel_rep = prove_src(src, VerifyMode::Release);
        assert!(rel_rep.obligations.iter().any(|o| o.subject == "LoopLat"
            && o.kind == "crdt_idempotence"
            && o.status == ProofStatus::Failed));
    }

    #[test]
    fn f22_refutes_inner_scope_shadow_bypass_commutativity() {
        let src = r#"
namespace Test.CrdtShadowBypass;

lattice u64 ShadowBypass(u64 a, u64 b) {
    u64 res = a;
    if (a < b) {
        u64 res = b;
    }
    return res;
}
"#;
        let report = prove_src(src, VerifyMode::Release);
        assert_eq!(report.overall_status(), "FAILED");
        let comm = report
            .obligations
            .iter()
            .find(|o| o.subject == "ShadowBypass" && o.kind == "crdt_commutativity")
            .expect("ShadowBypass commutativity VC");
        assert_eq!(
            comm.status,
            ProofStatus::Failed,
            "ShadowBypass must NOT prove commutative:\n{}",
            report.to_human("shadow.dk")
        );
        assert!(
            comm.counterexample
                .as_deref()
                .is_some_and(|c| c.contains("witness:")),
            "expected concrete witness for ShadowBypass, got: {:?}",
            comm.counterexample
        );
    }

    #[test]
    fn f22_refutes_packed_bits_flat_top_saturating_overflow() {
        let src = r#"
namespace Test.CrdtPackedFlatTop;

lattice u8 FlatTop(u8 a, u8 b) {
    if (a == b) {
        return a;
    }
    return a +| 255;
}

[Replicated]
region PackedState[64] {
    [PackedBits(4)] lattice(FlatTop) u8 Level;
}
"#;
        let report = prove_src(src, VerifyMode::Release);
        assert_eq!(report.overall_status(), "FAILED");
        let packed = report
            .obligations
            .iter()
            .find(|o| o.subject == "PackedState.Level" && o.kind == "crdt_packed_range")
            .expect("PackedState.Level crdt_packed_range VC");
        assert_eq!(
            packed.status,
            ProofStatus::Failed,
            "FlatTop saturates to u8::MAX=255 > 15 and must fail crdt_packed_range:\n{}",
            report.to_human("flattop.dk")
        );
        assert!(
            packed
                .counterexample
                .as_deref()
                .is_some_and(|c| c.contains("witness:")),
            "expected concrete witness for FlatTop packed range overflow, got: {:?}",
            packed.counterexample
        );
    }
}
