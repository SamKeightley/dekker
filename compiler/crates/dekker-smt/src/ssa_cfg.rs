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

#[derive(Clone, PartialEq, Eq)]
enum CursorHandle {
    ById(SsaExpr),
    BySlot(SsaExpr),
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
    /// Cursor binding -> SSA handle/slot used in `TryGet`/`TryGetAt`, for exact McCarthy aliasing.
    cursor_handle: BTreeMap<String, CursorHandle>,
    /// Lowered arg0 handles captured during `lower_call` for `TryGet`/`TryGetAt` expressions.
    try_get_handles: BTreeMap<ExprId, CursorHandle>,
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
            cursor_handle: BTreeMap::new(),
            try_get_handles: BTreeMap::new(),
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
                let handles_before = self.cursor_handle.clone();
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
                let then_handles = self.cursor_handle.clone();
                let then_term = self.terminated;
                if !then_term {
                    exits.push((self.current, self.versions.clone()));
                    self.terminate(SsaTerminator::Goto(join_bb));
                }

                self.versions = before.clone();
                self.cursor_of = cursors_before;
                self.cursor_handle = handles_before;
                self.switch_to(else_bb);
                self.emit(SsaInst::Assume {
                    pred: not_expr(pred),
                    reason: "with_else".into(),
                });
                self.lower_scoped_stmts(&else_body)?;
                let else_cursors = self.cursor_of.clone();
                let else_handles = self.cursor_handle.clone();
                let else_term = self.terminated;
                if !else_term {
                    exits.push((self.current, self.versions.clone()));
                    self.terminate(SsaTerminator::Goto(join_bb));
                }

