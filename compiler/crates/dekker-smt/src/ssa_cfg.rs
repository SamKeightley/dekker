#![forbid(unsafe_code)]

//! DIR -> SSA Basic-Block Control-Flow Graph (CFG) lowering for Phase 3 (`P3.2`).

use std::collections::{BTreeMap, BTreeSet};

use dekker_dir::DirModule;
use dekker_front::ast::{Expr, ExprId, FnBody, FnDecl, Module, Stmt, StmtId};
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_standalone_expr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaSort {
    Int { signed: bool, bits: u32 },
    UnboundedInt,
    Bool,
    Float { bits: u32 },
    Span { elem_bytes: u32 },
    Arena,
    Region(String),
    Opaque,
}

impl SsaSort {
    pub fn is_int(&self) -> bool {
        matches!(self, Self::Int { .. } | Self::UnboundedInt)
    }

    pub fn int_bounds(&self) -> Option<(i128, i128)> {
        match *self {
            Self::Int {
                signed: false,
                bits,
            } if bits > 0 && bits < 128 => Some((0, (1i128 << bits) - 1)),
            Self::Int { signed: true, bits } if bits > 0 && bits < 128 => {
                let lo = -(1i128 << (bits - 1));
                let hi = (1i128 << (bits - 1)) - 1;
                Some((lo, hi))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SsaVar {
    pub base: String,
    pub version: u32,
    pub sort: SsaSort,
}

impl SsaVar {
    pub fn smt_name(&self) -> String {
        let mut clean = String::with_capacity(self.base.len() + 12);
        clean.push_str("v_");
        for ch in self.base.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                clean.push(ch);
            } else {
                clean.push('_');
            }
        }
        clean.push('_');
        clean.push_str(&self.version.to_string());
        clean
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaBinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    AddWrap,
    SubWrap,
    MulWrap,
    AddSat,
    SubSat,
    MulSat,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Implies,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaUnOp {
    Not,
    Neg,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SsaConvKind {
    ProvenTo,
    ClampTo,
    TryToPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsaExpr {
    IntConst(i128),
    BoolConst(bool),
    Var(SsaVar),
    OldVar(String, SsaSort),
    RegionSum {
        region: String,
        col: String,
        old: bool,
    },
    RegionMetric {
        region: String,
        metric: String,
    },
    SpanLen(SsaVar),
    ArenaUsed(SsaVar),
    ArenaCap(SsaVar),
    Unary {
        op: SsaUnOp,
        rhs: Box<SsaExpr>,
        sort: SsaSort,
    },
    Binary {
        op: SsaBinOp,
        lhs: Box<SsaExpr>,
        rhs: Box<SsaExpr>,
        sort: SsaSort,
    },
    Ite {
        cond: Box<SsaExpr>,
        then_val: Box<SsaExpr>,
        else_val: Box<SsaExpr>,
        sort: SsaSort,
    },
    Conversion {
        src: Box<SsaExpr>,
        from_sort: SsaSort,
        to_sort: SsaSort,
        kind: SsaConvKind,
    },
    Uninterp {
        tag: String,
        sort: SsaSort,
    },
}

impl SsaExpr {
    pub fn sort(&self) -> SsaSort {
        match self {
            Self::IntConst(_)
            | Self::RegionSum { .. }
            | Self::RegionMetric { .. }
            | Self::SpanLen(_)
            | Self::ArenaUsed(_)
            | Self::ArenaCap(_) => SsaSort::UnboundedInt,
            Self::BoolConst(_) => SsaSort::Bool,
            Self::Var(v) => v.sort.clone(),
            Self::OldVar(_, s)
            | Self::Unary { sort: s, .. }
            | Self::Binary { sort: s, .. }
            | Self::Ite { sort: s, .. }
            | Self::Conversion { to_sort: s, .. }
            | Self::Uninterp { sort: s, .. } => s.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsignedArithOp {
    Add,
    Mul,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedArithOp {
    Add,
    Sub,
    Mul,
    Neg,
    DivMinNegOne,
    RemMinNegOne,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyCheckKind {
    UnsignedUnderflow {
        bits: u32,
    },
    UnsignedOverflow {
        op: UnsignedArithOp,
        bits: u32,
    },
    SignedOverflow {
        op: SignedArithOp,
        bits: u32,
    },
    DivByZero {
        signed: bool,
        bits: u32,
        is_rem: bool,
    },
    ShiftWidth {
        signed: bool,
        bits: u32,
        is_left: bool,
    },
    ShiftOverflow {
        signed: bool,
        bits: u32,
    },
    ProvenConversion {
        target_ty: String,
        min_val: i128,
        max_val: i128,
    },
    /// `is_subslice == false`: `idx < len` (`lhs = idx`, `rhs = Some(len)`);
    /// `is_subslice == true`: `start <= cap && slice_len <= cap - start` (`lhs = start`, `rhs = Some(slice_len)`, `extra = Some(cap)`).
    SliceBounds {
        is_subslice: bool,
    },
    /// `is_range == false`: `bit < bits` (`lhs = bit`);
    /// `is_range == true`: `lo <= hi && hi < bits` (`lhs = hi`, `rhs = Some(lo)`).
    BitBounds {
        bits: u32,
        is_range: bool,
    },
    /// `offset + needed_bytes <= span_len` (`lhs = offset`, `rhs = Some(span_len)`).
    WireBounds {
        needed_bytes: u32,
    },
    /// Call-site callee `requires` predicate (`lhs` must hold).
    CallRequires,
    /// Loop invariant predicate (`lhs` must hold). `step` is true on the latch.
    LoopInvariant {
        step: bool,
    },
}

#[derive(Debug, Clone)]
pub struct SsaCheckSite {
    pub kind: SafetyCheckKind,
    pub lhs: SsaExpr,
    pub rhs: Option<SsaExpr>,
    pub extra: Option<SsaExpr>,
    /// Intra-expression short-circuit guards (e.g. `A` on RHS of `A && B`, `!A` on RHS of `A || B`).
    pub inline_guard: Vec<SsaExpr>,
    pub source_expr: String,
    pub expr_id: Option<ExprId>,
    pub stmt_id: Option<StmtId>,
}

#[derive(Debug, Clone)]
pub struct SsaPhi {
    pub dst: SsaVar,
    pub incoming: Vec<(BlockId, SsaExpr)>,
}

#[derive(Debug, Clone)]
pub enum SsaInst {
    Assign { dst: SsaVar, val: SsaExpr },
    Assume { pred: SsaExpr, reason: String },
    Check(SsaCheckSite),
}

#[derive(Debug, Clone)]
pub enum SsaTerminator {
    Goto(BlockId),
    Branch {
        cond: SsaExpr,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Return {
        val: Option<SsaExpr>,
        is_ok: Option<bool>,
    },
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct SsaBlock {
    pub id: BlockId,
    pub phis: Vec<SsaPhi>,
    pub insts: Vec<SsaInst>,
    pub term: SsaTerminator,
    pub idom: Option<BlockId>,
}

#[derive(Debug, Clone)]
pub struct SsaFnCfg {
    pub subject: String,
    pub entry: BlockId,
    pub blocks: Vec<SsaBlock>,
    pub param_vars: Vec<(String, SsaVar)>,
    pub ret_sort: Option<SsaSort>,
    pub is_result_ty: bool,
}

pub fn lower_fn_to_ssa_cfg(
    f: &FnDecl,
    subject: &str,
    self_ty: Option<&str>,
    module: &Module,
    dir: &DirModule,
) -> Option<SsaFnCfg> {
    let FnBody::Block(stmts) = &f.body else {
        return None;
    };
    let mut lower = Lowerer::new(f, subject, self_ty, module, dir);
    lower.bind_params()?;
    lower.emit_entry_assumes()?;
    lower.lower_scoped_stmts(stmts)?;
    if !lower.terminated {
        lower.terminate(SsaTerminator::Return {
            val: None,
            is_ok: None,
        });
    }
    lower.compute_idoms();
    Some(lower.finish())
}

#[derive(Clone)]
struct ColKeyMeta {
    root: String,
    idx_key: Option<String>,
    col: String,
    index_idents: BTreeSet<String>,
}

struct Lowerer<'a> {
    f: &'a FnDecl,
    subject: String,
    self_ty: Option<&'a str>,
    module: &'a Module,
    dir: &'a DirModule,
    blocks: Vec<SsaBlock>,
    current: BlockId,
    versions: BTreeMap<String, SsaVar>,
    sorts: BTreeMap<String, SsaSort>,
    preds: Vec<Vec<BlockId>>,
    terminated: bool,
    inline_guards: Vec<SsaExpr>,
    param_vars: Vec<(String, SsaVar)>,
    ghost_depth: u32,
    loop_depth: u32,
    loops: Vec<LoopCtx>,
    /// Cursor or foreach binding -> region argument ident.
    cursor_of: BTreeMap<String, String>,
    /// Lexical scope stack of deferred statement blocks (`defer { ... }`), executed LIFO.
    defer_scopes: Vec<Vec<Vec<StmtId>>>,
    in_defer: u32,
    /// Metadata for materialized `col_*` SSA variables to track cross-row `(region, col)` aliasing.
    col_meta: BTreeMap<String, ColKeyMeta>,
    /// Contextual target integer sort from enclosing typed `VarDecl`, `Assign`, `Return`, or call parameter.
    expected_sort: Option<SsaSort>,
}

#[derive(Clone)]
struct LoopCtx {
    #[allow(dead_code)]
    header: BlockId,
    latch: BlockId,
    after: BlockId,
    #[allow(dead_code)]
    step: Option<StmtId>,
    defer_scope_depth: usize,
    exits: Vec<(BlockId, BTreeMap<String, SsaVar>)>,
    latch_incoming: Vec<(BlockId, BTreeMap<String, SsaVar>)>,
}

impl<'a> Lowerer<'a> {
    fn new(
        f: &'a FnDecl,
        subject: &str,
        self_ty: Option<&'a str>,
        module: &'a Module,
        dir: &'a DirModule,
    ) -> Self {
        let entry = SsaBlock {
            id: BlockId(0),
            phis: Vec::new(),
            insts: Vec::new(),
            term: SsaTerminator::Unreachable,
            idom: None,
        };
        Self {
            f,
            subject: subject.to_string(),
            self_ty,
            module,
            dir,
            blocks: vec![entry],
            current: BlockId(0),
            versions: BTreeMap::new(),
            sorts: BTreeMap::new(),
            preds: vec![Vec::new()],
            terminated: false,
            inline_guards: Vec::new(),
            param_vars: Vec::new(),
            ghost_depth: if f.is_ghost { 1 } else { 0 },
            loop_depth: 0,
            loops: Vec::new(),
            cursor_of: BTreeMap::new(),
            defer_scopes: Vec::new(),
            in_defer: 0,
            col_meta: BTreeMap::new(),
            expected_sort: None,
        }
    }

    fn finish(self) -> SsaFnCfg {
        SsaFnCfg {
            subject: self.subject,
            entry: BlockId(0),
            blocks: self.blocks,
            param_vars: self.param_vars,
            ret_sort: sort_of_type(&self.f.ret_ty.name),
            is_result_ty: self.f.ret_ty.error_ty.is_some(),
        }
    }

    fn new_block(&mut self) -> BlockId {
        let id = BlockId(self.blocks.len());
        self.blocks.push(SsaBlock {
            id,
            phis: Vec::new(),
            insts: Vec::new(),
            term: SsaTerminator::Unreachable,
            idom: None,
        });
        self.preds.push(Vec::new());
        id
    }

    fn switch_to(&mut self, id: BlockId) {
        self.current = id;
        self.terminated = !matches!(self.blocks[id.0].term, SsaTerminator::Unreachable);
    }

    fn emit(&mut self, inst: SsaInst) {
        if !self.terminated {
            self.blocks[self.current.0].insts.push(inst);
        }
    }

    fn terminate(&mut self, term: SsaTerminator) {
        if self.terminated {
            return;
        }
        match &term {
            SsaTerminator::Goto(dst) => self.preds[dst.0].push(self.current),
            SsaTerminator::Branch {
                then_bb, else_bb, ..
            } => {
                self.preds[then_bb.0].push(self.current);
                self.preds[else_bb.0].push(self.current);
            }
            _ => {}
        }
        self.blocks[self.current.0].term = term;
        self.terminated = true;
    }

    fn fresh(&mut self, base: &str, sort: SsaSort) -> SsaVar {
        let version = self.versions.get(base).map(|v| v.version + 1).unwrap_or(0);
        let var = SsaVar {
            base: base.to_string(),
            version,
            sort: sort.clone(),
        };
        self.versions.insert(base.to_string(), var.clone());
        self.sorts.insert(base.to_string(), sort);
        var
    }

    fn current_var(&self, name: &str) -> Option<SsaVar> {
        self.versions.get(name).cloned()
    }

    fn bind_params(&mut self) -> Option<()> {
        for p in &self.f.params {
            let ty = dekker_dir::refinement::unwrap_alias_type_ref(&p.ty, &self.dir.type_aliases);
            let sort = if p.name == "self" {
                if let Some(name) = self.self_ty {
                    SsaSort::Region(name.to_string())
                } else {
                    sort_of_type(&ty.name).unwrap_or(SsaSort::Opaque)
                }
            } else if self.dir.region_index.contains_key(&ty.name) {
                SsaSort::Region(ty.name.clone())
            } else {
                sort_of_type(&ty.name).unwrap_or(SsaSort::Opaque)
            };
            let var = SsaVar {
                base: p.name.clone(),
                version: 0,
                sort: sort.clone(),
            };
            self.versions.insert(p.name.clone(), var.clone());
            self.sorts.insert(p.name.clone(), sort);
            self.param_vars.push((p.name.clone(), var));
        }
        Some(())
    }

    fn emit_entry_assumes(&mut self) -> Option<()> {
        let params = self.param_vars.clone();
        for (name, var) in params {
            if let Some((lo, hi)) = var.sort.int_bounds() {
                self.emit(SsaInst::Assume {
                    pred: and_expr(
                        cmp(
                            SsaBinOp::Le,
                            SsaExpr::IntConst(lo),
                            SsaExpr::Var(var.clone()),
                        ),
                        cmp(
                            SsaBinOp::Le,
                            SsaExpr::Var(var.clone()),
                            SsaExpr::IntConst(hi),
                        ),
                    ),
                    reason: format!("param_width:{name}"),
                });
            }
            if matches!(var.sort, SsaSort::Span { .. }) {
                self.emit(SsaInst::Assume {
                    pred: cmp(
                        SsaBinOp::Ge,
                        SsaExpr::SpanLen(var.clone()),
                        SsaExpr::IntConst(0),
                    ),
                    reason: format!("span_len:{name}"),
                });
            }
            if let Some(param) = self.f.params.iter().find(|p| p.name == name) {
                for pred in dekker_dir::refinement::effective_refinement_predicates(
                    &param.ty,
                    &self.dir.type_aliases,
                ) {
                    if let Some(ssa) = lower_refinement_pred(&pred, &var) {
                        self.emit(SsaInst::Assume {
                            pred: ssa,
                            reason: format!("refinement:{name}"),
                        });
                    }
                }
            }
        }
        let used_names = collect_fn_idents(self.f, &self.module.arena);
        for (name, value) in &self.dir.const_values {
            if !used_names.contains(name) {
                continue;
            }
            match value {
                dekker_dir::comptime::ConstValue::Int(v) => {
                    let var = self.fresh(name, SsaSort::UnboundedInt);
                    self.emit(SsaInst::Assign {
                        dst: var.clone(),
                        val: SsaExpr::IntConst(*v),
                    });
                }
                dekker_dir::comptime::ConstValue::Bool(v) => {
                    let var = self.fresh(name, SsaSort::Bool);
                    self.emit(SsaInst::Assign {
                        dst: var.clone(),
                        val: SsaExpr::BoolConst(*v),
                    });
                }
            }
        }
        let mut used_regions = BTreeSet::new();
        if let Some(self_ty) = self.self_ty {
            used_regions.insert(self_ty.to_string());
        }
        for p in &self.f.params {
            let ty = dekker_dir::refinement::unwrap_alias_type_ref(&p.ty, &self.dir.type_aliases);
            if self.dir.region_index.contains_key(&ty.name) {
                used_regions.insert(ty.name.clone());
            }
        }
        for name in &used_names {
            if self.dir.region_index.contains_key(name) {
                used_regions.insert(name.clone());
            }
        }
        for region in &self.dir.regions {
            if region.is_resizable || !used_regions.contains(&region.name) {
                continue;
            }
            self.emit(SsaInst::Assume {
                pred: cmp(
                    SsaBinOp::Eq,
                    SsaExpr::RegionMetric {
                        region: region.name.clone(),
                        metric: "Capacity".into(),
                    },
                    SsaExpr::IntConst(i128::from(region.capacity)),
                ),
                reason: format!("capacity:{}", region.name),
            });
        }
        for contract in &self.f.contracts {
            if contract.kind == dekker_front::ast::ContractKind::Requires {
                if let Some(eid) = contract.expr {
                    self.ghost_depth += 1;
                    let pred_opt = self.lower_expr(eid);
                    self.ghost_depth -= 1;
                    let pred = pred_opt?;
                    self.emit(SsaInst::Assume {
                        pred,
                        reason: "requires".into(),
                    });
                }
            }
        }
        Some(())
    }

    fn lower_scoped_stmts(&mut self, stmts: &[StmtId]) -> Option<()> {
        self.defer_scopes.push(Vec::new());
        let res = self.lower_stmts(stmts);
        let defers = self.defer_scopes.pop().unwrap_or_default();
        res?;
        if !self.terminated && self.in_defer == 0 {
            for body in defers.into_iter().rev() {
                if self.terminated {
                    break;
                }
                self.in_defer += 1;
                let dres = self.lower_stmts(&body);
                self.in_defer -= 1;
                dres?;
            }
        }
        Some(())
    }

    fn run_defers_from(&mut self, min_depth: usize) -> Option<()> {
        if self.in_defer > 0 || min_depth >= self.defer_scopes.len() {
            return Some(());
        }
        let scopes = self.defer_scopes[min_depth..].to_vec();
        for scope in scopes.into_iter().rev() {
            for body in scope.into_iter().rev() {
                if self.terminated {
                    break;
                }
                self.in_defer += 1;
                let res = self.lower_stmts(&body);
                self.in_defer -= 1;
                res?;
            }
        }
        Some(())
    }

    fn lower_stmts(&mut self, stmts: &[StmtId]) -> Option<()> {
        for &sid in stmts {
            if self.terminated {
                break;
            }
            self.lower_stmt(sid)?;
        }
        Some(())
    }

    fn lower_stmt(&mut self, sid: StmtId) -> Option<()> {
        let stmt = self.module.arena.stmt(sid).clone();
        let ghost_stmt = self.module.arena.ghost_stmts.contains(&sid);
        if ghost_stmt {
            self.ghost_depth += 1;
        }
        let result = self.lower_stmt_inner(sid, stmt);
        if ghost_stmt {
            self.ghost_depth -= 1;
        }
        result
    }

    fn lower_stmt_inner(&mut self, sid: StmtId, stmt: Stmt) -> Option<()> {
        match stmt {
            Stmt::VarDecl { ty, name, init, .. } => {
                let n = self.module.arena.text.resolve(name).to_string();
                let declared_sort = ty.as_ref().and_then(|t| {
                    let base =
                        dekker_dir::refinement::unwrap_alias_type_ref(t, &self.dir.type_aliases);
                    sort_of_type(&base.name)
                });
                let prev_expected = self.expected_sort.clone();
                if matches!(declared_sort, Some(SsaSort::Int { .. })) {
                    self.expected_sort = declared_sort.clone();
                }
                let val_opt = self.lower_expr(init);
                self.expected_sort = prev_expected;
                let val = val_opt?;
                let sort = declared_sort
                    .or_else(|| {
                        self.dir
                            .expr_types
                            .get(&init)
                            .and_then(|t| sort_of_type(&t.name))
                    })
                    .unwrap_or_else(|| match val.sort() {
                        SsaSort::UnboundedInt => SsaSort::Opaque,
                        other => other,
                    });
                let dst = self.fresh(&n, sort);
                if matches!(dst.sort, SsaSort::Span { .. }) {
                    if let SsaExpr::Var(src_v) = &val {
                        if matches!(src_v.sort, SsaSort::Span { .. }) {
                            self.emit(SsaInst::Assume {
                                pred: cmp(
                                    SsaBinOp::Eq,
                                    SsaExpr::SpanLen(dst.clone()),
                                    SsaExpr::SpanLen(src_v.clone()),
                                ),
                                reason: "span_alias_len".into(),
                            });
                        }
                    }
                }
                self.emit(SsaInst::Assign { dst, val });
            }
            Stmt::Assign { target, op, value } => {
                self.lower_assign(sid, target, op, value)?;
            }
            Stmt::ExprStmt(eid) => {
                let _ = self.lower_expr(eid)?;
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if self.module.arena.comptime_if_stmts.contains(&sid) {
                    let take_then = self
                        .dir
                        .comptime_branches
                        .get(&sid)
                        .copied()
                        .unwrap_or(true);
                    if take_then {
                        self.lower_stmts(&then_body)?;
                    } else {
                        self.lower_stmts(&else_body)?;
                    }
                    return Some(());
                }
                self.lower_if(cond, &then_body, &else_body)?;
            }
            Stmt::While { cond, body } => {
                self.lower_loop(sid, Some(cond), &body, None, None)?;
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let n = self.module.arena.text.resolve(var).to_string();
                let start_e = self.lower_expr(start)?;
                let end_e = self.lower_expr(end)?;
                let sort = self
                    .dir
                    .expr_types
                    .get(&start)
                    .and_then(|t| sort_of_type(&t.name))
                    .unwrap_or(SsaSort::UnboundedInt);
                let dst = self.fresh(&n, sort);
                self.emit(SsaInst::Assign {
                    dst: dst.clone(),
                    val: start_e.clone(),
                });
                self.lower_loop(sid, None, &body, Some((dst, start_e, end_e)), None)?;
            }
            Stmt::Return(val) => {
                let ret_sort = sort_of_type(&self.f.ret_ty.name);
                let prev_expected = self.expected_sort.clone();
                if matches!(ret_sort, Some(SsaSort::Int { .. })) {
                    self.expected_sort = ret_sort;
                }
                let lowered_res = if let Some(eid) = val {
                    self.lower_expr(eid).map(Some)
                } else {
                    Some(None)
                };
                self.expected_sort = prev_expected;
                let lowered = lowered_res?;
                self.run_defers_from(0)?;
                self.terminate(SsaTerminator::Return {
                    val: lowered,
                    is_ok: None,
                });
            }
            Stmt::Break => {
                if let Some((after, defer_depth)) = self
                    .loops
                    .last()
                    .map(|ctx| (ctx.after, ctx.defer_scope_depth))
                {
                    self.run_defers_from(defer_depth)?;
                    let exit = (self.current, self.versions.clone());
                    if let Some(ctx) = self.loops.last_mut() {
                        ctx.exits.push(exit);
                    }
                    self.terminate(SsaTerminator::Goto(after));
                } else {
                    self.terminate(SsaTerminator::Unreachable);
                }
            }
            Stmt::Continue => {
                if let Some((latch, defer_depth)) = self
                    .loops
                    .last()
                    .map(|ctx| (ctx.latch, ctx.defer_scope_depth))
                {
                    self.run_defers_from(defer_depth)?;
                    let incoming = (self.current, self.versions.clone());
                    if let Some(ctx) = self.loops.last_mut() {
                        ctx.latch_incoming.push(incoming);
                    }
                    self.terminate(SsaTerminator::Goto(latch));
                } else {
                    self.terminate(SsaTerminator::Unreachable);
                }
            }
            Stmt::GhostBlock(body) => {
                self.ghost_depth += 1;
                let res = self.lower_scoped_stmts(&body);
                self.ghost_depth -= 1;
                res?;
            }
            Stmt::Defer { body } => {
                if let Some((heid, _)) = self.module.arena.handle_stmts.get(&sid).cloned() {
                    let _ = self.lower_expr(heid)?;
                    self.lower_scoped_stmts(&body)?;
                } else if let Some(scope) = self.defer_scopes.last_mut() {
                    scope.push(body);
                } else {
                    self.lower_stmts(&body)?;
                }
            }
            Stmt::Parallel(body) => {
                self.lower_scoped_stmts(&body)?;
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let n = self.module.arena.text.resolve(var).to_string();
                let val = self.lower_expr(init)?;
                let val_sort = self
                    .dir
                    .expr_types
                    .get(&init)
                    .and_then(|t| sort_of_type(t.name.trim_end_matches('?')))
                    .unwrap_or_else(|| val.sort());
                let pred = SsaExpr::Uninterp {
                    tag: format!("with_ok_{}_{}", n, sid.0),
                    sort: SsaSort::Bool,
                };
                let then_bb = self.new_block();
                let else_bb = self.new_block();
                let join_bb = self.new_block();
                self.terminate(SsaTerminator::Branch {
                    cond: pred.clone(),
                    then_bb,
                    else_bb,
                });
                let before = self.versions.clone();
                let cursors_before = self.cursor_of.clone();
                let mut exits = Vec::new();

                self.switch_to(then_bb);
                self.emit(SsaInst::Assume {
                    pred: pred.clone(),
                    reason: "with_then".into(),
                });
                let dst = self.fresh(&n, val_sort);
                self.emit(SsaInst::Assign { dst, val });
                self.lower_scoped_stmts(&body)?;
                let then_cursors = self.cursor_of.clone();
                let then_term = self.terminated;
                if !then_term {
                    exits.push((self.current, self.versions.clone()));
                    self.terminate(SsaTerminator::Goto(join_bb));
                }

                self.versions = before.clone();
                self.cursor_of = cursors_before;
                self.switch_to(else_bb);
                self.emit(SsaInst::Assume {
                    pred: not_expr(pred),
                    reason: "with_else".into(),
                });
                self.lower_scoped_stmts(&else_body)?;
                let else_cursors = self.cursor_of.clone();
                let else_term = self.terminated;
                if !else_term {
                    exits.push((self.current, self.versions.clone()));
                    self.terminate(SsaTerminator::Goto(join_bb));
                }

                if then_term && !else_term {
                    self.cursor_of = else_cursors;
                } else if !then_term && else_term {
                    self.cursor_of = then_cursors;
                } else if !then_term && !else_term {
                    self.cursor_of = then_cursors;
                    for (c, r) in else_cursors {
                        self.cursor_of.entry(c).or_insert(r);
                    }
                }
                self.merge_branch_exits(join_bb, &before, &exits);
            }
            Stmt::Switch { scrutinee, arms } => {
                let scr = self.lower_expr(scrutinee)?;
                self.lower_switch(sid, scrutinee, scr, &arms)?;
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                let before = self.cursor_of.clone();
                if let Some(root) = ident_name(region_expr, &self.module.arena) {
                    self.cursor_of
                        .insert(self.module.arena.text.resolve(var).to_string(), root);
                }
                self.lower_loop(sid, None, &body, None, None)?;
                self.cursor_of = before;
            }
            Stmt::Snapshot { body, .. } => {
                self.lower_loop(sid, None, &body, None, None)?;
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(init) = init {
                    self.lower_stmt(init)?;
                }
                self.lower_loop(sid, cond, &body, None, step)?;
            }
        }
        Some(())
    }

    fn lower_if(&mut self, cond: ExprId, then_body: &[StmtId], else_body: &[StmtId]) -> Option<()> {
        let pred = self.lower_expr(cond)?;
        let then_bb = self.new_block();
        let else_bb = self.new_block();
        let join_bb = self.new_block();
        self.terminate(SsaTerminator::Branch {
            cond: pred.clone(),
            then_bb,
            else_bb,
        });
        let before = self.versions.clone();
        let cursors_before = self.cursor_of.clone();
        let try_get = extract_try_get_cursor(cond, &self.module.arena);
        self.switch_to(then_bb);
        self.emit(SsaInst::Assume {
            pred: pred.clone(),
            reason: "if_then".into(),
        });
        if let Some((cursor, region, negated)) = &try_get {
            if !negated {
                self.cursor_of.insert(cursor.clone(), region.clone());
            }
        }
        self.lower_scoped_stmts(then_body)?;
        let then_end = self.current;
        let then_versions = self.versions.clone();
        let then_cursors = self.cursor_of.clone();
        let then_term = self.terminated;
        if !then_term {
            self.terminate(SsaTerminator::Goto(join_bb));
        }
        self.versions = before.clone();
        self.cursor_of = cursors_before.clone();
        self.switch_to(else_bb);
        self.emit(SsaInst::Assume {
            pred: not_expr(pred),
            reason: "if_else".into(),
        });
        if let Some((cursor, region, negated)) = &try_get {
            if *negated {
                self.cursor_of.insert(cursor.clone(), region.clone());
            }
        }
        self.lower_scoped_stmts(else_body)?;
        let else_end = self.current;
        let else_versions = self.versions.clone();
        let else_cursors = self.cursor_of.clone();
        let else_term = self.terminated;
        if !else_term {
            self.terminate(SsaTerminator::Goto(join_bb));
        }
        self.switch_to(join_bb);
        if then_term && else_term {
            self.terminate(SsaTerminator::Unreachable);
            return Some(());
        }
        if then_term {
            self.versions = else_versions;
            self.cursor_of = else_cursors;
            return Some(());
        }
        if else_term {
            self.versions = then_versions;
            self.cursor_of = then_cursors;
            return Some(());
        }
        self.cursor_of = then_cursors;
        for (cursor, region) in else_cursors {
            self.cursor_of.entry(cursor).or_insert(region);
        }
        self.insert_phis(join_bb, then_end, &then_versions, else_end, &else_versions);
        Some(())
    }

    fn insert_phis(
        &mut self,
        join: BlockId,
        then_end: BlockId,
        then_versions: &BTreeMap<String, SsaVar>,
        else_end: BlockId,
        else_versions: &BTreeMap<String, SsaVar>,
    ) {
        let mut names: BTreeSet<String> = then_versions.keys().cloned().collect();
        names.extend(else_versions.keys().cloned());
        for name in names {
            let Some(tv) = then_versions.get(&name) else {
                continue;
            };
            let Some(ev) = else_versions.get(&name) else {
                continue;
            };
            if tv.version == ev.version {
                self.versions.insert(name, tv.clone());
                continue;
            }
            let dst = SsaVar {
                base: name.clone(),
                version: tv.version.max(ev.version) + 1,
                sort: tv.sort.clone(),
            };
            self.blocks[join.0].phis.push(SsaPhi {
                dst: dst.clone(),
                incoming: vec![
                    (then_end, SsaExpr::Var(tv.clone())),
                    (else_end, SsaExpr::Var(ev.clone())),
                ],
            });
            self.versions.insert(name, dst);
        }
    }

    fn merge_branch_exits(
        &mut self,
        join: BlockId,
        entry_versions: &BTreeMap<String, SsaVar>,
        exits: &[(BlockId, BTreeMap<String, SsaVar>)],
    ) {
        self.switch_to(join);
        if exits.is_empty() {
            self.terminate(SsaTerminator::Unreachable);
            return;
        }
        if exits.len() == 1 {
            self.versions = exits[0].1.clone();
            return;
        }
        let mut names: BTreeSet<String> = entry_versions.keys().cloned().collect();
        for (_, vers) in exits {
            names.extend(vers.keys().cloned());
        }
        let mut merged = BTreeMap::new();
        for name in names {
            let mut incoming = Vec::with_capacity(exits.len());
            let mut all_have = true;
            let mut max_ver = self.versions.get(&name).map(|v| v.version).unwrap_or(0);
            let mut first_ver = None;
            let mut all_same = true;
            let mut sort_opt = self.sorts.get(&name).cloned();
            for (pred, vers) in exits {
                if let Some(v) = vers.get(&name).or_else(|| entry_versions.get(&name)) {
                    max_ver = max_ver.max(v.version);
                    match first_ver {
                        None => first_ver = Some(v.version),
                        Some(fv) if fv != v.version => all_same = false,
                        _ => {}
                    }
                    if sort_opt.is_none() {
                        sort_opt = Some(v.sort.clone());
                    }
                    incoming.push((*pred, SsaExpr::Var(v.clone())));
                } else {
                    all_have = false;
                    break;
                }
            }
            if !all_have || incoming.is_empty() {
                continue;
            }
            if all_same {
                if let SsaExpr::Var(v) = &incoming[0].1 {
                    merged.insert(name, v.clone());
                }
                continue;
            }
            let Some(sort) = sort_opt else {
                continue;
            };
            let dst = SsaVar {
                base: name.clone(),
                version: max_ver + 1,
                sort: sort.clone(),
            };
            self.sorts.insert(name.clone(), sort);
            self.blocks[join.0].phis.push(SsaPhi {
                dst: dst.clone(),
