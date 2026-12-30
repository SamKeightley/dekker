#![forbid(unsafe_code)]

//! Compact deterministic binary `.dmeta` interface & proof-chain artifact (`P3.6` — `C6`, `R045`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write};

use dekker_front::ast::{
    format_expr_canonical, AstArena, Attr, AttrArg, ColumnDecl, ConstDecl, ContractClause,
    ContractKind, EffectClause, EffectKind, EnumDecl, EnumVariant, ExecProfile, Expr, ExprId,
    FieldDecl, FnBody, FnDecl, InterfaceDecl, InterfaceMethodSig, InterpPart, LambdaBody,
    LambdaParam, Module, ParamDecl, ParamMode, QueryStage, ReduceClause, RegionDecl, RegionMember,
    Stmt, StmtId, StructDecl, SwitchArm, SwitchExprArm, SwitchPattern, SyntaxStyle, TypeAliasDecl,
    TypeRef, UnaryOp, UnitDecl,
};
use dekker_front::diag::{json_escape, DiagnosticBag, Span};
use dekker_front::parser::parse_standalone_expr;

use crate::comptime::ConstValue;
use crate::sha256::{hex_to_sha256, sha256, sha256_to_hex};
use crate::wire::WireEndian;
use crate::{ColumnAccess, ColumnEffect, DirModule};

/// 8-byte file magic + format version (`DKMETA01`).
pub const DMETA_MAGIC: &[u8; 8] = b"DKMETA01";
/// Internal marker attribute attached to stub functions decoded from a proof-verified `.dmeta`.
pub const DMETA_VERIFIED_EXTERN_ATTR: &str = "__dmeta_verified_extern";

/// Returns `true` iff `func` is a compiler-synthesized proof-verified `.dmeta` extern stub.
///
/// Parsed source functions and attributes always carry 1-indexed non-zero spans, so
/// requiring `Span::default()` prevents source code from spoofing `[__dmeta_verified_extern]`
/// to bypass fail-closed `todo;` checks.
pub fn is_dmeta_verified_extern(func: &FnDecl) -> bool {
    matches!(func.body, FnBody::Todo)
        && func.span == Span::default()
        && func.attrs.iter().any(|a| {
            a.name == DMETA_VERIFIED_EXTERN_ATTR && a.args.is_empty() && a.span == Span::default()
        })
}

/// Fixed binary header size in bytes (`8 + 4 + 32 + 32 + 32`).
pub const DMETA_HEADER_BYTES: usize = 108;

/// Header flag bits (`flags: u32` little-endian at offset `8..12`).
pub const DMETA_FLAG_DETERMINISTIC: u32 = 1 << 0;
pub const DMETA_FLAG_CONSTANT_TIME: u32 = 1 << 1;
pub const DMETA_FLAG_NO_DYNAMIC_GROWTH: u32 = 1 << 2;
pub const DMETA_FLAG_SYNTAX_CLEAN: u32 = 1 << 3;
pub const DMETA_FLAG_PROFILE_SHIFT: u32 = 4;
pub const DMETA_FLAG_PROFILE_MASK: u32 = 0x7 << 4;
pub const DMETA_FLAG_PROOF_VERIFIED: u32 = 1 << 7;
const DMETA_FLAG_KNOWN_MASK: u32 = 0xFF;

/// Tagged section identifiers.
pub const SEC_PACKAGE_POLICY: u8 = 0x01;
pub const SEC_TYPES_LAYOUTS: u8 = 0x02;
pub const SEC_REGIONS: u8 = 0x03;
pub const SEC_FUNCTIONS: u8 = 0x04;
pub const SEC_PROOF_CHAIN: u8 = 0x05;
pub const SEC_TRAILER_SHA256: u8 = 0xFF;

const MAX_TYPE_NESTING_DEPTH: usize = 32;
const MAX_PREALLOC_ELEMS: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmetaDepLink {
    pub package: String,
    pub version: String,
    pub dmeta_sha256: String,
    pub proof_merkle_root: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DmetaError {
    BadMagic,
    Truncated,
    ChecksumMismatch,
    UnknownSection(u8),
    InvalidUtf8,
    Malformed(&'static str),
}

impl fmt::Display for DmetaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => write!(f, "invalid `.dmeta` magic header (expected `DKMETA01`)"),
            Self::Truncated => write!(f, "truncated `.dmeta` binary artifact"),
            Self::ChecksumMismatch => write!(f, "`.dmeta` trailing SHA-256 checksum mismatch"),
            Self::UnknownSection(tag) => write!(f, "unknown `.dmeta` section tag 0x{tag:02x}"),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 payload in `.dmeta` artifact"),
            Self::Malformed(msg) => write!(f, "malformed `.dmeta` artifact: {msg}"),
        }
    }
}

impl std::error::Error for DmetaError {}

#[derive(Debug, Clone)]
pub struct DmetaArtifact {
    pub package_name: String,
    pub version: String,
    pub namespace: String,
    pub flags: u32,
    pub ast_sha256: [u8; 32],
    pub interface_sha256: [u8; 32],
    pub own_obligations_merkle_root: [u8; 32],
    pub proof_merkle_root: [u8; 32],
    pub obligation_count: u32,
    pub capabilities_used: Vec<String>,
    pub dep_links: Vec<DmetaDepLink>,
    pub stub_module: Module,
}

