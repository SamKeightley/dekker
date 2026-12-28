//! Three-Pass Modular Semantic Checker (`Freeze 0.2` rigor) for Verid:
//! - Pass 1: Top-level signatures, Abelian unit algebra, protocol states, and
//!   Second-Class Borrow Storage Confinement (`E_SECOND_CLASS_ESCAPE`).
//! - Pass 2: Body verification (`E_LINK_FORGERY`, `E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`,
//!   `E_ALIAS_OVERLAP`, `E_IMMUT_MUTATION`, `E_USE_AFTER_MOVE`, `E_UNIT_MISMATCH`,
//!   `E_SECRET_BRANCH`, `E_UNTRUSTED_DEREF`, `E_LOOP_CTRL`).
//! - Pass 3: Fixed-point transitive capability/effect propagation (accounting for
//!   `simulate(...) with { ... }` local handlers) and `policy` / `with [...]`
//!   ceiling enforcement (`E_CAP_ESCALATION`).

use crate::types::{AccessPath, DiagCode, QualType, SemaError, TypeKind, UnitVec};
use std::collections::{BTreeMap, BTreeSet};
use verid_front::ast::{
    Arg, ArmBody, AttrItem, BinOp, Block, ElseBranch, Expr, ExprKind, FnDecl, Module, Pattern,
    PatternKind, PipelineDecl, PipelineStep, RecordField, StateKind, Stmt, TableDecl, TableEntry,
    TopDecl, TypeArg, TypeBody, TypeExpr, TypeModified, TypePrefixMod, TypePrimary, UnaryOp,
    UnitExpr, UnitFactor, UnitOp, VerifyStmt,
};
use verid_front::Span;