                if then_term && !else_term {
                    self.cursor_of = else_cursors;
                    self.cursor_handle = else_handles;
                } else if !then_term && else_term {
                    self.cursor_of = then_cursors;
                    self.cursor_handle = then_handles;
                } else if !then_term && !else_term {
                    self.cursor_of = then_cursors;
                    for (c, r) in else_cursors {
                        self.cursor_of.entry(c).or_insert(r);
                    }
                    self.cursor_handle = merge_cursor_handles(then_handles, else_handles);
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
                let handles_before = self.cursor_handle.clone();
                let var_name = self.module.arena.text.resolve(var).to_string();
                self.cursor_handle.remove(&var_name);
                if let Some(root) = ident_name(region_expr, &self.module.arena) {
                    self.cursor_of.insert(var_name, root);
                }
                self.lower_loop(sid, None, &body, None, None)?;
                self.cursor_of = before;
                self.cursor_handle = handles_before;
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
        let handles_before = self.cursor_handle.clone();
        let try_get = extract_try_get_cursor(cond, &self.module.arena);
        self.switch_to(then_bb);
        self.emit(SsaInst::Assume {
            pred: pred.clone(),
            reason: "if_then".into(),
        });
        if let Some((cursor, region, call_eid, negated)) = &try_get {
            if !negated {
                self.cursor_of.insert(cursor.clone(), region.clone());
                if let Some(handle) = self.try_get_handles.get(call_eid).cloned() {
                    self.cursor_handle.insert(cursor.clone(), handle);
                } else {
                    self.cursor_handle.remove(cursor);
                }
            }
        }
        self.lower_scoped_stmts(then_body)?;
        let then_end = self.current;
        let then_versions = self.versions.clone();
        let then_cursors = self.cursor_of.clone();
        let then_handles = self.cursor_handle.clone();
        let then_term = self.terminated;
        if !then_term {
            self.terminate(SsaTerminator::Goto(join_bb));
        }
        self.versions = before.clone();
        self.cursor_of = cursors_before.clone();
        self.cursor_handle = handles_before;
        self.switch_to(else_bb);
        self.emit(SsaInst::Assume {
            pred: not_expr(pred),
            reason: "if_else".into(),
        });
        if let Some((cursor, region, call_eid, negated)) = &try_get {
            if *negated {
                self.cursor_of.insert(cursor.clone(), region.clone());
                if let Some(handle) = self.try_get_handles.get(call_eid).cloned() {
                    self.cursor_handle.insert(cursor.clone(), handle);
                } else {
                    self.cursor_handle.remove(cursor);
                }
            }
        }
        self.lower_scoped_stmts(else_body)?;
        let else_end = self.current;
        let else_versions = self.versions.clone();
        let else_cursors = self.cursor_of.clone();
        let else_handles = self.cursor_handle.clone();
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
            self.cursor_handle = else_handles;
            return Some(());
        }
        if else_term {
            self.versions = then_versions;
            self.cursor_of = then_cursors;
            self.cursor_handle = then_handles;
            return Some(());
        }
        self.cursor_of = then_cursors;
        for (cursor, region) in else_cursors {
            self.cursor_of.entry(cursor).or_insert(region);
        }
        self.cursor_handle = merge_cursor_handles(then_handles, else_handles);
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
                incoming,
            });
            merged.insert(name, dst);
        }
        self.versions = merged;
    }

    fn lower_loop(
        &mut self,
        sid: StmtId,
        cond: Option<ExprId>,
        body: &[StmtId],
        range: Option<(SsaVar, SsaExpr, SsaExpr)>,
        step: Option<StmtId>,
    ) -> Option<()> {
        let mut modified: BTreeSet<String> = BTreeSet::new();
        let mut modified_fields: Vec<(String, ExprId)> = Vec::new();
        let mut has_call_in_loop = false;
        collect_modified(body, &self.module.arena, &mut modified);
        collect_modified_field_targets(
            body,
            &self.module.arena,
            &mut modified_fields,
            &mut has_call_in_loop,
        );
        if let Some(step) = step {
            collect_modified(&[step], &self.module.arena, &mut modified);
            collect_modified_field_targets(
                &[step],
                &self.module.arena,
                &mut modified_fields,
                &mut has_call_in_loop,
            );
        }
        if let Some((var, _, _)) = &range {
            modified.insert(var.base.clone());
        }
        // Pre-materialize modified `col_*` field keys in the preheader so loop header
        // and exit phis are emitted even when a column is first written inside the loop,
        // and include any already-live aliasing `col_*` keys in `modified`.
        for (key, target_eid) in &modified_fields {
            self.record_col_meta_from_expr(key, *target_eid);
            if !self.sorts.contains_key(key) {
                let sort = self
                    .dir
                    .expr_types
                    .get(target_eid)
                    .and_then(|t| sort_of_type(&t.name))
                    .or_else(|| self.infer_field_expr_sort(*target_eid))
                    .unwrap_or(SsaSort::UnboundedInt);
                let var = self.fresh(key, sort.clone());
                if let Some((lo, hi)) = sort.int_bounds() {
                    self.emit(SsaInst::Assume {
                        pred: and_expr(
                            cmp(
                                SsaBinOp::Le,
                                SsaExpr::IntConst(lo),
                                SsaExpr::Var(var.clone()),
                            ),
                            cmp(SsaBinOp::Le, SsaExpr::Var(var), SsaExpr::IntConst(hi)),
                        ),
                        reason: format!("preloop_col:{key}"),
                    });
                }
            }
            if let Some(w_meta) = self.col_meta.get(key).cloned() {
                let w_owner = self.owner_of(&w_meta.root);
                let live_keys: Vec<String> = self.versions.keys().cloned().collect();
                for live in live_keys {
                    if live.starts_with("col_") && self.col_keys_may_alias(&w_owner, &w_meta, &live)
                    {
                        modified.insert(live);
                    }
                }
            }
        }
        if has_call_in_loop {
            for live in self.versions.keys() {
                if live.starts_with("col_") {
                    modified.insert(live.clone());
                }
            }
        }
        // Also include any live `col_*` key indexed by a loop-modified local variable.
        let live_keys: Vec<String> = self.versions.keys().cloned().collect();
        for live in live_keys {
            if let Some(meta) = self.col_meta.get(&live) {
                if meta.index_idents.iter().any(|id| modified.contains(id)) {
                    modified.insert(live);
                }
            }
        }

        let header = self.new_block();
        let body_bb = self.new_block();
        let latch = self.new_block();
        let after = self.new_block();
        let preheader = self.current;
        let pre_versions = self.versions.clone();
        let defer_scope_depth = self.defer_scopes.len();
        self.terminate(SsaTerminator::Goto(header));
        self.loops.push(LoopCtx {
            header,
            latch,
            after,
            step,
            defer_scope_depth,
            exits: Vec::new(),
            latch_incoming: Vec::new(),
        });
        self.switch_to(header);
        for name in &modified {
            if let Some(sort) = self.sorts.get(name).cloned() {
                let dst = self.fresh(name, sort.clone());
                if let Some((lo, hi)) = sort.int_bounds() {
                    self.emit(SsaInst::Assume {
                        pred: and_expr(
                            cmp(
                                SsaBinOp::Le,
                                SsaExpr::IntConst(lo),
                                SsaExpr::Var(dst.clone()),
                            ),
                            cmp(SsaBinOp::Le, SsaExpr::Var(dst), SsaExpr::IntConst(hi)),
                        ),
                        reason: "loop_phi_width".into(),
                    });
                }
            }
        }
        if let Some((var, start, end)) = &range {
            if let Some(iter) = self.current_var(&var.base) {
                self.emit(SsaInst::Assume {
                    pred: cmp(SsaBinOp::Le, start.clone(), SsaExpr::Var(iter)),
                    reason: "for_range".into(),
                });
            }
            let _ = end;
        }
        if let Some(contracts) = self.module.arena.loop_contracts.get(&sid).cloned() {
            for c in contracts {
                if c.kind == dekker_front::ast::ContractKind::Invariant {
                    if let Some(eid) = c.expr {
                        self.ghost_depth += 1;
                        let pred_opt = self.lower_expr(eid);
                        self.ghost_depth -= 1;
                        if let Some(pred) = pred_opt {
                            self.emit(SsaInst::Check(SsaCheckSite {
                                kind: SafetyCheckKind::LoopInvariant { step: false },
                                lhs: pred.clone(),
                                rhs: None,
                                extra: None,
                                inline_guard: self.inline_guards.clone(),
                                source_expr: format!("invariant({})", c.expr_text),
                                expr_id: Some(eid),
                                stmt_id: Some(sid),
                            }));
                            self.emit(SsaInst::Assume {
                                pred,
                                reason: "loop_invariant".into(),
                            });
                        }
                    }
                }
            }
        }
        let loop_pred = if let Some(cond) = cond {
            self.lower_expr(cond)?
        } else if let Some((var, _, end)) = &range {
            let iter = self
                .current_var(&var.base)
                .map(SsaExpr::Var)
                .unwrap_or_else(|| SsaExpr::IntConst(0));
            cmp(SsaBinOp::Lt, iter, end.clone())
        } else {
            SsaExpr::Uninterp {
                tag: format!("loop_more_{}", sid.0),
                sort: SsaSort::Bool,
            }
        };
        self.terminate(SsaTerminator::Branch {
            cond: loop_pred.clone(),
            then_bb: body_bb,
            else_bb: after,
        });
        let header_versions = self.versions.clone();
        let loop_handles_before = self.cursor_handle.clone();
        self.switch_to(body_bb);
        self.emit(SsaInst::Assume {
            pred: loop_pred.clone(),
            reason: "loop_cond".into(),
        });
        self.loop_depth += 1;
        self.lower_scoped_stmts(body)?;
        self.loop_depth -= 1;
        if !self.terminated {
            let incoming = (self.current, self.versions.clone());
            if let Some(ctx) = self.loops.last_mut() {
                ctx.latch_incoming.push(incoming);
            }
            self.terminate(SsaTerminator::Goto(latch));
        }
        self.cursor_handle = loop_handles_before;
        let latch_incoming = self
            .loops
            .last()
            .map(|ctx| ctx.latch_incoming.clone())
            .unwrap_or_default();
        self.switch_to(latch);
        self.insert_exit_phis(latch, &latch_incoming, &modified);
        if let Some(step) = step {
            self.lower_stmt(step)?;
        }
        if let Some((var, _, _)) = &range {
            if let Some(cur) = self.current_var(&var.base) {
                let lhs = SsaExpr::Var(cur.clone());
                let rhs = SsaExpr::IntConst(1);
                if let Some(kind) = arith_check(&cur.sort, SsaBinOp::Add, &lhs, &rhs) {
                    self.emit(SsaInst::Check(SsaCheckSite {
                        kind,
                        lhs: lhs.clone(),
                        rhs: Some(rhs.clone()),
                        extra: None,
                        inline_guard: self.inline_guards.clone(),
                        source_expr: var.base.clone(),
                        expr_id: None,
                        stmt_id: Some(sid),
                    }));
                }
                let dst = self.fresh(&var.base, cur.sort.clone());
                self.emit(SsaInst::Assign {
                    dst,
                    val: bin(SsaBinOp::Add, lhs, rhs, cur.sort),
                });
            }
        }
        if let Some(contracts) = self.module.arena.loop_contracts.get(&sid).cloned() {
            for c in contracts {
                if c.kind == dekker_front::ast::ContractKind::Invariant {
                    if let Some(eid) = c.expr {
                        self.ghost_depth += 1;
                        let pred_opt = self.lower_expr(eid);
                        self.ghost_depth -= 1;
                        if let Some(pred) = pred_opt {
                            self.emit(SsaInst::Check(SsaCheckSite {
                                kind: SafetyCheckKind::LoopInvariant { step: true },
                                lhs: pred,
                                rhs: None,
                                extra: None,
                                inline_guard: self.inline_guards.clone(),
                                source_expr: format!("invariant({})", c.expr_text),
                                expr_id: Some(eid),
                                stmt_id: Some(sid),
                            }));
                        }
                    }
                }
            }
        }
        if !self.terminated {
            self.terminate(SsaTerminator::Goto(header));
        }
        let latch_versions = self.versions.clone();
        self.insert_header_phis(
            header,
            &modified,
            &header_versions,
            preheader,
            &pre_versions,
            latch,
            &latch_versions,
        );
        let mut ctx = self.loops.pop().expect("loop context");
        ctx.exits.push((header, header_versions));
        self.switch_to(after);
        self.insert_exit_phis(after, &ctx.exits, &modified);
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_header_phis(
        &mut self,
        header: BlockId,
        modified: &BTreeSet<String>,
        header_versions: &BTreeMap<String, SsaVar>,
        preheader: BlockId,
        pre_versions: &BTreeMap<String, SsaVar>,
        latch: BlockId,
        latch_versions: &BTreeMap<String, SsaVar>,
    ) {
        for name in modified {
            let Some(dst) = header_versions.get(name).cloned() else {
                continue;
            };
            let pre = pre_versions
                .get(name)
                .cloned()
                .unwrap_or_else(|| dst.clone());
            let back = latch_versions
                .get(name)
                .cloned()
                .unwrap_or_else(|| dst.clone());
            self.blocks[header.0].phis.push(SsaPhi {
                dst,
                incoming: vec![(preheader, SsaExpr::Var(pre)), (latch, SsaExpr::Var(back))],
            });
        }
    }

    fn insert_exit_phis(
        &mut self,
        after: BlockId,
        exits: &[(BlockId, BTreeMap<String, SsaVar>)],
        modified: &BTreeSet<String>,
    ) {
        if exits.is_empty() {
            return;
        }
        for name in modified {
            let Some(sort) = self.sorts.get(name).cloned() else {
                continue;
            };
            let mut incoming = Vec::new();
            for (pred, versions) in exits {
                if let Some(var) = versions.get(name) {
                    incoming.push((*pred, SsaExpr::Var(var.clone())));
                }
            }
            if incoming.is_empty() {
                continue;
            }
            if incoming.len() == 1 {
                let var = match &incoming[0].1 {
                    SsaExpr::Var(v) => v.clone(),
                    _ => self.fresh(name, sort),
                };
                self.versions.insert(name.clone(), var);
                continue;
            }
            let dst = self.fresh(name, sort);
            self.blocks[after.0].phis.push(SsaPhi { dst, incoming });
        }
    }

    fn lower_switch(
        &mut self,
        sid: StmtId,
        scr_eid: ExprId,
        scr: SsaExpr,
        arms: &[dekker_front::ast::SwitchArm],
    ) -> Option<()> {
        let join = self.new_block();
        let entry_versions = self.versions.clone();
        let entry_cursors = self.cursor_of.clone();
        let entry_handles = self.cursor_handle.clone();
        let mut exits: Vec<(BlockId, BTreeMap<String, SsaVar>)> = Vec::new();
        let mut saw_catch_all = false;
        let mut saw_some = false;
        let mut saw_none = false;
        let mut saw_ok = false;
        let mut saw_err = false;
        let scr_can_eq = scr.sort().is_int() || matches!(scr.sort(), SsaSort::Bool);

        for (arm_idx, arm) in arms.iter().enumerate() {
            if self.terminated {
                break;
            }
            match &arm.pattern {
                dekker_front::ast::SwitchPattern::Some(_) => saw_some = true,
                dekker_front::ast::SwitchPattern::None => saw_none = true,
                dekker_front::ast::SwitchPattern::Ok(_) => saw_ok = true,
                dekker_front::ast::SwitchPattern::Err(_) => saw_err = true,
                _ => {}
            }
            let has_variant_destructure = self
                .module
                .arena
                .switch_variant_bindings
                .contains_key(&(sid, arm_idx));
            let (cond, is_catch_all) = match &arm.pattern {
                dekker_front::ast::SwitchPattern::Default => (SsaExpr::BoolConst(true), true),
                dekker_front::ast::SwitchPattern::Expr(peid) => {
                    let v = self.lower_expr(*peid)?;
                    let v_can_eq = v.sort().is_int() || matches!(v.sort(), SsaSort::Bool);
                    if !has_variant_destructure && scr_can_eq && v_can_eq {
                        (cmp(SsaBinOp::Eq, scr.clone(), v), false)
                    } else {
                        (
                            SsaExpr::Uninterp {
                                tag: format!("switch_arm_{}_{}", sid.0, arm_idx),
                                sort: SsaSort::Bool,
                            },
                            false,
                        )
                    }
                }
                _ => (
                    SsaExpr::Uninterp {
                        tag: format!("switch_pat_{}_{}", sid.0, arm_idx),
                        sort: SsaSort::Bool,
                    },
                    false,
                ),
            };
            let body_bb = self.new_block();
            let next_bb = self.new_block();
            self.terminate(SsaTerminator::Branch {
                cond: cond.clone(),
                then_bb: body_bb,
                else_bb: next_bb,
            });
            let cascade_versions = self.versions.clone();
            let cascade_cursors = self.cursor_of.clone();
            let cascade_handles = self.cursor_handle.clone();

            self.switch_to(body_bb);
            self.emit(SsaInst::Assume {
                pred: cond.clone(),
                reason: "switch_arm".into(),
            });
            if let Some(sym) = arm.pattern.binding() {
                let bname = self.module.arena.text.resolve(sym).to_string();
                let bsort = self
                    .dir
                    .expr_types
                    .get(&scr_eid)
                    .and_then(|t| sort_of_type(t.name.trim_end_matches('?')))
                    .unwrap_or(SsaSort::Opaque);
                let dst = self.fresh(&bname, bsort.clone());
                self.emit(SsaInst::Assign {
                    dst: dst.clone(),
                    val: SsaExpr::Uninterp {
                        tag: format!("switch_bind_{}_{}", sid.0, arm_idx),
                        sort: bsort.clone(),
                    },
                });
                if let Some((lo, hi)) = bsort.int_bounds() {
                    self.emit(SsaInst::Assume {
                        pred: and_expr(
                            cmp(
                                SsaBinOp::Le,
                                SsaExpr::IntConst(lo),
                                SsaExpr::Var(dst.clone()),
                            ),
                            cmp(SsaBinOp::Le, SsaExpr::Var(dst), SsaExpr::IntConst(hi)),
                        ),
                        reason: "switch_bind_width".into(),
                    });
                }
            }
            if let Some((_, bindings)) = self
                .module
                .arena
                .switch_variant_bindings
                .get(&(sid, arm_idx))
                .cloned()
            {
                for (bidx, bname) in bindings.into_iter().enumerate() {
                    if bname == "_" {
                        continue;
                    }
                    let dst = self.fresh(&bname, SsaSort::Opaque);
                    self.emit(SsaInst::Assign {
                        dst,
                        val: SsaExpr::Uninterp {
                            tag: format!("variant_bind_{}_{}_{}", sid.0, arm_idx, bidx),
                            sort: SsaSort::Opaque,
                        },
                    });
                }
            }
            self.lower_scoped_stmts(&arm.body)?;
            if !self.terminated {
                exits.push((self.current, self.versions.clone()));
                self.terminate(SsaTerminator::Goto(join));
            }

            self.versions = cascade_versions;
            self.cursor_of = cascade_cursors;
            self.cursor_handle = cascade_handles;
            self.switch_to(next_bb);
            if is_catch_all {
                self.terminate(SsaTerminator::Unreachable);
                saw_catch_all = true;
                break;
            }
            self.emit(SsaInst::Assume {
                pred: not_expr(cond),
                reason: "switch_next".into(),
            });
        }

        let exhaustive_adt = (saw_some && saw_none) || (saw_ok && saw_err);
        if !saw_catch_all && !self.terminated {
            if exhaustive_adt {
                self.terminate(SsaTerminator::Unreachable);
            } else {
                exits.push((self.current, self.versions.clone()));
                self.terminate(SsaTerminator::Goto(join));
            }
        }
        self.cursor_of = entry_cursors;
        self.cursor_handle = entry_handles;
        self.merge_branch_exits(join, &entry_versions, &exits);
        Some(())
    }

    fn lower_assign(
        &mut self,
        sid: StmtId,
        target: ExprId,
        op: dekker_front::ast::AssignOp,
        value: ExprId,
    ) -> Option<()> {
        let target_hint = ident_name(target, &self.module.arena)
            .and_then(|n| self.sorts.get(&n).cloned())
            .or_else(|| {
                self.dir
                    .expr_types
                    .get(&target)
                    .and_then(|t| sort_of_type(&t.name))
            })
            .or_else(|| self.infer_field_expr_sort(target));
        let prev_expected = self.expected_sort.clone();
        if matches!(target_hint, Some(SsaSort::Int { .. })) {
            self.expected_sort = target_hint;
        }
        let rhs_opt = self.lower_expr(value);
        self.expected_sort = prev_expected;
        let rhs = rhs_opt?;
        let Some(name) = ident_name(target, &self.module.arena) else {
            let lhs = self.lower_expr(target)?;
            let sort = lhs.sort();
            let mut checks = Vec::new();
            match op {
                dekker_front::ast::AssignOp::Assign => {}
                dekker_front::ast::AssignOp::AddAssign => {
                    if let Some(k) = arith_check(&sort, SsaBinOp::Add, &lhs, &rhs) {
                        checks.push(k);
                    }
                }
                dekker_front::ast::AssignOp::SubAssign => {
                    if let Some(k) = arith_check(&sort, SsaBinOp::Sub, &lhs, &rhs) {
                        checks.push(k);
                    }
                }
                dekker_front::ast::AssignOp::MulAssign => {
                    if let Some(k) = arith_check(&sort, SsaBinOp::Mul, &lhs, &rhs) {
                        checks.push(k);
                    }
                }
                dekker_front::ast::AssignOp::DivAssign => {
                    if let Some(k) = arith_check(&sort, SsaBinOp::Div, &lhs, &rhs) {
                        checks.push(k);
                    }
                    checks.push(SafetyCheckKind::DivByZero {
                        signed: matches!(sort, SsaSort::Int { signed: true, .. }),
                        bits: int_bits(&sort),
                        is_rem: false,
                    });
                }
            }
            if self.ghost_depth == 0 {
                let src = dekker_front::ast::format_expr_canonical(&self.module.arena, target);
                for kind in checks {
                    self.emit(SsaInst::Check(SsaCheckSite {
                        kind,
                        lhs: lhs.clone(),
                        rhs: Some(rhs.clone()),
                        extra: None,
                        inline_guard: self.inline_guards.clone(),
                        source_expr: src.clone(),
                        expr_id: Some(target),
                        stmt_id: Some(sid),
                    }));
                }
            }
            if let SsaExpr::Var(v) = &lhs {
                if v.base.starts_with("col_") {
                    self.record_col_meta_from_expr(&v.base, target);
                    let result = match op {
                        dekker_front::ast::AssignOp::Assign => rhs.clone(),
                        dekker_front::ast::AssignOp::AddAssign => {
                            bin(SsaBinOp::Add, lhs.clone(), rhs.clone(), v.sort.clone())
                        }
                        dekker_front::ast::AssignOp::SubAssign => {
                            bin(SsaBinOp::Sub, lhs.clone(), rhs.clone(), v.sort.clone())
                        }
                        dekker_front::ast::AssignOp::MulAssign => {
                            bin(SsaBinOp::Mul, lhs.clone(), rhs.clone(), v.sort.clone())
                        }
                        dekker_front::ast::AssignOp::DivAssign => {
                            bin(SsaBinOp::Div, lhs.clone(), rhs.clone(), v.sort.clone())
                        }
                    };
                    let prev_written = lhs.clone();
                    let written_key = v.base.clone();
                    let dst = self.fresh(&written_key, v.sort.clone());
                    let written_val = SsaExpr::Var(dst.clone());
                    self.emit(SsaInst::Assign { dst, val: result });
                    self.update_aliasing_column_keys(&written_key, &prev_written, &written_val);
                    self.havoc_column_fields_matching(None, |k| {
                        k.ends_with("_DeltaCount") || k.ends_with("_Total")
                    });
                }
            }
            return Some(());
        };
        let lhs = self
            .current_var(&name)
            .map(SsaExpr::Var)
            .unwrap_or_else(|| SsaExpr::Uninterp {
                tag: name.clone(),
                sort: rhs.sort(),
            });
        let sort = lhs.sort();
        let mut checks = Vec::new();
        let expr = match op {
            dekker_front::ast::AssignOp::Assign => rhs.clone(),
            dekker_front::ast::AssignOp::AddAssign => {
                if let Some(k) = arith_check(&sort, SsaBinOp::Add, &lhs, &rhs) {
                    checks.push(k);
                }
                bin(SsaBinOp::Add, lhs.clone(), rhs.clone(), sort.clone())
            }
            dekker_front::ast::AssignOp::SubAssign => {
                if let Some(k) = arith_check(&sort, SsaBinOp::Sub, &lhs, &rhs) {
                    checks.push(k);
                }
                bin(SsaBinOp::Sub, lhs.clone(), rhs.clone(), sort.clone())
            }
            dekker_front::ast::AssignOp::MulAssign => {
                if let Some(k) = arith_check(&sort, SsaBinOp::Mul, &lhs, &rhs) {
                    checks.push(k);
                }
                bin(SsaBinOp::Mul, lhs.clone(), rhs.clone(), sort.clone())
            }
            dekker_front::ast::AssignOp::DivAssign => {
                if let Some(k) = arith_check(&sort, SsaBinOp::Div, &lhs, &rhs) {
                    checks.push(k);
                }
                checks.push(SafetyCheckKind::DivByZero {
                    signed: matches!(sort, SsaSort::Int { signed: true, .. }),
                    bits: int_bits(&sort),
                    is_rem: false,
                });
                bin(SsaBinOp::Div, lhs.clone(), rhs.clone(), sort.clone())
            }
        };
        if self.ghost_depth == 0 {
            let src = dekker_front::ast::format_expr_canonical(&self.module.arena, target);
            for kind in checks {
                self.emit(SsaInst::Check(SsaCheckSite {
                    kind,
                    lhs: lhs.clone(),
                    rhs: Some(rhs.clone()),
                    extra: None,
                    inline_guard: self.inline_guards.clone(),
                    source_expr: src.clone(),
                    expr_id: Some(target),
                    stmt_id: Some(sid),
                }));
            }
        }
        let dst = self.fresh(&name, sort);
        self.emit(SsaInst::Assign { dst, val: expr });
        self.havoc_columns_indexed_by(&name);
        Some(())
    }

    fn lower_expr(&mut self, eid: ExprId) -> Option<SsaExpr> {
        let expr = self.module.arena.expr(eid).clone();
        match expr {
            Expr::IntLit(s) => parse_int_lit(&s).map(SsaExpr::IntConst),
            Expr::BoolLit(b) => Some(SsaExpr::BoolConst(b)),
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(sym);
                if let Some(var) = self.current_var(name) {
                    Some(SsaExpr::Var(var))
                } else if let Some(dekker_dir::comptime::ConstValue::Int(v)) =
                    self.dir.const_values.get(name)
                {
                    Some(SsaExpr::IntConst(*v))
                } else {
                    Some(SsaExpr::Uninterp {
                        tag: name.to_string(),
                        sort: self
                            .dir
                            .expr_types
                            .get(&eid)
                            .and_then(|t| sort_of_type(&t.name))
                            .unwrap_or(SsaSort::Opaque),
                    })
                }
            }
            Expr::Grouped(inner) => self.lower_expr(inner),
            Expr::Unary { op, rhs } => {
                if op == dekker_front::ast::UnaryOp::Neg {
                    if let Expr::IntLit(s) = self.module.arena.expr(rhs) {
                        if let Some(v) = parse_int_lit(s) {
                            if let Some(neg) = v.checked_neg() {
                                return Some(SsaExpr::IntConst(neg));
                            }
                        }
                    }
                    if let Some(min) = signed_min_literal(eid, rhs, self.module, self.dir) {
                        return Some(SsaExpr::IntConst(min));
                    }
                }
                let rhs_e = self.lower_expr(rhs)?;
                let sort = rhs_e.sort();
                if op == dekker_front::ast::UnaryOp::Neg {
                    if self.ghost_depth == 0 {
                        if let SsaSort::Int { signed: true, bits } = sort {
                            self.emit(SsaInst::Check(SsaCheckSite {
                                kind: SafetyCheckKind::SignedOverflow {
                                    op: SignedArithOp::Neg,
                                    bits,
                                },
                                lhs: rhs_e.clone(),
                                rhs: None,
                                extra: None,
                                inline_guard: self.inline_guards.clone(),
                                source_expr: dekker_front::ast::format_expr_canonical(
                                    &self.module.arena,
                                    eid,
                                ),
                                expr_id: Some(eid),
                                stmt_id: None,
                            }));
                        }
                    }
                    Some(SsaExpr::Unary {
                        op: SsaUnOp::Neg,
                        rhs: Box::new(rhs_e),
                        sort,
                    })
                } else {
                    Some(SsaExpr::Unary {
                        op: SsaUnOp::Not,
                        rhs: Box::new(rhs_e),
                        sort: SsaSort::Bool,
                    })
                }
            }
            Expr::Binary { op, lhs, rhs } => self.lower_binary(eid, op, lhs, rhs),
            Expr::NumericConversion {
                receiver,
                method,
                target,
            } => {
                let src = self.lower_expr(receiver)?;
                let method_name = self.module.arena.text.resolve(method);
                let target_name = self.module.arena.text.resolve(target).to_string();
                let to_sort = sort_of_type(&target_name).unwrap_or(SsaSort::Opaque);
                if method_name == "ProvenTo" {
                    if self.ghost_depth == 0 {
                        if let Some((min_val, max_val)) = to_sort.int_bounds() {
                            self.emit(SsaInst::Check(SsaCheckSite {
                                kind: SafetyCheckKind::ProvenConversion {
                                    target_ty: target_name,
                                    min_val,
                                    max_val,
                                },
                                lhs: src.clone(),
                                rhs: None,
                                extra: None,
                                inline_guard: self.inline_guards.clone(),
                                source_expr: dekker_front::ast::format_expr_canonical(
                                    &self.module.arena,
                                    eid,
                                ),
                                expr_id: Some(eid),
                                stmt_id: None,
                            }));
                        }
                    }
                    let dst = self.fresh("__conv", to_sort.clone());
                    self.emit(SsaInst::Assign {
                        dst: dst.clone(),
                        val: src,
                    });
                    if let Some((lo, hi)) = to_sort.int_bounds() {
                        self.emit(SsaInst::Assume {
                            pred: and_expr(
                                cmp(
                                    SsaBinOp::Le,
                                    SsaExpr::IntConst(lo),
                                    SsaExpr::Var(dst.clone()),
                                ),
                                cmp(
                                    SsaBinOp::Le,
                                    SsaExpr::Var(dst.clone()),
                                    SsaExpr::IntConst(hi),
                                ),
                            ),
                            reason: "proven_to".into(),
                        });
                    }
                    Some(SsaExpr::Var(dst))
                } else if method_name == "ClampTo" {
                    let dst = self.fresh("__clamp", to_sort.clone());
                    self.emit(SsaInst::Assign {
                        dst: dst.clone(),
                        val: src,
                    });
                    if let Some((lo, hi)) = to_sort.int_bounds() {
                        self.emit(SsaInst::Assume {
                            pred: and_expr(
                                cmp(
                                    SsaBinOp::Le,
                                    SsaExpr::IntConst(lo),
                                    SsaExpr::Var(dst.clone()),
                                ),
                                cmp(
                                    SsaBinOp::Le,
                                    SsaExpr::Var(dst.clone()),
                                    SsaExpr::IntConst(hi),
                                ),
                            ),
                            reason: "clamp_to".into(),
                        });
                    }
                    Some(SsaExpr::Var(dst))
                } else {
                    Some(SsaExpr::Conversion {
                        src: Box::new(src.clone()),
                        from_sort: src.sort(),
                        to_sort,
                        kind: SsaConvKind::TryToPayload,
                    })
                }
            }
            Expr::BitIndex { base, bit } => {
                let base_e = self.lower_expr(base)?;
                let bit_e = self.lower_expr(bit)?;
                let base_ty = self
                    .dir
                    .expr_types
                    .get(&base)
                    .map(|t| t.name.as_str())
                    .unwrap_or("");
                if is_span_ty(base_ty) || matches!(base_e.sort(), SsaSort::Span { .. }) {
                    let len = match &base_e {
                        SsaExpr::Var(v)
                            if base_ty == "Arena" || matches!(v.sort, SsaSort::Arena) =>
                        {
                            SsaExpr::ArenaUsed(v.clone())
                        }
                        SsaExpr::Var(v) => SsaExpr::SpanLen(v.clone()),
                        _ => SsaExpr::Uninterp {
                            tag: "span_len".into(),
                            sort: SsaSort::UnboundedInt,
                        },
                    };
                    if self.ghost_depth == 0 {
                        self.emit(SsaInst::Check(SsaCheckSite {
                            kind: SafetyCheckKind::SliceBounds { is_subslice: false },
                            lhs: bit_e,
                            rhs: Some(len),
                            extra: None,
                            inline_guard: self.inline_guards.clone(),
                            source_expr: dekker_front::ast::format_expr_canonical(
                                &self.module.arena,
                                eid,
                            ),
                            expr_id: Some(eid),
                            stmt_id: None,
                        }));
                    }
                    Some(SsaExpr::Uninterp {
                        tag: format!("span_index_{}", eid.0),
                        sort: self
                            .dir
                            .expr_types
                            .get(&eid)
                            .and_then(|t| sort_of_type(&t.name))
                            .unwrap_or(SsaSort::Opaque),
                    })
                } else if sort_of_type(base_ty).is_some_and(|s| s.is_int())
                    || base_e.sort().is_int()
                {
                    let bits = sort_of_type(base_ty)
                        .map(|s| int_bits(&s))
                        .unwrap_or_else(|| int_bits(&base_e.sort()));
                    if self.ghost_depth == 0 {
                        self.emit(SsaInst::Check(SsaCheckSite {
                            kind: SafetyCheckKind::BitBounds {
                                bits,
                                is_range: false,
                            },
                            lhs: bit_e,
                            rhs: None,
                            extra: None,
                            inline_guard: self.inline_guards.clone(),
                            source_expr: dekker_front::ast::format_expr_canonical(
                                &self.module.arena,
                                eid,
                            ),
                            expr_id: Some(eid),
                            stmt_id: None,
                        }));
                    }
                    Some(SsaExpr::Uninterp {
                        tag: format!("bit_index_{}", eid.0),
                        sort: SsaSort::Bool,
                    })
                } else {
                    Some(SsaExpr::Uninterp {
                        tag: format!("region_index_{}", eid.0),
                        sort: self
                            .dir
                            .expr_types
                            .get(&eid)
                            .and_then(|t| sort_of_type(&t.name))
                            .unwrap_or(SsaSort::Opaque),
                    })
                }
            }
            Expr::BitSlice { base, hi, lo } => {
                let base_e = self.lower_expr(base)?;
                let hi_e = self.lower_expr(hi)?;
                let lo_e = self.lower_expr(lo)?;
                let bits = self
                    .dir
                    .expr_types
                    .get(&base)
                    .and_then(|t| sort_of_type(&t.name))
                    .map(|s| int_bits(&s))
                    .unwrap_or_else(|| int_bits(&base_e.sort()));
                if self.ghost_depth == 0 {
                    self.emit(SsaInst::Check(SsaCheckSite {
                        kind: SafetyCheckKind::BitBounds {
                            bits,
                            is_range: true,
                        },
                        lhs: hi_e,
                        rhs: Some(lo_e),
                        extra: None,
                        inline_guard: self.inline_guards.clone(),
                        source_expr: dekker_front::ast::format_expr_canonical(
                            &self.module.arena,
                            eid,
                        ),
                        expr_id: Some(eid),
                        stmt_id: None,
                    }));
                }
                Some(SsaExpr::Uninterp {
                    tag: format!("bit_slice_{}", eid.0),
                    sort: SsaSort::Opaque,
                })
            }
            Expr::Call { callee, args } => self.lower_call(eid, callee, &args),
            Expr::Try(inner) => {
                let _ = self.lower_expr(inner)?;
                Some(SsaExpr::Uninterp {
                    tag: "try".into(),
                    sort: self
                        .dir
                        .expr_types
                        .get(&eid)
                        .and_then(|t| sort_of_type(&t.name))
                        .unwrap_or(SsaSort::Opaque),
                })
            }
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => {
                let scr = self.lower_expr(scrutinee)?;
                if let Some(sym) = binding {
                    let name = self.module.arena.text.resolve(sym).to_string();
                    let sort = self
                        .dir
                        .expr_types
                        .get(&scrutinee)
                        .and_then(|t| sort_of_type(&t.name))
                        .unwrap_or(SsaSort::Opaque);
                    let dst = self.fresh(&name, sort);
                    self.emit(SsaInst::Assign { dst, val: scr });
                }
                Some(SsaExpr::Uninterp {
                    tag: format!("is_{kind:?}"),
                    sort: SsaSort::Bool,
                })
            }
            Expr::NoneLit => Some(SsaExpr::Uninterp {
                tag: "none".into(),
                sort: SsaSort::Opaque,
            }),
            Expr::OkVal(inner) => {
                if let Some(inner) = inner {
                    let _ = self.lower_expr(inner)?;
                }
                Some(SsaExpr::Uninterp {
                    tag: "ok".into(),
                    sort: self
                        .dir
                        .expr_types
                        .get(&eid)
                        .and_then(|t| sort_of_type(&t.name))
                        .unwrap_or(SsaSort::Opaque),
                })
            }
            Expr::ErrVal(inner) => {
                let _ = self.lower_expr(inner)?;
                Some(SsaExpr::Uninterp {
                    tag: "err".into(),
                    sort: SsaSort::Opaque,
                })
            }
            Expr::StructLit { fields, .. } => {
                for &(_, feid) in &fields {
                    let _ = self.lower_expr(feid)?;
                }
                Some(SsaExpr::Uninterp {
                    tag: format!("struct_lit_{}", eid.0),
                    sort: SsaSort::Opaque,
                })
            }
            Expr::InterpStr(parts) => {
                for part in &parts {
                    if let dekker_front::ast::InterpPart::Expr(peid) = part {
                        let _ = self.lower_expr(*peid)?;
                    }
                }
                Some(SsaExpr::Uninterp {
                    tag: format!("interp_{}", eid.0),
                    sort: SsaSort::Opaque,
                })
            }
            Expr::Switch { scrutinee, arms } => {
                let scr = self.lower_expr(scrutinee)?;
                let out_sort = self
                    .dir
                    .expr_types
                    .get(&eid)
                    .and_then(|t| sort_of_type(&t.name))
                    .unwrap_or(SsaSort::Opaque);
                let scr_can_eq = scr.sort().is_int() || matches!(scr.sort(), SsaSort::Bool);
                let guard_mark = self.inline_guards.len();
                let mut lowered_arms: Vec<(SsaExpr, bool, SsaExpr)> =
                    Vec::with_capacity(arms.len());

                for (arm_idx, arm) in arms.iter().enumerate() {
                    let saved_versions = self.versions.clone();
                    let (cond, is_default) = match &arm.pattern {
                        dekker_front::ast::SwitchPattern::Default => {
                            (SsaExpr::BoolConst(true), true)
                        }
                        dekker_front::ast::SwitchPattern::Expr(peid) => {
                            let pat_v = self.lower_expr(*peid)?;
                            let pat_can_eq =
                                pat_v.sort().is_int() || matches!(pat_v.sort(), SsaSort::Bool);
                            if scr_can_eq && pat_can_eq {
                                (cmp(SsaBinOp::Eq, scr.clone(), pat_v), false)
                            } else {
                                (
                                    SsaExpr::Uninterp {
                                        tag: format!("switch_expr_arm_{}_{}", eid.0, arm_idx),
                                        sort: SsaSort::Bool,
                                    },
                                    false,
                                )
                            }
                        }
                        _ => {
                            if let Some(sym) = arm.pattern.binding() {
                                let bname = self.module.arena.text.resolve(sym).to_string();
                                let bsort = self
                                    .dir
                                    .expr_types
                                    .get(&scrutinee)
                                    .and_then(|t| sort_of_type(t.name.trim_end_matches('?')))
                                    .unwrap_or(SsaSort::Opaque);
                                let dst = self.fresh(&bname, bsort.clone());
                                self.emit(SsaInst::Assign {
                                    dst: dst.clone(),
                                    val: SsaExpr::Uninterp {
                                        tag: format!("switch_expr_bind_{}_{}", eid.0, arm_idx),
                                        sort: bsort.clone(),
                                    },
                                });
                                if let Some((lo, hi)) = bsort.int_bounds() {
                                    self.emit(SsaInst::Assume {
                                        pred: and_expr(
                                            cmp(
                                                SsaBinOp::Le,
                                                SsaExpr::IntConst(lo),
                                                SsaExpr::Var(dst.clone()),
                                            ),
                                            cmp(
                                                SsaBinOp::Le,
                                                SsaExpr::Var(dst),
                                                SsaExpr::IntConst(hi),
                                            ),
                                        ),
                                        reason: "switch_expr_bind_width".into(),
                                    });
                                }
                            }
                            (
                                SsaExpr::Uninterp {
                                    tag: format!("switch_expr_pat_{}_{}", eid.0, arm_idx),
                                    sort: SsaSort::Bool,
                                },
                                false,
                            )
                        }
                    };
                    if !is_default {
                        self.inline_guards.push(cond.clone());
                    }
                    let val_res = self.lower_expr(arm.value);
                    if !is_default {
                        self.inline_guards.pop();
                    }
                    self.versions = saved_versions;
                    let val = val_res?;
                    let final_sort = if matches!(out_sort, SsaSort::Opaque) {
                        val.sort()
                    } else {
                        out_sort.clone()
                    };
                    lowered_arms.push((cond.clone(), is_default, val));
                    if is_default {
                        let _ = final_sort;
                        break;
                    }
                    self.inline_guards.push(not_expr(cond));
                }
                self.inline_guards.truncate(guard_mark);

                let resolved_sort = if matches!(out_sort, SsaSort::Opaque) {
                    lowered_arms
                        .first()
                        .map(|(_, _, v)| v.sort())
                        .unwrap_or(SsaSort::Opaque)
                } else {
                    out_sort
                };
                let mut last = SsaExpr::Uninterp {
                    tag: format!("switch_unmatched_{}", eid.0),
                    sort: resolved_sort.clone(),
                };
                for (cond, is_default, val) in lowered_arms.into_iter().rev() {
                    if is_default {
                        last = val;
                    } else {
                        last = SsaExpr::Ite {
                            cond: Box::new(cond),
                            then_val: Box::new(val),
                            else_val: Box::new(last),
                            sort: resolved_sort.clone(),
                        };
                    }
                }
                Some(last)
            }
            Expr::Ref(inner) | Expr::Move(inner) | Expr::OptionalField { base: inner, .. } => {
                self.lower_expr(inner)
            }
            Expr::Field { base, field } => {
                let base_e = self.lower_expr(base)?;
                let fname = self.module.arena.text.resolve(field);
                if fname == "MaxValue" || fname == "MinValue" {
                    if let Expr::Ident(sym) = self.module.arena.expr(base) {
                        let ty = self.module.arena.text.resolve(*sym);
                        if let Some(sort) = sort_of_type(ty) {
                            if let Some((lo, hi)) = sort.int_bounds() {
                                return Some(SsaExpr::IntConst(if fname == "MaxValue" {
                                    hi
                                } else {
                                    lo
                                }));
                            }
                        }
                    }
                }
                if matches!(fname, "Len" | "Length" | "len") {
                    if let SsaExpr::Var(v) = base_e {
                        return Some(SsaExpr::SpanLen(v));
                    }
                }
                if fname == "UsedBytes" {
                    if let SsaExpr::Var(v) = base_e {
                        return Some(SsaExpr::ArenaUsed(v));
                    }
                }
                if fname == "CapacityBytes" {
                    if let SsaExpr::Var(v) = base_e {
                        return Some(SsaExpr::ArenaCap(v));
                    }
                }
                let sort = self
                    .dir
                    .expr_types
                    .get(&eid)
                    .and_then(|t| sort_of_type(&t.name))
                    .or_else(|| self.infer_field_expr_sort(eid))
                    .unwrap_or(SsaSort::Opaque);
                if sort.is_int() {
                    let key = field_ssa_key(eid, &self.module.arena).unwrap_or_else(|| {
                        let root = field_root_name(base, &self.module.arena)
                            .unwrap_or_else(|| "anon".into());
                        format!("col_{root}_{fname}")
                    });
                    self.record_col_meta_from_expr(&key, eid);
                    if let Some(var) = self.current_var(&key) {
                        return Some(SsaExpr::Var(var));
                    }
                    let var = self.fresh(&key, sort);
                    self.emit_fixed_region_capacity_assume(base, fname, &var);
                    return Some(SsaExpr::Var(var));
                }
                Some(SsaExpr::Uninterp {
                    tag: fname.to_string(),
                    sort,
                })
            }
            _ => Some(SsaExpr::Uninterp {
                tag: format!("expr_{}", eid.0),
                sort: self
                    .dir
                    .expr_types
                    .get(&eid)
                    .and_then(|t| sort_of_type(&t.name))
                    .unwrap_or(SsaSort::Opaque),
            }),
        }
    }

    fn lower_binary(
        &mut self,
        eid: ExprId,
        op: dekker_front::ast::BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Option<SsaExpr> {
        if op == dekker_front::ast::BinaryOp::And {
            let l = self.lower_expr(lhs)?;
            self.inline_guards.push(l.clone());
            let r = self.lower_expr(rhs)?;
            self.inline_guards.pop();
            return Some(bin(SsaBinOp::And, l, r, SsaSort::Bool));
        }
        if op == dekker_front::ast::BinaryOp::Or {
            let l = self.lower_expr(lhs)?;
            self.inline_guards.push(not_expr(l.clone()));
            let r = self.lower_expr(rhs)?;
            self.inline_guards.pop();
            return Some(bin(SsaBinOp::Or, l, r, SsaSort::Bool));
        }
        let ssa_op = map_bin_op(op)?;
        let is_cmp_or_logic = matches!(
            ssa_op,
            SsaBinOp::Eq
                | SsaBinOp::Ne
                | SsaBinOp::Lt
                | SsaBinOp::Le
                | SsaBinOp::Gt
                | SsaBinOp::Ge
                | SsaBinOp::And
                | SsaBinOp::Or
                | SsaBinOp::Implies
        );
        let prev_expected = self.expected_sort.clone();
        if is_cmp_or_logic {
            self.expected_sort = None;
        }
        let l_opt = self.lower_expr(lhs);
        let r_opt = if l_opt.is_some() {
            if matches!(ssa_op, SsaBinOp::Shl | SsaBinOp::Shr) {
                let saved = self.expected_sort.take();
                let ro = self.lower_expr(rhs);
                self.expected_sort = saved;
                ro
            } else {
                self.lower_expr(rhs)
            }
        } else {
            None
        };
        self.expected_sort = prev_expected.clone();
        let l = l_opt?;
        let r = r_opt?;
        let lhs_bound_sort = type_bound_sort(lhs, &self.module.arena);
        let rhs_bound_sort = if matches!(ssa_op, SsaBinOp::Shl | SsaBinOp::Shr) {
            None
        } else {
            type_bound_sort(rhs, &self.module.arena)
        };
        let expr_int_sort = self
            .dir
            .expr_types
            .get(&eid)
            .and_then(|t| sort_of_type(&t.name))
            .filter(|s| matches!(s, SsaSort::Int { .. }));
        let sort = if matches!(l.sort(), SsaSort::Int { .. }) {
            l.sort()
        } else if let Some(s) = lhs_bound_sort {
            s
        } else if !matches!(ssa_op, SsaBinOp::Shl | SsaBinOp::Shr)
            && matches!(r.sort(), SsaSort::Int { .. })
        {
            r.sort()
        } else if let Some(s) = rhs_bound_sort {
            s
        } else if !is_cmp_or_logic && matches!(prev_expected, Some(SsaSort::Int { .. })) {
            prev_expected.unwrap()
        } else if let Some(s) = expr_int_sort {
            s
        } else {
            self.dir
                .expr_types
                .get(&lhs)
                .and_then(|t| sort_of_type(&t.name))
                .unwrap_or_else(|| l.sort())
        };
        if self.ghost_depth == 0 {
            if let Some(kind) = arith_check(&sort, ssa_op, &l, &r) {
                self.emit(SsaInst::Check(SsaCheckSite {
                    kind,
                    lhs: l.clone(),
                    rhs: Some(r.clone()),
                    extra: None,
                    inline_guard: self.inline_guards.clone(),
                    source_expr: dekker_front::ast::format_expr_canonical(&self.module.arena, eid),
                    expr_id: Some(eid),
                    stmt_id: None,
                }));
            }
        }
        if self.ghost_depth == 0
            && matches!(ssa_op, SsaBinOp::Div | SsaBinOp::Rem)
            && matches!(sort, SsaSort::Int { .. })
        {
            self.emit(SsaInst::Check(SsaCheckSite {
                kind: SafetyCheckKind::DivByZero {
                    signed: matches!(sort, SsaSort::Int { signed: true, .. }),
                    bits: int_bits(&sort),
                    is_rem: ssa_op == SsaBinOp::Rem,
                },
                lhs: l.clone(),
                rhs: Some(r.clone()),
                extra: None,
                inline_guard: self.inline_guards.clone(),
                source_expr: dekker_front::ast::format_expr_canonical(&self.module.arena, eid),
                expr_id: Some(eid),
                stmt_id: None,
            }));
        }
        if self.ghost_depth == 0 && matches!(ssa_op, SsaBinOp::Shl | SsaBinOp::Shr) {
            self.emit(SsaInst::Check(SsaCheckSite {
                kind: SafetyCheckKind::ShiftWidth {
                    signed: matches!(sort, SsaSort::Int { signed: true, .. }),
                    bits: int_bits(&sort),
                    is_left: ssa_op == SsaBinOp::Shl,
                },
                lhs: l.clone(),
                rhs: Some(r.clone()),
                extra: None,
                inline_guard: self.inline_guards.clone(),
                source_expr: dekker_front::ast::format_expr_canonical(&self.module.arena, eid),
                expr_id: Some(eid),
                stmt_id: None,
            }));
        }
        let out_sort = if matches!(
            ssa_op,
            SsaBinOp::Eq
                | SsaBinOp::Ne
                | SsaBinOp::Lt
                | SsaBinOp::Le
                | SsaBinOp::Gt
                | SsaBinOp::Ge
                | SsaBinOp::And
                | SsaBinOp::Or
                | SsaBinOp::Implies
        ) {
            SsaSort::Bool
        } else {
            sort
        };
        Some(bin(ssa_op, l, r, out_sort))
    }

    fn apply_call_frame(
        &mut self,
        callee: ExprId,
        callee_name: &str,
        params: &[dekker_front::ast::ParamDecl],
        args: &[ExprId],
    ) {
        for (param, &arg) in params.iter().zip(args.iter()) {
            if matches!(
                param.mode,
                dekker_front::ast::ParamMode::Ref
                    | dekker_front::ast::ParamMode::Out
                    | dekker_front::ast::ParamMode::Move
            ) {
                if let Some(name) = ident_name(arg, &self.module.arena) {
                    if let Some(sort) = self.sorts.get(&name).cloned() {
                        let _ = self.fresh(&name, sort);
                    }
                }
            }
        }
        let effects = if let Some(&idx) = self.dir.fn_index.get(callee_name) {
            self.dir.functions[idx].inferred_effects.clone()
        } else {
            self.dir
                .impl_method_effects
                .get(callee_name)
                .cloned()
                .unwrap_or_default()
        };
        let region_args = self.call_region_args(callee, params, args);
        for eff in effects {
            let roots = self.roots_for_region_effect(&region_args, &eff.region);
            match eff.access {
                dekker_dir::ColumnAccess::Read => {}
                dekker_dir::ColumnAccess::Write => {
                    if eff.column == "*" {
                        self.havoc_column_fields_for_roots(roots.as_deref(), false);
                    } else {
                        let col = format!("_{}", eff.column);
                        self.havoc_column_fields_for_roots_matching(roots.as_deref(), |k| {
                            k.ends_with(&col)
                        });
                    }
                }
                dekker_dir::ColumnAccess::Spawn | dekker_dir::ColumnAccess::Destroy => {
                    self.havoc_column_fields_for_roots(roots.as_deref(), false);
                }
            }
        }
    }

    fn call_region_args(
        &self,
        callee: ExprId,
        params: &[dekker_front::ast::ParamDecl],
        args: &[ExprId],
    ) -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if let Expr::Field { base, .. } = self.module.arena.expr(callee) {
            if let Some(name) = ident_name(*base, &self.module.arena) {
                if let Some(ty) = self.dir.expr_types.get(base) {
                    let ty_name = ty.name.trim_end_matches('?');
                    if self.dir.region_index.contains_key(ty_name) {
                        out.entry(ty_name.to_string()).or_default().push(name);
                    }
                } else if let Some(self_ty) = self.self_ty {
                    out.entry(self_ty.to_string()).or_default().push(name);
                }
            }
        }
        for (param, &arg) in params.iter().zip(args.iter()) {
            let ty =
                dekker_dir::refinement::unwrap_alias_type_ref(&param.ty, &self.dir.type_aliases);
            if self.dir.region_index.contains_key(&ty.name) {
                if let Some(name) = ident_name(arg, &self.module.arena) {
                    out.entry(ty.name.clone()).or_default().push(name);
                }
            }
        }
        out
    }

    fn roots_for_region_effect(
        &self,
        region_args: &BTreeMap<String, Vec<String>>,
        region: &str,
    ) -> Option<Vec<String>> {
        let args = region_args.get(region)?;
        if args.is_empty() {
            return None;
        }
        let mut roots = BTreeSet::new();
        for arg in args {
            roots.insert(arg.clone());
            for (cursor, owner) in &self.cursor_of {
                if owner == arg {
                    roots.insert(cursor.clone());
                }
            }
        }
        Some(roots.into_iter().collect())
    }

    fn havoc_column_fields_for_roots(
        &mut self,
        roots: Option<&[String]>,
        compact_only_retired: bool,
    ) {
        self.havoc_column_fields_for_roots_matching(roots, |k| {
            if compact_only_retired {
                k.contains("Retired")
            } else {
                true
            }
        });
    }

    fn havoc_column_fields_for_roots_matching(
        &mut self,
        roots: Option<&[String]>,
        pred: impl Fn(&str) -> bool,
    ) {
        match roots {
            Some(rs) if !rs.is_empty() => {
                for root in rs {
                    self.havoc_column_fields_matching(Some(root), &pred);
                }
            }
            _ => self.havoc_column_fields_matching(None, pred),
        }
    }

    fn havoc_column_fields(&mut self, root: Option<&str>, compact_only_retired: bool) {
        self.havoc_column_fields_matching(root, |k| {
            if compact_only_retired {
                k.contains("Retired")
            } else {
                true
            }
        });
    }

    fn havoc_column_fields_matching(&mut self, root: Option<&str>, pred: impl Fn(&str) -> bool) {
        let keys: Vec<String> = self
            .versions
            .keys()
            .filter(|k| {
                if !k.starts_with("col_") || !pred(k) {
                    return false;
                }
                match root {
                    Some(r) => k.starts_with(&format!("col_{r}_")) || k.contains(&format!("_{r}_")),
                    None => true,
                }
            })
            .cloned()
            .collect();
        for key in keys {
            if let Some(sort) = self.sorts.get(&key).cloned() {
                let havoc = self.fresh(&key, sort.clone());
                if let Some((lo, hi)) = sort.int_bounds() {
                    self.emit(SsaInst::Assume {
                        pred: and_expr(
                            cmp(
                                SsaBinOp::Le,
                                SsaExpr::IntConst(lo),
                                SsaExpr::Var(havoc.clone()),
                            ),
                            cmp(SsaBinOp::Le, SsaExpr::Var(havoc), SsaExpr::IntConst(hi)),
                        ),
                        reason: format!("havoc:{key}"),
                    });
                }
            }
        }
    }

    fn owner_of(&self, root: &str) -> String {
        self.cursor_of
            .get(root)
            .cloned()
            .unwrap_or_else(|| root.to_string())
    }

    fn record_col_meta_from_expr(&mut self, key: &str, eid: ExprId) {
        if self.col_meta.contains_key(key) {
            return;
        }
        let Expr::Field { base, field } = self.module.arena.expr(eid) else {
            return;
        };
        let col = self.module.arena.text.resolve(*field).to_string();
        let Some(root) = field_root_name(*base, &self.module.arena) else {
            return;
        };
        let mut idx_key = None;
        let mut index_idents = BTreeSet::new();
        let mut cur = *base;
        while let Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) =
            self.module.arena.expr(cur)
        {
            cur = *inner;
        }
        if let Expr::BitIndex { bit, .. } = self.module.arena.expr(cur) {
            let raw = dekker_front::ast::format_expr_canonical(&self.module.arena, *bit);
            idx_key = Some(raw);
            collect_expr_idents(*bit, &self.module.arena, &mut index_idents);
        }
        self.col_meta.insert(
            key.to_string(),
            ColKeyMeta {
                root,
                idx_key,
                col,
                index_idents,
            },
        );
    }

    fn col_keys_may_alias(
        &self,
        written_owner: &str,
        written_meta: &ColKeyMeta,
        other_key: &str,
    ) -> bool {
        if let Some(other_meta) = self.col_meta.get(other_key) {
            if other_meta.col != written_meta.col {
                return false;
            }
            if self.owner_of(&other_meta.root) != written_owner {
                return false;
            }
            if let (Some(k1), Some(k2)) = (&written_meta.idx_key, &other_meta.idx_key) {
                if let (Some(i1), Some(i2)) = (parse_int_lit(k1), parse_int_lit(k2)) {
                    if i1 != i2 {
                        return false;
                    }
                }
            }
            true
        } else {
            other_key.ends_with(&format!("_{}", written_meta.col))
                && (other_key.starts_with(&format!("col_{written_owner}_"))
                    || other_key.starts_with(&format!("col_{}_", written_meta.root)))
        }
    }

    fn cursor_alias_cond(&self, written_meta: &ColKeyMeta, other_key: &str) -> Option<SsaExpr> {
        if written_meta.idx_key.is_some() {
            return None;
        }
        let other_meta = self.col_meta.get(other_key)?;
        if other_meta.idx_key.is_some() {
            return None;
        }
        let w_handle = self.cursor_handle.get(&written_meta.root)?;
        let o_handle = self.cursor_handle.get(&other_meta.root)?;
        match (w_handle, o_handle) {
            (CursorHandle::ById(a), CursorHandle::ById(b))
            | (CursorHandle::BySlot(a), CursorHandle::BySlot(b))
                if a.sort() == b.sort() =>
            {
                Some(cmp(SsaBinOp::Eq, a.clone(), b.clone()))
            }
            _ => None,
        }
    }

    fn update_aliasing_column_keys(
        &mut self,
        written_key: &str,
        prev_written: &SsaExpr,
        written_val: &SsaExpr,
    ) {
        let Some(w_meta) = self.col_meta.get(written_key).cloned() else {
            return;
        };
        let w_owner = self.owner_of(&w_meta.root);
        let keys: Vec<String> = self
            .versions
            .keys()
            .filter(|k| k.as_str() != written_key && k.starts_with("col_"))
            .filter(|k| self.col_keys_may_alias(&w_owner, &w_meta, k))
            .cloned()
            .collect();
        for key in keys {
            if let Some(prev_other_var) = self.current_var(&key) {
                if prev_other_var.sort == written_val.sort() {
                    let sort = prev_other_var.sort.clone();
                    let alias_eq =
                        self.fresh(&format!("alias_eq_{written_key}_{key}"), SsaSort::Bool);
                    if let Some(known_alias_cond) = self.cursor_alias_cond(&w_meta, &key) {
                        self.emit(SsaInst::Assign {
                            dst: alias_eq.clone(),
                            val: known_alias_cond,
                        });
                    }
                    self.emit(SsaInst::Assume {
                        pred: bin(
                            SsaBinOp::Implies,
                            SsaExpr::Var(alias_eq.clone()),
                            cmp(
                                SsaBinOp::Eq,
                                prev_written.clone(),
                                SsaExpr::Var(prev_other_var.clone()),
                            ),
                            SsaSort::Bool,
                        ),
                        reason: format!("alias_coherence:{written_key}=={key}"),
                    });
                    let next_other = self.fresh(&key, sort.clone());
                    self.emit(SsaInst::Assign {
                        dst: next_other,
                        val: SsaExpr::Ite {
                            cond: Box::new(SsaExpr::Var(alias_eq)),
                            then_val: Box::new(written_val.clone()),
                            else_val: Box::new(SsaExpr::Var(prev_other_var)),
                            sort,
                        },
                    });
                    continue;
                }
            }
            if let Some(sort) = self.sorts.get(&key).cloned() {
                let havoc = self.fresh(&key, sort.clone());
                if let Some((lo, hi)) = sort.int_bounds() {
                    self.emit(SsaInst::Assume {
                        pred: and_expr(
                            cmp(
                                SsaBinOp::Le,
                                SsaExpr::IntConst(lo),
                                SsaExpr::Var(havoc.clone()),
                            ),
                            cmp(SsaBinOp::Le, SsaExpr::Var(havoc), SsaExpr::IntConst(hi)),
                        ),
                        reason: format!("alias_havoc:{key}"),
                    });
                }
            }
        }
    }

    fn havoc_columns_indexed_by(&mut self, local_name: &str) {
        let keys: Vec<String> = self
            .versions
            .keys()
            .filter(|k| {
                self.col_meta
                    .get(*k)
                    .is_some_and(|m| m.index_idents.contains(local_name))
            })
            .cloned()
            .collect();
        for key in keys {
            if let Some(sort) = self.sorts.get(&key).cloned() {
                let havoc = self.fresh(&key, sort.clone());
                if let Some((lo, hi)) = sort.int_bounds() {
                    self.emit(SsaInst::Assume {
                        pred: and_expr(
                            cmp(
                                SsaBinOp::Le,
                                SsaExpr::IntConst(lo),
                                SsaExpr::Var(havoc.clone()),
                            ),
                            cmp(SsaBinOp::Le, SsaExpr::Var(havoc), SsaExpr::IntConst(hi)),
                        ),
                        reason: format!("idx_reassign_havoc:{key}"),
                    });
                }
            }
        }
    }

    fn emit_fixed_region_capacity_assume(&mut self, base_eid: ExprId, fname: &str, var: &SsaVar) {
        if fname != "Capacity" {
            return;
        }
        let Some(root) = field_root_name(base_eid, &self.module.arena) else {
            return;
        };
        let region_name = self.sorts.get(&root).and_then(|s| match s {
            SsaSort::Region(r) => Some(r.clone()),
            _ => None,
        });
        if let Some(rname) = region_name {
            if let Some(&r_idx) = self.dir.region_index.get(&rname) {
                let reg = &self.dir.regions[r_idx];
                if !reg.is_resizable {
                    self.emit(SsaInst::Assume {
                        pred: cmp(
                            SsaBinOp::Eq,
                            SsaExpr::Var(var.clone()),
                            SsaExpr::IntConst(i128::from(reg.capacity)),
                        ),
                        reason: format!("region_cap:{root}"),
                    });
                }
            }
        }
    }

    fn infer_field_expr_sort(&self, eid: ExprId) -> Option<SsaSort> {
        let Expr::Field { base, field } = self.module.arena.expr(eid) else {
            return None;
        };
        let fname = self.module.arena.text.resolve(*field);
        let root = field_root_name(*base, &self.module.arena)?;
        let owner = self.owner_of(&root);
        self.receiver_field_sort(&owner, fname)
            .or_else(|| self.receiver_field_sort(&root, fname))
    }

    fn lower_call(&mut self, eid: ExprId, callee: ExprId, args: &[ExprId]) -> Option<SsaExpr> {
        let mut lowered = Vec::new();
        for &a in args {
            lowered.push(self.lower_expr(a)?);
        }
        if let Expr::Field { base, field } = self.module.arena.expr(callee) {
            let fname = self.module.arena.text.resolve(*field).to_string();
            let base_e = self.lower_expr(*base)?;
            let recv_is_span = matches!(base_e.sort(), SsaSort::Span { .. })
                || self
                    .dir
                    .expr_types
                    .get(base)
                    .is_some_and(|t| is_span_ty(&t.name));

            if fname == "ByteAt" && lowered.len() == 1 {
                let len = match &base_e {
                    SsaExpr::Var(v) => SsaExpr::ArenaUsed(v.clone()),
                    _ => SsaExpr::Uninterp {
                        tag: "used_bytes".into(),
                        sort: SsaSort::UnboundedInt,
                    },
                };
                if self.ghost_depth == 0 {
                    self.emit(SsaInst::Check(SsaCheckSite {
                        kind: SafetyCheckKind::SliceBounds { is_subslice: false },
                        lhs: lowered[0].clone(),
                        rhs: Some(len),
                        extra: None,
                        inline_guard: self.inline_guards.clone(),
                        source_expr: dekker_front::ast::format_expr_canonical(
                            &self.module.arena,
                            eid,
                        ),
                        expr_id: Some(eid),
                        stmt_id: None,
                    }));
                }
            }
            if recv_is_span && lowered.len() == 1 {
                let wire_spec = match fname.as_str() {
                    "u8" => Some((1u32, 8u32)),
                    "u16_le" | "u16_be" => Some((2u32, 16u32)),
                    "u32_le" | "u32_be" => Some((4u32, 32u32)),
                    "u64_le" | "u64_be" => Some((8u32, 64u32)),
                    _ => None,
                };
                if let Some((needed_bytes, ret_bits)) = wire_spec {
                    let span_len = match &base_e {
                        SsaExpr::Var(v) if matches!(v.sort, SsaSort::Arena) => {
                            SsaExpr::ArenaUsed(v.clone())
                        }
                        SsaExpr::Var(v) => SsaExpr::SpanLen(v.clone()),
                        _ => SsaExpr::Uninterp {
                            tag: format!("span_len_{}", eid.0),
                            sort: SsaSort::UnboundedInt,
                        },
                    };
                    if self.ghost_depth == 0 {
                        self.emit(SsaInst::Check(SsaCheckSite {
                            kind: SafetyCheckKind::WireBounds { needed_bytes },
                            lhs: lowered[0].clone(),
                            rhs: Some(span_len),
                            extra: None,
                            inline_guard: self.inline_guards.clone(),
                            source_expr: dekker_front::ast::format_expr_canonical(
                                &self.module.arena,
                                eid,
                            ),
                            expr_id: Some(eid),
                            stmt_id: None,
                        }));
                    }
                    let ret_sort = SsaSort::Int {
                        signed: false,
                        bits: ret_bits,
                    };
                    let dst = self.fresh("__wire", ret_sort.clone());
                    self.emit(SsaInst::Assign {
                        dst: dst.clone(),
                        val: SsaExpr::Uninterp {
                            tag: format!("wire_{}_{}", fname, eid.0),
                            sort: ret_sort.clone(),
                        },
                    });
                    if let Some((lo, hi)) = ret_sort.int_bounds() {
                        self.emit(SsaInst::Assume {
                            pred: and_expr(
                                cmp(
                                    SsaBinOp::Le,
                                    SsaExpr::IntConst(lo),
                                    SsaExpr::Var(dst.clone()),
                                ),
                                cmp(
                                    SsaBinOp::Le,
                                    SsaExpr::Var(dst.clone()),
                                    SsaExpr::IntConst(hi),
                                ),
                            ),
                            reason: "wire_width".into(),
                        });
                    }
                    return Some(SsaExpr::Var(dst));
                }
            }
            if matches!(fname.as_str(), "TryGet" | "TryGetAt")
                && lowered.len() == 2
                && matches!(lowered[0], SsaExpr::Var(_) | SsaExpr::IntConst(_))
            {
                let handle = if fname == "TryGet" {
                    CursorHandle::ById(lowered[0].clone())
                } else {
                    CursorHandle::BySlot(lowered[0].clone())
                };
                self.try_get_handles.insert(eid, handle);
            }
            if is_invalidating_method(&fname) {
                if fname == "Compact" {
                    self.cursor_handle
                        .retain(|_, h| matches!(h, CursorHandle::ById(_)));
                }
                if fname == "MigrateTo" {
                    if let Some(&dest) = args.first() {
                        let dest_root = field_root_name(dest, &self.module.arena);
                        self.havoc_column_fields(dest_root.as_deref(), false);
                    } else {
                        self.havoc_column_fields(None, false);
                    }
                } else if fname == "SweepOrphans" {
                    let root = field_root_name(*base, &self.module.arena);
                    self.havoc_column_fields(root.as_deref(), false);
                } else if fname == "TrySpawn" || fname == "TrySpawnDefault" || fname == "Spawn" {
                    let resizable = field_root_name(*base, &self.module.arena)
                        .and_then(|name| {
                            self.current_var(&name)
                                .or_else(|| self.versions.get(&name).cloned())
                        })
                        .and_then(|v| match v.sort {
                            SsaSort::Region(region) => self
                                .dir
                                .regions
                                .iter()
                                .find(|r| r.name == region)
                                .map(|r| r.is_resizable),
                            _ => None,
                        })
                        .unwrap_or(true);
                    if resizable {
                        self.havoc_column_fields_matching(None, |k| {
                            k.contains("Capacity") || k.contains("Retired")
                        });
                    }
                } else if fname == "FlushDeltas" || fname == "DiscardDeltas" {
                    self.havoc_column_fields_matching(None, |k| {
                        k.contains("Balance") || k.contains("Delta")
                    });
                } else if fname == "Intern" {
                    self.havoc_column_fields_matching(None, |k| k.contains("LiveCount"));
                } else {
                    self.havoc_column_fields(None, fname == "Compact");
                }
            }
            if fname == "FlipFrame" || fname == "Rollback" {
                self.cursor_handle.clear();
                self.havoc_column_fields(None, false);
            }
            if matches!(fname.as_str(), "Slice" | "slice" | "subslice") && lowered.len() == 2 {
                let cap = match &base_e {
                    SsaExpr::Var(v) if matches!(v.sort, SsaSort::Arena) => {
                        SsaExpr::ArenaUsed(v.clone())
                    }
                    SsaExpr::Var(v) => SsaExpr::SpanLen(v.clone()),
                    _ => SsaExpr::Uninterp {
                        tag: "cap".into(),
                        sort: SsaSort::UnboundedInt,
                    },
                };
                let slice_len = if fname == "subslice" {
                    match (&lowered[0], &lowered[1]) {
                        (SsaExpr::IntConst(s), SsaExpr::IntConst(e)) => {
                            if let Some(diff) = e.checked_sub(*s) {
                                SsaExpr::IntConst(diff)
                            } else {
                                bin(
                                    SsaBinOp::Sub,
                                    lowered[1].clone(),
                                    lowered[0].clone(),
                                    SsaSort::UnboundedInt,
                                )
                            }
                        }
                        _ => bin(
                            SsaBinOp::Sub,
                            lowered[1].clone(),
                            lowered[0].clone(),
                            SsaSort::UnboundedInt,
                        ),
                    }
                } else {
                    lowered[1].clone()
                };
                if self.ghost_depth == 0 {
                    self.emit(SsaInst::Check(SsaCheckSite {
                        kind: SafetyCheckKind::SliceBounds { is_subslice: true },
                        lhs: lowered[0].clone(),
                        rhs: Some(slice_len.clone()),
                        extra: Some(cap),
                        inline_guard: self.inline_guards.clone(),
                        source_expr: dekker_front::ast::format_expr_canonical(
                            &self.module.arena,
                            eid,
                        ),
                        expr_id: Some(eid),
                        stmt_id: None,
                    }));
                }
                let dst = self.fresh("__slice", SsaSort::Span { elem_bytes: 1 });
                self.emit(SsaInst::Assign {
                    dst: dst.clone(),
                    val: SsaExpr::Uninterp {
                        tag: format!("slice_{}", eid.0),
                        sort: SsaSort::Span { elem_bytes: 1 },
                    },
                });
                self.emit(SsaInst::Assume {
                    pred: cmp(SsaBinOp::Eq, SsaExpr::SpanLen(dst.clone()), slice_len),
                    reason: "subslice_len".into(),
                });
                return Some(SsaExpr::Var(dst));
            }
            if fname == "Encode" && lowered.len() == 2 {
                if let Expr::Ident(sym) = self.module.arena.expr(*base) {
                    let ty = self.module.arena.text.resolve(*sym);
                    if let Some(layout) = self.dir.wire_layouts.get(ty) {
                        let span = match &lowered[1] {
                            SsaExpr::Var(v) => SsaExpr::SpanLen(v.clone()),
                            _ => SsaExpr::IntConst(0),
                        };
                        if self.ghost_depth == 0 {
                            self.emit(SsaInst::Check(SsaCheckSite {
                                kind: SafetyCheckKind::WireBounds {
                                    needed_bytes: layout.total_bytes,
                                },
                                lhs: SsaExpr::IntConst(0),
                                rhs: Some(span),
                                extra: None,
                                inline_guard: self.inline_guards.clone(),
                                source_expr: dekker_front::ast::format_expr_canonical(
                                    &self.module.arena,
                                    eid,
                                ),
                                expr_id: Some(eid),
                                stmt_id: None,
                            }));
                        }
                    }
                }
            }
        }
        if let Some((callee_name, params, contracts, mutated_params)) =
            callee_summary(self.module, self.dir, callee)
        {
            let mut pre_subst = BTreeMap::new();
            let mut arg_roots: BTreeMap<String, (String, dekker_front::ast::TypeRef)> =
                BTreeMap::new();
            for (param, (&arg_eid, arg_val)) in params.iter().zip(args.iter().zip(lowered.iter())) {
                pre_subst.insert(param.name.clone(), arg_val.clone());
                if let Some(aroot) = field_root_name(arg_eid, &self.module.arena)
                    .or_else(|| ident_name(arg_eid, &self.module.arena))
                {
                    arg_roots.insert(param.name.clone(), (aroot, param.ty.clone()));
                }
            }
            let recv_root = self.bind_method_receiver(callee, &mut pre_subst);
            self.materialize_contract_fields(&contracts, recv_root.as_deref(), &arg_roots);
            let mut old_fields = recv_root
                .as_deref()
                .map(|root| self.snapshot_receiver_fields(root))
                .unwrap_or_default();
            for (aroot, _) in arg_roots.values() {
                for (k, v) in self.snapshot_receiver_fields(aroot) {
                    old_fields.entry(k).or_insert(v);
                }
            }
            let mut float_args: BTreeMap<String, f64> = BTreeMap::new();
            for (param, &arg_eid) in params.iter().zip(args.iter()) {
                let resolved_ty = dekker_dir::refinement::unwrap_alias_type_ref(
                    &param.ty,
                    &self.dir.type_aliases,
                );
                if resolved_ty.name == "f64"
                    && !resolved_ty.optional
                    && resolved_ty.error_ty.is_none()
                {
                    if let Some((fv, _)) =
                        eval_const_f64_expr(arg_eid, &self.module.arena, &BTreeMap::new())
                    {
                        float_args.insert(param.name.clone(), fv);
                    }
                }
            }
            for contract in &contracts {
                if contract.kind != dekker_front::ast::ContractKind::Requires {
                    continue;
                }
                let pred = contract
                    .expr
                    .and_then(|eid_req| {
                        self.lower_subst_expr(
                            eid_req,
                            &pre_subst,
                            &pre_subst,
                            &arg_roots,
                            recv_root.as_deref(),
                            &old_fields,
                            false,
                        )
                        .or_else(|| {
                            eval_const_float_subst_bool(eid_req, &self.module.arena, &float_args)
                                .map(SsaExpr::BoolConst)
                        })
                    })
                    .unwrap_or(SsaExpr::BoolConst(false));
                if self.ghost_depth == 0 {
                    self.emit(SsaInst::Check(SsaCheckSite {
                        kind: SafetyCheckKind::CallRequires,
                        lhs: pred,
                        rhs: None,
                        extra: None,
                        inline_guard: self.inline_guards.clone(),
                        source_expr: format!("{callee_name} requires({})", contract.expr_text),
                        expr_id: Some(eid),
                        stmt_id: None,
                    }));
                }
            }
            let sort = self
                .dir
                .expr_types
                .get(&eid)
                .and_then(|t| sort_of_type(&t.name))
                .unwrap_or(SsaSort::Opaque);
            let result = if let Some((lo, hi)) = sort.int_bounds() {
                let dst = self.fresh("__call", sort);
                self.emit(SsaInst::Assign {
                    dst: dst.clone(),
                    val: SsaExpr::Uninterp {
                        tag: format!("call_{}", eid.0),
                        sort: dst.sort.clone(),
                    },
                });
                self.emit(SsaInst::Assume {
                    pred: and_expr(
                        cmp(
                            SsaBinOp::Le,
                            SsaExpr::IntConst(lo),
                            SsaExpr::Var(dst.clone()),
                        ),
                        cmp(
                            SsaBinOp::Le,
                            SsaExpr::Var(dst.clone()),
                            SsaExpr::IntConst(hi),
                        ),
                    ),
                    reason: "call_width".into(),
                });
                SsaExpr::Var(dst)
            } else {
                SsaExpr::Uninterp {
                    tag: format!("call_{}", eid.0),
                    sort,
                }
            };
            self.apply_call_frame(callee, &callee_name, &params, args);
            if let Some(root) = recv_root.as_deref() {
                self.havoc_column_fields(Some(root), false);
            }
            let mut post_subst = pre_subst.clone();
            post_subst.insert("result".into(), result.clone());
            for (param, &arg_eid) in params.iter().zip(args.iter()) {
                if matches!(
                    param.mode,
                    dekker_front::ast::ParamMode::Ref
                        | dekker_front::ast::ParamMode::Out
                        | dekker_front::ast::ParamMode::Move
                ) {
                    if let Some(aname) = ident_name(arg_eid, &self.module.arena) {
                        if let Some(cur_var) = self.current_var(&aname) {
                            post_subst.insert(param.name.clone(), SsaExpr::Var(cur_var));
                            continue;
                        }
                    }
                    let psort = self.resolve_param_sort(&param.ty);
                    let sk = self.fresh_param_skolem(&param.name, eid, psort);
                    post_subst.insert(param.name.clone(), sk);
                } else if mutated_params.contains(&param.name) {
                    let psort = self.resolve_param_sort(&param.ty);
                    let sk = self.fresh_param_skolem(&param.name, eid, psort);
                    post_subst.insert(param.name.clone(), sk);
                }
            }
            for contract in &contracts {
                if contract.kind != dekker_front::ast::ContractKind::Ensures {
                    continue;
                }
                if let Some(eid_ens) = contract.expr {
                    if let Some(pred) = self.lower_subst_expr(
                        eid_ens,
                        &post_subst,
                        &pre_subst,
                        &arg_roots,
                        recv_root.as_deref(),
                        &old_fields,
                        false,
                    ) {
                        self.emit(SsaInst::Assume {
                            pred,
                            reason: format!("call_ensures:{callee_name}"),
                        });
                    }
                }
            }
            return Some(result);
        }
        if self.unknown_call_may_mutate(callee) {
            self.havoc_column_fields(None, false);
        }
        let sort = self
            .dir
            .expr_types
            .get(&eid)
            .and_then(|t| sort_of_type(&t.name))
            .unwrap_or(SsaSort::Opaque);
        if let Some((lo, hi)) = sort.int_bounds() {
            let dst = self.fresh("__call", sort);
            self.emit(SsaInst::Assign {
                dst: dst.clone(),
                val: SsaExpr::Uninterp {
                    tag: format!("call_{}", eid.0),
                    sort: dst.sort.clone(),
                },
            });
            self.emit(SsaInst::Assume {
                pred: and_expr(
                    cmp(
                        SsaBinOp::Le,
                        SsaExpr::IntConst(lo),
                        SsaExpr::Var(dst.clone()),
                    ),
                    cmp(
                        SsaBinOp::Le,
                        SsaExpr::Var(dst.clone()),
                        SsaExpr::IntConst(hi),
                    ),
                ),
                reason: "call_width".into(),
            });
            return Some(SsaExpr::Var(dst));
        }
        Some(SsaExpr::Uninterp {
            tag: format!("call_{}", eid.0),
            sort,
        })
    }

    fn resolve_param_sort(&self, ty: &dekker_front::ast::TypeRef) -> SsaSort {
        let base = dekker_dir::refinement::unwrap_alias_type_ref(ty, &self.dir.type_aliases);
        if self.dir.region_index.contains_key(&base.name) {
            SsaSort::Region(base.name)
        } else {
            sort_of_type(&base.name).unwrap_or(SsaSort::Opaque)
        }
    }

    fn fresh_param_skolem(&mut self, param_name: &str, call_eid: ExprId, sort: SsaSort) -> SsaExpr {
        if let Some((lo, hi)) = sort.int_bounds() {
            let dst = self.fresh(&format!("__param_{param_name}"), sort.clone());
            self.emit(SsaInst::Assign {
                dst: dst.clone(),
                val: SsaExpr::Uninterp {
                    tag: format!("mut_param_{}_{}", param_name, call_eid.0),
                    sort,
                },
            });
            self.emit(SsaInst::Assume {
                pred: and_expr(
                    cmp(
                        SsaBinOp::Le,
                        SsaExpr::IntConst(lo),
                        SsaExpr::Var(dst.clone()),
                    ),
                    cmp(
                        SsaBinOp::Le,
                        SsaExpr::Var(dst.clone()),
                        SsaExpr::IntConst(hi),
                    ),
                ),
                reason: "mut_param_width".into(),
            });
            SsaExpr::Var(dst)
        } else if matches!(sort, SsaSort::Bool) {
            let dst = self.fresh(&format!("__param_{param_name}"), SsaSort::Bool);
            self.emit(SsaInst::Assign {
                dst: dst.clone(),
                val: SsaExpr::Uninterp {
                    tag: format!("mut_param_{}_{}", param_name, call_eid.0),
                    sort: SsaSort::Bool,
                },
            });
            SsaExpr::Var(dst)
        } else {
            SsaExpr::Uninterp {
                tag: format!("mut_param_{}_{}", param_name, call_eid.0),
                sort,
            }
        }
    }

    fn bind_method_receiver(
        &mut self,
        callee: ExprId,
        subst: &mut BTreeMap<String, SsaExpr>,
    ) -> Option<String> {
        let Expr::Field { base, .. } = self.module.arena.expr(callee) else {
            return None;
        };
        let recv = self.lower_expr(*base)?;
        subst.insert("self".into(), recv);
        field_root_name(*base, &self.module.arena).or_else(|| ident_name(*base, &self.module.arena))
    }

    fn materialize_contract_fields(
        &mut self,
        contracts: &[dekker_front::ast::ContractClause],
        recv_root: Option<&str>,
        arg_roots: &BTreeMap<String, (String, dekker_front::ast::TypeRef)>,
    ) {
        if recv_root.is_none() && arg_roots.is_empty() {
            return;
        }
        for contract in contracts {
            if let Some(eid) = contract.expr {
                self.materialize_expr_fields(eid, recv_root, arg_roots);
            }
        }
    }

    fn materialize_expr_fields(
        &mut self,
        eid: ExprId,
        recv_root: Option<&str>,
        arg_roots: &BTreeMap<String, (String, dekker_front::ast::TypeRef)>,
    ) {
        match self.module.arena.expr(eid).clone() {
            Expr::Field { .. } => {
                if let Some(parts) = field_path_parts(eid, &self.module.arena) {
                    if parts.len() >= 2 {
                        let head = parts[0].as_str();
                        if head == "self" {
                            if let Some(root) = recv_root {
                                let mut key_parts = vec![root.to_string()];
                                key_parts.extend(parts.into_iter().skip(1));
                                let fname = key_parts.last().cloned().unwrap_or_default();
                                let _ = self.subst_receiver_path(
                                    eid,
                                    &key_parts,
                                    &fname,
                                    None,
                                    false,
                                    &BTreeMap::new(),
                                );
                            }
                        } else if let Some((aroot, pty)) = arg_roots.get(head) {
                            let mut key_parts = vec![aroot.clone()];
                            key_parts.extend(parts.into_iter().skip(1));
                            let fname = key_parts.last().cloned().unwrap_or_default();
                            let _ = self.subst_receiver_path(
                                eid,
                                &key_parts,
                                &fname,
                                Some(pty),
                                false,
                                &BTreeMap::new(),
                            );
                        }
                    }
                }
            }
            Expr::Grouped(inner)
            | Expr::Ref(inner)
            | Expr::Move(inner)
            | Expr::Unary { rhs: inner, .. } => {
                self.materialize_expr_fields(inner, recv_root, arg_roots)
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.materialize_expr_fields(lhs, recv_root, arg_roots);
                self.materialize_expr_fields(rhs, recv_root, arg_roots);
            }
            Expr::Call { callee, args } => {
                self.materialize_expr_fields(callee, recv_root, arg_roots);
                for arg in args {
                    self.materialize_expr_fields(arg, recv_root, arg_roots);
                }
            }
            _ => {}
        }
    }

    fn snapshot_receiver_fields(&self, root: &str) -> BTreeMap<String, SsaVar> {
        let prefix = format!("col_{root}_");
        self.versions
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(key, var)| (key.clone(), var.clone()))
            .collect()
    }

    fn subst_receiver_path(
        &mut self,
        eid: ExprId,
        parts: &[String],
        fname: &str,
        param_ty_hint: Option<&dekker_front::ast::TypeRef>,
        in_old: bool,
        old_fields: &BTreeMap<String, SsaVar>,
    ) -> Option<SsaExpr> {
        let root = parts.first()?;
        if parts.len() == 2 && matches!(fname, "Len" | "Length" | "len") {
            if let Some(var) = self.current_var(root) {
                return Some(SsaExpr::SpanLen(var));
            }
        }
        if parts.len() == 2 && fname == "UsedBytes" {
            if let Some(var) = self.current_var(root) {
                return Some(SsaExpr::ArenaUsed(var));
            }
        }
        if parts.len() == 2 && fname == "CapacityBytes" {
            if let Some(var) = self.current_var(root) {
                return Some(SsaExpr::ArenaCap(var));
            }
        }
        let sort = self
            .dir
            .expr_types
            .get(&eid)
            .and_then(|t| sort_of_type(&t.name))
            .or_else(|| self.resolve_path_field_sort(parts, param_ty_hint))
            .or_else(|| self.receiver_field_sort(root, fname))
            .unwrap_or(SsaSort::Opaque);
        if sort.is_int() {
            let key = format!("col_{}", parts.join("_"));
            if in_old {
                if let Some(var) = old_fields.get(&key) {
                    return Some(SsaExpr::Var(var.clone()));
                }
            }
            if let Some(var) = self.current_var(&key) {
                return Some(SsaExpr::Var(var));
            }
            let var = self.fresh(&key, sort);
            if parts.len() == 2 && fname == "Capacity" {
                let rname = param_ty_hint
                    .map(|t| {
                        dekker_dir::refinement::unwrap_alias_type_ref(t, &self.dir.type_aliases)
                            .name
                    })
                    .or_else(|| {
                        self.sorts.get(root).and_then(|s| match s {
                            SsaSort::Region(r) => Some(r.clone()),
                            _ => None,
                        })
                    });
                if let Some(rname) = rname {
                    if let Some(&r_idx) = self.dir.region_index.get(&rname) {
                        let reg = &self.dir.regions[r_idx];
                        if !reg.is_resizable {
                            self.emit(SsaInst::Assume {
                                pred: cmp(
                                    SsaBinOp::Eq,
                                    SsaExpr::Var(var.clone()),
                                    SsaExpr::IntConst(i128::from(reg.capacity)),
                                ),
                                reason: format!("region_cap:{root}"),
                            });
                        }
                    }
                }
            }
            return Some(SsaExpr::Var(var));
        }
        None
    }

    fn resolve_path_field_sort(
        &self,
        parts: &[String],
        param_ty_hint: Option<&dekker_front::ast::TypeRef>,
    ) -> Option<SsaSort> {
        if parts.len() < 2 {
            return None;
        }
        let root = &parts[0];
        let mut cur_ty_name = param_ty_hint
            .map(|t| dekker_dir::refinement::unwrap_alias_type_ref(t, &self.dir.type_aliases).name)
            .or_else(|| {
                self.sorts.get(root).and_then(|sort| match sort {
                    SsaSort::Region(name) => Some(name.clone()),
                    _ => None,
                })
            })
            .or_else(|| {
                self.f.params.iter().find(|p| p.name == *root).map(|p| {
                    dekker_dir::refinement::unwrap_alias_type_ref(&p.ty, &self.dir.type_aliases)
                        .name
                })
            })?;

        for (step_idx, fname) in parts[1..].iter().enumerate() {
            let is_last = step_idx + 2 == parts.len();
            if let Some(&s_idx) = self.dir.struct_index.get(&cur_ty_name) {
                let field = self.module.structs[s_idx]
                    .fields
                    .iter()
                    .find(|f| f.name == *fname)?;
                let base = dekker_dir::refinement::unwrap_alias_type_ref(
                    &field.ty,
                    &self.dir.type_aliases,
                );
                if is_last {
                    return sort_of_type(&base.name);
                }
                cur_ty_name = base.name;
            } else if is_last {
                if let Some(&r_idx) = self.dir.region_index.get(&cur_ty_name) {
                    if matches!(
                        fname.as_str(),
                        "Capacity" | "LiveCount" | "RetiredCount" | "DeltaCount"
                    ) {
                        return Some(SsaSort::Int {
                            signed: false,
                            bits: 32,
                        });
                    }
                    let col = self.dir.regions[r_idx]
                        .columns
                        .iter()
                        .find(|c| c.name == *fname)?;
                    let base = dekker_dir::refinement::unwrap_alias_type_ref(
                        &col.ty,
                        &self.dir.type_aliases,
                    );
                    return sort_of_type(&base.name);
                }
                return None;
            } else {
                return None;
            }
        }
        None
    }

    fn receiver_field_sort(&self, root: &str, fname: &str) -> Option<SsaSort> {
        self.resolve_path_field_sort(&[root.to_string(), fname.to_string()], None)
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_subst_expr(
        &mut self,
        eid: ExprId,
        subst: &BTreeMap<String, SsaExpr>,
        old_subst: &BTreeMap<String, SsaExpr>,
        arg_roots: &BTreeMap<String, (String, dekker_front::ast::TypeRef)>,
        recv_root: Option<&str>,
        old_fields: &BTreeMap<String, SsaVar>,
        in_old: bool,
    ) -> Option<SsaExpr> {
        match self.module.arena.expr(eid).clone() {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(sym);
                if in_old {
                    if let Some(v) = old_subst.get(name) {
                        return Some(v.clone());
                    }
                }
                if let Some(v) = subst.get(name) {
                    return Some(v.clone());
                }
                match self.dir.const_values.get(name) {
                    Some(dekker_dir::comptime::ConstValue::Int(v)) => Some(SsaExpr::IntConst(*v)),
                    Some(dekker_dir::comptime::ConstValue::Bool(b)) => Some(SsaExpr::BoolConst(*b)),
                    None => None,
                }
            }
            Expr::IntLit(s) => parse_int_lit(&s).map(SsaExpr::IntConst),
            Expr::BoolLit(b) => Some(SsaExpr::BoolConst(b)),
            Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => self.lower_subst_expr(
                inner, subst, old_subst, arg_roots, recv_root, old_fields, in_old,
            ),
            Expr::Call { callee, args } => {
                let cu = match self.module.arena.expr(callee) {
                    Expr::Grouped(inner) => *inner,
                    _ => callee,
                };
                if matches!(
                    self.module.arena.expr(cu),
                    Expr::Ident(sym) if self.module.arena.text.resolve(*sym) == "old"
                ) && args.len() == 1
                {
                    return self.lower_subst_expr(
                        args[0], subst, old_subst, arg_roots, recv_root, old_fields, true,
                    );
                }
                None
            }
            Expr::Unary { op, rhs } => {
                if op == dekker_front::ast::UnaryOp::Neg {
                    if let Expr::IntLit(s) = self.module.arena.expr(rhs) {
                        if let Some(v) = parse_int_lit(s).and_then(i128::checked_neg) {
                            return Some(SsaExpr::IntConst(v));
                        }
                    }
                }
                let rhs = self.lower_subst_expr(
                    rhs, subst, old_subst, arg_roots, recv_root, old_fields, in_old,
                )?;
                Some(SsaExpr::Unary {
                    op: match op {
                        dekker_front::ast::UnaryOp::Neg => SsaUnOp::Neg,
                        dekker_front::ast::UnaryOp::Not => SsaUnOp::Not,
                    },
                    rhs: Box::new(rhs.clone()),
                    sort: if matches!(op, dekker_front::ast::UnaryOp::Not) {
                        SsaSort::Bool
                    } else {
                        rhs.sort()
                    },
                })
            }
            Expr::Binary { op, lhs, rhs } => {
                let l = self.lower_subst_expr(
                    lhs, subst, old_subst, arg_roots, recv_root, old_fields, in_old,
                )?;
                let r = self.lower_subst_expr(
                    rhs, subst, old_subst, arg_roots, recv_root, old_fields, in_old,
                )?;
                let ssa_op = map_bin_op(op)?;
                let sort = if matches!(
                    ssa_op,
                    SsaBinOp::Eq
                        | SsaBinOp::Ne
                        | SsaBinOp::Lt
                        | SsaBinOp::Le
                        | SsaBinOp::Gt
                        | SsaBinOp::Ge
                        | SsaBinOp::And
                        | SsaBinOp::Or
                        | SsaBinOp::Implies
                ) {
                    SsaSort::Bool
                } else if matches!(l.sort(), SsaSort::Int { .. }) {
                    l.sort()
                } else {
                    r.sort()
                };
                Some(bin(ssa_op, l, r, sort))
            }
            Expr::Field { base, field } => {
                let fname = self.module.arena.text.resolve(field);
                if fname == "MaxValue" || fname == "MinValue" {
                    if let Expr::Ident(sym) = self.module.arena.expr(base) {
                        let ty = self.module.arena.text.resolve(*sym);
                        if let Some(sort) = sort_of_type(ty) {
                            if let Some((lo, hi)) = sort.int_bounds() {
                                return Some(SsaExpr::IntConst(if fname == "MaxValue" {
                                    hi
                                } else {
                                    lo
                                }));
                            }
                        }
                    }
                }
                if matches!(
                    fname,
                    "Len" | "Length" | "len" | "UsedBytes" | "CapacityBytes"
                ) {
                    if let Some(SsaExpr::Var(v)) = self.lower_subst_expr(
                        base, subst, old_subst, arg_roots, recv_root, old_fields, in_old,
                    ) {
                        return Some(match fname {
                            "UsedBytes" => SsaExpr::ArenaUsed(v),
                            "CapacityBytes" => SsaExpr::ArenaCap(v),
                            _ => SsaExpr::SpanLen(v),
                        });
                    }
                }
                if let Some(parts) = field_path_parts(eid, &self.module.arena) {
                    if parts.len() >= 2 {
                        let head = parts[0].as_str();
                        if head == "self" {
                            if let Some(root) = recv_root {
                                let mut key_parts = vec![root.to_string()];
                                key_parts.extend(parts.into_iter().skip(1));
                                return self.subst_receiver_path(
                                    eid, &key_parts, fname, None, in_old, old_fields,
                                );
                            }
                        } else if let Some((aroot, pty)) = arg_roots.get(head) {
                            let mut key_parts = vec![aroot.clone()];
                            key_parts.extend(parts.into_iter().skip(1));
                            return self.subst_receiver_path(
                                eid,
                                &key_parts,
                                fname,
                                Some(pty),
                                in_old,
                                old_fields,
                            );
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn unknown_call_may_mutate(&self, callee: ExprId) -> bool {
        match self.module.arena.expr(callee) {
            Expr::Ident(sym) => {
                let name = self.module.arena.text.resolve(*sym);
                if name == "PrintLn"
                    || name == "Assert"
                    || name == "secret_eq"
                    || dekker_dir::check::AGENT_BUILTINS
                        .iter()
                        .any(|(b, _, _)| *b == name)
                    || self.dir.pipeline_index.contains_key(name)
                    || self.dir.struct_index.contains_key(name)
                    || self
                        .module
                        .variants
                        .iter()
                        .any(|v| v.arms.iter().any(|a| a.name == name))
                {
                    return false;
                }
                !self.module.functions.iter().any(|f| f.name == name)
            }
            Expr::Field { field, .. } => {
                let name = self.module.arena.text.resolve(*field);
                !matches!(
                    name,
                    "TryGet"
                        | "TryGetAt"
                        | "Get"
                        | "get"
                        | "Len"
                        | "Length"
                        | "len"
                        | "is_empty"
                        | "as_slice"
                        | "u8"
                        | "u16_le"
                        | "u16_be"
                        | "u32_le"
                        | "u32_be"
                        | "u64_le"
                        | "u64_be"
                        | "slice"
                        | "subslice"
                        | "Capacity"
                        | "LiveCount"
                        | "RetiredCount"
                        | "DeltaCount"
                        | "UsedBytes"
                        | "CapacityBytes"
                        | "ByteAt"
                        | "Slice"
                        | "Sum"
                        | "Contains"
                        | "Encode"
                        | "Find"
                        | "Freeze"
                        | "FreezeBase"
                        | "AdvancePhase"
                        | "Sync"
                        | "Commit"
                        | "AdviseCold"
                ) && !is_invalidating_method(name)
            }
            _ => true,
        }
    }

    fn compute_idoms(&mut self) {
        let n = self.blocks.len();
        let mut rpo = Vec::new();
        let mut seen = vec![false; n];
        fn dfs(b: usize, blocks: &[SsaBlock], seen: &mut [bool], rpo: &mut Vec<usize>) {
            if seen[b] {
                return;
            }
            seen[b] = true;
            match &blocks[b].term {
                SsaTerminator::Goto(d) => dfs(d.0, blocks, seen, rpo),
                SsaTerminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    dfs(then_bb.0, blocks, seen, rpo);
                    dfs(else_bb.0, blocks, seen, rpo);
                }
                _ => {}
            }
            rpo.push(b);
        }
        dfs(0, &self.blocks, &mut seen, &mut rpo);
        rpo.reverse();
        let mut rpo_index = vec![usize::MAX; n];
        for (i, &b) in rpo.iter().enumerate() {
            rpo_index[b] = i;
        }
        let mut idom = vec![None; n];
        idom[0] = Some(0usize);
        let mut changed = true;
        while changed {
            changed = false;
            for &b in rpo.iter().skip(1) {
                let mut new_idom: Option<usize> = None;
                for &p in &self.preds[b] {
                    if idom[p.0].is_none() {
                        continue;
                    }
                    new_idom = Some(match new_idom {
                        None => p.0,
                        Some(cur) => intersect(p.0, cur, &idom, &rpo_index),
                    });
                }
                if new_idom != idom[b] {
                    idom[b] = new_idom;
                    changed = true;
                }
            }
        }
        for (i, block) in self.blocks.iter_mut().enumerate() {
            block.idom = if i == 0 { None } else { idom[i].map(BlockId) };
        }
    }
}

fn intersect(mut a: usize, mut b: usize, idom: &[Option<usize>], rpo_index: &[usize]) -> usize {
    while a != b {
        while rpo_index[a] > rpo_index[b] {
            a = idom[a].unwrap_or(a);
        }
        while rpo_index[b] > rpo_index[a] {
            b = idom[b].unwrap_or(b);
        }
    }
    a
}

fn is_invalidating_method(name: &str) -> bool {
    matches!(
        name,
        "Reclaim"
            | "Compact"
            | "Destroy"
            | "Release"
            | "Drop"
            | "PageFlip"
            | "PageFlipSwap"
            | "SweepOrphans"
            | "Rollback"
            | "TrySpawn"
            | "TrySpawnDefault"
            | "Spawn"
            | "MigrateTo"
            | "FlushDeltas"
            | "DiscardDeltas"
            | "Intern"
            | "FlipFrame"
    )
}

fn is_span_ty(name: &str) -> bool {
    name.starts_with("Span")
        || name.starts_with("ReadOnlySpan")
        || name == "Slice"
        || name.starts_with("Slice<")
        || name.starts_with("Slice[")
        || name == "Arena"
}

fn callee_mutated_params(f: &FnDecl, arena: &dekker_front::ast::AstArena) -> BTreeSet<String> {
    let mut modified = BTreeSet::new();
    let FnBody::Block(stmts) = &f.body else {
        return modified;
    };
    collect_modified(stmts, arena, &mut modified);
    collect_ref_out_targets_stmts(stmts, arena, &mut modified);
    let param_names: BTreeSet<String> = f.params.iter().map(|p| p.name.clone()).collect();
    modified
        .into_iter()
        .filter(|n| param_names.contains(n))
        .collect()
}

fn collect_ref_out_targets_stmts(
    stmts: &[StmtId],
    arena: &dekker_front::ast::AstArena,
    out: &mut BTreeSet<String>,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => collect_ref_out_targets_expr(*init, arena, out),
            Stmt::Assign { target, value, .. } => {
                collect_ref_out_targets_expr(*target, arena, out);
                collect_ref_out_targets_expr(*value, arena, out);
            }
            Stmt::ExprStmt(eid) | Stmt::Return(Some(eid)) => {
                collect_ref_out_targets_expr(*eid, arena, out)
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_ref_out_targets_expr(*cond, arena, out);
                collect_ref_out_targets_stmts(then_body, arena, out);
                collect_ref_out_targets_stmts(else_body, arena, out);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_ref_out_targets_expr(*init, arena, out);
                collect_ref_out_targets_stmts(body, arena, out);
                collect_ref_out_targets_stmts(else_body, arena, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_ref_out_targets_expr(*scrutinee, arena, out);
                for arm in arms {
                    collect_ref_out_targets_stmts(&arm.body, arena, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_ref_out_targets_expr(*cond, arena, out);
                collect_ref_out_targets_stmts(body, arena, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_ref_out_targets_stmts(&[*i], arena, out);
                }
                if let Some(c) = cond {
                    collect_ref_out_targets_expr(*c, arena, out);
                }
                if let Some(s) = step {
                    collect_ref_out_targets_stmts(&[*s], arena, out);
                }
                collect_ref_out_targets_stmts(body, arena, out);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_ref_out_targets_expr(*start, arena, out);
                collect_ref_out_targets_expr(*end, arena, out);
                collect_ref_out_targets_stmts(body, arena, out);
            }
            Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::GhostBlock(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. } => collect_ref_out_targets_stmts(body, arena, out),
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_ref_out_targets_expr(
    eid: ExprId,
    arena: &dekker_front::ast::AstArena,
    out: &mut BTreeSet<String>,
) {
    match arena.expr(eid) {
        Expr::OutVar(sym) => {
            out.insert(arena.text.resolve(*sym).to_string());
        }
        Expr::Ref(inner) | Expr::Move(inner) => {
            if let Some(name) = ident_name(*inner, arena) {
                out.insert(name);
            }
            collect_ref_out_targets_expr(*inner, arena, out);
        }
        Expr::Grouped(inner)
        | Expr::Field { base: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => collect_ref_out_targets_expr(*inner, arena, out),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            collect_ref_out_targets_expr(*lhs, arena, out);
            collect_ref_out_targets_expr(*rhs, arena, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_ref_out_targets_expr(*base, arena, out);
            collect_ref_out_targets_expr(*hi, arena, out);
            collect_ref_out_targets_expr(*lo, arena, out);
        }
        Expr::Call { callee, args } => {
            collect_ref_out_targets_expr(*callee, arena, out);
            for &a in args {
                collect_ref_out_targets_expr(a, arena, out);
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, fe) in fields {
                collect_ref_out_targets_expr(fe, arena, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_ref_out_targets_expr(*scrutinee, arena, out);
            for arm in arms {
                collect_ref_out_targets_expr(arm.value, arena, out);
            }
        }
        _ => {}
    }
}

fn lower_refinement_pred(pred: &str, var: &SsaVar) -> Option<SsaExpr> {
    let mut diags = DiagnosticBag::new();
    let (arena, eid) = parse_standalone_expr(pred, &mut diags)?;
    if diags.has_errors() {
        return None;
    }
    lower_standalone_expr(&arena, eid, var)
}

#[allow(clippy::type_complexity)]
fn callee_summary(
    module: &Module,
    dir: &DirModule,
    callee: ExprId,
) -> Option<(
    String,
    Vec<dekker_front::ast::ParamDecl>,
    Vec<dekker_front::ast::ContractClause>,
    BTreeSet<String>,
)> {
    match module.arena.expr(callee) {
        Expr::Ident(sym) => {
            let name = module.arena.text.resolve(*sym);
            module.functions.iter().find(|f| f.name == name).map(|f| {
                (
                    f.name.clone(),
                    f.params.clone(),
                    f.contracts.clone(),
                    callee_mutated_params(f, &module.arena),
                )
            })
        }
        Expr::Field { base, field } => {
            let name = module.arena.text.resolve(*field);
            let recv_ty = dir
                .expr_types
                .get(base)
                .map(|t| t.name.trim_end_matches('?').to_string());
            if let Some(ty) = recv_ty.as_deref() {
                if let Some(&idx) = dir.interface_index.get(ty) {
                    if let Some(sig) = module.interfaces[idx]
                        .methods
                        .iter()
                        .find(|m| m.name == name)
                    {
                        return Some((
                            format!("{ty}.{name}"),
                            sig.params.clone(),
                            sig.contracts.clone(),
                            BTreeSet::new(),
                        ));
                    }
                }
            }
            let mut matches = Vec::new();
            for imp in &module.implements {
                if recv_ty.as_deref().is_some_and(|ty| ty != imp.target_ty) {
                    continue;
                }
                if let Some(method) = imp.methods.iter().find(|m| m.name == name) {
                    matches.push((
                        format!("{}.{}", imp.target_ty, method.name),
                        method.params.clone(),
                        method.contracts.clone(),
                        callee_mutated_params(method, &module.arena),
                    ));
                }
            }
            if matches.len() == 1 {
                matches.pop()
            } else {
                None
            }
        }
        _ => None,
    }
}

fn lower_standalone_expr(
    arena: &dekker_front::ast::AstArena,
    eid: ExprId,
    self_var: &SsaVar,
) -> Option<SsaExpr> {
    match arena.expr(eid) {
        Expr::Ident(sym) if arena.text.resolve(*sym) == "self" => {
            Some(SsaExpr::Var(self_var.clone()))
        }
        Expr::Field { base, field } => {
            let fname = arena.text.resolve(*field);
            if matches!(arena.expr(*base), Expr::Ident(s) if arena.text.resolve(*s) == "self") {
                if matches!(fname, "Len" | "Length" | "len") {
                    return Some(SsaExpr::SpanLen(self_var.clone()));
                }
                if fname == "UsedBytes" {
                    return Some(SsaExpr::ArenaUsed(self_var.clone()));
                }
            }
            None
        }
        Expr::IntLit(s) => parse_int_lit(s).map(SsaExpr::IntConst),
        Expr::BoolLit(b) => Some(SsaExpr::BoolConst(*b)),
        Expr::Grouped(inner) => lower_standalone_expr(arena, *inner, self_var),
        Expr::Unary { op, rhs } => {
            let rhs = lower_standalone_expr(arena, *rhs, self_var)?;
            Some(SsaExpr::Unary {
                op: match op {
                    dekker_front::ast::UnaryOp::Neg => SsaUnOp::Neg,
                    dekker_front::ast::UnaryOp::Not => SsaUnOp::Not,
                },
                rhs: Box::new(rhs),
                sort: if matches!(op, dekker_front::ast::UnaryOp::Not) {
                    SsaSort::Bool
                } else {
                    self_var.sort.clone()
                },
            })
        }
        Expr::Binary { op, lhs, rhs } => {
            let l = lower_standalone_expr(arena, *lhs, self_var)?;
            let r = lower_standalone_expr(arena, *rhs, self_var)?;
            let ssa_op = map_bin_op(*op)?;
            let sort = if matches!(
                ssa_op,
                SsaBinOp::Eq
                    | SsaBinOp::Ne
                    | SsaBinOp::Lt
                    | SsaBinOp::Le
                    | SsaBinOp::Gt
                    | SsaBinOp::Ge
                    | SsaBinOp::And
                    | SsaBinOp::Or
                    | SsaBinOp::Implies
            ) {
                SsaSort::Bool
            } else {
                self_var.sort.clone()
            };
            Some(bin(ssa_op, l, r, sort))
        }
        _ => None,
    }
}

fn sort_of_type(name: &str) -> Option<SsaSort> {
    Some(match name {
        "u8" | "byte" => SsaSort::Int {
            signed: false,
            bits: 8,
        },
        "u16" => SsaSort::Int {
            signed: false,
            bits: 16,
        },
        "u32" => SsaSort::Int {
            signed: false,
            bits: 32,
        },
        "u64" | "usize" => SsaSort::Int {
            signed: false,
            bits: 64,
        },
        "i8" => SsaSort::Int {
            signed: true,
            bits: 8,
        },
        "i16" => SsaSort::Int {
            signed: true,
            bits: 16,
        },
        "i32" => SsaSort::Int {
            signed: true,
            bits: 32,
        },
        "i64" | "isize" => SsaSort::Int {
            signed: true,
            bits: 64,
        },
        "bool" => SsaSort::Bool,
        "f32" => SsaSort::Float { bits: 32 },
        "f64" => SsaSort::Float { bits: 64 },
        n if n.starts_with("Span")
            || n.starts_with("ReadOnlySpan")
            || n == "Slice"
            || n.starts_with("Slice<")
            || n.starts_with("Slice[") =>
        {
            SsaSort::Span { elem_bytes: 1 }
        }
        "Arena" => SsaSort::Arena,
        _ => return None,
    })
}

fn parse_int_lit(s: &str) -> Option<i128> {
    let cleaned = s.replace('_', "");
    if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        i128::from_str_radix(hex, 16).ok()
    } else {
        cleaned.parse().ok()
    }
}

fn type_bound_sort(eid: ExprId, arena: &dekker_front::ast::AstArena) -> Option<SsaSort> {
    match arena.expr(eid) {
        Expr::Grouped(inner) => type_bound_sort(*inner, arena),
        Expr::Field { base, field } => {
            let fname = arena.text.resolve(*field);
            if fname == "MaxValue" || fname == "MinValue" {
                if let Expr::Ident(sym) = arena.expr(*base) {
                    return sort_of_type(arena.text.resolve(*sym))
                        .filter(|s| matches!(s, SsaSort::Int { .. }));
                }
            }
            None
        }
        _ => None,
    }
}

fn signed_min_literal(eid: ExprId, rhs: ExprId, module: &Module, dir: &DirModule) -> Option<i128> {
    let Expr::IntLit(s) = module.arena.expr(rhs) else {
        return None;
    };
    let v = parse_int_lit(s)?;
    let bits = dir
        .expr_types
        .get(&eid)
        .and_then(|t| sort_of_type(&t.name))
        .and_then(|s| match s {
            SsaSort::Int { signed: true, bits } => Some(bits),
            _ => None,
        })?;
    let min = -(1i128 << (bits - 1));
    if v == (1i128 << (bits - 1)) {
        Some(min)
    } else {
        None
    }
}

fn collect_fn_idents(f: &FnDecl, arena: &dekker_front::ast::AstArena) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let FnBody::Block(stmts) = &f.body {
        collect_stmt_idents(stmts, arena, &mut out);
    }
    for contract in &f.contracts {
        if let Some(eid) = contract.expr {
            collect_expr_idents(eid, arena, &mut out);
        }
    }
    out
}

fn collect_stmt_idents(
    stmts: &[StmtId],
    arena: &dekker_front::ast::AstArena,
    out: &mut BTreeSet<String>,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => collect_expr_idents(*init, arena, out),
            Stmt::Assign { target, value, .. } => {
                collect_expr_idents(*target, arena, out);
                collect_expr_idents(*value, arena, out);
            }
            Stmt::ExprStmt(eid) | Stmt::Return(Some(eid)) => collect_expr_idents(*eid, arena, out),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_expr_idents(*cond, arena, out);
                collect_stmt_idents(then_body, arena, out);
                collect_stmt_idents(else_body, arena, out);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_expr_idents(*init, arena, out);
                collect_stmt_idents(body, arena, out);
                collect_stmt_idents(else_body, arena, out);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_expr_idents(*scrutinee, arena, out);
                for arm in arms {
                    collect_stmt_idents(&arm.body, arena, out);
                }
            }
            Stmt::While { cond, body } => {
                collect_expr_idents(*cond, arena, out);
                collect_stmt_idents(body, arena, out);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(s) = init {
                    collect_stmt_idents(&[*s], arena, out);
                }
                if let Some(c) = cond {
                    collect_expr_idents(*c, arena, out);
                }
                if let Some(s) = step {
                    collect_stmt_idents(&[*s], arena, out);
                }
                collect_stmt_idents(body, arena, out);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_expr_idents(*start, arena, out);
                collect_expr_idents(*end, arena, out);
                collect_stmt_idents(body, arena, out);
            }
            Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::GhostBlock(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. } => {
                if let Stmt::Foreach { region_expr, .. } | Stmt::Snapshot { region_expr, .. } =
                    arena.stmt(sid)
                {
                    collect_expr_idents(*region_expr, arena, out);
                }
                collect_stmt_idents(body, arena, out);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn collect_expr_idents(
    eid: ExprId,
    arena: &dekker_front::ast::AstArena,
    out: &mut BTreeSet<String>,
) {
    match arena.expr(eid) {
        Expr::Ident(sym) | Expr::OutVar(sym) | Expr::GenericInst { name: sym, .. } => {
            out.insert(arena.text.resolve(*sym).to_string());
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::Grouped(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base) => collect_expr_idents(*base, arena, out),
        Expr::NumericConversion { receiver, .. } => collect_expr_idents(*receiver, arena, out),
        Expr::BitIndex { base, bit } => {
            collect_expr_idents(*base, arena, out);
            collect_expr_idents(*bit, arena, out);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_idents(*base, arena, out);
            collect_expr_idents(*hi, arena, out);
            collect_expr_idents(*lo, arena, out);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_expr_idents(*lhs, arena, out);
            collect_expr_idents(*rhs, arena, out);
        }
        Expr::Call { callee, args } => {
            collect_expr_idents(*callee, arena, out);
            for &a in args {
                collect_expr_idents(a, arena, out);
            }
        }
        Expr::StructLit { fields, .. } => {
            for (_, e) in fields {
                collect_expr_idents(*e, arena, out);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_idents(*scrutinee, arena, out);
            for arm in arms {
                collect_expr_idents(arm.value, arena, out);
            }
        }
        Expr::IsPattern { scrutinee, .. } => collect_expr_idents(*scrutinee, arena, out),
        Expr::Query { source, .. } => collect_expr_idents(*source, arena, out),
        Expr::Lambda { body, .. } => match body {
            dekker_front::ast::LambdaBody::Expr(e) => collect_expr_idents(*e, arena, out),
            dekker_front::ast::LambdaBody::Block(stmts) => {
                collect_stmt_idents(stmts, arena, out);
            }
        },
        Expr::InterpStr(parts) => {
            for part in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = part {
                    collect_expr_idents(*e, arena, out);
                }
            }
        }
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::OkVal(None) => {}
    }
}

fn encode_idx_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "anon".to_string();
    }
    let mut out = String::with_capacity(trimmed.len() + 4);
    for ch in trimmed.chars() {
        match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' => out.push(ch),
            '+' => out.push_str("_add_"),
            '-' => out.push_str("_sub_"),
            '*' => out.push_str("_mul_"),
            '/' => out.push_str("_div_"),
            '%' => out.push_str("_rem_"),
            '.' => out.push_str("_dot_"),
            '[' | '(' => out.push_str("_lp_"),
            ']' | ')' => out.push_str("_rp_"),
            ' ' => {}
            other => {
                out.push('_');
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("{:x}", other as u32));
                out.push('_');
            }
        }
    }
    if out.is_empty() {
        "anon".to_string()
    } else {
        out
    }
}

fn field_path_parts(eid: ExprId, arena: &dekker_front::ast::AstArena) -> Option<Vec<String>> {
    match arena.expr(eid) {
        Expr::Ident(sym) => Some(vec![arena.text.resolve(*sym).to_string()]),
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            field_path_parts(*inner, arena)
        }
        Expr::BitIndex { base, bit } => {
            let mut parts = field_path_parts(*base, arena)?;
            let raw = dekker_front::ast::format_expr_canonical(arena, *bit);
            parts.push(encode_idx_key(&raw));
            Some(parts)
        }
        Expr::Field { base, field } => {
            let mut parts = field_path_parts(*base, arena)?;
            parts.push(arena.text.resolve(*field).to_string());
            Some(parts)
        }
        _ => None,
    }
}

fn field_ssa_key(eid: ExprId, arena: &dekker_front::ast::AstArena) -> Option<String> {
    let parts = field_path_parts(eid, arena)?;
    if parts.len() < 2 {
        return None;
    }
    Some(format!("col_{}", parts.join("_")))
}

fn field_root_name(eid: ExprId, arena: &dekker_front::ast::AstArena) -> Option<String> {
    match arena.expr(eid) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            field_root_name(*inner, arena)
        }
        Expr::Field { base, .. } | Expr::BitIndex { base, .. } => field_root_name(*base, arena),
        _ => None,
    }
}

fn ident_name(eid: ExprId, arena: &dekker_front::ast::AstArena) -> Option<String> {
    match arena.expr(eid) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        Expr::Grouped(inner) => ident_name(*inner, arena),
        _ => None,
    }
}

fn merge_cursor_handles(
    then_handles: BTreeMap<String, CursorHandle>,
    else_handles: BTreeMap<String, CursorHandle>,
) -> BTreeMap<String, CursorHandle> {
    let mut merged = BTreeMap::new();
    for (cursor, th) in then_handles {
        if else_handles.get(&cursor) == Some(&th) {
            merged.insert(cursor, th);
        }
    }
    merged
}

fn extract_try_get_cursor(
    expr_id: ExprId,
    arena: &dekker_front::ast::AstArena,
) -> Option<(String, String, ExprId, bool)> {
    let (inner, negated) = match arena.expr(expr_id) {
        Expr::Unary {
            op: dekker_front::ast::UnaryOp::Not,
            rhs,
        } => (*rhs, true),
        Expr::Grouped(inner) => {
            return extract_try_get_cursor(*inner, arena);
        }
        _ => (expr_id, false),
    };
    if let Expr::Call { callee, args } = arena.expr(inner) {
        if let Expr::Field { base, field } = arena.expr(*callee) {
            if matches!(arena.text.resolve(*field), "TryGet" | "TryGetAt") && args.len() == 2 {
                if let Expr::OutVar(out_sym) = arena.expr(args[1]) {
                    let region = ident_name(*base, arena)?;
                    let var_name = arena.text.resolve(*out_sym).to_string();
                    return Some((var_name, region, inner, negated));
                }
            }
        }
    }
    None
}

fn int_bits(sort: &SsaSort) -> u32 {
    match sort {
        SsaSort::Int { bits, .. } => *bits,
        _ => 64,
    }
}

fn map_bin_op(op: dekker_front::ast::BinaryOp) -> Option<SsaBinOp> {
    Some(match op {
        dekker_front::ast::BinaryOp::Add => SsaBinOp::Add,
        dekker_front::ast::BinaryOp::Sub => SsaBinOp::Sub,
        dekker_front::ast::BinaryOp::Mul => SsaBinOp::Mul,
        dekker_front::ast::BinaryOp::Div => SsaBinOp::Div,
        dekker_front::ast::BinaryOp::Rem => SsaBinOp::Rem,
        dekker_front::ast::BinaryOp::AddWrap => SsaBinOp::AddWrap,
        dekker_front::ast::BinaryOp::SubWrap => SsaBinOp::SubWrap,
        dekker_front::ast::BinaryOp::MulWrap => SsaBinOp::MulWrap,
        dekker_front::ast::BinaryOp::AddSat => SsaBinOp::AddSat,
        dekker_front::ast::BinaryOp::SubSat => SsaBinOp::SubSat,
        dekker_front::ast::BinaryOp::MulSat => SsaBinOp::MulSat,
        dekker_front::ast::BinaryOp::BitAnd => SsaBinOp::BitAnd,
        dekker_front::ast::BinaryOp::BitOr => SsaBinOp::BitOr,
        dekker_front::ast::BinaryOp::BitXor => SsaBinOp::BitXor,
        dekker_front::ast::BinaryOp::Shl => SsaBinOp::Shl,
        dekker_front::ast::BinaryOp::Shr => SsaBinOp::Shr,
        dekker_front::ast::BinaryOp::Eq => SsaBinOp::Eq,
        dekker_front::ast::BinaryOp::Ne => SsaBinOp::Ne,
        dekker_front::ast::BinaryOp::Lt => SsaBinOp::Lt,
        dekker_front::ast::BinaryOp::Le => SsaBinOp::Le,
        dekker_front::ast::BinaryOp::Gt => SsaBinOp::Gt,
        dekker_front::ast::BinaryOp::Ge => SsaBinOp::Ge,
        dekker_front::ast::BinaryOp::And => SsaBinOp::And,
        dekker_front::ast::BinaryOp::Or => SsaBinOp::Or,
        dekker_front::ast::BinaryOp::Implies => SsaBinOp::Implies,
        dekker_front::ast::BinaryOp::Coalesce => return None,
    })
}

fn arith_check(
    sort: &SsaSort,
    op: SsaBinOp,
    lhs: &SsaExpr,
    rhs: &SsaExpr,
) -> Option<SafetyCheckKind> {
    let SsaSort::Int { signed, bits } = sort else {
        return None;
    };
    if !*signed
        && op == SsaBinOp::Sub
        && rhs.sort() == *sort
        && sort
            .int_bounds()
            .is_some_and(|(_, hi)| matches!(lhs, SsaExpr::IntConst(c) if *c == hi))
    {
        return None;
    }
    match (signed, op) {
        (false, SsaBinOp::Add) => Some(SafetyCheckKind::UnsignedOverflow {
            op: UnsignedArithOp::Add,
            bits: *bits,
        }),
        (false, SsaBinOp::Sub) => Some(SafetyCheckKind::UnsignedUnderflow { bits: *bits }),
        (false, SsaBinOp::Mul) => Some(SafetyCheckKind::UnsignedOverflow {
            op: UnsignedArithOp::Mul,
            bits: *bits,
        }),
        (true, SsaBinOp::Add) => Some(SafetyCheckKind::SignedOverflow {
            op: SignedArithOp::Add,
            bits: *bits,
        }),
        (true, SsaBinOp::Sub) => Some(SafetyCheckKind::SignedOverflow {
            op: SignedArithOp::Sub,
            bits: *bits,
        }),
        (true, SsaBinOp::Mul) => Some(SafetyCheckKind::SignedOverflow {
            op: SignedArithOp::Mul,
            bits: *bits,
        }),
        (true, SsaBinOp::Div) => Some(SafetyCheckKind::SignedOverflow {
            op: SignedArithOp::DivMinNegOne,
            bits: *bits,
        }),
        (true, SsaBinOp::Rem) => Some(SafetyCheckKind::SignedOverflow {
            op: SignedArithOp::RemMinNegOne,
            bits: *bits,
        }),
        _ => None,
    }
}

fn cmp(op: SsaBinOp, lhs: SsaExpr, rhs: SsaExpr) -> SsaExpr {
    SsaExpr::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        sort: SsaSort::Bool,
    }
}

fn bin(op: SsaBinOp, lhs: SsaExpr, rhs: SsaExpr, sort: SsaSort) -> SsaExpr {
    SsaExpr::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        sort,
    }
}

fn and_expr(a: SsaExpr, b: SsaExpr) -> SsaExpr {
    bin(SsaBinOp::And, a, b, SsaSort::Bool)
}

fn not_expr(e: SsaExpr) -> SsaExpr {
    if let SsaExpr::Unary {
        op: SsaUnOp::Not,
        rhs,
        ..
    } = e
    {
        return *rhs;
    }
    SsaExpr::Unary {
        op: SsaUnOp::Not,
        rhs: Box::new(e),
        sort: SsaSort::Bool,
    }
}

fn collect_modified(
    stmts: &[StmtId],
    arena: &dekker_front::ast::AstArena,
    out: &mut BTreeSet<String>,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { name, .. } => {
                out.insert(arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, .. } => {
                if let Some(n) = ident_name(*target, arena) {
                    out.insert(n);
                } else if let Some(key) = field_ssa_key(*target, arena) {
                    out.insert(key);
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_modified(then_body, arena, out);
                collect_modified(else_body, arena, out);
            }
            Stmt::While { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::GhostBlock(body)
            | Stmt::Snapshot { body, .. }
            | Stmt::Foreach { body, .. } => collect_modified(body, arena, out),
            Stmt::ForRange { var, body, .. } => {
                out.insert(arena.text.resolve(*var).to_string());
                collect_modified(body, arena, out);
            }
            Stmt::With {
                body, else_body, ..
            } => {
                collect_modified(body, arena, out);
                collect_modified(else_body, arena, out);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    collect_modified(&arm.body, arena, out);
                }
            }
            Stmt::For {
                init, step, body, ..
            } => {
                if let Some(i) = init {
                    collect_modified(&[*i], arena, out);
                }
                if let Some(s) = step {
                    collect_modified(&[*s], arena, out);
                }
                collect_modified(body, arena, out);
            }
            _ => {}
        }
    }
    collect_ref_out_targets_stmts(stmts, arena, out);
}

fn collect_modified_field_targets(
    stmts: &[StmtId],
    arena: &dekker_front::ast::AstArena,
    out: &mut Vec<(String, ExprId)>,
    has_call: &mut bool,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => {
                if expr_contains_call(*init, arena) {
                    *has_call = true;
                }
            }
            Stmt::Assign { target, value, .. } => {
                if ident_name(*target, arena).is_none() {
                    if let Some(key) = field_ssa_key(*target, arena) {
                        out.push((key, *target));
                    }
                }
                if expr_contains_call(*target, arena) || expr_contains_call(*value, arena) {
                    *has_call = true;
                }
            }
            Stmt::ExprStmt(eid) | Stmt::Return(Some(eid)) => {
                if expr_contains_call(*eid, arena) {
                    *has_call = true;
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                if expr_contains_call(*cond, arena) {
                    *has_call = true;
                }
                collect_modified_field_targets(then_body, arena, out, has_call);
                collect_modified_field_targets(else_body, arena, out, has_call);
            }
            Stmt::While { cond, body } => {
                if expr_contains_call(*cond, arena) {
                    *has_call = true;
                }
                collect_modified_field_targets(body, arena, out, has_call);
            }
            Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::GhostBlock(body)
            | Stmt::Snapshot { body, .. }
            | Stmt::Foreach { body, .. } => {
                collect_modified_field_targets(body, arena, out, has_call);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                if expr_contains_call(*start, arena) || expr_contains_call(*end, arena) {
                    *has_call = true;
                }
                collect_modified_field_targets(body, arena, out, has_call);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                if expr_contains_call(*init, arena) {
                    *has_call = true;
                }
                collect_modified_field_targets(body, arena, out, has_call);
                collect_modified_field_targets(else_body, arena, out, has_call);
            }
            Stmt::Switch { scrutinee, arms } => {
                if expr_contains_call(*scrutinee, arena) {
                    *has_call = true;
                }
                for arm in arms {
                    collect_modified_field_targets(&arm.body, arena, out, has_call);
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_modified_field_targets(&[*i], arena, out, has_call);
                }
                if let Some(c) = cond {
                    if expr_contains_call(*c, arena) {
                        *has_call = true;
                    }
                }
                if let Some(s) = step {
                    collect_modified_field_targets(&[*s], arena, out, has_call);
                }
                collect_modified_field_targets(body, arena, out, has_call);
            }
            _ => {}
        }
    }
}