// ============================================================================
// Export & Transitive Capability Helpers
// ============================================================================

struct ExportFilter {
    explicit_exports: BTreeSet<String>,
    has_explicit_export_clause: bool,
    has_any_pub_decl: bool,
}

impl ExportFilter {
    fn new(module: &Module) -> Self {
        let explicit_exports: BTreeSet<String> =
            module.exports.iter().map(|(n, _)| n.clone()).collect();
        let has_explicit_export_clause = !explicit_exports.is_empty()
            || (module.syntax_style == SyntaxStyle::Clean && module.namespace_span.is_some());
        let has_any_pub_decl = module.units.iter().any(|d| d.is_pub)
            || module.type_aliases.iter().any(|d| d.is_pub)
            || module.consts.iter().any(|d| d.is_pub)
            || module.enums.iter().any(|d| d.is_pub)
            || module.structs.iter().any(|d| d.is_pub)
            || module.interfaces.iter().any(|d| d.is_pub)
            || module.regions.iter().any(|d| d.is_pub)
            || module.functions.iter().any(|d| d.is_pub);
        Self {
            explicit_exports,
            has_explicit_export_clause,
            has_any_pub_decl,
        }
    }

    fn include(&self, name: &str, is_pub: bool) -> bool {
        if !self.explicit_exports.is_empty() {
            return self.explicit_exports.contains(name) || is_pub;
        }
        if self.has_explicit_export_clause || self.has_any_pub_decl {
            return is_pub;
        }
        true
    }

    fn effective_pub(&self, name: &str, is_pub: bool) -> bool {
        is_pub || self.explicit_exports.contains(name)
    }
}

fn strip_cap_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed.strip_prefix("Capability.").unwrap_or(trimmed)
}

fn collect_attr_caps(attrs: &[Attr], out: &mut BTreeSet<String>) {
    for a in attrs {
        if a.name == "Capability" {
            for arg in &a.args {
                let cap = strip_cap_prefix(&arg.value);
                if !cap.is_empty() {
                    out.insert(cap.to_string());
                }
            }
        }
    }
}

fn collect_stmts_callees(
    arena: &AstArena,
    stmts: &[StmtId],
    fn_names: &BTreeSet<String>,
    callees: &mut BTreeSet<String>,
) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => collect_expr_callees(arena, *init, fn_names, callees),
            Stmt::Assign { target, value, .. } => {
                collect_expr_callees(arena, *target, fn_names, callees);
                collect_expr_callees(arena, *value, fn_names, callees);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                collect_expr_callees(arena, *e, fn_names, callees);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                collect_expr_callees(arena, *cond, fn_names, callees);
                collect_stmts_callees(arena, then_body, fn_names, callees);
                collect_stmts_callees(arena, else_body, fn_names, callees);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                collect_expr_callees(arena, *init, fn_names, callees);
                collect_stmts_callees(arena, body, fn_names, callees);
                collect_stmts_callees(arena, else_body, fn_names, callees);
            }
            Stmt::Switch { scrutinee, arms } => {
                collect_expr_callees(arena, *scrutinee, fn_names, callees);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        collect_expr_callees(arena, pe, fn_names, callees);
                    }
                    collect_stmts_callees(arena, &arm.body, fn_names, callees);
                }
            }
            Stmt::While { cond, body } => {
                collect_expr_callees(arena, *cond, fn_names, callees);
                collect_stmts_callees(arena, body, fn_names, callees);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    collect_stmts_callees(arena, &[*i], fn_names, callees);
                }
                if let Some(c) = cond {
                    collect_expr_callees(arena, *c, fn_names, callees);
                }
                if let Some(s) = step {
                    collect_stmts_callees(arena, &[*s], fn_names, callees);
                }
                collect_stmts_callees(arena, body, fn_names, callees);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                collect_expr_callees(arena, *start, fn_names, callees);
                collect_expr_callees(arena, *end, fn_names, callees);
                collect_stmts_callees(arena, body, fn_names, callees);
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                collect_stmts_callees(arena, body, fn_names, callees);
            }
            Stmt::Foreach {
                region_expr, body, ..
            }
            | Stmt::Snapshot { region_expr, body } => {
                collect_expr_callees(arena, *region_expr, fn_names, callees);
                collect_stmts_callees(arena, body, fn_names, callees);
            }
            Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
        }
    }
}