#[derive(Debug, Clone, Default)]
pub struct ModulePolicy {
    pub deterministic: Option<bool>,
    pub dynamic_heap: Option<bool>,
    pub max_stack: Option<i64>,
    pub forbid: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct RecordSchema {
    pub name: String,
    pub is_wire: bool,
    pub wire_attrs: Vec<String>,
    pub fields: BTreeMap<String, QualType>,
    pub field_order: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SumSchema {
    pub name: String,
    pub variants: BTreeMap<String, Vec<QualType>>,
    pub variant_order: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TableSchema {
    pub name: String,
    pub is_columns_only: bool,
    pub columns: BTreeMap<String, QualType>,
    pub column_order: Vec<String>,
    pub cases: BTreeMap<String, Vec<(String, QualType)>>,
}

#[derive(Debug, Clone)]
pub struct ProtocolSchema {
    pub name: String,
    pub states: BTreeMap<String, StateKind>,
    pub transitions: BTreeMap<(String, String), String>,
}

#[derive(Debug, Clone)]
pub struct ParamSig {
    pub name: String,
    pub ty: QualType,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FnSig {
    pub name: String,
    pub is_pub: bool,
    pub type_params: Vec<String>,
    pub params: Vec<ParamSig>,
    pub ret: QualType,
    pub declared_effects: BTreeSet<String>,
    pub declared_attrs: Vec<String>,
    /// `Table -> None` means whole-table `Read(Table)` / `Write(Table)`; `Some(cols)` means column list.
    pub declared_reads: BTreeMap<String, Option<BTreeSet<String>>>,
    pub declared_writes: BTreeMap<String, Option<BTreeSet<String>>>,
    pub has_with_clause: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Default)]
pub struct FnCapSummary {
    pub direct_effects: BTreeSet<String>,
    pub transitive_effects: BTreeSet<String>,
    pub table_reads: BTreeSet<(String, Option<String>)>,
    pub table_writes: BTreeSet<(String, Option<String>)>,
    pub expanded_caps: Vec<String>,
}

#[derive(Debug, Clone)]
struct CallEdge {
    callee: String,
    handled_effects: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct SemaReport {
    pub module_name: String,
    pub policy: ModulePolicy,
    pub units: BTreeMap<String, UnitVec>,
    pub records: BTreeMap<String, RecordSchema>,
    pub sums: BTreeMap<String, SumSchema>,
    pub tables: BTreeMap<String, TableSchema>,
    pub protocols: BTreeMap<String, ProtocolSchema>,
    pub effects: BTreeMap<String, BTreeMap<String, FnSig>>,
    pub constants: BTreeMap<String, QualType>,
    pub functions: BTreeMap<String, FnSig>,
    pub fn_caps: BTreeMap<String, FnCapSummary>,
    pub pipeline_caps: BTreeMap<String, Vec<String>>,
}

pub fn check_module(module: &Module) -> Result<SemaReport, SemaError> {
    let mut checker = ModuleChecker::new(module);
    checker.pass1_collect_and_audit_storage()?;
    checker.pass2_verify_bodies()?;
    checker.pass3_propagate_capabilities()?;
    Ok(checker.into_report())
}

struct ModuleChecker<'a> {
    module: &'a Module,
    policy: ModulePolicy,
    units: BTreeMap<String, UnitVec>,
    type_aliases: BTreeMap<String, TypeExpr>,
    records: BTreeMap<String, RecordSchema>,
    sums: BTreeMap<String, SumSchema>,
    tables: BTreeMap<String, TableSchema>,
    protocols: BTreeMap<String, ProtocolSchema>,
    all_protocol_states: BTreeSet<String>,
    effects: BTreeMap<String, BTreeMap<String, FnSig>>,
    known_effect_names: BTreeSet<String>,
    constants: BTreeMap<String, QualType>,
    functions: BTreeMap<String, FnSig>,
    fn_caps: BTreeMap<String, FnCapSummary>,
    fn_call_edges: BTreeMap<String, Vec<CallEdge>>,
    verify_effects: Vec<(String, Span, BTreeSet<String>, Vec<CallEdge>)>,
    pipeline_caps: BTreeMap<String, Vec<String>>,
}

impl<'a> ModuleChecker<'a> {
    fn new(module: &'a Module) -> Self {
        let known_effect_names: BTreeSet<String> =
            ["Net", "Fs", "Ffi", "Asm", "Clock", "Store", "Rng", "Mmio"]
                .into_iter()
                .map(str::to_owned)
                .collect();
        Self {
            module,
            policy: ModulePolicy::default(),
            units: BTreeMap::new(),
            type_aliases: BTreeMap::new(),
            records: BTreeMap::new(),
            sums: BTreeMap::new(),
            tables: BTreeMap::new(),
            protocols: BTreeMap::new(),
            all_protocol_states: BTreeSet::new(),
            effects: BTreeMap::new(),
            known_effect_names,
            constants: BTreeMap::new(),
            functions: BTreeMap::new(),
            fn_caps: BTreeMap::new(),
            fn_call_edges: BTreeMap::new(),
            verify_effects: Vec::new(),
            pipeline_caps: BTreeMap::new(),
        }
    }

    fn into_report(self) -> SemaReport {
        SemaReport {
            module_name: self.module.name.join("."),
            policy: self.policy,
            units: self.units,
            records: self.records,
            sums: self.sums,
            tables: self.tables,
            protocols: self.protocols,
            effects: self.effects,
            constants: self.constants,
            functions: self.functions,
            fn_caps: self.fn_caps,
            pipeline_caps: self.pipeline_caps,
        }
    }

    // =========================================================================
    // PASS 1: Top-Level Signatures, Unit Algebra, & Storage Confinement Audit
    // =========================================================================

    fn pass1_collect_and_audit_storage(&mut self) -> Result<(), SemaError> {
        if let Some(pol) = &self.module.policy {
            for arg in &pol.args {
                if let Arg::Named { name, value, .. } = arg {
                    match name.as_str() {
                        "deterministic" => {
                            if let ExprKind::BoolLit(b) = value.kind {
                                self.policy.deterministic = Some(b);
                            }
                        }
                        "dynamic_heap" => {
                            if let ExprKind::BoolLit(b) = value.kind {
                                self.policy.dynamic_heap = Some(b);
                            }
                        }
                        "max_stack" => {
                            if let ExprKind::IntLit(s) = &value.kind {
                                self.policy.max_stack = Some(parse_i64_clean(s));
                            }
                        }
                        "forbid" => {
                            if let ExprKind::List(items) = &value.kind {
                                for it in items {
                                    if let ExprKind::Ident(cap) = &it.kind {
                                        self.policy.forbid.insert(cap.clone());
                                        self.known_effect_names.insert(cap.clone());
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // 1a. Collect units, protocols, type names, table names, and effect names first.
        for decl in &self.module.decls {
            match decl {
                TopDecl::Unit(u) => {
                    let resolved = match &u.def {
                        None => UnitVec::single(&u.name, 1),
                        Some(ue) => self.eval_ast_unit_expr(ue),
                    };
                    self.units.insert(u.name.clone(), resolved);
                }
                TopDecl::Protocol(p) => {
                    let mut states = BTreeMap::new();
                    let mut transitions = BTreeMap::new();
                    for st in &p.states {
                        states.insert(st.name.clone(), st.kind);
                        self.all_protocol_states.insert(st.name.clone());
                        for tr in &st.transitions {
                            transitions.insert(
                                (st.name.clone(), tr.event.clone()),
                                tr.target.clone(),
                            );
                        }
                    }
                    self.protocols.insert(
                        p.name.clone(),
                        ProtocolSchema {
                            name: p.name.clone(),
                            states,
                            transitions,
                        },
                    );
                }
                TopDecl::Type(td) => match &td.body {
                    TypeBody::Alias(te) => {
                        self.type_aliases.insert(td.name.clone(), te.clone());
                    }
                    TypeBody::Record(_) | TypeBody::Wire { .. } => {
                        self.records.insert(
                            td.name.clone(),
                            RecordSchema {
                                name: td.name.clone(),
                                is_wire: matches!(td.body, TypeBody::Wire { .. }),
                                wire_attrs: Vec::new(),
                                fields: BTreeMap::new(),
                                field_order: Vec::new(),
                            },
                        );
                    }
                    TypeBody::Sum(_) => {
                        self.sums.insert(
                            td.name.clone(),
                            SumSchema {
                                name: td.name.clone(),
                                variants: BTreeMap::new(),
                                variant_order: Vec::new(),
                            },
                        );
                    }
                },
                TopDecl::Table(tbl) => {
                    self.tables.insert(
                        tbl.name.clone(),
                        TableSchema {
                            name: tbl.name.clone(),
                            is_columns_only: matches!(
                                tbl.flavor,
                                verid_front::ast::TableFlavor::Columns
                            ),
                            columns: BTreeMap::new(),
                            column_order: Vec::new(),
                            cases: BTreeMap::new(),
                        },
                    );
                }
                TopDecl::Effect(eff) => {
                    self.known_effect_names.insert(eff.name.clone());
                    self.effects.entry(eff.name.clone()).or_default();
                }
                _ => {}
            }
        }

        // 1b. Resolve record, wire, sum, and table fields + enforce E_SECOND_CLASS_ESCAPE.
        let mut raw_tables: Vec<&TableDecl> = Vec::new();
        for decl in &self.module.decls {
            match decl {
                TopDecl::Type(td) => match &td.body {
                    TypeBody::Alias(_) => {}
                    TypeBody::Record(fields) => {
                        let schema = self.build_record_schema(&td.name, false, &[], fields)?;
                        self.records.insert(td.name.clone(), schema);
                    }
                    TypeBody::Wire { attrs, fields } => {
                        let schema = self.build_record_schema(&td.name, true, attrs, fields)?;
                        self.records.insert(td.name.clone(), schema);
                    }
                    TypeBody::Sum(variants) => {
                        let mut vmap = BTreeMap::new();
                        let mut vorder = Vec::new();
                        for v in variants {
                            let mut payloads = Vec::new();
                            for p_ty in &v.payload {
                                let qt = self.lower_type_expr(p_ty);
                                qt.check_storable(
                                    &v.span,
                                    &format!("sum variant '{}.{}'", td.name, v.name),
                                )?;
                                payloads.push(qt);
                            }
                            vorder.push(v.name.clone());
                            vmap.insert(v.name.clone(), payloads);
                        }
                        self.sums.insert(
                            td.name.clone(),
                            SumSchema {
                                name: td.name.clone(),
                                variants: vmap,
                                variant_order: vorder,
                            },
                        );
                    }
                },
                TopDecl::Table(tbl) => raw_tables.push(tbl),
                _ => {}
            }
        }

        // First populate direct fields on all tables, then resolve `include`s.
        for tbl in &raw_tables {
            let mut cols = BTreeMap::new();
            let mut order = Vec::new();
            let mut cases = BTreeMap::new();
            for entry in &tbl.entries {
                match entry {
                    TableEntry::Field(rf) => {
                        let mut qt = self.lower_record_field_type(rf);
                        qt.check_storable(
                            &rf.span,
                            &format!("table column '{}.{}'", tbl.name, rf.name),
                        )?;
                        if Self::has_secret_prop(&rf.props) {
                            qt.is_secret = true;
                        }
                        order.push(rf.name.clone());
                        cols.insert(rf.name.clone(), qt);
                    }
                    TableEntry::Case { name, fields, .. } => {
                        let mut cfields = Vec::new();
                        for rf in fields {
                            let mut qt = self.lower_record_field_type(rf);
                            qt.check_storable(
                                &rf.span,
                                &format!("table case column '{}.{}.{}'", tbl.name, name, rf.name),
                            )?;
                            if Self::has_secret_prop(&rf.props) {
                                qt.is_secret = true;
                            }
                            cols.entry(rf.name.clone()).or_insert_with(|| {
                                order.push(rf.name.clone());
                                qt.clone()
                            });
                            cfields.push((rf.name.clone(), qt));
                        }
                        cases.insert(name.clone(), cfields);
                    }
                    TableEntry::Include(_, _) => {}
                }
            }
            if let Some(ts) = self.tables.get_mut(&tbl.name) {
                ts.columns = cols;
                ts.column_order = order;
                ts.cases = cases;
            }
        }
        for tbl in &raw_tables {
            let mut included_cols = Vec::new();
            for entry in &tbl.entries {
                if let TableEntry::Include(path, _) = entry {
                    if let Some(inc_name) = path.last() {
                        if let Some(src_tbl) = self.tables.get(inc_name) {
                            for cname in &src_tbl.column_order {
                                if let Some(cty) = src_tbl.columns.get(cname) {
                                    included_cols.push((cname.clone(), cty.clone()));
                                }
                            }
                        }
                    }
                }
            }
            if !included_cols.is_empty() {
                if let Some(dst_tbl) = self.tables.get_mut(&tbl.name) {
                    let mut new_order = Vec::new();
                    for (cname, cty) in included_cols {
                        let key = cname.clone();
                        dst_tbl.columns.entry(cname).or_insert_with(|| {
                            new_order.push(key);
                            cty
                        });
                    }
                    new_order.append(&mut dst_tbl.column_order);
                    dst_tbl.column_order = new_order;
                }
            }
        }

        // 1c. Collect constants, effects, and function headers + audit return/param storage.
        for decl in &self.module.decls {
            match decl {
                TopDecl::Const(c) => {
                    let qt = self.lower_type_expr(&c.ty);
                    qt.check_storable(&c.span, &format!("const '{}'", c.name))?;
                    self.constants.insert(c.name.clone(), qt);
                }
                TopDecl::Effect(eff) => {
                    let mut op_map = BTreeMap::new();
                    for op in &eff.ops {
                        let params = op
                            .params
                            .iter()
                            .map(|p| ParamSig {
                                name: p.name.clone(),
                                ty: self.lower_type_expr(&p.ty),
                                span: p.span.clone(),
                            })
                            .collect();
                        let ret = op
                            .ret
                            .as_ref()
                            .map_or_else(QualType::unit, |r| self.lower_type_expr(r));
                        op_map.insert(
                            op.name.clone(),
                            FnSig {
                                name: format!("{}.{}", eff.name, op.name),
                                is_pub: eff.is_pub,
                                type_params: Vec::new(),
                                params,
                                ret,
                                declared_effects: [eff.name.clone()].into_iter().collect(),
                                declared_attrs: Vec::new(),
                                declared_reads: BTreeMap::new(),
                                declared_writes: BTreeMap::new(),
                                has_with_clause: true,
                                span: op.span.clone(),
                            },
                        );
                    }
                    self.effects.insert(eff.name.clone(), op_map);
                }
                TopDecl::Fn(f) => {
                    let sig = self.build_fn_sig(f)?;
                    self.functions.insert(f.name.clone(), sig);
                }
                _ => {}
            }
        }

        Ok(())
    }

    fn has_secret_prop(props: &[AttrItem]) -> bool {
        props
            .iter()
            .any(|a| a.name.eq_ignore_ascii_case("secret"))
    }

    fn lower_record_field_type(&self, rf: &RecordField) -> QualType {
        let mut qt = self.lower_type_expr(&rf.ty);
        if Self::has_secret_prop(&rf.props) {
            qt.is_secret = true;
        }
        qt
    }

    fn build_record_schema(
        &self,
        name: &str,
        is_wire: bool,
        wire_attrs: &[String],
        fields: &[RecordField],
    ) -> Result<RecordSchema, SemaError> {
        let mut fmap = BTreeMap::new();
        let mut order = Vec::new();
        for rf in fields {
            let qt = self.lower_record_field_type(rf);
            qt.check_storable(&rf.span, &format!("record field '{name}.{}'", rf.name))?;
            order.push(rf.name.clone());
            fmap.insert(rf.name.clone(), qt);
        }
        Ok(RecordSchema {
            name: name.to_owned(),
            is_wire,
            wire_attrs: wire_attrs.to_vec(),
            fields: fmap,
            field_order: order,
        })
    }

    fn build_fn_sig(&self, f: &FnDecl) -> Result<FnSig, SemaError> {
        let mut params = Vec::with_capacity(f.params.len());
        for p in &f.params {
            let mut qt = self.lower_type_expr(&p.ty);
            qt.check_nested_storable(
                &p.span,
                &format!("parameter '{}' of function '{}'", p.name, f.name),
            )?;
            // Assign distinct parameter brands to unbranded Table parameters for cross-pool safety.
            if let TypeKind::Table { name, brand } = &mut qt.kind {
                if brand.is_none() {
                    *brand = Some(format!("@param#{name}#{}", p.name));
                }
            }
            params.push(ParamSig {
                name: p.name.clone(),
                ty: qt,
                span: p.span.clone(),
            });
        }

        let ret = match &f.ret {
            Some(rt) => {
                let qt = self.lower_type_expr(rt);
                qt.check_storable(&rt.span, &format!("return type of function '{}'", f.name))?;
                qt
            }
            None => QualType::unit(),
        };

        let mut declared_effects = BTreeSet::new();
        let mut declared_attrs = Vec::new();
        let mut declared_reads: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
        let mut declared_writes: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();

        if let Some(attrs) = &f.effects {
            for attr in attrs {
                declared_attrs.push(attr.to_string());
                match attr.name.as_str() {
                    "Read" => Self::collect_table_footprint(&attr.args, &mut declared_reads),
                    "Write" => Self::collect_table_footprint(&attr.args, &mut declared_writes),
                    "Deterministic" | "Pure" | "NoAlloc" => {}
                    other => {
                        declared_effects.insert(other.to_owned());
                    }
                }
            }
        }

        Ok(FnSig {
            name: f.name.clone(),
            is_pub: f.is_pub,
            type_params: f.type_params.clone(),
            params,
            ret,
            declared_effects,
            declared_attrs,
            declared_reads,
            declared_writes,
            has_with_clause: f.effects.is_some(),
            span: f.span.clone(),
        })
    }

    fn collect_table_footprint(
        args: &[Arg],
        target: &mut BTreeMap<String, Option<BTreeSet<String>>>,
    ) {
        for arg in args {
            if let Arg::Positional(expr) = arg {
                match &expr.kind {
                    ExprKind::Ident(tbl) => {
                        target.insert(tbl.clone(), None);
                    }
                    ExprKind::Field { base, field } => {
                        if let ExprKind::Ident(tbl) = &base.kind {
                            match target.get_mut(tbl) {
                                Some(None) => {}
                                Some(Some(cols)) => {
                                    cols.insert(field.clone());
                                }
                                None => {
                                    let mut cols = BTreeSet::new();
                                    cols.insert(field.clone());
                                    target.insert(tbl.clone(), Some(cols));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // --- Unit & Type Lowering ---

    fn eval_ast_unit_expr(&self, ue: &UnitExpr) -> UnitVec {
        let mut acc = self.eval_unit_factor(&ue.first);
        for (op, fac) in &ue.chain {
            let rhs = self.eval_unit_factor(fac);
            let sign = match op {
                UnitOp::Mul => 1,
                UnitOp::Div => -1,
            };
            acc = acc.combine(&rhs, sign);
        }
        acc
    }

    fn eval_unit_factor(&self, fac: &UnitFactor) -> UnitVec {
        match fac {
            UnitFactor::One(_) => UnitVec::dimensionless(),
            UnitFactor::Named { path, exp } => {
                let uname = path.last().cloned().unwrap_or_default();
                if let Some(existing) = self.units.get(&uname) {
                    existing.scale(*exp)
                } else {
                    UnitVec::single(&uname, *exp)
                }
            }
        }
    }

    fn eval_type_args_as_units(&self, args: &[TypeArg]) -> UnitVec {
        let mut acc = UnitVec::dimensionless();
        for arg in args {
            match arg {
                TypeArg::IntUnit { chain, .. } => {
                    for (op, fac) in chain {
                        let sign = if *op == UnitOp::Mul { 1 } else { -1 };
                        acc = acc.combine(&self.eval_unit_factor(fac), sign);
                    }
                }
                TypeArg::UnitOrNamed { path, exp, chain } => {
                    let base = UnitFactor::Named {
                        path: path.clone(),
                        exp: exp.unwrap_or(1),
                    };
                    acc = acc.combine(&self.eval_unit_factor(&base), 1);
                    for (op, fac) in chain {
                        let sign = if *op == UnitOp::Mul { 1 } else { -1 };
                        acc = acc.combine(&self.eval_unit_factor(fac), sign);
                    }
                }
                _ => {}
            }
        }
        acc
    }

    pub(crate) fn try_eval_expr_as_units(&self, expr: &Expr) -> Option<UnitVec> {
        match &expr.kind {
            ExprKind::Ident(name) => self.units.get(name).cloned(),
            ExprKind::IntLit(s) if parse_i64_clean(s) == 1 => Some(UnitVec::dimensionless()),
            ExprKind::Binary {
                op: BinOp::Mul,
                lhs,
                rhs,
            } => {
                let l = self.try_eval_expr_as_units(lhs)?;
                let r = self.try_eval_expr_as_units(rhs)?;
                Some(l.combine(&r, 1))
            }
            ExprKind::Binary {
                op: BinOp::Div,
                lhs,
                rhs,
            } => {
                let l = self.try_eval_expr_as_units(lhs)?;
                let r = self.try_eval_expr_as_units(rhs)?;
                Some(l.combine(&r, -1))
            }
            ExprKind::Binary {
                op: BinOp::Pow,
                lhs,
                rhs,
            } => {
                let l = self.try_eval_expr_as_units(lhs)?;
                if let ExprKind::IntLit(s) = &rhs.kind {
                    Some(l.scale(parse_i64_clean(s) as i32))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn lower_type_expr(&self, te: &TypeExpr) -> QualType {
        let ok = self.lower_type_modified(&te.ok);
        if let Some(err_tm) = &te.err {
            let err = self.lower_type_modified(err_tm);
            QualType::plain(TypeKind::Result {
                ok: Box::new(ok),
                err: Box::new(err),
            })
        } else {
            ok
        }
    }

    fn lower_type_modified(&self, tm: &TypeModified) -> QualType {
        let mut qt = self.lower_type_primary(&tm.primary);
        match tm.prefix {
            Some(TypePrefixMod::Mut) => qt.is_mut_borrow = true,
            Some(TypePrefixMod::Untrusted) => qt.is_untrusted = true,
            Some(TypePrefixMod::Linear) => qt.is_linear = true,
            Some(TypePrefixMod::Secret) => qt.is_secret = true,
            None => {}
        }
        qt
    }

    fn lower_type_primary(&self, tp: &TypePrimary) -> QualType {
        match tp {
            TypePrimary::Unit => QualType::unit(),
            TypePrimary::Fn { params, ret } => {
                let ps = params.iter().map(|p| self.lower_type_expr(p)).collect();
                let r = Box::new(self.lower_type_modified(ret));
                QualType::plain(TypeKind::Fn { params: ps, ret: r })
            }
            TypePrimary::Tuple { elems, optional } => {
                let es = elems.iter().map(|e| self.lower_type_expr(e)).collect();
                let tup = QualType::plain(TypeKind::Tuple(es));
                if *optional {
                    QualType::plain(TypeKind::Option(Box::new(tup)))
                } else {
                    tup
                }
            }
            TypePrimary::Named {
                path,
                args,
                optional,
            } => {
                let base = path.last().map_or("", String::as_str);
                let core = self.lower_named_type(base, args);
                if *optional {
                    QualType::plain(TypeKind::Option(Box::new(core)))
                } else {
                    core
                }
            }
        }
    }

    fn lower_named_type(&self, base: &str, args: &[TypeArg]) -> QualType {
        if args.is_empty() {
            if let Some(alias_te) = self.type_aliases.get(base) {
                return self.lower_type_expr(alias_te);
            }
        }

        let units = || self.eval_type_args_as_units(args);
        let kind = match base {
            "Unit" => TypeKind::Unit,
            "bool" => TypeKind::Bool,
            "char" => TypeKind::Char,
            "str" | "String" => TypeKind::Str,
            "u8" => TypeKind::Int {
                bits: 8,
                signed: false,
                units: units(),
            },
            "u16" => TypeKind::Int {
                bits: 16,
                signed: false,
                units: units(),
            },
            "u32" => TypeKind::Int {
                bits: 32,
                signed: false,
                units: units(),
            },
            "u64" => TypeKind::Int {
                bits: 64,
                signed: false,
                units: units(),
            },
            "u128" => TypeKind::Int {
                bits: 128,
                signed: false,
                units: units(),
            },
            "usize" => TypeKind::Int {
                bits: 1,
                signed: false,
                units: units(),
            },
            "i8" => TypeKind::Int {
                bits: 8,
                signed: true,
                units: units(),
            },
            "i16" => TypeKind::Int {
                bits: 16,
                signed: true,
                units: units(),
            },
            "i32" => TypeKind::Int {
                bits: 32,
                signed: true,
                units: units(),
            },
            "i64" => TypeKind::Int {
                bits: 64,
                signed: true,
                units: units(),
            },
            "i128" => TypeKind::Int {
                bits: 128,
                signed: true,
                units: units(),
            },
            "isize" => TypeKind::Int {
                bits: 1,
                signed: true,
                units: units(),
            },
            "f16" => TypeKind::Float {
                bits: 16,
                units: units(),
            },
            "f32" => TypeKind::Float {
                bits: 32,
                units: units(),
            },
            "f64" => TypeKind::Float {
                bits: 64,
                units: units(),
            },
            "Secret" => {
                let inner = args
                    .first()
                    .map_or_else(QualType::unknown, |a| self.lower_type_arg_as_type(a));
                return inner.with_secret(true);
            }
            "Owned" => {
                let mut inner = args
                    .first()
                    .map_or_else(QualType::unknown, |a| self.lower_type_arg_as_type(a));
                inner.is_linear = true;
                return inner;
            }
            "Option" => {
                let inner = args
                    .first()
                    .map_or_else(QualType::unknown, |a| self.lower_type_arg_as_type(a));
                TypeKind::Option(Box::new(inner))
            }
            "Slice" => {
                let inner = args
                    .first()
                    .map_or_else(QualType::unknown, |a| self.lower_type_arg_as_type(a));
                TypeKind::Slice(Box::new(inner))
            }
            "Id" | "Link" => {
                let (table, state, brand) = self.extract_id_target(args);
                TypeKind::Id {
                    table,
                    state,
                    brand,
                }
            }
            other => {
                if self.tables.contains_key(other) {
                    let brand = args.first().and_then(|a| match a {
                        TypeArg::UnitOrNamed { path, .. } => path.last().cloned(),
                        _ => None,
                    });
                    TypeKind::Table {
                        name: other.to_owned(),
                        brand,
                    }
                } else if self.records.contains_key(other) {
                    TypeKind::Record(other.to_owned())
                } else if self.sums.contains_key(other) {
                    TypeKind::Sum(other.to_owned())
                } else {
                    TypeKind::Unknown
                }
            }
        };
        QualType::plain(kind)
    }

    fn extract_id_target(&self, args: &[TypeArg]) -> (String, Option<String>, Option<String>) {
        match args.first() {
            Some(TypeArg::AtTag { base, tag }) => {
                let tbl = base.last().cloned().unwrap_or_default();
                let t = tag.last().cloned().unwrap_or_default();
                if self.all_protocol_states.contains(&t) {
                    (tbl, Some(t), None)
                } else {
                    (tbl, None, Some(t))
                }
            }
            Some(TypeArg::UnitOrNamed { path, .. }) => {
                (path.last().cloned().unwrap_or_default(), None, None)
            }
            Some(TypeArg::Nested { path, args: inner, .. }) => {
                let tbl = path.last().cloned().unwrap_or_default();
                let brand = inner.first().and_then(|a| match a {
                    TypeArg::UnitOrNamed { path: p, .. } => p.last().cloned(),
                    _ => None,
                });
                (tbl, None, brand)
            }
            _ => (String::new(), None, None),
        }
    }

    fn lower_type_arg_as_type(&self, arg: &TypeArg) -> QualType {
        match arg {
            TypeArg::Modified {
                prefix,
                path,
                args,
                optional,
            } => {
                let base = path.last().map_or("", String::as_str);
                let mut qt = self.lower_named_type(base, args);
                if *optional {
                    qt = QualType::plain(TypeKind::Option(Box::new(qt)));
                }
                match prefix {
                    TypePrefixMod::Mut => qt.is_mut_borrow = true,
                    TypePrefixMod::Untrusted => qt.is_untrusted = true,
                    TypePrefixMod::Linear => qt.is_linear = true,
                    TypePrefixMod::Secret => qt.is_secret = true,
                }
                qt
            }
            TypeArg::Nested {
                path,
                args,
                optional,
            } => {
                let base = path.last().map_or("", String::as_str);
                let qt = self.lower_named_type(base, args);
                if *optional {
                    QualType::plain(TypeKind::Option(Box::new(qt)))
                } else {
                    qt
                }
            }
            TypeArg::OptionalNamed(path) => {
                let base = path.last().map_or("", String::as_str);
                let qt = self.lower_named_type(base, &[]);
                QualType::plain(TypeKind::Option(Box::new(qt)))
            }
            TypeArg::AtTag { base, tag } => {
                let tbl = base.last().cloned().unwrap_or_default();
                let t = tag.last().cloned().unwrap_or_default();
                if self.tables.contains_key(&tbl) {
                    QualType::plain(TypeKind::Table {
                        name: tbl,
                        brand: Some(t),
                    })
                } else {
                    QualType::unknown()
                }
            }
            TypeArg::UnitOrNamed { path, .. } => {
                let base = path.last().map_or("", String::as_str);
                self.lower_named_type(base, &[])
            }
            TypeArg::IntUnit { .. } => QualType::unknown(),
        }
    }

    // =========================================================================
    // PASS 2: Body Verification (Functions, Constants, Pipelines, Laws, Verify)
    // =========================================================================

    fn pass2_verify_bodies(&mut self) -> Result<(), SemaError> {
        for decl in &self.module.decls {
            match decl {
                TopDecl::Const(c) => {
                    let expected = self
                        .constants
                        .get(&c.name)
                        .cloned()
                        .unwrap_or_else(QualType::unknown);
                    let dummy_sig = FnSig {
                        name: format!("const {}", c.name),
                        is_pub: c.is_pub,
                        type_params: Vec::new(),
                        params: Vec::new(),
                        ret: expected.clone(),
                        declared_effects: BTreeSet::new(),
                        declared_attrs: Vec::new(),
                        declared_reads: BTreeMap::new(),
                        declared_writes: BTreeMap::new(),
                        has_with_clause: true,
                        span: c.span.clone(),
                    };
                    let mut ctx = BodyCheckCtx::new(self, &dummy_sig);
                    let val = ctx.check_expr(&c.value)?;
                    ctx.verify_assignable(&expected, &val, &c.span, &format!("const '{}'", c.name))?;
                }
                TopDecl::Fn(f) => {
                    let sig = self.functions.get(&f.name).cloned().unwrap();
                    let mut ctx = BodyCheckCtx::new(self, &sig);
                    // Verify contract expressions (in pure inspection mode with `result` available in `ensures`).
                    for contract in &f.contracts {
                        match contract {
                            verid_front::ast::ContractClause::Requires(e, _) => {
                                let saved_consumed = ctx.consumed_linear.clone();
                                let _ = ctx.check_expr(e)?;
                                ctx.consumed_linear = saved_consumed;
                            }
                            verid_front::ast::ContractClause::Ensures(e, _) => {
                                let saved_consumed = ctx.consumed_linear.clone();
                                let saved_locals = ctx.locals.clone();
                                ctx.locals.insert(
                                    "result".to_owned(),
                                    LocalVar {
                                        ty: sig.ret.clone(),
                                        mutable: false,
                                        scope_depth: 1,
                                        param_table: None,
                                    },
                                );
                                let _ = ctx.check_expr(e)?;
                                ctx.locals = saved_locals;
                                ctx.consumed_linear = saved_consumed;
                            }
                        }
                    }
                    ctx.check_block(&f.body)?;
                    let edges = ctx.call_edges;
                    let summary = FnCapSummary {
                        direct_effects: ctx.direct_effects.clone(),
                        transitive_effects: ctx.direct_effects,
                        table_reads: ctx.table_reads,
                        table_writes: ctx.table_writes,
                        expanded_caps: Vec::new(),
                    };
                    self.fn_caps.insert(f.name.clone(), summary);
                    self.fn_call_edges.insert(f.name.clone(), edges);
                }
                TopDecl::Pipeline(pipe) => {
                    self.check_pipeline_decl(pipe)?;
                }
                TopDecl::Law(law) => {
                    for clause in &law.clauses {
                        let dummy_sig = FnSig {
                            name: format!("law {}", law.name),
                            is_pub: false,
                            type_params: Vec::new(),
                            params: clause
                                .params
                                .iter()
                                .map(|qp| ParamSig {
                                    name: qp.name.clone(),
                                    ty: self.lower_type_modified(&qp.ty),
                                    span: qp.span.clone(),
                                })
                                .collect(),
                            ret: QualType::unit(),
                            declared_effects: BTreeSet::new(),
                            declared_attrs: Vec::new(),
                            declared_reads: BTreeMap::new(),
                            declared_writes: BTreeMap::new(),
                            has_with_clause: false,
                            span: clause.span.clone(),
                        };
                        let mut ctx = BodyCheckCtx::new(self, &dummy_sig);
                        if let Some(w) = &clause.where_clause {
                            let cond = ctx.check_expr(w)?;
                            ctx.check_not_secret(&cond, &w.span, "where clause")?;
                        }
                        ctx.check_block(&clause.body)?;
                    }
                }
                TopDecl::Verify(v) => {
                    let dummy_sig = FnSig {
                        name: format!("verify {}", v.name),
                        is_pub: false,
                        type_params: Vec::new(),
                        params: Vec::new(),
                        ret: QualType::unit(),
                        declared_effects: BTreeSet::new(),
                        declared_attrs: Vec::new(),
                        declared_reads: BTreeMap::new(),
                        declared_writes: BTreeMap::new(),
                        has_with_clause: false,
                        span: v.span.clone(),
                    };
                    let mut ctx = BodyCheckCtx::new(self, &dummy_sig);
                    for vs in &v.stmts {
                        if let VerifyStmt::Stmt(s) = vs {
                            ctx.check_stmt(s)?;
                        }
                    }
                    let direct_effs = ctx.direct_effects;
                    let edges = ctx.call_edges;
                    self.verify_effects.push((
                        v.name.clone(),
                        v.span.clone(),
                        direct_effs,
                        edges,
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn check_pipeline_decl(&mut self, pipe: &PipelineDecl) -> Result<(), SemaError> {
        let mut params = Vec::new();
        for p in &pipe.params {
            let mut qt = self.lower_type_expr(&p.ty);
            qt.check_nested_storable(
                &p.span,
                &format!("parameter '{}' of pipeline '{}'", p.name, pipe.name),
            )?;
            if let TypeKind::Table { name, brand } = &mut qt.kind {
                if brand.is_none() {
                    *brand = Some(format!("@param#{name}#{}", p.name));
                }
            }
            params.push(ParamSig {
                name: p.name.clone(),
                ty: qt,
                span: p.span.clone(),
            });
        }

        let dummy_sig = FnSig {
            name: pipe.name.clone(),
            is_pub: pipe.is_pub,
            type_params: Vec::new(),
            params,
            ret: QualType::unit(),
            declared_effects: BTreeSet::new(),
            declared_attrs: Vec::new(),
            declared_reads: BTreeMap::new(),
            declared_writes: BTreeMap::new(),
            has_with_clause: pipe.effects.is_some(),
            span: pipe.span.clone(),
        };
        let mut ctx = BodyCheckCtx::new(self, &dummy_sig);
        let mut step_callees = Vec::new();
        for st in &pipe.steps {
            if let PipelineStep::Step { callee, args, span } = st {
                let call_expr = Expr {
                    kind: ExprKind::Call {
                        callee: Box::new(Expr {
                            kind: ExprKind::Ident(callee.clone()),
                            span: span.clone(),
                        }),
                        args: args.clone(),
                    },
                    span: span.clone(),
                };
                let _ = ctx.check_expr(&call_expr)?;
                step_callees.push(callee.clone());
            }
        }

        let mut agg = BTreeSet::new();
        if let Some(attrs) = &pipe.effects {
            for a in attrs {
                agg.insert(a.to_string());
            }
        }
        for c in step_callees {
            if let Some(fsig) = self.functions.get(&c) {
                for a in &fsig.declared_attrs {
                    agg.insert(a.clone());
                }
            }
        }
        self.pipeline_caps
            .insert(pipe.name.clone(), agg.into_iter().collect());
        Ok(())
    }

    // =========================================================================
    // PASS 3: Fixed-Point Capability Propagation & Ceiling Verification
    // =========================================================================

    fn pass3_propagate_capabilities(&mut self) -> Result<(), SemaError> {
        let fn_names: Vec<String> = self.functions.keys().cloned().collect();
        let mut changed = true;
        while changed {
            changed = false;
            for fname in &fn_names {
                let edges = self
                    .fn_call_edges
                    .get(fname)
                    .cloned()
                    .unwrap_or_default();
                let mut add = BTreeSet::new();
                for edge in edges {
                    if let Some(callee_sig) = self.functions.get(&edge.callee) {
                        let mut callee_effs = callee_sig.declared_effects.clone();
                        if let Some(callee_sum) = self.fn_caps.get(&edge.callee) {
                            callee_effs.extend(callee_sum.transitive_effects.iter().cloned());
                        }
                        for eff in callee_effs {
                            if !edge.handled_effects.contains(&eff) {
                                add.insert(eff);
                            }
                        }
                    }
                }
                if let Some(sum) = self.fn_caps.get_mut(fname) {
                    let before = sum.transitive_effects.len();
                    sum.transitive_effects.extend(add);
                    if sum.transitive_effects.len() > before {
                        changed = true;
                    }
                }
            }
        }

        // Verify module `policy [.forbid := [...]]` and function `with [...]` ceilings.
        for fname in &fn_names {
            let sig = &self.functions[fname];
            let sum = self.fn_caps.get(fname).cloned().unwrap_or_default();

            // 1. Check module `.forbid` ceiling against both declared and transitive effects.
            let all_used: BTreeSet<String> = sig
                .declared_effects
                .union(&sum.transitive_effects)
                .cloned()
                .collect();
            if let Some(forbidden) = all_used.intersection(&self.policy.forbid).next() {
                return Err(SemaError::new(
                    DiagCode::CapEscalation,
                    sig.span.clone(),
                    format!(
                        "function '{fname}' requires capability '{forbidden}', which is forbidden by module policy '.forbid'"
                    ),
                    format!(
                        "handle '{forbidden}' locally via 'simulate(...) with {{ on {forbidden}... }}' or remove it from module policy '.forbid'"
                    ),
                ));
            }

            // 2. Check function `with [...]` effect ceiling.
            if let Some(ungranted) = sum
                .transitive_effects
                .difference(&sig.declared_effects)
                .next()
            {
                let mut suggested: Vec<String> = sig.declared_attrs.clone();
                suggested.push(ungranted.clone());
                return Err(SemaError::new(
                    DiagCode::CapEscalation,
                    sig.span.clone(),
                    format!(
                        "function '{fname}' invokes ungranted capability '{ungranted}' not declared in 'with [...]'"
                    ),
                    format!("declare 'with [{}]' on function '{fname}'", suggested.join(", ")),
                ));
            }

            // 3. Check parameter SoA table Write(...) / Read(...) footprint ceilings.
            for (tbl, opt_col) in &sum.table_writes {
                let covered = match sig.declared_writes.get(tbl) {
                    Some(None) => true,
                    Some(Some(cols)) => opt_col.as_ref().is_some_and(|c| cols.contains(c)),
                    None => false,
                };
                if !covered {
                    let needed = match opt_col {
                        Some(c) => format!("Write({tbl}.{c})"),
                        None => format!("Write({tbl})"),
                    };
                    return Err(SemaError::new(
                        DiagCode::CapEscalation,
                        sig.span.clone(),
                        format!(
                            "function '{fname}' mutates table '{tbl}' without '{needed}' in 'with [...]'"
                        ),
                        format!("add '{needed}' to 'with [...]' of '{fname}'"),
                    ));
                }
            }

            for (tbl, opt_col) in &sum.table_reads {
                let has_explicit_footprint =
                    sig.declared_reads.contains_key(tbl) || sig.declared_writes.contains_key(tbl);
                if has_explicit_footprint {
                    let covered_by_write = match sig.declared_writes.get(tbl) {
                        Some(None) => true,
                        Some(Some(cols)) => opt_col.as_ref().is_none_or(|c| cols.contains(c)),
                        None => false,
                    };
                    let covered_by_read = match sig.declared_reads.get(tbl) {
                        Some(None) => true,
                        Some(Some(cols)) => opt_col.as_ref().is_none_or(|c| cols.contains(c)),
                        None => false,
                    };
                    if !covered_by_write && !covered_by_read {
                        let needed = match opt_col {
                            Some(c) => format!("Read({tbl}.{c})"),
                            None => format!("Read({tbl})"),
                        };
                        return Err(SemaError::new(
                            DiagCode::CapEscalation,
                            sig.span.clone(),
                            format!(
                                "function '{fname}' reads undeclared column on '{tbl}' (missing '{needed}')"
                            ),
                            format!("add '{needed}' to 'with [...]' of '{fname}'"),
                        ));
                    }
                }
            }

            // Build canonical expanded capability outline list for `.vdi` emitter.
            let mut expanded: BTreeSet<String> = BTreeSet::new();
            for eff in &all_used {
                expanded.insert(eff.clone());
            }
            for a in &sig.declared_attrs {
                expanded.insert(a.clone());
            }
            if let Some(s) = self.fn_caps.get_mut(fname) {
                s.expanded_caps = expanded.into_iter().collect();
            }
        }

        // Also check `verify` blocks against module `.forbid` policy (unhandled effects).
        for (vname, vspan, direct_effs, edges) in &self.verify_effects {
            let mut used = direct_effs.clone();
            for edge in edges {
                if let Some(csum) = self.fn_caps.get(&edge.callee) {
                    for eff in &csum.transitive_effects {
                        if !edge.handled_effects.contains(eff) {
                            used.insert(eff.clone());
                        }
                    }
                }
            }
            if let Some(forbidden) = used.intersection(&self.policy.forbid).next() {
                return Err(SemaError::new(
                    DiagCode::CapEscalation,
                    vspan.clone(),
                    format!(
                        "verify block '{vname}' invokes forbidden capability '{forbidden}' outside 'simulate'"
                    ),
                    format!(
                        "wrap call in 'simulate(...) with {{ on {forbidden}... }}'"
                    ),
                ));
            }
        }

        Ok(())
    }
}

// =============================================================================
// Intra-Procedural Body Verification Context (Pass 2)
// =============================================================================

#[derive(Debug, Clone)]
struct LocalVar {
    ty: QualType,
    mutable: bool,
    scope_depth: usize,
    /// Set to `Some(TableName)` if this binding originates from a function parameter table.
    param_table: Option<String>,
}

#[derive(Debug, Clone)]
struct CheckedExpr {
    ty: QualType,
    path: Option<AccessPath>,
    from_generic_combinator: bool,
}

impl CheckedExpr {
    fn rvalue(ty: QualType) -> Self {
        Self {
            ty,
            path: None,
            from_generic_combinator: false,
        }
    }
}

struct BodyCheckCtx<'a, 'm> {
    mc: &'a ModuleChecker<'m>,
    sig: &'a FnSig,
    scope_depth: usize,
    loop_depth: usize,
    loop_linear_floor: Option<usize>,
    locals: BTreeMap<String, LocalVar>,
    consumed_linear: BTreeSet<String>,
    /// Existential local table brands -> lexical `scope_depth` where minted.
    existential_brands: BTreeMap<String, usize>,
    active_sim_effects: BTreeSet<String>,
    direct_effects: BTreeSet<String>,
    table_reads: BTreeSet<(String, Option<String>)>,
    table_writes: BTreeSet<(String, Option<String>)>,
    call_edges: Vec<CallEdge>,
    in_nursery: bool,
    nursery_borrows: Vec<(bool, AccessPath, Span)>,
}

impl<'a, 'm> BodyCheckCtx<'a, 'm> {
    fn new(mc: &'a ModuleChecker<'m>, sig: &'a FnSig) -> Self {
        let mut locals = BTreeMap::new();
        for p in &sig.params {
            let param_table = match &p.ty.kind {
                TypeKind::Table { name, .. } => Some(name.clone()),
                _ => None,
            };
            locals.insert(
                p.name.clone(),
                LocalVar {
                    ty: p.ty.clone(),
                    mutable: p.ty.is_mut_borrow,
                    scope_depth: 1,
                    param_table,
                },
            );
        }
        Self {
            mc,
            sig,
            scope_depth: 1,
            loop_depth: 0,
            loop_linear_floor: None,
            locals,
            consumed_linear: BTreeSet::new(),
            existential_brands: BTreeMap::new(),
            active_sim_effects: BTreeSet::new(),
            direct_effects: BTreeSet::new(),
            table_reads: BTreeSet::new(),
            table_writes: BTreeSet::new(),
            call_edges: Vec::new(),
            in_nursery: false,
            nursery_borrows: Vec::new(),
        }
    }

    fn check_not_secret(&self, ce: &CheckedExpr, span: &Span, ctx_desc: &str) -> Result<(), SemaError> {
        if ce.ty.is_secret {
            return Err(SemaError::new(
                DiagCode::SecretBranch,
                span.clone(),
                format!(
                    "secret-tainted value cannot govern control-flow or memory index in {ctx_desc}"
                ),
                "use constant-time branchless selection instead of branching or indexing on secret data",
            ));
        }
        Ok(())
    }

    fn check_no_brand_escape(
        &self,
        ty: &QualType,
        target_depth: usize,
        span: &Span,
        action: &str,
    ) -> Result<(), SemaError> {
        let mut brands = BTreeSet::new();
        ty.collect_brands(&mut brands);
        for b in brands {
            if let Some(&minted_at) = self.existential_brands.get(b) {
                if target_depth < minted_at {
                    return Err(SemaError::new(
                        DiagCode::BrandEscape,
                        span.clone(),
                        format!(
                            "scoped table handle with brand '{b}' cannot escape lexical scope via {action}"
                        ),
                        "keep scoped table handles inside their lexical block or allocate in a caller-provided table parameter",
                    ));
                }
            }
        }
        Ok(())
    }

    fn consume_linear_expr(&mut self, ce: &CheckedExpr, span: &Span) -> Result<(), SemaError> {
        if !ce.ty.is_linear {
            return Ok(());
        }
        if let Some(p) = &ce.path {
            if p.steps.is_empty() {
                self.consume_linear_var(&p.root, span)?;
            }
        }
        Ok(())
    }

    fn consume_linear_var(&mut self, name: &str, span: &Span) -> Result<(), SemaError> {
        let Some(lv) = self.locals.get(name) else {
            return Ok(());
        };
        if !lv.ty.is_linear {
            return Ok(());
        }
        if self.consumed_linear.contains(name) {
            return Err(SemaError::new(
                DiagCode::UseAfterMove,
                span.clone(),
                format!("linear binding '{name}' used after move/consumption"),
                "each linear handle can be consumed or transitioned at most once",
            ));
        }
        if let Some(floor) = self.loop_linear_floor {
            if lv.scope_depth <= floor {
                return Err(SemaError::new(
                    DiagCode::UseAfterMove,
                    span.clone(),
                    format!("outer linear binding '{name}' cannot be consumed inside a loop"),
                    "move or transition outer linear handles outside the loop body",
                ));
            }
        }
        self.consumed_linear.insert(name.to_owned());
        Ok(())
    }

    fn verify_assignable(
        &self,
        expected: &QualType,
        actual: &CheckedExpr,
        span: &Span,
        ctx_desc: &str,
    ) -> Result<(), SemaError> {
        // Untrusted taint confinement: `untrusted` cannot flow into trusted target.
        if actual.ty.is_untrusted && !expected.is_untrusted && !matches!(expected.kind, TypeKind::Unknown) {
            return Err(SemaError::new(
                DiagCode::UntrustedDeref,
                span.clone(),
                format!(
                    "untrusted value '{}' cannot flow into trusted type '{}' in {ctx_desc}",
                    actual.ty.display_canonical(),
                    expected.display_canonical()
                ),
                "validate untrusted input via '.as_checked_slice()' and explicit bounds/header guards first",
            ));
        }

        // Unwrap Result `ok` / Option matching before checking inner Id/Units.
        match (&expected.kind, &actual.ty.kind) {
            (TypeKind::Unknown, _) | (_, TypeKind::Unknown) => return Ok(()),
            (TypeKind::Option(_), TypeKind::Option(inner)) if matches!(inner.kind, TypeKind::Unknown) => {
                return Ok(());
            }
            (TypeKind::Option(exp_inner), TypeKind::Option(act_inner)) => {
                let sub = CheckedExpr::rvalue((**act_inner).clone());
                return self.verify_assignable(exp_inner, &sub, span, ctx_desc);
            }
            (TypeKind::Result { ok: e_ok, err: e_err }, TypeKind::Result { ok: a_ok, err: a_err }) => {
                if !matches!(a_ok.kind, TypeKind::Unknown) {
                    let sub_ok = CheckedExpr::rvalue((**a_ok).clone());
                    self.verify_assignable(e_ok, &sub_ok, span, ctx_desc)?;
                }
                if !matches!(a_err.kind, TypeKind::Unknown) {
                    let sub_err = CheckedExpr::rvalue((**a_err).clone());
                    self.verify_assignable(e_err, &sub_err, span, ctx_desc)?;
                }
                return Ok(());
            }
            _ => {}
        }

        // Unforgeable `Id[...]` checks (`E_LINK_FORGERY`, `E_BRAND_MISMATCH`, `E_TYPESTATE_MISMATCH`).
        if expected.contains_id() {
            match (&expected.kind, &actual.ty.kind) {
                (
                    TypeKind::Id {
                        table: exp_tbl,
                        state: exp_st,
                        brand: exp_br,
                    },
                    TypeKind::Id {
                        table: act_tbl,
                        state: act_st,
                        brand: act_br,
                    },
                ) => {
                    if !exp_tbl.is_empty() && !act_tbl.is_empty() && exp_tbl != act_tbl {
                        return Err(SemaError::new(
                            DiagCode::BrandMismatch,
                            span.clone(),
                            format!(
                                "table handle mismatch in {ctx_desc}: expected 'Id[{exp_tbl}]', got 'Id[{act_tbl}]'"
                            ),
                            format!("use a handle minted from '{exp_tbl}'"),
                        ));
                    }
                    if let (Some(eb), Some(ab)) = (exp_br, act_br) {
                        if eb != ab {
                            return Err(SemaError::new(
                                DiagCode::BrandMismatch,
                                span.clone(),
                                format!(
                                    "table pool brand mismatch in {ctx_desc}: expected '{eb}', got '{ab}'"
                                ),
                                "ensure handle and table belong to the same pool instance",
                            ));
                        }
                    }
                    if let Some(es) = exp_st {
                        if act_st.as_deref() != Some(es.as_str()) {
                            return Err(SemaError::new(
                                DiagCode::TypestateMismatch,
                                span.clone(),
                                format!(
                                    "typestate mismatch in {ctx_desc}: expected '@ {es}', got '{}'",
                                    act_st.as_deref().unwrap_or("<untyped>")
                                ),
                                format!("transition handle to state '{es}' via protocol transition first"),
                            ));
                        }
                    }
                    return Ok(());
                }
                _ => {
                    return Err(SemaError::new(
                        DiagCode::LinkForgery,
                        span.clone(),
                        format!(
                            "cannot forge '{}' from '{}' in {ctx_desc}",
                            expected.display_canonical(),
                            actual.ty.display_canonical()
                        ),
                        "mint handles exclusively via table '.try_spawn()' / '.try_spawn_state()'",
                    ));
                }
            }
        }

        // Table brand check (`Table[G1]` vs `Table[G2]`).
        if let (
            TypeKind::Table {
                name: t1,
                brand: Some(b1),
            },
            TypeKind::Table {
                name: t2,
                brand: Some(b2),
            },
        ) = (&expected.kind, &actual.ty.kind)
        {
            if t1 == t2 && !b1.starts_with("@param#") && !b2.starts_with("@param#") && b1 != b2 {
                return Err(SemaError::new(
                    DiagCode::BrandMismatch,
                    span.clone(),
                    format!("table brand mismatch in {ctx_desc}: expected '{b1}', got '{b2}'"),
                    "pass the matching branded table pool",
                ));
            }
        }

        // Abelian physical/currency `[unit]` unification (`E_UNIT_MISMATCH`).
        if let (Some(u_exp), Some(u_act)) = (expected.units(), actual.ty.units()) {
            if u_exp != u_act {
                return Err(SemaError::new(
                    DiagCode::UnitMismatch,
                    span.clone(),
                    format!(
                        "dimensional unit mismatch in {ctx_desc}: expected '[{}]', got '[{}]'",
                        u_exp.display_canonical(),
                        u_act.display_canonical()
                    ),
                    format!("convert expression to unit '[{}]'", u_exp.display_canonical()),
                ));
            }
        }

        Ok(())
    }

    fn check_block(&mut self, block: &Block) -> Result<(), SemaError> {
        self.scope_depth += 1;
        let saved_locals = self.locals.clone();
        let saved_brands = self.existential_brands.clone();
        for stmt in &block.stmts {
            self.check_stmt(stmt)?;
        }
        self.locals = saved_locals;
        self.existential_brands = saved_brands;
        self.scope_depth -= 1;
        Ok(())
    }

    fn bind_pattern(&mut self, pat: &Pattern, ty: &QualType, mutable: bool, param_table: Option<String>) {
        match &pat.kind {
            PatternKind::Bind(name) => {
                self.locals.insert(
                    name.clone(),
                    LocalVar {
                        ty: ty.clone(),
                        mutable,
                        scope_depth: self.scope_depth,
                        param_table,
                    },
                );
            }
            PatternKind::Ok(inner) => {
                let sub_ty = match &ty.kind {
                    TypeKind::Result { ok, .. } => (**ok).clone(),
                    _ => QualType::unknown(),
                };
                self.bind_pattern(inner, &sub_ty, mutable, None);
            }
            PatternKind::Err(inner) => {
                let sub_ty = match &ty.kind {
                    TypeKind::Result { err, .. } => (**err).clone(),
                    _ => QualType::unknown(),
                };
                self.bind_pattern(inner, &sub_ty, mutable, None);
            }
            PatternKind::Some(inner) => {
                let sub_ty = match &ty.kind {
                    TypeKind::Option(opt) => (**opt).clone(),
                    _ => QualType::unknown(),
                };
                self.bind_pattern(inner, &sub_ty, mutable, None);
            }
            PatternKind::Tuple(elems) => {
                for (idx, p) in elems.iter().enumerate() {
                    let elem_ty = match &ty.kind {
                        TypeKind::Tuple(ts) => ts.get(idx).cloned().unwrap_or_else(QualType::unknown),
                        _ => QualType::unknown(),
                    };
                    let pt = match &elem_ty.kind {
                        TypeKind::Table { name, .. } => param_table.clone().or_else(|| Some(name.clone())),
                        _ => None,
                    };
                    self.bind_pattern(p, &elem_ty, mutable, pt);
                }
            }
            PatternKind::Variant { path, args } => {
                let var_payloads = if path.len() >= 2 {
                    self.mc
                        .sums
                        .get(&path[0])
                        .and_then(|s| s.variants.get(&path[1]))
                        .cloned()
                } else {
                    None
                };
                for (idx, p) in args.iter().enumerate() {
                    let p_ty = var_payloads
                        .as_ref()
                        .and_then(|v| v.get(idx).cloned())
                        .unwrap_or_else(QualType::unknown);
                    self.bind_pattern(p, &p_ty, mutable, None);
                }
            }
            _ => {}
        }
    }

    fn register_local_table_brand(&mut self, var_name: &str, ty: &mut QualType, line: u32) {
        if let TypeKind::Table { name, brand } = &mut ty.kind {
            let is_new_local = match brand {
                None => true,
                Some(b) => b.starts_with("@local#"),
            };
            if is_new_local {
                let fresh = format!("@local#{name}#{var_name}_{line}");
                self.existential_brands
                    .insert(fresh.clone(), self.scope_depth);
                *brand = Some(fresh);
            }
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> Result<(), SemaError> {
        match stmt {
            Stmt::Let {
                pat,
                ty,
                init,
                span,
            } => {
                let ann = if let Some(te) = ty {
                    let qt = self.mc.lower_type_expr(te);
                    qt.check_storable(span, "local 'let' binding")?;
                    Some(qt)
                } else {
                    None
                };
                let rhs = self.check_expr(init)?;
                if let Some(exp) = &ann {
                    self.verify_assignable(exp, &rhs, span, "let binding")?;
                }
                self.consume_linear_expr(&rhs, span)?;
                let mut final_ty = ann.unwrap_or(rhs.ty);
                // Preserve brand/linear qualifiers from RHS when unannotated or compatible.
                if let PatternKind::Bind(name) = &pat.kind {
                    if rhs.path.is_none() {
                        self.register_local_table_brand(name, &mut final_ty, span.line);
                    }
                }
                let origin_tbl = rhs
                    .path
                    .as_ref()
                    .and_then(|p| self.locals.get(&p.root))
                    .and_then(|lv| lv.param_table.clone());
                self.bind_pattern(pat, &final_ty, false, origin_tbl);
            }
            Stmt::Mut {
                name,
                ty,
                init,
                span,
            } => {
                let ann = if let Some(te) = ty {
                    let qt = self.mc.lower_type_expr(te);
                    qt.check_storable(span, &format!("mutable local '{name}'"))?;
                    Some(qt)
                } else {
                    None
                };
                let rhs = self.check_expr(init)?;
                if let Some(exp) = &ann {
                    self.verify_assignable(exp, &rhs, span, &format!("mut '{name}'"))?;
                }
                self.consume_linear_expr(&rhs, span)?;
                let mut final_ty = ann.unwrap_or(rhs.ty);
                if rhs.path.is_none() {
                    self.register_local_table_brand(name, &mut final_ty, span.line);
                }
                let origin_tbl = rhs
                    .path
                    .as_ref()
                    .and_then(|p| self.locals.get(&p.root))
                    .and_then(|lv| lv.param_table.clone());
                self.locals.insert(
                    name.clone(),
                    LocalVar {
                        ty: final_ty,
                        mutable: true,
                        scope_depth: self.scope_depth,
                        param_table: origin_tbl,
                    },
                );
            }
            Stmt::Set {
                target,
                value,
                span,
            } => {
                self.check_set_mutation(target, value, span)?;
            }
            Stmt::If {
                cond,
                then_block,
                else_branch,
                span,
            } => {
                let c = self.check_expr(cond)?;
                self.check_not_secret(&c, span, "'if' condition")?;
                let base_consumed = self.consumed_linear.clone();
                self.check_block(then_block)?;
                let mut joined = self.consumed_linear.clone();
                self.consumed_linear = base_consumed;
                if let Some(eb) = else_branch {
                    match eb {
                        ElseBranch::ElseIf(elif) => self.check_stmt(elif)?,
                        ElseBranch::Block(b) => self.check_block(b)?,
                    }
                    joined.extend(self.consumed_linear.iter().cloned());
                }
                self.consumed_linear = joined;
            }
            Stmt::While {
                cond,
                invariants,
                body,
                span,
            } => {
                let c = self.check_expr(cond)?;
                self.check_not_secret(&c, span, "'while' condition")?;
                for inv in invariants {
                    let _ = self.check_expr(inv)?;
                }
                let prev_floor = self.loop_linear_floor;
                self.loop_linear_floor =
                    Some(prev_floor.map_or(self.scope_depth, |f| f.max(self.scope_depth)));
                self.loop_depth += 1;
                let res = self.check_block(body);
                self.loop_depth -= 1;
                self.loop_linear_floor = prev_floor;
                res?;
            }
            Stmt::For {
                pat,
                iter,
                range,
                body,
                span,
                ..
            } => {
                let it = self.check_expr(iter)?;
                if range.is_none() && it.ty.is_untrusted {
                    return Err(SemaError::new(
                        DiagCode::UntrustedDeref,
                        span.clone(),
                        "cannot iterate directly over untrusted slice without '.as_checked_slice()'",
                        "validate slice via '.as_checked_slice()' before iterating",
                    ));
                }
                let mut row_mutable = false;
                let mut row_param_tbl = None;
                let elem_ty = if let Some((_, hi_expr)) = range {
                    let hi = self.check_expr(hi_expr)?;
                    self.check_not_secret(&it, span, "for-loop range start")?;
                    self.check_not_secret(&hi, span, "for-loop range bound")?;
                    it.ty.clone()
                } else {
                    match &it.ty.kind {
                        TypeKind::Table { name, brand } => {
                            if let Some(p) = &it.path {
                                if let Some(lv) = self.locals.get(&p.root) {
                                    row_mutable = lv.mutable || lv.ty.is_mut_borrow;
                                    row_param_tbl = lv.param_table.clone();
                                }
                            }
                            QualType {
                                kind: TypeKind::RowView {
                                    table: name.clone(),
                                    brand: brand.clone(),
                                },
                                is_mut_borrow: row_mutable,
                                is_linear: false,
                                is_untrusted: false,
                                is_secret: false,
                            }
                        }
                        TypeKind::Slice(inner) | TypeKind::Stream(inner) => (**inner).clone(),
                        _ => QualType::unknown(),
                    }
                };

                let prev_floor = self.loop_linear_floor;
                self.loop_linear_floor =
                    Some(prev_floor.map_or(self.scope_depth, |f| f.max(self.scope_depth)));
                self.loop_depth += 1;
                self.scope_depth += 1;
                let saved_locals = self.locals.clone();
                self.bind_pattern(pat, &elem_ty, row_mutable, row_param_tbl);
                for st in &body.stmts {
                    self.check_stmt(st)?;
                }
                self.locals = saved_locals;
                self.scope_depth -= 1;
                self.loop_depth -= 1;
                self.loop_linear_floor = prev_floor;
            }
            Stmt::ParallelFor(inner, _) => self.check_stmt(inner)?,
            Stmt::ParallelBlock(blk, _) | Stmt::Defer { body: blk, .. } => {
                self.check_block(blk)?;
            }
            Stmt::Nursery { args, body, .. } => {
                for a in args {
                    self.check_arg(a)?;
                }
                let prev_nursery = self.in_nursery;
                let prev_borrows = std::mem::take(&mut self.nursery_borrows);
                self.in_nursery = true;
                let res = self.check_block(body);
                let spawned_borrows = std::mem::replace(&mut self.nursery_borrows, prev_borrows);
                self.in_nursery = prev_nursery;
                res?;
                Self::verify_pairwise_disjoint(&spawned_borrows, "concurrent nursery spawn")?;
            }
            Stmt::Spawn { expr, span } => {
                if self.in_nursery {
                    if let ExprKind::Call { callee, args } = &expr.kind {
                        if let ExprKind::Ident(fname) = &callee.kind {
                            if let Some(fsig) = self.mc.functions.get(fname) {
                                for (idx, arg) in args.iter().enumerate() {
                                    let ae = self.check_arg(arg)?;
                                    if let (Some(psig), Some(path)) =
                                        (fsig.params.get(idx), ae.path)
                                    {
                                        let excl = psig.ty.is_mut_borrow || psig.ty.is_linear;
                                        self.nursery_borrows.push((excl, path, span.clone()));
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = self.check_expr(expr)?;
            }
            Stmt::Simulate {
                args, arms, body, ..
            } => {
                for a in args {
                    self.check_arg(a)?;
                }
                let mut newly_handled = BTreeSet::new();
                for arm in arms {
                    if let Some(eff_name) = arm.effect_op.first() {
                        newly_handled.insert(eff_name.clone());
                    }
                    let op_sig = if arm.effect_op.len() >= 2 {
                        self.mc
                            .effects
                            .get(&arm.effect_op[0])
                            .and_then(|ops| ops.get(&arm.effect_op[1]))
                    } else {
                        None
                    };
                    let saved_locals = self.locals.clone();
                    self.scope_depth += 1;
                    for (idx, pname) in arm.params.iter().enumerate() {
                        let pty = op_sig
                            .and_then(|s| s.params.get(idx))
                            .map_or_else(QualType::unknown, |ps| ps.ty.clone());
                        self.locals.insert(
                            pname.clone(),
                            LocalVar {
                                ty: pty,
                                mutable: false,
                                scope_depth: self.scope_depth,
                                param_table: None,
                            },
                        );
                    }
                    let expected_arm_ret = op_sig.map(|s| s.ret.clone());
                    let _ = self.check_arm_body(&arm.body, expected_arm_ret.as_ref())?;
                    self.scope_depth -= 1;
                    self.locals = saved_locals;
                }

                let saved_sim = self.active_sim_effects.clone();
                self.active_sim_effects.extend(newly_handled);
                let res = self.check_block(body);
                self.active_sim_effects = saved_sim;
                res?;
            }
            Stmt::Return { value, span } => {
                if let Some(e) = value {
                    let r = self.check_expr(e)?;
                    self.consume_linear_expr(&r, span)?;
                    self.check_no_brand_escape(&r.ty, 0, span, "return")?;
                    self.verify_assignable(&self.sig.ret, &r, span, "return statement")?;
                }
            }
            Stmt::Break(span) => {
                if self.loop_depth == 0 {
                    return Err(SemaError::new(
                        DiagCode::LoopCtrl,
                        span.clone(),
                        "'break' statement is not allowed outside of a loop",
                        "remove 'break' or place it inside a 'while' or 'for' loop",
                    ));
                }
            }
            Stmt::Continue(span) => {
                if self.loop_depth == 0 {
                    return Err(SemaError::new(
                        DiagCode::LoopCtrl,
                        span.clone(),
                        "'continue' statement is not allowed outside of a loop",
                        "remove 'continue' or place it inside a 'while' or 'for' loop",
                    ));
                }
            }
            Stmt::Assert { cond, .. } => {
                let _ = self.check_expr(cond)?;
            }
            Stmt::Expr(e) => {
                let _ = self.check_expr(e)?;
            }
        }
        Ok(())
    }

    fn check_set_mutation(
        &mut self,
        target: &Expr,
        value: &Expr,
        span: &Span,
    ) -> Result<(), SemaError> {
        let lhs = self.check_lvalue_target(target)?;
        let Some(tpath) = &lhs.path else {
            return Err(SemaError::new(
                DiagCode::ImmutMutation,
                span.clone(),
                "target of 'set ... <- ...' must be an assignable variable, field, or table column",
                "assign to a 'mut' local or a field of a 'mut' parameter",
            ));
        };
        let Some(root_var) = self.locals.get(&tpath.root).cloned() else {
            return Err(SemaError::new(
                DiagCode::ImmutMutation,
                span.clone(),
                format!("cannot mutate undeclared or constant symbol '{}'", tpath.root),
                "declare variable with 'mut' before mutating via 'set'",
            ));
        };

        let can_mutate = if tpath.steps.is_empty() {
            root_var.mutable
        } else {
            root_var.mutable || root_var.ty.is_mut_borrow
        };
        if !can_mutate {
            return Err(SemaError::new(
                DiagCode::ImmutMutation,
                span.clone(),
                format!(
                    "cannot mutate immutable binding '{}' via 'set'",
                    tpath.root
                ),
                format!(
                    "declare '{}' with 'mut' (or 'mut {}' parameter)",
                    tpath.root,
                    root_var.ty.display_canonical()
                ),
            ));
        }

        // Record parameter table Write footprint if mutating a column on a parameter table.
        if let Some(tbl_name) = &root_var.param_table {
            let col_opt = tpath.steps.iter().rev().find_map(|st| match st {
                crate::types::PathStep::Field(f) => Some(f.clone()),
                crate::types::PathStep::WildcardIndex => None,
            });
            self.table_writes.insert((tbl_name.clone(), col_opt));
        }

        let rhs = self.check_expr(value)?;
        self.consume_linear_expr(&rhs, span)?;
        self.verify_assignable(&lhs.ty, &rhs, span, "set mutation")?;
        self.check_no_brand_escape(&rhs.ty, root_var.scope_depth, span, "outer mutation")?;
        Ok(())
    }

    /// Evaluates the LHS of `set target <- rhs` without recording a table Read footprint for the final written column.
    fn check_lvalue_target(&mut self, target: &Expr) -> Result<CheckedExpr, SemaError> {
        if let ExprKind::Field { base, field } = &target.kind {
            let b = self.check_expr(base)?;
            let fty = self.resolve_member_type(&b.ty, field, false, None);
            let path = b.path.map(|p| p.push_field(field));
            return Ok(CheckedExpr {
                ty: fty,
                path,
                from_generic_combinator: false,
            });
        }
        self.check_expr(target)
    }

    fn check_arm_body(
        &mut self,
        body: &ArmBody,
        expected_return: Option<&QualType>,
    ) -> Result<QualType, SemaError> {
        match body {
            ArmBody::Block(b) => {
                let prev_ret = self.sig.ret.clone();
                if let Some(er) = expected_return {
                    // Check block with simulated arm return expectation if inside `simulate`.
                    let mut sub_sig = self.sig.clone();
                    sub_sig.ret = er.clone();
                    // Swap sig temporarily by checking statements directly.
                    self.scope_depth += 1;
                    let saved_locals = self.locals.clone();
                    for st in &b.stmts {
                        if let Stmt::Return {
                            value: Some(e),
                            span,
                        } = st
                        {
                            let r = self.check_expr(e)?;
                            self.consume_linear_expr(&r, span)?;
                            self.check_no_brand_escape(&r.ty, 0, span, "return")?;
                            self.verify_assignable(&sub_sig.ret, &r, span, "return")?;
                        } else {
                            self.check_stmt(st)?;
                        }
                    }
                    self.locals = saved_locals;
                    self.scope_depth -= 1;
                    let _ = prev_ret;
                } else {
                    self.check_block(b)?;
                }
                Ok(QualType::unit())
            }
            ArmBody::Expr(e) => {
                let ce = self.check_expr(e)?;
                if let Some(er) = expected_return {
                    self.verify_assignable(er, &ce, &e.span, "handler arm")?;
                }
                Ok(ce.ty)
            }
            ArmBody::Return(opt_e, span) => {
                if let Some(e) = opt_e {
                    let r = self.check_expr(e)?;
                    self.consume_linear_expr(&r, span)?;
                    self.check_no_brand_escape(&r.ty, 0, span, "return")?;
                    let target_ret = expected_return.unwrap_or(&self.sig.ret);
                    self.verify_assignable(target_ret, &r, span, "return")?;
                }
                Ok(QualType::unknown())
            }
            ArmBody::Break(span) => {
                if self.loop_depth == 0 {
                    return Err(SemaError::new(
                        DiagCode::LoopCtrl,
                        span.clone(),
                        "'break' is not allowed outside of a loop",
                        "place 'break' inside a 'while' or 'for' loop",
                    ));
                }
                Ok(QualType::unknown())
            }
            ArmBody::Continue(span) => {
                if self.loop_depth == 0 {
                    return Err(SemaError::new(
                        DiagCode::LoopCtrl,
                        span.clone(),
                        "'continue' is not allowed outside of a loop",
                        "place 'continue' inside a 'while' or 'for' loop",
                    ));
                }
                Ok(QualType::unknown())
            }
            ArmBody::Set {
                target,
                value,
                span,
            } => {
                self.check_set_mutation(target, value, span)?;
                Ok(QualType::unit())
            }
        }
    }

    fn check_arg(&mut self, arg: &Arg) -> Result<CheckedExpr, SemaError> {
        match arg {
            Arg::Named { value, .. } | Arg::Positional(value) => self.check_expr(value),
        }
    }

    fn resolve_member_type(
        &mut self,
        recv_ty: &QualType,
        field: &str,
        record_read: bool,
        param_tbl_origin: Option<&str>,
    ) -> QualType {
        let secret = recv_ty.is_secret;
        match &recv_ty.kind {
            TypeKind::Slice(_) if field == "len" => QualType::plain(TypeKind::Int {
                bits: 32,
                signed: false,
                units: UnitVec::dimensionless(),
            })
            .with_secret(secret),
            TypeKind::Table { name, .. } => {
                if matches!(
                    field,
                    "live_count" | "ingested_count" | "flushed_count" | "len" | "capacity"
                ) {
                    return QualType::plain(TypeKind::Int {
                        bits: 32,
                        signed: false,
                        units: UnitVec::dimensionless(),
                    });
                }
                if let Some(ts) = self.mc.tables.get(name) {
                    if let Some(cty) = ts.columns.get(field) {
                        if record_read && param_tbl_origin.is_some() {
                            self.table_reads
                                .insert((name.clone(), Some(field.to_owned())));
                        }
                        return cty.clone().with_secret(secret);
                    }
                }
                QualType::unknown().with_secret(secret)
            }
            TypeKind::RowView { table, .. } => {
                if let Some(ts) = self.mc.tables.get(table) {
                    if let Some(cty) = ts.columns.get(field) {
                        if record_read && param_tbl_origin.is_some() {
                            self.table_reads
                                .insert((table.clone(), Some(field.to_owned())));
                        }
                        return cty.clone().with_secret(secret);
                    }
                }
                QualType::unknown().with_secret(secret)
            }
            TypeKind::Record(rname) => self
                .mc
                .records
                .get(rname)
                .and_then(|r| r.fields.get(field).cloned())
                .unwrap_or_else(QualType::unknown)
                .with_secret(secret),
            _ => QualType::unknown().with_secret(secret),
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Result<CheckedExpr, SemaError> {
        let span = &expr.span;
        match &expr.kind {
            ExprKind::Hole { .. } => Ok(CheckedExpr::rvalue(QualType::unknown())),
            ExprKind::IntLit(_) => Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Int {
                bits: 0,
                signed: true,
                units: UnitVec::dimensionless(),
            }))),
            ExprKind::FloatLit(_) => Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Float {
                bits: 0,
                units: UnitVec::dimensionless(),
            }))),
            ExprKind::StrLit(_) => Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Str))),
            ExprKind::CharLit(_) => Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Char))),
            ExprKind::BoolLit(_) => Ok(CheckedExpr::rvalue(QualType::bool_ty())),
            ExprKind::NoneLit => Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Option(
                Box::new(QualType::unknown()),
            )))),
            ExprKind::UnitLit => Ok(CheckedExpr::rvalue(QualType::unit())),
            ExprKind::Ident(name) => {
                if self.consumed_linear.contains(name) {
                    return Err(SemaError::new(
                        DiagCode::UseAfterMove,
                        span.clone(),
                        format!("linear binding '{name}' accessed after move/consumption"),
                        "do not access a linear handle after it has been transitioned or moved",
                    ));
                }
                if let Some(lv) = self.locals.get(name) {
                    return Ok(CheckedExpr {
                        ty: lv.ty.clone(),
                        path: Some(AccessPath::var(name)),
                        from_generic_combinator: false,
                    });
                }
                if let Some(cty) = self.mc.constants.get(name) {
                    return Ok(CheckedExpr::rvalue(cty.clone()));
                }
                Ok(CheckedExpr {
                    ty: QualType::unknown(),
                    path: Some(AccessPath::var(name)),
                    from_generic_combinator: false,
                })
            }
            ExprKind::Ok(inner) => {
                let c = self.check_expr(inner)?;
                self.consume_linear_expr(&c, span)?;
                let mut res = QualType::plain(TypeKind::Result {
                    ok: Box::new(c.ty.clone()),
                    err: Box::new(QualType::unknown()),
                });
                res.is_linear = c.ty.is_linear;
                res.is_untrusted = c.ty.is_untrusted;
                res.is_secret = c.ty.is_secret;
                Ok(CheckedExpr::rvalue(res))
            }
            ExprKind::Err(inner) => {
                let c = self.check_expr(inner)?;
                self.consume_linear_expr(&c, span)?;
                Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Result {
                    ok: Box::new(QualType::unknown()),
                    err: Box::new(c.ty),
                })))
            }
            ExprKind::Some(inner) => {
                let c = self.check_expr(inner)?;
                self.consume_linear_expr(&c, span)?;
                let mut opt = QualType::plain(TypeKind::Option(Box::new(c.ty.clone())));
                opt.is_linear = c.ty.is_linear;
                opt.is_untrusted = c.ty.is_untrusted;
                opt.is_secret = c.ty.is_secret;
                Ok(CheckedExpr::rvalue(opt))
            }
            ExprKind::AnonRecord(fields) => {
                for fi in fields {
                    let v = self.check_expr(&fi.value)?;
                    self.consume_linear_expr(&v, &fi.span)?;
                }
                Ok(CheckedExpr::rvalue(QualType::unknown()))
            }
            ExprKind::TypedRecord { target, fields } => {
                let rname = match &target.kind {
                    ExprKind::Ident(n) => Some(n.clone()),
                    _ => None,
                };
                let schema = rname
                    .as_deref()
                    .and_then(|n| self.mc.records.get(n))
                    .cloned();
                for fi in fields {
                    let v = self.check_expr(&fi.value)?;
                    self.consume_linear_expr(&v, &fi.span)?;
                    if let Some(sc) = &schema {
                        if let Some(fty) = sc.fields.get(&fi.name) {
                            self.verify_assignable(
                                fty,
                                &v,
                                &fi.span,
                                &format!("field '{}.{}'", sc.name, fi.name),
                            )?;
                        }
                    }
                }
                let ty = match rname {
                    Some(n) if self.mc.records.contains_key(&n) => {
                        QualType::plain(TypeKind::Record(n))
                    }
                    _ => QualType::unknown(),
                };
                Ok(CheckedExpr::rvalue(ty))
            }
            ExprKind::Tuple(elems) => {
                let mut tys = Vec::with_capacity(elems.len());
                let mut any_secret = false;
                for e in elems {
                    let ce = self.check_expr(e)?;
                    self.consume_linear_expr(&ce, &e.span)?;
                    any_secret |= ce.ty.is_secret;
                    tys.push(ce.ty);
                }
                Ok(CheckedExpr::rvalue(
                    QualType::plain(TypeKind::Tuple(tys)).with_secret(any_secret),
                ))
            }
            ExprKind::List(elems) => {
                let mut elem_ty = QualType::unknown();
                let mut any_secret = false;
                for e in elems {
                    let ce = self.check_expr(e)?;
                    self.consume_linear_expr(&ce, &e.span)?;
                    any_secret |= ce.ty.is_secret;
                    if matches!(elem_ty.kind, TypeKind::Unknown) {
                        elem_ty = ce.ty;
                    }
                }
                Ok(CheckedExpr::rvalue(
                    QualType::plain(TypeKind::Slice(Box::new(elem_ty))).with_secret(any_secret),
                ))
            }
            ExprKind::Lambda { params, body } => {
                self.check_lambda(params, body, None)
            }
            ExprKind::Match { scrutinee, arms } => {
                let scr = self.check_expr(scrutinee)?;
                self.check_not_secret(&scr, &scrutinee.span, "'match' scrutinee")?;
                let base_consumed = self.consumed_linear.clone();
                let mut joined_consumed = base_consumed.clone();
                let mut arm_ty = QualType::unknown();
                for arm in arms {
                    self.consumed_linear = base_consumed.clone();
                    let saved_locals = self.locals.clone();
                    self.scope_depth += 1;
                    self.bind_pattern(&arm.pat, &scr.ty, false, None);
                    if let Some(g) = &arm.guard {
                        let gc = self.check_expr(g)?;
                        self.check_not_secret(&gc, &g.span, "match arm guard")?;
                    }
                    let bty = self.check_arm_body(&arm.body, None)?;
                    if matches!(arm_ty.kind, TypeKind::Unknown) && !matches!(bty.kind, TypeKind::Unknown) {
                        arm_ty = bty;
                    }
                    self.scope_depth -= 1;
                    self.locals = saved_locals;
                    joined_consumed.extend(self.consumed_linear.iter().cloned());
                }
                self.consumed_linear = joined_consumed;
                Ok(CheckedExpr::rvalue(arm_ty))
            }
            ExprKind::Unary { op, expr: inner } => {
                let c = self.check_expr(inner)?;
                let ty = match op {
                    UnaryOp::Not => QualType::bool_ty().with_secret(c.ty.is_secret),
                    UnaryOp::Neg => c.ty,
                };
                Ok(CheckedExpr::rvalue(ty))
            }
            ExprKind::Binary { op, lhs, rhs } => self.check_binary(*op, lhs, rhs, span),
            ExprKind::Field { base, field } => {
                // Check enum variant constructor without args (`GatewayErr.QueueFull`, `EscrowProto.Created`).
                if let ExprKind::Ident(root_name) = &base.kind {
                    if self.mc.sums.contains_key(root_name) {
                        return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Sum(
                            root_name.clone(),
                        ))));
                    }
                }
                let b = self.check_expr(base)?;
                let param_origin = b
                    .path
                    .as_ref()
                    .and_then(|p| self.locals.get(&p.root))
                    .and_then(|lv| lv.param_table.clone());
                let fty = self.resolve_member_type(&b.ty, field, true, param_origin.as_deref());
                let path = b.path.map(|p| p.push_field(field));
                Ok(CheckedExpr {
                    ty: fty,
                    path,
                    from_generic_combinator: false,
                })
            }
            ExprKind::OptChain { base, field } => {
                let b = self.check_expr(base)?;
                let inner = match &b.ty.kind {
                    TypeKind::Option(o) => (**o).clone(),
                    _ => b.ty.clone(),
                };
                let fty = self.resolve_member_type(&inner, field, true, None);
                Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Option(
                    Box::new(fty),
                ))))
            }
            ExprKind::Index { base, index, range } => {
                self.check_index(base, index, range.as_ref(), span)
            }
            ExprKind::Call { callee, args } => self.check_call(callee, args, None, span),
            ExprKind::Try(inner) => {
                let c = self.check_expr(inner)?;
                let unwrapped = match c.ty.kind {
                    TypeKind::Result { ok, .. } => {
                        let mut o = *ok;
                        o.is_linear |= c.ty.is_linear;
                        o.is_untrusted |= c.ty.is_untrusted;
                        o.is_secret |= c.ty.is_secret;
                        o
                    }
                    TypeKind::Option(opt) => {
                        let mut o = *opt;
                        o.is_linear |= c.ty.is_linear;
                        o.is_untrusted |= c.ty.is_untrusted;
                        o.is_secret |= c.ty.is_secret;
                        o
                    }
                    _ => c.ty,
                };
                Ok(CheckedExpr::rvalue(unwrapped))
            }
        }
    }

    fn check_lambda(
        &mut self,
        params: &[verid_front::ast::LambdaParam],
        body: &ArmBody,
        inferred_first_param: Option<QualType>,
    ) -> Result<CheckedExpr, SemaError> {
        let saved_locals = self.locals.clone();
        let saved_loop = self.loop_depth;
        self.loop_depth = 0;
        self.scope_depth += 1;
        let mut param_tys = Vec::new();
        for (idx, lp) in params.iter().enumerate() {
            let pty = if let Some(te) = &lp.ty {
                self.mc.lower_type_expr(te)
            } else if idx == 0 {
                inferred_first_param
                    .clone()
                    .unwrap_or_else(QualType::unknown)
            } else {
                QualType::unknown()
            };
            let param_tbl = match &pty.kind {
                TypeKind::RowView { table, .. } | TypeKind::Table { name: table, .. } => {
                    Some(table.clone())
                }
                _ => None,
            };
            self.locals.insert(
                lp.name.clone(),
                LocalVar {
                    ty: pty.clone(),
                    mutable: pty.is_mut_borrow,
                    scope_depth: self.scope_depth,
                    param_table: param_tbl,
                },
            );
            param_tys.push(pty);
        }
        let ret_ty = self.check_arm_body(body, None)?;
        self.scope_depth -= 1;
        self.loop_depth = saved_loop;
        self.locals = saved_locals;
        Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Fn {
            params: param_tys,
            ret: Box::new(ret_ty),
        })))
    }

    fn check_binary(
        &mut self,
        op: BinOp,
        lhs_expr: &Expr,
        rhs_expr: &Expr,
        span: &Span,
    ) -> Result<CheckedExpr, SemaError> {
        if op == BinOp::Pipe {
            let piped = self.check_expr(lhs_expr)?;
            if let ExprKind::Call { callee, args } = &rhs_expr.kind {
                return self.check_call(callee, args, Some(piped), &rhs_expr.span);
            }
            let rhs = self.check_expr(rhs_expr)?;
            return Ok(rhs);
        }

        let lhs = self.check_expr(lhs_expr)?;
        let rhs = self.check_expr(rhs_expr)?;
        let secret = lhs.ty.is_secret || rhs.ty.is_secret;

        match op {
            BinOp::Coalesce => {
                let inner_lhs = match &lhs.ty.kind {
                    TypeKind::Option(o) => (**o).clone(),
                    _ => lhs.ty.clone(),
                };
                if !lhs.from_generic_combinator {
                    self.verify_assignable(&inner_lhs, &rhs, span, "'??' coalesce")?;
                }
                let out_ty = if matches!(inner_lhs.kind, TypeKind::Unknown) || lhs.from_generic_combinator {
                    rhs.ty
                } else {
                    inner_lhs
                };
                Ok(CheckedExpr::rvalue(out_ty.with_secret(secret)))
            }
            BinOp::And | BinOp::Or => {
                Ok(CheckedExpr::rvalue(QualType::bool_ty().with_secret(secret)))
            }
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                let out = if matches!(lhs.ty.kind, TypeKind::Int { bits: 0, .. }) {
                    rhs.ty
                } else {
                    lhs.ty
                };
                Ok(CheckedExpr::rvalue(out.with_secret(secret)))
            }
            BinOp::Add
            | BinOp::Sub
            | BinOp::AddWrap
            | BinOp::SubWrap
            | BinOp::AddSat
            | BinOp::SubSat => {
                if let (Some(u1), Some(u2)) = (lhs.ty.units(), rhs.ty.units()) {
                    if u1 != u2 {
                        return Err(SemaError::new(
                            DiagCode::UnitMismatch,
                            span.clone(),
                            format!(
                                "cannot apply '{}' to mismatched units '[{}]' and '[{}]'",
                                op.symbol(),
                                u1.display_canonical(),
                                u2.display_canonical()
                            ),
                            "ensure both operands carry identical dimensional units",
                        ));
                    }
                }
                let base_ty = Self::pick_concrete_numeric(&lhs.ty, &rhs.ty);
                Ok(CheckedExpr::rvalue(base_ty.with_secret(secret)))
            }
            BinOp::Mul | BinOp::MulWrap | BinOp::MulSat => {
                if let (Some(u1), Some(u2)) = (lhs.ty.units(), rhs.ty.units()) {
                    let combined = u1.combine(u2, 1);
                    let base_ty = Self::pick_concrete_numeric(&lhs.ty, &rhs.ty).with_units(combined);
                    return Ok(CheckedExpr::rvalue(base_ty.with_secret(secret)));
                }
                Ok(CheckedExpr::rvalue(
                    Self::pick_concrete_numeric(&lhs.ty, &rhs.ty).with_secret(secret),
                ))
            }
            BinOp::Div => {
                if let (Some(u1), Some(u2)) = (lhs.ty.units(), rhs.ty.units()) {
                    let combined = u1.combine(u2, -1);
                    let base_ty = Self::pick_concrete_numeric(&lhs.ty, &rhs.ty).with_units(combined);
                    return Ok(CheckedExpr::rvalue(base_ty.with_secret(secret)));
                }
                Ok(CheckedExpr::rvalue(
                    Self::pick_concrete_numeric(&lhs.ty, &rhs.ty).with_secret(secret),
                ))
            }
            BinOp::Rem => Ok(CheckedExpr::rvalue(lhs.ty.with_secret(secret))),
            BinOp::Pow => {
                let mut out = lhs.ty.clone();
                if let (Some(u1), ExprKind::IntLit(s)) = (lhs.ty.units(), &rhs_expr.kind) {
                    let k = parse_i64_clean(s) as i32;
                    out = out.with_units(u1.scale(k));
                }
                Ok(CheckedExpr::rvalue(out.with_secret(secret)))
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if lhs.ty.contains_id() || rhs.ty.contains_id() {
                    if lhs.ty.contains_id() {
                        self.verify_assignable(&lhs.ty, &rhs, span, "handle comparison")?;
                    } else {
                        self.verify_assignable(&rhs.ty, &lhs, span, "handle comparison")?;
                    }
                } else if let (Some(u1), Some(u2)) = (lhs.ty.units(), rhs.ty.units()) {
                    if u1 != u2 {
                        return Err(SemaError::new(
                            DiagCode::UnitMismatch,
                            span.clone(),
                            format!(
                                "cannot compare ('{}') mismatched units '[{}]' and '[{}]'",
                                op.symbol(),
                                u1.display_canonical(),
                                u2.display_canonical()
                            ),
                            "compare values with identical dimensional units",
                        ));
                    }
                }
                Ok(CheckedExpr::rvalue(QualType::bool_ty().with_secret(secret)))
            }
            BinOp::Pipe => unreachable!(),
        }
    }

    fn pick_concrete_numeric(a: &QualType, b: &QualType) -> QualType {
        match (&a.kind, &b.kind) {
            (TypeKind::Int { bits: 0, .. }, TypeKind::Int { .. }) => b.clone(),
            (TypeKind::Float { bits: 0, .. }, TypeKind::Float { .. }) => b.clone(),
            (TypeKind::Unknown, _) => b.clone(),
            _ => a.clone(),
        }
    }

    fn check_index(
        &mut self,
        base_expr: &Expr,
        index_expr: &Expr,
        range: Option<&(verid_front::ast::RangeKind, Box<Expr>)>,
        span: &Span,
    ) -> Result<CheckedExpr, SemaError> {
        let base = self.check_expr(base_expr)?;

        // Check numeric literal / scalar dimensional unit attachment (`0.0[kg]`, `10_000[epoch_ms]`).
        if range.is_none() && base.ty.is_numeric() {
            if let Some(uvec) = self.mc.try_eval_expr_as_units(index_expr) {
                return Ok(CheckedExpr::rvalue(base.ty.with_units(uvec)));
            }
        }

        let idx = self.check_expr(index_expr)?;
        self.check_not_secret(&idx, &index_expr.span, "array/table index")?;

        if let Some((_, hi_expr)) = range {
            let hi = self.check_expr(hi_expr)?;
            self.check_not_secret(&hi, &hi_expr.span, "slice range upper bound")?;
            // Sub-slicing `cursor[a..b]` preserves `is_untrusted` and `is_secret`.
            let path = base.path.map(|p| p.push_index());
            return Ok(CheckedExpr {
                ty: base.ty,
                path,
                from_generic_combinator: false,
            });
        }

        // Scalar element indexing on `untrusted Slice[...]` is strictly forbidden (`E_UNTRUSTED_DEREF`).
        if base.ty.is_untrusted {
            return Err(SemaError::new(
                DiagCode::UntrustedDeref,
                span.clone(),
                format!(
                    "raw indexing on '{}' is forbidden without '.as_checked_slice()'",
                    base.ty.display_canonical()
                ),
                "call '.as_checked_slice()' and validate bounds before indexing",
            ));
        }

        match &base.ty.kind {
            TypeKind::Table {
                name: tbl_name,
                brand: tbl_brand,
            } => {
                match &idx.ty.kind {
                    TypeKind::Id {
                        table: id_tbl,
                        brand: id_brand,
                        ..
                    } => {
                        if !id_tbl.is_empty() && id_tbl != tbl_name {
                            return Err(SemaError::new(
                                DiagCode::BrandMismatch,
                                span.clone(),
                                format!(
                                    "cannot index table '{tbl_name}' with handle of type 'Id[{id_tbl}]'"
                                ),
                                format!("use an 'Id[{tbl_name}]' handle"),
                            ));
                        }
                        if let (Some(tb), Some(ib)) = (tbl_brand, id_brand) {
                            if tb != ib {
                                return Err(SemaError::new(
                                    DiagCode::BrandMismatch,
                                    span.clone(),
                                    format!(
                                        "table pool brand mismatch when indexing '{tbl_name}': pool is '{tb}', handle is '{ib}'"
                                    ),
                                    "index using a handle minted from the same table pool instance",
                                ));
                            }
                        }
                    }
                    TypeKind::Unknown => {}
                    _ => {
                        return Err(SemaError::new(
                            DiagCode::LinkForgery,
                            span.clone(),
                            format!(
                                "cannot index table '{tbl_name}' with raw '{}' (unforgeable 'Id[{tbl_name}]' required)",
                                idx.ty.display_canonical()
                            ),
                            format!("mint a typed 'Id[{tbl_name}]' handle via '.try_spawn()'"),
                        ));
                    }
                }
                let path = base.path.map(|p| p.push_index());
                Ok(CheckedExpr {
                    ty: QualType {
                        kind: TypeKind::RowView {
                            table: tbl_name.clone(),
                            brand: tbl_brand.clone(),
                        },
                        is_mut_borrow: base.ty.is_mut_borrow,
                        is_linear: false,
                        is_untrusted: false,
                        is_secret: base.ty.is_secret,
                    },
                    path,
                    from_generic_combinator: false,
                })
            }
            TypeKind::Slice(elem) => {
                let path = base.path.map(|p| p.push_index());
                Ok(CheckedExpr {
                    ty: (**elem).clone().with_secret(base.ty.is_secret),
                    path,
                    from_generic_combinator: false,
                })
            }
            _ => Ok(CheckedExpr {
                ty: QualType::unknown().with_secret(base.ty.is_secret),
                path: base.path.map(|p| p.push_index()),
                from_generic_combinator: false,
            }),
        }
    }

    fn check_call(
        &mut self,
        callee: &Expr,
        args: &[Arg],
        piped_first: Option<CheckedExpr>,
        span: &Span,
    ) -> Result<CheckedExpr, SemaError> {
        // 1. Reject direct `Id(...)` / `Link(...)` handle forgery.
        if let ExprKind::Ident(fname) = &callee.kind {
            if matches!(fname.as_str(), "Id" | "Link" | "forge_id") {
                return Err(SemaError::new(
                    DiagCode::LinkForgery,
                    span.clone(),
                    format!("direct '{fname}(...)' handle construction is forbidden"),
                    "mint handles exclusively through a live table pool",
                ));
            }

            // Pipeline collection combinators: `filter`, `map`, `max`, `min`, `sum`, `count`.
            if let Some(piped) = &piped_first {
                match fname.as_str() {
                    "filter" => {
                        let row_ty = Self::pipeline_elem_type(&piped.ty);
                        if let Some(Arg::Positional(Expr {
                            kind: ExprKind::Lambda { params, body },
                            ..
                        })) = args.first()
                        {
                            let _ = self.check_lambda(params, body, Some(row_ty.clone()))?;
                        }
                        return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Stream(
                            Box::new(row_ty),
                        ))));
                    }
                    "map" => {
                        let row_ty = Self::pipeline_elem_type(&piped.ty);
                        let mut mapped_ty = QualType::unknown();
                        if let Some(Arg::Positional(Expr {
                            kind: ExprKind::Lambda { params, body },
                            ..
                        })) = args.first()
                        {
                            let lam = self.check_lambda(params, body, Some(row_ty))?;
                            if let TypeKind::Fn { ret, .. } = lam.ty.kind {
                                mapped_ty = *ret;
                            }
                        }
                        return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Stream(
                            Box::new(mapped_ty),
                        ))));
                    }
                    "max" | "min" => {
                        let elem = Self::pipeline_elem_type(&piped.ty);
                        return Ok(CheckedExpr {
                            ty: QualType::plain(TypeKind::Option(Box::new(elem))),
                            path: None,
                            from_generic_combinator: true,
                        });
                    }
                    _ => {}
                }
            }
        }

        // 2. Qualified calls: `Effect.op(...)`, `SumType.Variant(...)`, `TableType.scoped()`, or `recv.method(...)`.
        if let ExprKind::Field { base, field } = &callee.kind {
            if let ExprKind::Ident(root_name) = &base.kind {
                // 2a. Effect call `Clock.now_ms()`, `Net.poll_packet()`, `Store.append_wal(...)`
                if self.mc.effects.contains_key(root_name)
                    || (self.mc.known_effect_names.contains(root_name)
                        && !self.locals.contains_key(root_name))
                {
                    if !self.active_sim_effects.contains(root_name) {
                        self.direct_effects.insert(root_name.clone());
                    }
                    if let Some(op_sig) = self
                        .mc
                        .effects
                        .get(root_name)
                        .and_then(|ops| ops.get(field))
                        .cloned()
                    {
                        return self.verify_fn_call_args(&op_sig, args, piped_first, span, false);
                    }
                    for a in args {
                        let _ = self.check_arg(a)?;
                    }
                    return Ok(CheckedExpr::rvalue(QualType::unknown()));
                }

                // 2b. Sum variant constructor `ParseErr.UnsupportedVersion(ver)`
                if let Some(sum_sc) = self.mc.sums.get(root_name).cloned() {
                    if let Some(payloads) = sum_sc.variants.get(field) {
                        for (idx, a) in args.iter().enumerate() {
                            let ca = self.check_arg(a)?;
                            self.consume_linear_expr(&ca, span)?;
                            if let Some(exp_ty) = payloads.get(idx) {
                                self.verify_assignable(
                                    exp_ty,
                                    &ca,
                                    span,
                                    &format!("variant '{root_name}.{field}'"),
                                )?;
                            }
                        }
                    }
                    return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Sum(
                        root_name.clone(),
                    ))));
                }

                // 2c. Scoped local table constructor `Accounts.scoped()` / `Accounts.local()` / `Accounts.new()`
                if self.mc.tables.contains_key(root_name)
                    && matches!(field.as_str(), "scoped" | "local" | "new")
                {
                    let fresh = format!("@local#{root_name}#line_{}", span.line);
                    self.existential_brands
                        .insert(fresh.clone(), self.scope_depth);
                    return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Table {
                        name: root_name.clone(),
                        brand: Some(fresh),
                    })));
                }
            }

            // 2d. Instance method call `recv.method(args...)`
            let recv = self.check_expr(base)?;
            return self.check_method_call(recv, field, args, span);
        }