fn expr_contains_call(eid: ExprId, arena: &dekker_front::ast::AstArena) -> bool {
    match arena.expr(eid) {
        Expr::Call { .. } => true,
        Expr::Grouped(inner)
        | Expr::Field { base: inner, .. }
        | Expr::OptionalField { base: inner, .. }
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::NumericConversion {
            receiver: inner, ..
        }
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => expr_contains_call(*inner, arena),
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => expr_contains_call(*lhs, arena) || expr_contains_call(*rhs, arena),
        Expr::BitSlice { base, hi, lo } => {
            expr_contains_call(*base, arena)
                || expr_contains_call(*hi, arena)
                || expr_contains_call(*lo, arena)
        }
        Expr::StructLit { fields, .. } => {
            fields.iter().any(|&(_, fe)| expr_contains_call(fe, arena))
        }
        Expr::Switch { scrutinee, arms } => {
            expr_contains_call(*scrutinee, arena)
                || arms.iter().any(|arm| expr_contains_call(arm.value, arena))
        }
        _ => false,
    }
}

fn eval_const_f64_expr(
    eid: ExprId,
    arena: &dekker_front::ast::AstArena,
    float_args: &BTreeMap<String, f64>,
) -> Option<(f64, bool)> {
    let (v, has_f64) = match arena.expr(eid) {
        Expr::FloatLit(s) => (s.replace('_', "").parse::<f64>().ok()?, true),
        Expr::IntLit(s) => {
            let iv = parse_int_lit(s)?;
            if iv.unsigned_abs() > (1u128 << 53) {
                return None;
            }
            (iv as f64, false)
        }
        Expr::Ident(sym) => (*float_args.get(arena.text.resolve(*sym))?, true),
        Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
            eval_const_f64_expr(*inner, arena, float_args)?
        }
        Expr::Unary {
            op: dekker_front::ast::UnaryOp::Neg,
            rhs,
        } => {
            let (v, hf) = eval_const_f64_expr(*rhs, arena, float_args)?;
            (-v, hf)
        }
        Expr::Binary { op, lhs, rhs } => {
            let (l, lf) = eval_const_f64_expr(*lhs, arena, float_args)?;
            let (r, rf) = eval_const_f64_expr(*rhs, arena, float_args)?;
            if !(lf || rf) {
                return None;
            }
            let out = match op {
                dekker_front::ast::BinaryOp::Add => l + r,
                dekker_front::ast::BinaryOp::Sub => l - r,
                dekker_front::ast::BinaryOp::Mul => l * r,
                dekker_front::ast::BinaryOp::Div => {
                    if r == 0.0 {
                        return None;
                    }
                    l / r
                }
                _ => return None,
            };
            (out, true)
        }
        _ => return None,
    };
    v.is_finite().then_some((v, has_f64))
}