fn collect_expr_callees(
    arena: &AstArena,
    eid: ExprId,
    fn_names: &BTreeSet<String>,
    callees: &mut BTreeSet<String>,
) {
    match arena.expr(eid) {
        Expr::Call { callee, args } => {
            match arena.expr(*callee) {
                Expr::Ident(sym) => {
                    let name = arena.text.resolve(*sym);
                    if fn_names.contains(name) {
                        callees.insert(name.to_string());
                    }
                }
                Expr::GenericInst { name, .. } => {
                    let s = arena.text.resolve(*name);
                    if fn_names.contains(s) {
                        callees.insert(s.to_string());
                    }
                }
                _ => collect_expr_callees(arena, *callee, fn_names, callees),
            }
            for &a in args {
                collect_expr_callees(arena, a, fn_names, callees);
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    collect_expr_callees(arena, *e, fn_names, callees);
                }
            }
        }
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::NumericConversion { receiver: base, .. }
        | Expr::Grouped(base)
        | Expr::Unary { rhs: base, .. }
        | Expr::Try(base)
        | Expr::Ref(base)
        | Expr::Move(base)
        | Expr::OkVal(Some(base))
        | Expr::ErrVal(base)
        | Expr::IsPattern {
            scrutinee: base, ..
        } => collect_expr_callees(arena, *base, fn_names, callees),
        Expr::BitIndex { base, bit } => {
            collect_expr_callees(arena, *base, fn_names, callees);
            collect_expr_callees(arena, *bit, fn_names, callees);
        }
        Expr::BitSlice { base, hi, lo } => {
            collect_expr_callees(arena, *base, fn_names, callees);
            collect_expr_callees(arena, *hi, fn_names, callees);
            collect_expr_callees(arena, *lo, fn_names, callees);
        }
        Expr::Binary { lhs, rhs, .. } => {
            collect_expr_callees(arena, *lhs, fn_names, callees);
            collect_expr_callees(arena, *rhs, fn_names, callees);
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                collect_expr_callees(arena, v, fn_names, callees);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            collect_expr_callees(arena, *scrutinee, fn_names, callees);
            for arm in arms {
                if let SwitchPattern::Expr(pe) = arm.pattern {
                    collect_expr_callees(arena, pe, fn_names, callees);
                }
                collect_expr_callees(arena, arm.value, fn_names, callees);
            }
        }
        Expr::Query { source, stages } => {
            collect_expr_callees(arena, *source, fn_names, callees);
            for st in stages {
                if let Some(r) = st.rhs_region {
                    collect_expr_callees(arena, r, fn_names, callees);
                }
                collect_expr_callees(arena, st.lambda_body, fn_names, callees);
            }
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => collect_expr_callees(arena, *e, fn_names, callees),
            LambdaBody::Block(stmts) => collect_stmts_callees(arena, stmts, fn_names, callees),
        },
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::StrLit(_)
        | Expr::CharLit(_, _)
        | Expr::BoolLit(_)
        | Expr::NoneLit
        | Expr::Ident(_)
        | Expr::GenericInst { .. }
        | Expr::OutVar(_)
        | Expr::OkVal(None) => {}
    }
}