        // 3. Direct function call `foo(args...)`
        if let ExprKind::Ident(fname) = &callee.kind {
            if fname == "old" {
                if let Some(first_arg) = args.first() {
                    return self.check_arg(first_arg);
                }
                return Ok(CheckedExpr::rvalue(QualType::unknown()));
            }
            if let Some(fsig) = self.mc.functions.get(fname).cloned() {
                return self.verify_fn_call_args(&fsig, args, piped_first, span, true);
            }
        }

        // External / imported helper function call: still verify arguments & linear consumption.
        if let Some(p) = piped_first {
            self.consume_linear_expr(&p, span)?;
        }
        for a in args {
            let ca = self.check_arg(a)?;
            self.consume_linear_expr(&ca, span)?;
        }
        Ok(CheckedExpr::rvalue(QualType::unknown()))
    }

    fn pipeline_elem_type(ty: &QualType) -> QualType {
        match &ty.kind {
            TypeKind::Table { name, brand } => QualType::plain(TypeKind::RowView {
                table: name.clone(),
                brand: brand.clone(),
            }),
            TypeKind::Stream(inner) | TypeKind::Slice(inner) => (**inner).clone(),
            _ => QualType::unknown(),
        }
    }

    fn check_method_call(
        &mut self,
        recv: CheckedExpr,
        method: &str,
        args: &[Arg],
        span: &Span,
    ) -> Result<CheckedExpr, SemaError> {
        if matches!(
            method,
            "as_id" | "to_id" | "from_raw_id" | "as_link" | "to_link" | "from_raw_link"
        ) {
            return Err(SemaError::new(
                DiagCode::LinkForgery,
                span.clone(),
                format!("integer-to-handle cast '.{method}()' is forbidden in safe Verid"),
                "mint handles from a live table pool via '.try_spawn()'",
            ));
        }

        match method {
            "as_checked_slice" => {
                let mut clean = recv.ty;
                clean.is_untrusted = false;
                return Ok(CheckedExpr::rvalue(clean));
            }
            "to_u8" => {
                return Ok(CheckedExpr::rvalue(
                    QualType::plain(TypeKind::Int {
                        bits: 8,
                        signed: false,
                        units: recv.ty.units().cloned().unwrap_or_default(),
                    })
                    .with_secret(recv.ty.is_secret),
                ));
            }
            "to_u16" => {
                return Ok(CheckedExpr::rvalue(
                    QualType::plain(TypeKind::Int {
                        bits: 16,
                        signed: false,
                        units: recv.ty.units().cloned().unwrap_or_default(),
                    })
                    .with_secret(recv.ty.is_secret),
                ));
            }
            "to_u32" => {
                return Ok(CheckedExpr::rvalue(
                    QualType::plain(TypeKind::Int {
                        bits: 32,
                        signed: false,
                        units: recv.ty.units().cloned().unwrap_or_default(),
                    })
                    .with_secret(recv.ty.is_secret),
                ));
            }
            "to_u64" => {
                return Ok(CheckedExpr::rvalue(
                    QualType::plain(TypeKind::Int {
                        bits: 64,
                        signed: false,
                        units: recv.ty.units().cloned().unwrap_or_default(),
                    })
                    .with_secret(recv.ty.is_secret),
                ));
            }
            "ok_or" => {
                let err_arg = if let Some(a) = args.first() {
                    self.check_arg(a)?.ty
                } else {
                    QualType::unknown()
                };
                let ok_inner = match recv.ty.kind {
                    TypeKind::Option(inner) => *inner,
                    other => QualType::plain(other),
                };
                let mut res = QualType::plain(TypeKind::Result {
                    ok: Box::new(ok_inner.clone()),
                    err: Box::new(err_arg),
                });
                res.is_linear = recv.ty.is_linear || ok_inner.is_linear;
                return Ok(CheckedExpr::rvalue(res));
            }
            _ => {}
        }

        // Table pool methods
        if let TypeKind::Table {
            name: tbl_name,
            brand: tbl_brand,
        } = &recv.ty.kind
        {
            let (is_mut_recv, param_origin) = recv
                .path
                .as_ref()
                .and_then(|p| self.locals.get(&p.root))
                .map_or((recv.ty.is_mut_borrow, None), |lv| {
                    (lv.mutable || lv.ty.is_mut_borrow, lv.param_table.clone())
                });

            let require_mut_table = |this: &mut Self| -> Result<(), SemaError> {
                if !is_mut_recv {
                    return Err(SemaError::new(
                        DiagCode::ImmutMutation,
                        span.clone(),
                        format!(
                            "cannot call mutating method '.{method}()' on immutable table '{tbl_name}'"
                        ),
                        format!("declare or accept '{tbl_name}' as 'mut {tbl_name}'"),
                    ));
                }
                if let Some(pt) = &param_origin {
                    this.table_writes.insert((pt.clone(), None));
                }
                Ok(())
            };

            match method {
                "mint" | "alloc" => {
                    require_mut_table(self)?;
                    return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Id {
                        table: tbl_name.clone(),
                        state: None,
                        brand: tbl_brand.clone(),
                    })));
                }
                "try_spawn" => {
                    require_mut_table(self)?;
                    let id_ty = QualType::plain(TypeKind::Id {
                        table: tbl_name.clone(),
                        state: None,
                        brand: tbl_brand.clone(),
                    });
                    return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Option(
                        Box::new(id_ty),
                    ))));
                }
                "try_spawn_case" => {
                    require_mut_table(self)?;
                    let id_ty = QualType::plain(TypeKind::Id {
                        table: tbl_name.clone(),
                        state: None,
                        brand: tbl_brand.clone(),
                    });
                    return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Option(
                        Box::new(id_ty),
                    ))));
                }
                "try_spawn_state" => {
                    require_mut_table(self)?;
                    let (state_opt, is_terminal) = args
                        .first()
                        .and_then(|a| match a {
                            Arg::Positional(Expr {
                                kind: ExprKind::Field { base, field },
                                ..
                            }) => {
                                if let ExprKind::Ident(proto_name) = &base.kind {
                                    let term = self
                                        .mc
                                        .protocols
                                        .get(proto_name)
                                        .and_then(|pr| pr.states.get(field))
                                        .is_some_and(|sk| *sk == StateKind::Terminal);
                                    Some((Some(field.clone()), term))
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        })
                        .unwrap_or((None, false));
                    let mut id_ty = QualType::plain(TypeKind::Id {
                        table: tbl_name.clone(),
                        state: state_opt,
                        brand: tbl_brand.clone(),
                    });
                    id_ty.is_linear = !is_terminal;
                    return Ok(CheckedExpr::rvalue(QualType::plain(TypeKind::Option(
                        Box::new(id_ty),
                    ))));
                }
                "transition" => {
                    require_mut_table(self)?;
                    let handle_ce = if let Some(first) = args.first() {
                        self.check_arg(first)?
                    } else {
                        return Ok(CheckedExpr::rvalue(QualType::unknown()));
                    };

                    // Check handle belongs to this table and consume linear ownership.
                    let cur_state = match &handle_ce.ty.kind {
                        TypeKind::Id {
                            table: id_tbl,
                            state,
                            brand: id_brand,
                        } => {
                            if !id_tbl.is_empty() && id_tbl != tbl_name {
                                return Err(SemaError::new(
                                    DiagCode::BrandMismatch,
                                    span.clone(),
                                    format!(
                                        "cannot transition 'Id[{id_tbl}]' on table '{tbl_name}'"
                                    ),
                                    format!("pass a handle belonging to '{tbl_name}'"),
                                ));
                            }
                            if let (Some(tb), Some(ib)) = (tbl_brand, id_brand) {
                                if tb != ib {
                                    return Err(SemaError::new(
                                        DiagCode::BrandMismatch,
                                        span.clone(),
                                        format!(
                                            "table pool brand mismatch in '.transition()': expected '{tb}', got '{ib}'"
                                        ),
                                        "transition handle on the same pool that minted it",
                                    ));
                                }
                            }
                            state.clone()
                        }
                        _ => {
                            return Err(SemaError::new(
                                DiagCode::LinkForgery,
                                span.clone(),
                                "first argument to '.transition()' must be a valid 'Id[Table @ State]'",
                                "pass a handle minted by '.try_spawn_state()'",
                            ));
                        }
                    };
                    self.consume_linear_expr(&handle_ce, span)?;

                    let mut next_state = None;
                    let mut is_terminal = false;
                    if let Some(Arg::Positional(Expr {
                        kind: ExprKind::Field { base, field: ev },
                        ..
                    })) = args.get(1)
                    {
                        if let ExprKind::Ident(proto_name) = &base.kind {
                            if let Some(proto) = self.mc.protocols.get(proto_name) {
                                if let Some(cs) = &cur_state {
                                    if let Some(ns) =
                                        proto.transitions.get(&(cs.clone(), ev.clone()))
                                    {
                                        is_terminal = proto
                                            .states
                                            .get(ns)
                                            .is_some_and(|sk| *sk == StateKind::Terminal);
                                        next_state = Some(ns.clone());
                                    } else {
                                        return Err(SemaError::new(
                                            DiagCode::TypestateMismatch,
                                            span.clone(),
                                            format!(
                                                "invalid protocol transition '{proto_name}.{ev}' from state '{cs}'"
                                            ),
                                            "invoke only transitions permitted from the handle's current state",
                                        ));
                                    }
                                }
                            }
                        }
                    }

                    let mut out_id = QualType::plain(TypeKind::Id {
                        table: tbl_name.clone(),
                        state: next_state,
                        brand: tbl_brand.clone(),
                    });
                    out_id.is_linear = !is_terminal;
                    return Ok(CheckedExpr::rvalue(out_id));
                }
                "split_spsc" => {
                    require_mut_table(self)?;
                    let mut half = QualType::plain(TypeKind::Table {
                        name: tbl_name.clone(),
                        brand: tbl_brand.clone(),
                    });
                    half.is_mut_borrow = true;
                    return Ok(CheckedExpr {
                        ty: QualType::plain(TypeKind::Tuple(vec![half.clone(), half])),
                        path: recv.path,
                        from_generic_combinator: false,
                    });
                }
                _ => {}
            }
        }

        for a in args {
            let ca = self.check_arg(a)?;
            self.consume_linear_expr(&ca, span)?;
        }
        Ok(CheckedExpr::rvalue(QualType::unknown()))
    }

    fn verify_fn_call_args(
        &mut self,
        fsig: &FnSig,
        args: &[Arg],
        piped_first: Option<CheckedExpr>,
        span: &Span,
        record_edge: bool,
    ) -> Result<CheckedExpr, SemaError> {
        if record_edge {
            self.call_edges.push(CallEdge {
                callee: fsig.name.clone(),
                handled_effects: self.active_sim_effects.clone(),
            });
        }

        let mut eval_args: Vec<(CheckedExpr, Span)> = Vec::new();
        if let Some(p) = piped_first {
            eval_args.push((p, span.clone()));
        }
        for a in args {
            let a_span = match a {
                Arg::Named { span: s, .. } => s.clone(),
                Arg::Positional(e) => e.span.clone(),
            };
            eval_args.push((self.check_arg(a)?, a_span));
        }

        let mut borrow_checks: Vec<(bool, AccessPath, Span)> = Vec::new();

        for (idx, (aexpr, aspan)) in eval_args.iter().enumerate() {
            let Some(psig) = fsig.params.get(idx) else {
                self.consume_linear_expr(aexpr, aspan)?;
                continue;
            };

            // Enforce mutability & second-class borrow discipline for `mut` parameters.
            if psig.ty.is_mut_borrow {
                let Some(apath) = &aexpr.path else {
                    return Err(SemaError::new(
                        DiagCode::ImmutMutation,
                        aspan.clone(),
                        format!(
                            "parameter '{}' of '{}' requires a mutable variable/place ('{}'), got temporary value",
                            psig.name,
                            fsig.name,
                            psig.ty.display_canonical()
                        ),
                        "bind value to a 'mut' local variable before passing as 'mut'",
                    ));
                };
                if let Some(lv) = self.locals.get(&apath.root) {
                    if !(lv.mutable || lv.ty.is_mut_borrow) {
                        return Err(SemaError::new(
                            DiagCode::ImmutMutation,
                            aspan.clone(),
                            format!(
                                "cannot pass immutable binding '{}' to 'mut' parameter '{}' of '{}'",
                                apath.root, psig.name, fsig.name
                            ),
                            format!("declare '{}' with 'mut'", apath.root),
                        ));
                    }
                    // Propagate callee's declared table Read/Write footprints to caller's parameter table.
                    if let Some(caller_tbl) = &lv.param_table {
                        if let TypeKind::Table {
                            name: callee_tbl, ..
                        } = &psig.ty.kind
                        {
                            if let Some(wcols) = fsig.declared_writes.get(callee_tbl) {
                                match wcols {
                                    None => {
                                        self.table_writes.insert((caller_tbl.clone(), None));
                                    }
                                    Some(cols) => {
                                        for c in cols {
                                            self.table_writes
                                                .insert((caller_tbl.clone(), Some(c.clone())));
                                        }
                                    }
                                }
                            }
                            if let Some(rcols) = fsig.declared_reads.get(callee_tbl) {
                                match rcols {
                                    None => {
                                        self.table_reads.insert((caller_tbl.clone(), None));
                                    }
                                    Some(cols) => {
                                        for c in cols {
                                            self.table_reads
                                                .insert((caller_tbl.clone(), Some(c.clone())));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            self.verify_assignable(
                &psig.ty,
                aexpr,
                aspan,
                &format!("argument '{}' of '{}'", psig.name, fsig.name),
            )?;

            if let Some(apath) = &aexpr.path {
                let is_excl = psig.ty.is_mut_borrow || psig.ty.is_linear || aexpr.ty.is_linear;
                borrow_checks.push((is_excl, apath.clone(), aspan.clone()));
            }
        }

        // Second-Class Disjoint Syntactic Access-Path Borrow Check (`E_ALIAS_OVERLAP`).
        Self::verify_pairwise_disjoint(&borrow_checks, &format!("call to '{}'", fsig.name))?;

        // Consume linear arguments after disjointness check.
        for (idx, (aexpr, aspan)) in eval_args.iter().enumerate() {
            let param_linear = fsig.params.get(idx).is_some_and(|p| p.ty.is_linear);
            if param_linear || aexpr.ty.is_linear {
                if let Some(p) = &aexpr.path {
                    if p.steps.is_empty() {
                        self.consume_linear_var(&p.root, aspan)?;
                    }
                }
            }
        }

        Ok(CheckedExpr::rvalue(fsig.ret.clone()))
    }

    fn verify_pairwise_disjoint(
        borrows: &[(bool, AccessPath, Span)],
        call_desc: &str,
    ) -> Result<(), SemaError> {
        for i in 0..borrows.len() {
            let (excl1, p1, sp1) = &borrows[i];
            for (excl2, p2, _) in borrows.iter().skip(i + 1) {
                if (*excl1 || *excl2) && p1.overlaps(p2) {
                    return Err(SemaError::new(
                        DiagCode::AliasOverlap,
                        sp1.clone(),
                        format!(
                            "overlapping access paths '{}' and '{}' in {call_desc}",
                            p1.display(),
                            p2.display()
                        ),
                        "pass disjoint columns/variables (or use '.split_spsc()') so mutable/linear borrows never alias",
                    ));
                }
            }
        }
        Ok(())
    }
}

fn parse_i64_clean(lexeme: &str) -> i64 {
    let clean: String = lexeme.chars().filter(|&c| c != '_').collect();
    if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).unwrap_or(0)
    } else {
        clean.parse::<i64>().unwrap_or(0)
    }
}