fn eval_const_float_subst_bool(
    eid: ExprId,
    arena: &dekker_front::ast::AstArena,
    float_args: &BTreeMap<String, f64>,
) -> Option<bool> {
    match arena.expr(eid) {
        Expr::BoolLit(b) => Some(*b),
        Expr::Grouped(inner) => eval_const_float_subst_bool(*inner, arena, float_args),
        Expr::Unary {
            op: dekker_front::ast::UnaryOp::Not,
            rhs,
        } => Some(!eval_const_float_subst_bool(*rhs, arena, float_args)?),
        Expr::Binary { op, lhs, rhs } => match op {
            dekker_front::ast::BinaryOp::And => {
                let l = eval_const_float_subst_bool(*lhs, arena, float_args)?;
                let r = eval_const_float_subst_bool(*rhs, arena, float_args)?;
                Some(l && r)
            }
            dekker_front::ast::BinaryOp::Or => {
                let l = eval_const_float_subst_bool(*lhs, arena, float_args)?;
                let r = eval_const_float_subst_bool(*rhs, arena, float_args)?;
                Some(l || r)
            }
            dekker_front::ast::BinaryOp::Implies => {
                let l = eval_const_float_subst_bool(*lhs, arena, float_args)?;
                let r = eval_const_float_subst_bool(*rhs, arena, float_args)?;
                Some(!l || r)
            }
            dekker_front::ast::BinaryOp::Eq
            | dekker_front::ast::BinaryOp::Ne
            | dekker_front::ast::BinaryOp::Lt
            | dekker_front::ast::BinaryOp::Le
            | dekker_front::ast::BinaryOp::Gt
            | dekker_front::ast::BinaryOp::Ge => {
                let (l, lf) = eval_const_f64_expr(*lhs, arena, float_args)?;
                let (r, rf) = eval_const_f64_expr(*rhs, arena, float_args)?;
                if !(lf || rf) {
                    return None;
                }
                Some(match op {
                    dekker_front::ast::BinaryOp::Eq => l == r,
                    dekker_front::ast::BinaryOp::Ne => l != r,
                    dekker_front::ast::BinaryOp::Lt => l < r,
                    dekker_front::ast::BinaryOp::Le => l <= r,
                    dekker_front::ast::BinaryOp::Gt => l > r,
                    dekker_front::ast::BinaryOp::Ge => l >= r,
                    _ => unreachable!(),
                })
            }
            _ => None,
        },
        _ => None,
    }
}