fn compute_transitive_caps(
    module: &Module,
    dir: &DirModule,
) -> (BTreeMap<String, BTreeSet<String>>, BTreeSet<String>) {
    let fn_names: BTreeSet<String> = module.functions.iter().map(|f| f.name.clone()).collect();
    let mut fn_caps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut call_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for f in &module.functions {
        let mut caps = BTreeSet::new();
        collect_attr_caps(&f.attrs, &mut caps);
        if let Some(&idx) = dir.fn_index.get(&f.name) {
            for c in &dir.functions[idx].capabilities {
                let clean = strip_cap_prefix(c);
                if !clean.is_empty() {
                    caps.insert(clean.to_string());
                }
            }
        }
        if let Some(fmeta) = module.arena.bck_fn_meta.get(&f.name) {
            for c in &fmeta.using_caps {
                let clean = strip_cap_prefix(c);
                if !clean.is_empty() {
                    caps.insert(clean.to_string());
                }
            }
        }
        let mut callees = BTreeSet::new();
        if let FnBody::Block(stmts) = &f.body {
            crate::collect_stmt_builtin_capabilities(stmts, &module.arena, &mut caps);
            collect_stmts_callees(&module.arena, stmts, &fn_names, &mut callees);
        }
        fn_caps.insert(f.name.clone(), caps);
        call_edges.insert(f.name.clone(), callees);
    }

    loop {
        let mut changed = false;
        let snapshot = fn_caps.clone();
        for (fname, callees) in &call_edges {
            let entry = fn_caps.entry(fname.clone()).or_default();
            for callee in callees {
                if let Some(callee_caps) = snapshot.get(callee) {
                    for c in callee_caps {
                        if entry.insert(c.clone()) {
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    let mut module_caps = BTreeSet::new();
    for caps in fn_caps.values() {
        module_caps.extend(caps.iter().cloned());
    }
    for lat in &module.lattices {
        collect_attr_caps(&lat.attrs, &mut module_caps);
        if let FnBody::Block(stmts) = &lat.body {
            crate::collect_stmt_builtin_capabilities(stmts, &module.arena, &mut module_caps);
        }
    }
    for imp in &module.implements {
        collect_attr_caps(&imp.attrs, &mut module_caps);
        for m in &imp.methods {
            collect_attr_caps(&m.attrs, &mut module_caps);
            if let FnBody::Block(stmts) = &m.body {
                crate::collect_stmt_builtin_capabilities(stmts, &module.arena, &mut module_caps);
            }
        }
    }
    for pipe in &module.pipelines {
        collect_attr_caps(&pipe.attrs, &mut module_caps);
        crate::collect_stmt_builtin_capabilities(&pipe.steps, &module.arena, &mut module_caps);
    }

    (fn_caps, module_caps)
}

fn collect_fn_effects(f: &FnDecl, dir: &DirModule) -> BTreeSet<ColumnEffect> {
    if let Some(&idx) = dir.fn_index.get(&f.name) {
        let effs = &dir.functions[idx].inferred_effects;
        if !effs.is_empty() {
            return effs.clone();
        }
    }
    let mut fallback = BTreeSet::new();
    for clause in &f.effects {
        for raw_target in &clause.targets {
            let target = raw_target.trim();
            if target.is_empty() {
                continue;
            }
            let (region, column) = match target.split_once('.') {
                Some((r, c)) => (r.trim().to_string(), c.trim().to_string()),
                None => (target.to_string(), "*".to_string()),
            };
            match clause.kind {
                EffectKind::Reads => {
                    fallback.insert(ColumnEffect {
                        region,
                        column,
                        access: ColumnAccess::Read,
                    });
                }
                EffectKind::Writes => {
                    fallback.insert(ColumnEffect {
                        region,
                        column,
                        access: ColumnAccess::Write,
                    });
                }
                EffectKind::MutatesLayout => {
                    fallback.insert(ColumnEffect {
                        region: region.clone(),
                        column: "*".to_string(),
                        access: ColumnAccess::Spawn,
                    });
                    fallback.insert(ColumnEffect {
                        region,
                        column: "*".to_string(),
                        access: ColumnAccess::Destroy,
                    });
                }
            }
        }
    }
    fallback
}

fn effects_to_clauses(effects: &[ColumnEffect]) -> Vec<EffectClause> {
    let mut reads = BTreeSet::new();
    let mut writes = BTreeSet::new();
    let mut layout = BTreeSet::new();
    for eff in effects {
        match eff.access {
            ColumnAccess::Read => {
                if eff.column == "*" {
                    reads.insert(eff.region.clone());
                } else {
                    reads.insert(format!("{}.{}", eff.region, eff.column));
                }
            }
            ColumnAccess::Write => {
                if eff.column == "*" {
                    writes.insert(eff.region.clone());
                } else {
                    writes.insert(format!("{}.{}", eff.region, eff.column));
                }
            }
            ColumnAccess::Spawn | ColumnAccess::Destroy => {
                layout.insert(eff.region.clone());
            }
        }
    }
    let mut clauses = Vec::new();
    if !reads.is_empty() {
        clauses.push(EffectClause {
            kind: EffectKind::Reads,
            targets: reads.into_iter().collect(),
            span: Span::default(),
        });
    }
    if !writes.is_empty() {
        clauses.push(EffectClause {
            kind: EffectKind::Writes,
            targets: writes.into_iter().collect(),
            span: Span::default(),
        });
    }
    if !layout.is_empty() {
        clauses.push(EffectClause {
            kind: EffectKind::MutatesLayout,
            targets: layout.into_iter().collect(),
            span: Span::default(),
        });
    }
    clauses
}

// ============================================================================
// Binary Serialization Helpers (Little-Endian, Deterministic)
// ============================================================================

fn write_u8(buf: &mut Vec<u8>, v: u8) {
    buf.push(v);
}

fn write_bool(buf: &mut Vec<u8>, v: bool) {
    buf.push(u8::from(v));
}

fn write_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_i64(buf: &mut Vec<u8>, v: i64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_i128(buf: &mut Vec<u8>, v: i128) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn write_str(buf: &mut Vec<u8>, s: &str) {
    write_u32(buf, s.len() as u32);
    buf.extend_from_slice(s.as_bytes());
}

fn write_opt_str(buf: &mut Vec<u8>, s: Option<&str>) {
    match s {
        Some(v) => {
            write_u8(buf, 1);
            write_str(buf, v);
        }
        None => write_u8(buf, 0),
    }
}

fn write_opt_u32(buf: &mut Vec<u8>, v: Option<u32>) {
    match v {
        Some(n) => {
            write_u8(buf, 1);
            write_u32(buf, n);
        }
        None => write_u8(buf, 0),
    }
}

fn write_opt_u64(buf: &mut Vec<u8>, v: Option<u64>) {
    match v {
        Some(n) => {
            write_u8(buf, 1);
            write_u64(buf, n);
        }
        None => write_u8(buf, 0),
    }
}

fn write_opt_i64(buf: &mut Vec<u8>, v: Option<i64>) {
    match v {
        Some(n) => {
            write_u8(buf, 1);
            write_i64(buf, n);
        }
        None => write_u8(buf, 0),
    }
}

fn write_str_list(buf: &mut Vec<u8>, items: &[String]) {
    write_u32(buf, items.len() as u32);
    for s in items {
        write_str(buf, s);
    }
}

fn write_type_ref(buf: &mut Vec<u8>, ty: &TypeRef) {
    write_str(buf, &ty.name);
    write_opt_str(buf, ty.unit.as_deref());
    write_bool(buf, ty.optional);
    write_opt_str(buf, ty.refinement.as_deref());
    match &ty.error_ty {
        Some(err) => {
            write_u8(buf, 1);
            write_type_ref(buf, err);
        }
        None => write_u8(buf, 0),
    }
}

fn write_param_mode(buf: &mut Vec<u8>, mode: ParamMode) {
    let code = match mode {
        ParamMode::Default => 0,
        ParamMode::In => 1,
        ParamMode::Ref => 2,
        ParamMode::Out => 3,
        ParamMode::Move => 4,
    };
    write_u8(buf, code);
}

fn write_contract_kind(buf: &mut Vec<u8>, kind: ContractKind) {
    let code = match kind {
        ContractKind::Requires => 0,
        ContractKind::Ensures => 1,
        ContractKind::Invariant => 2,
        ContractKind::Decreases => 3,
    };
    write_u8(buf, code);
}

fn write_effect_kind(buf: &mut Vec<u8>, kind: EffectKind) {
    let code = match kind {
        EffectKind::Reads => 0,
        EffectKind::Writes => 1,
        EffectKind::MutatesLayout => 2,
    };
    write_u8(buf, code);
}

fn write_column_access(buf: &mut Vec<u8>, access: ColumnAccess) {
    let code = match access {
        ColumnAccess::Read => 0,
        ColumnAccess::Write => 1,
        ColumnAccess::Spawn => 2,
        ColumnAccess::Destroy => 3,
    };
    write_u8(buf, code);
}

fn push_section(out: &mut Vec<u8>, tag: u8, payload: &[u8]) {
    out.push(tag);
    write_u32(out, payload.len() as u32);
    out.extend_from_slice(payload);
}

// ============================================================================
// Binary Deserialization Helpers (Fail-Closed)
// ============================================================================

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_exact(&mut self, len: usize) -> Result<&'a [u8], DmetaError> {
        let end = self.pos.checked_add(len).ok_or(DmetaError::Truncated)?;
        if end > self.bytes.len() {
            return Err(DmetaError::Truncated);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, DmetaError> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, DmetaError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DmetaError::Malformed("invalid boolean byte")),
        }
    }

    fn read_u32(&mut self) -> Result<u32, DmetaError> {
        let s = self.read_exact(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, DmetaError> {
        let s = self.read_exact(8)?;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_i64(&mut self) -> Result<i64, DmetaError> {
        let s = self.read_exact(8)?;
        Ok(i64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    fn read_i128(&mut self) -> Result<i128, DmetaError> {
        let s = self.read_exact(16)?;
        let mut arr = [0u8; 16];
        arr.copy_from_slice(s);
        Ok(i128::from_le_bytes(arr))
    }

    fn read_bytes32(&mut self) -> Result<[u8; 32], DmetaError> {
        let s = self.read_exact(32)?;
        let mut arr = [0u8; 32];
        arr.copy_from_slice(s);
        Ok(arr)
    }

    fn read_str(&mut self) -> Result<String, DmetaError> {
        let len = self.read_u32()? as usize;
        let raw = self.read_exact(len)?;
        let s = std::str::from_utf8(raw).map_err(|_| DmetaError::InvalidUtf8)?;
        Ok(s.to_string())
    }

    fn read_opt_str(&mut self) -> Result<Option<String>, DmetaError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_str()?)),
            _ => Err(DmetaError::Malformed("invalid optional string tag")),
        }
    }

    fn read_opt_u32(&mut self) -> Result<Option<u32>, DmetaError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_u32()?)),
            _ => Err(DmetaError::Malformed("invalid optional u32 tag")),
        }
    }

    fn read_opt_u64(&mut self) -> Result<Option<u64>, DmetaError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_u64()?)),
            _ => Err(DmetaError::Malformed("invalid optional u64 tag")),
        }
    }

    fn read_opt_i64(&mut self) -> Result<Option<i64>, DmetaError> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_i64()?)),
            _ => Err(DmetaError::Malformed("invalid optional i64 tag")),
        }
    }

    fn read_str_list(&mut self) -> Result<Vec<String>, DmetaError> {
        let count = self.read_u32()? as usize;
        let mut out = Vec::with_capacity(count.min(self.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..count {
            out.push(self.read_str()?);
        }
        Ok(out)
    }

    fn read_type_ref(&mut self, depth: usize) -> Result<TypeRef, DmetaError> {
        if depth > MAX_TYPE_NESTING_DEPTH {
            return Err(DmetaError::Malformed("type nesting depth exceeded"));
        }
        let name = self.read_str()?;
        let unit = self.read_opt_str()?;
        let optional = self.read_bool()?;
        let refinement = self.read_opt_str()?;
        let error_ty = match self.read_u8()? {
            0 => None,
            1 => Some(Box::new(self.read_type_ref(depth + 1)?)),
            _ => return Err(DmetaError::Malformed("invalid error_ty tag")),
        };
        Ok(TypeRef {
            name,
            unit,
            optional,
            refinement,
            error_ty,
            span: Span::default(),
        })
    }

    fn read_param_mode(&mut self) -> Result<ParamMode, DmetaError> {
        match self.read_u8()? {
            0 => Ok(ParamMode::Default),
            1 => Ok(ParamMode::In),
            2 => Ok(ParamMode::Ref),
            3 => Ok(ParamMode::Out),
            4 => Ok(ParamMode::Move),
            _ => Err(DmetaError::Malformed("invalid ParamMode tag")),
        }
    }

    fn read_contract_kind(&mut self) -> Result<ContractKind, DmetaError> {
        match self.read_u8()? {
            0 => Ok(ContractKind::Requires),
            1 => Ok(ContractKind::Ensures),
            2 => Ok(ContractKind::Invariant),
            3 => Ok(ContractKind::Decreases),
            _ => Err(DmetaError::Malformed("invalid ContractKind tag")),
        }
    }

    fn read_effect_kind(&mut self) -> Result<EffectKind, DmetaError> {
        match self.read_u8()? {
            0 => Ok(EffectKind::Reads),
            1 => Ok(EffectKind::Writes),
            2 => Ok(EffectKind::MutatesLayout),
            _ => Err(DmetaError::Malformed("invalid EffectKind tag")),
        }
    }

    fn read_column_access(&mut self) -> Result<ColumnAccess, DmetaError> {
        match self.read_u8()? {
            0 => Ok(ColumnAccess::Read),
            1 => Ok(ColumnAccess::Write),
            2 => Ok(ColumnAccess::Spawn),
            3 => Ok(ColumnAccess::Destroy),
            _ => Err(DmetaError::Malformed("invalid ColumnAccess tag")),
        }
    }

    fn expect_eof(&self) -> Result<(), DmetaError> {
        if self.pos != self.bytes.len() {
            return Err(DmetaError::Malformed("trailing bytes inside section"));
        }
        Ok(())
    }
}

// ============================================================================
// AST Arena Copy Helper (for reconstructed contract/const/derived expressions)
// ============================================================================

fn copy_pattern(src: &AstArena, pat: &SwitchPattern, dst: &mut AstArena) -> SwitchPattern {
    match pat {
        SwitchPattern::Expr(e) => SwitchPattern::Expr(copy_expr_to_arena(src, *e, dst)),
        SwitchPattern::Ok(b) => SwitchPattern::Ok(b.map(|s| dst.text.intern(src.text.resolve(s)))),
        SwitchPattern::Err(b) => {
            SwitchPattern::Err(b.map(|s| dst.text.intern(src.text.resolve(s))))
        }
        SwitchPattern::Some(b) => {
            SwitchPattern::Some(b.map(|s| dst.text.intern(src.text.resolve(s))))
        }
        SwitchPattern::None => SwitchPattern::None,
        SwitchPattern::Default => SwitchPattern::Default,
    }
}

fn copy_stmt_to_arena(src: &AstArena, id: StmtId, dst: &mut AstArena) -> StmtId {
    let span = src.stmt_span(id);
    let copied = match src.stmt(id) {
        Stmt::VarDecl {
            is_using,
            ty,
            name,
            init,
        } => Stmt::VarDecl {
            is_using: *is_using,
            ty: ty.clone(),
            name: dst.text.intern(src.text.resolve(*name)),
            init: copy_expr_to_arena(src, *init, dst),
        },
        Stmt::Assign { target, op, value } => Stmt::Assign {
            target: copy_expr_to_arena(src, *target, dst),
            op: *op,
            value: copy_expr_to_arena(src, *value, dst),
        },
        Stmt::ExprStmt(e) => Stmt::ExprStmt(copy_expr_to_arena(src, *e, dst)),
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => Stmt::If {
            cond: copy_expr_to_arena(src, *cond, dst),
            then_body: then_body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
            else_body: else_body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => Stmt::With {
            var: dst.text.intern(src.text.resolve(*var)),
            init: copy_expr_to_arena(src, *init, dst),
            body: body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
            else_body: else_body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::Switch { scrutinee, arms } => Stmt::Switch {
            scrutinee: copy_expr_to_arena(src, *scrutinee, dst),
            arms: arms
                .iter()
                .map(|a| SwitchArm {
                    pattern: copy_pattern(src, &a.pattern, dst),
                    body: a
                        .body
                        .iter()
                        .map(|&s| copy_stmt_to_arena(src, s, dst))
                        .collect(),
                    span: a.span,
                })
                .collect(),
        },
        Stmt::While { cond, body } => Stmt::While {
            cond: copy_expr_to_arena(src, *cond, dst),
            body: body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => Stmt::For {
            init: init.map(|s| copy_stmt_to_arena(src, s, dst)),
            cond: cond.map(|e| copy_expr_to_arena(src, e, dst)),
            step: step.map(|s| copy_stmt_to_arena(src, s, dst)),
            body: body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => Stmt::ForRange {
            var: dst.text.intern(src.text.resolve(*var)),
            start: copy_expr_to_arena(src, *start, dst),
            end: copy_expr_to_arena(src, *end, dst),
            body: body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::Defer { body } => Stmt::Defer {
            body: body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::Break => Stmt::Break,
        Stmt::Continue => Stmt::Continue,
        Stmt::Parallel(body) => Stmt::Parallel(
            body.iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        ),
        Stmt::Foreach {
            parallel,
            var,
            region_expr,
            reductions,
            body,
        } => Stmt::Foreach {
            parallel: *parallel,
            var: dst.text.intern(src.text.resolve(*var)),
            region_expr: copy_expr_to_arena(src, *region_expr, dst),
            reductions: reductions
                .iter()
                .map(|r| ReduceClause {
                    acc: dst.text.intern(src.text.resolve(r.acc)),
                    op: r.op,
                    span: r.span,
                })
                .collect(),
            body: body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::Snapshot { region_expr, body } => Stmt::Snapshot {
            region_expr: copy_expr_to_arena(src, *region_expr, dst),
            body: body
                .iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        },
        Stmt::GhostBlock(body) => Stmt::GhostBlock(
            body.iter()
                .map(|&s| copy_stmt_to_arena(src, s, dst))
                .collect(),
        ),
        Stmt::Return(e) => Stmt::Return(e.map(|eid| copy_expr_to_arena(src, eid, dst))),
    };
    dst.alloc_stmt(copied, span)
}

fn copy_expr_to_arena(src: &AstArena, id: ExprId, dst: &mut AstArena) -> ExprId {
    let span = src.expr_span(id);
    let copied = match src.expr(id) {
        Expr::IntLit(s) => Expr::IntLit(s.clone()),
        Expr::FloatLit(s) => Expr::FloatLit(s.clone()),
        Expr::StrLit(s) => Expr::StrLit(s.clone()),
        Expr::InterpStr(parts) => Expr::InterpStr(
            parts
                .iter()
                .map(|p| match p {
                    InterpPart::Literal(s) => InterpPart::Literal(s.clone()),
                    InterpPart::Expr(e) => InterpPart::Expr(copy_expr_to_arena(src, *e, dst)),
                })
                .collect(),
        ),
        Expr::CharLit(b, raw) => Expr::CharLit(*b, raw.clone()),
        Expr::BoolLit(b) => Expr::BoolLit(*b),
        Expr::NoneLit => Expr::NoneLit,
        Expr::Ident(sym) => Expr::Ident(dst.text.intern(src.text.resolve(*sym))),
        Expr::GenericInst { name, type_args } => Expr::GenericInst {
            name: dst.text.intern(src.text.resolve(*name)),
            type_args: type_args.clone(),
        },
        Expr::Field { base, field } => Expr::Field {
            base: copy_expr_to_arena(src, *base, dst),
            field: dst.text.intern(src.text.resolve(*field)),
        },
        Expr::OptionalField { base, field } => Expr::OptionalField {
            base: copy_expr_to_arena(src, *base, dst),
            field: dst.text.intern(src.text.resolve(*field)),
        },
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => Expr::NumericConversion {
            receiver: copy_expr_to_arena(src, *receiver, dst),
            method: dst.text.intern(src.text.resolve(*method)),
            target: dst.text.intern(src.text.resolve(*target)),
        },
        Expr::BitIndex { base, bit } => Expr::BitIndex {
            base: copy_expr_to_arena(src, *base, dst),
            bit: copy_expr_to_arena(src, *bit, dst),
        },
        Expr::BitSlice { base, hi, lo } => Expr::BitSlice {
            base: copy_expr_to_arena(src, *base, dst),
            hi: copy_expr_to_arena(src, *hi, dst),
            lo: copy_expr_to_arena(src, *lo, dst),
        },
        Expr::Grouped(inner) => Expr::Grouped(copy_expr_to_arena(src, *inner, dst)),
        Expr::Unary { op, rhs } => Expr::Unary {
            op: *op,
            rhs: copy_expr_to_arena(src, *rhs, dst),
        },
        Expr::Binary { op, lhs, rhs } => Expr::Binary {
            op: *op,
            lhs: copy_expr_to_arena(src, *lhs, dst),
            rhs: copy_expr_to_arena(src, *rhs, dst),
        },
        Expr::Call { callee, args } => Expr::Call {
            callee: copy_expr_to_arena(src, *callee, dst),
            args: args
                .iter()
                .map(|&a| copy_expr_to_arena(src, a, dst))
                .collect(),
        },
        Expr::StructLit {
            ty_name,
            type_args,
            fields,
            has_default_rest,
        } => Expr::StructLit {
            ty_name: ty_name.map(|s| dst.text.intern(src.text.resolve(s))),
            type_args: type_args.clone(),
            fields: fields
                .iter()
                .map(|&(k, v)| {
                    (
                        dst.text.intern(src.text.resolve(k)),
                        copy_expr_to_arena(src, v, dst),
                    )
                })
                .collect(),
            has_default_rest: *has_default_rest,
        },
        Expr::Switch { scrutinee, arms } => Expr::Switch {
            scrutinee: copy_expr_to_arena(src, *scrutinee, dst),
            arms: arms
                .iter()
                .map(|a| SwitchExprArm {
                    pattern: copy_pattern(src, &a.pattern, dst),
                    value: copy_expr_to_arena(src, a.value, dst),
                    span: a.span,
                })
                .collect(),
        },
        Expr::Try(e) => Expr::Try(copy_expr_to_arena(src, *e, dst)),
        Expr::OutVar(sym) => Expr::OutVar(dst.text.intern(src.text.resolve(*sym))),
        Expr::Ref(e) => Expr::Ref(copy_expr_to_arena(src, *e, dst)),
        Expr::Move(e) => Expr::Move(copy_expr_to_arena(src, *e, dst)),
        Expr::IsPattern {
            scrutinee,
            kind,
            binding,
        } => Expr::IsPattern {
            scrutinee: copy_expr_to_arena(src, *scrutinee, dst),
            kind: *kind,
            binding: binding.map(|s| dst.text.intern(src.text.resolve(s))),
        },
        Expr::Query { source, stages } => Expr::Query {
            source: copy_expr_to_arena(src, *source, dst),
            stages: stages
                .iter()
                .map(|st| QueryStage {
                    op: st.op.clone(),
                    rhs_region: st.rhs_region.map(|r| copy_expr_to_arena(src, r, dst)),
                    lambda_param: dst.text.intern(src.text.resolve(st.lambda_param)),
                    second_param: st
                        .second_param
                        .map(|p| dst.text.intern(src.text.resolve(p))),
                    lambda_body: copy_expr_to_arena(src, st.lambda_body, dst),
                    is_zero_arg: st.is_zero_arg,
                    span: st.span,
                })
                .collect(),
        },
        Expr::Lambda { params, body } => Expr::Lambda {
            params: params
                .iter()
                .map(|p| LambdaParam {
                    ty: p.ty.clone(),
                    name: dst.text.intern(src.text.resolve(p.name)),
                    span: p.span,
                })
                .collect(),
            body: match body {
                LambdaBody::Expr(e) => LambdaBody::Expr(copy_expr_to_arena(src, *e, dst)),
                LambdaBody::Block(stmts) => LambdaBody::Block(
                    stmts
                        .iter()
                        .map(|&s| copy_stmt_to_arena(src, s, dst))
                        .collect(),
                ),
            },
        },
        Expr::OkVal(e) => Expr::OkVal(e.map(|eid| copy_expr_to_arena(src, eid, dst))),
        Expr::ErrVal(e) => Expr::ErrVal(copy_expr_to_arena(src, *e, dst)),
    };
    dst.alloc_expr(copied, span)
}

fn parse_expr_into_arena(text: &str, arena: &mut AstArena) -> Option<ExprId> {
    let mut diags = DiagnosticBag::new();
    let (tmp_arena, root) = parse_standalone_expr(text, &mut diags)?;
    if diags.has_errors() {
        return None;
    }
    Some(copy_expr_to_arena(&tmp_arena, root, arena))
}

fn alloc_int_const_expr(value: i128, arena: &mut AstArena) -> ExprId {
    if value < 0 {
        let mag = arena.alloc_expr(
            Expr::IntLit(value.unsigned_abs().to_string()),
            Span::default(),
        );
        arena.alloc_expr(
            Expr::Unary {
                op: UnaryOp::Neg,
                rhs: mag,
            },
            Span::default(),
        )
    } else {
        arena.alloc_expr(Expr::IntLit(value.to_string()), Span::default())
    }
}

// ============================================================================
// Flag Encoding / Decoding
// ============================================================================

fn encode_flags(module: &Module, dir: &DirModule, proof_verified: bool) -> u32 {
    let mut flags = 0u32;
    if dir.policy.deterministic {
        flags |= DMETA_FLAG_DETERMINISTIC;
    }
    if dir.policy.constant_time {
        flags |= DMETA_FLAG_CONSTANT_TIME;
    }
    if dir.policy.no_dynamic_growth {
        flags |= DMETA_FLAG_NO_DYNAMIC_GROWTH;
    }
    if module.syntax_style == SyntaxStyle::Clean {
        flags |= DMETA_FLAG_SYNTAX_CLEAN;
    }
    let prof_bits: u32 = match module.profile {
        None => 0,
        Some(ExecProfile::Freestanding) => 1,
        Some(ExecProfile::Systems) => 2,
        Some(ExecProfile::App) => 3,
        Some(ExecProfile::Script) => 4,
    };
    flags |= (prof_bits & 0x7) << DMETA_FLAG_PROFILE_SHIFT;
    if proof_verified {
        flags |= DMETA_FLAG_PROOF_VERIFIED;
    }
    flags
}

fn decode_profile_from_flags(flags: u32) -> Result<Option<ExecProfile>, DmetaError> {
    match (flags & DMETA_FLAG_PROFILE_MASK) >> DMETA_FLAG_PROFILE_SHIFT {
        0 => Ok(None),
        1 => Ok(Some(ExecProfile::Freestanding)),
        2 => Ok(Some(ExecProfile::Systems)),
        3 => Ok(Some(ExecProfile::App)),
        4 => Ok(Some(ExecProfile::Script)),
        _ => Err(DmetaError::Malformed("invalid ExecProfile in header flags")),
    }
}

fn profile_name(prof: ExecProfile) -> &'static str {
    match prof {
        ExecProfile::Freestanding => "freestanding",
        ExecProfile::Systems => "systems",
        ExecProfile::App => "app",
        ExecProfile::Script => "script",
    }
}

// ============================================================================
// Public Encoder (`encode_dmeta`)
// ============================================================================

/// Encodes a deterministic `DKMETA01` binary `.dmeta` artifact.
