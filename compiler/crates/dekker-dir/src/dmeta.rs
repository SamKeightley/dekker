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
#[allow(clippy::too_many_arguments)]
pub fn encode_dmeta(
    module: &Module,
    dir: &DirModule,
    package_name: &str,
    version: &str,
    own_obligations_merkle_root: [u8; 32],
    proof_merkle_root: [u8; 32],
    obligation_count: u32,
    proof_verified: bool,
    dep_links: &[DmetaDepLink],
) -> Vec<u8> {
    let flags = encode_flags(module, dir, proof_verified);
    let ast_sha256 =
        hex_to_sha256(&dir.ast_sha256).unwrap_or_else(|| sha256(dir.ast_sha256.as_bytes()));
    let iface_hex = crate::canonical_proof_interface_sha256(module, dir);
    let interface_sha256 =
        hex_to_sha256(&iface_hex).unwrap_or_else(|| sha256(iface_hex.as_bytes()));

    let mut out = Vec::with_capacity(512);
    // Fixed 108-byte little-endian header:
    //   0..8   : DMETA_MAGIC ("DKMETA01")
    //   8..12  : flags (u32 LE)
    //   12..44 : ast_sha256 ([u8; 32])
    //   44..76 : interface_sha256 ([u8; 32])
    //   76..108: proof_merkle_root ([u8; 32])
    out.extend_from_slice(DMETA_MAGIC);
    write_u32(&mut out, flags);
    out.extend_from_slice(&ast_sha256);
    out.extend_from_slice(&interface_sha256);
    out.extend_from_slice(&proof_merkle_root);
    debug_assert_eq!(out.len(), DMETA_HEADER_BYTES);

    let filter = ExportFilter::new(module);
    let (fn_caps, module_caps) = compute_transitive_caps(module, dir);

    let namespace = if !module.namespace.is_empty() {
        module.namespace.as_str()
    } else {
        dir.namespace.as_str()
    };

    // 0x01 SEC_PACKAGE_POLICY
    let mut sec1 = Vec::new();
    write_str(&mut sec1, package_name);
    write_str(&mut sec1, version);
    write_str(&mut sec1, namespace);
    write_str(&mut sec1, &dir.policy.environment);
    write_opt_u32(&mut sec1, dir.policy.max_stack_bytes);
    write_opt_u64(&mut sec1, dir.policy.max_memory_bytes);
    write_opt_u32(&mut sec1, dir.policy.max_solver_ms);
    let sorted_caps: Vec<String> = module_caps.into_iter().collect();
    write_str_list(&mut sec1, &sorted_caps);
    let sorted_forbid: Vec<String> = dir.policy.forbid_capabilities.iter().cloned().collect();
    write_str_list(&mut sec1, &sorted_forbid);
    let sorted_exports: Vec<String> = module
        .exports
        .iter()
        .map(|(n, _)| n.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    write_str_list(&mut sec1, &sorted_exports);
    push_section(&mut out, SEC_PACKAGE_POLICY, &sec1);

    // 0x02 SEC_TYPES_LAYOUTS (each sub-table deterministically BTreeMap-sorted by name)
    let mut sec2 = Vec::new();

    let mut units_map: BTreeMap<&str, &UnitDecl> = BTreeMap::new();
    for u in &module.units {
        if filter.include(&u.name, u.is_pub) {
            units_map.entry(u.name.as_str()).or_insert(u);
        }
    }
    write_u32(&mut sec2, units_map.len() as u32);
    for u in units_map.values() {
        write_str(&mut sec2, &u.name);
        write_bool(&mut sec2, filter.effective_pub(&u.name, u.is_pub));
        write_opt_str(&mut sec2, u.expr.as_deref());
    }

    let mut aliases_map: BTreeMap<&str, &TypeAliasDecl> = BTreeMap::new();
    for ta in &module.type_aliases {
        if filter.include(&ta.name, ta.is_pub) {
            aliases_map.entry(ta.name.as_str()).or_insert(ta);
        }
    }
    write_u32(&mut sec2, aliases_map.len() as u32);
    for ta in aliases_map.values() {
        write_str(&mut sec2, &ta.name);
        write_bool(&mut sec2, filter.effective_pub(&ta.name, ta.is_pub));
        write_type_ref(&mut sec2, &ta.base_ty);
        let preds: Vec<String> = dir
            .type_aliases
            .get(&ta.name)
            .map(|r| r.predicates.clone())
            .unwrap_or_else(|| ta.base_ty.refinement.iter().cloned().collect());
        write_str_list(&mut sec2, &preds);
    }

    let mut consts_map: BTreeMap<&str, &ConstDecl> = BTreeMap::new();
    for c in &module.consts {
        if filter.include(&c.name, c.is_pub) {
            consts_map.entry(c.name.as_str()).or_insert(c);
        }
    }
    write_u32(&mut sec2, consts_map.len() as u32);
    for c in consts_map.values() {
        write_str(&mut sec2, &c.name);
        write_bool(&mut sec2, filter.effective_pub(&c.name, c.is_pub));
        write_type_ref(&mut sec2, &c.ty);
        match dir.const_values.get(&c.name) {
            Some(ConstValue::Int(n)) => {
                write_u8(&mut sec2, 0);
                write_i128(&mut sec2, *n);
            }
            Some(ConstValue::Bool(b)) => {
                write_u8(&mut sec2, 1);
                write_bool(&mut sec2, *b);
            }
            None => {
                write_u8(&mut sec2, 2);
                let expr_txt = format_expr_canonical(&module.arena, c.init);
                write_str(&mut sec2, &expr_txt);
            }
        }
    }

    let mut enums_map: BTreeMap<&str, &EnumDecl> = BTreeMap::new();
    for en in &module.enums {
        if filter.include(&en.name, en.is_pub) {
            enums_map.entry(en.name.as_str()).or_insert(en);
        }
    }
    write_u32(&mut sec2, enums_map.len() as u32);
    for en in enums_map.values() {
        write_str(&mut sec2, &en.name);
        write_bool(&mut sec2, filter.effective_pub(&en.name, en.is_pub));
        write_opt_str(&mut sec2, en.backing_ty.as_deref());
        write_u32(&mut sec2, en.variants.len() as u32);
        for v in &en.variants {
            write_str(&mut sec2, &v.name);
            write_opt_i64(&mut sec2, v.value);
        }
    }

    let mut structs_map: BTreeMap<&str, &StructDecl> = BTreeMap::new();
    for st in &module.structs {
        if filter.include(&st.name, st.is_pub) {
            structs_map.entry(st.name.as_str()).or_insert(st);
        }
    }
    write_u32(&mut sec2, structs_map.len() as u32);
    for st in structs_map.values() {
        write_str(&mut sec2, &st.name);
        write_bool(&mut sec2, filter.effective_pub(&st.name, st.is_pub));
        write_bool(&mut sec2, st.is_wire);
        write_u32(&mut sec2, st.fields.len() as u32);
        for f in &st.fields {
            write_str(&mut sec2, &f.name);
            write_type_ref(&mut sec2, &f.ty);
        }
        if let Some(wl) = dir.wire_layouts.get(&st.name) {
            write_u8(&mut sec2, 1);
            write_u8(
                &mut sec2,
                match wl.endian {
                    WireEndian::Big => 0,
                    WireEndian::Little => 1,
                },
            );
            write_bool(&mut sec2, wl.is_packed);
            write_u32(&mut sec2, wl.total_bytes);
            write_u32(&mut sec2, wl.fields.len() as u32);
            for wf in &wl.fields {
                write_str(&mut sec2, &wf.name);
                write_u32(&mut sec2, wf.offset);
                write_u32(&mut sec2, wf.size);
            }
        } else {
            write_u8(&mut sec2, 0);
        }
    }

    let mut ifaces_map: BTreeMap<&str, &InterfaceDecl> = BTreeMap::new();
    for iface in &module.interfaces {
        if filter.include(&iface.name, iface.is_pub) {
            ifaces_map.entry(iface.name.as_str()).or_insert(iface);
        }
    }
    write_u32(&mut sec2, ifaces_map.len() as u32);
    for iface in ifaces_map.values() {
        write_str(&mut sec2, &iface.name);
        write_bool(&mut sec2, filter.effective_pub(&iface.name, iface.is_pub));
        write_u32(&mut sec2, iface.methods.len() as u32);
        for m in &iface.methods {
            write_str(&mut sec2, &m.name);
            write_type_ref(&mut sec2, &m.ret_ty);
            write_u32(&mut sec2, m.params.len() as u32);
            for p in &m.params {
                write_str(&mut sec2, &p.name);
                write_param_mode(&mut sec2, p.mode);
                write_type_ref(&mut sec2, &p.ty);
            }
            write_u32(&mut sec2, m.effects.len() as u32);
            for eff in &m.effects {
                write_effect_kind(&mut sec2, eff.kind);
                write_str_list(&mut sec2, &eff.targets);
            }
            write_u32(&mut sec2, m.contracts.len() as u32);
            for c in &m.contracts {
                write_contract_kind(&mut sec2, c.kind);
                write_str(&mut sec2, &c.expr_text);
            }
        }
    }
    push_section(&mut out, SEC_TYPES_LAYOUTS, &sec2);

    // 0x03 SEC_REGIONS (deterministically sorted by region name)
    let mut sec3 = Vec::new();
    let region_pub_map: BTreeMap<&str, bool> = module
        .regions
        .iter()
        .map(|r| (r.name.as_str(), r.is_pub))
        .collect();
    let mut regions_map: BTreeMap<&str, (&crate::DirRegion, bool)> = BTreeMap::new();
    for dr in &dir.regions {
        let is_pub = region_pub_map
            .get(dr.name.as_str())
            .copied()
            .unwrap_or(false);
        if filter.include(&dr.name, is_pub) {
            regions_map
                .entry(dr.name.as_str())
                .or_insert((dr, filter.effective_pub(&dr.name, is_pub)));
        }
    }
    write_u32(&mut sec3, regions_map.len() as u32);
    for (dr, is_pub) in regions_map.values() {
        write_str(&mut sec3, &dr.name);
        write_bool(&mut sec3, *is_pub);
        write_u32(&mut sec3, dr.capacity);
        write_bool(&mut sec3, dr.is_resizable);
        write_opt_u32(&mut sec3, dr.resizable_max_capacity);
        write_bool(&mut sec3, dr.is_monotonic);
        write_bool(&mut sec3, dr.is_frame);
        write_u64(&mut sec3, dr.schema_hash_u64);
        let cols: Vec<&crate::DirColumn> = dr
            .columns
            .iter()
            .filter(|c| c.is_synthesized_grad_for.is_none())
            .collect();
        write_u32(&mut sec3, cols.len() as u32);
        for col in cols {
            write_str(&mut sec3, &col.name);
            write_type_ref(&mut sec3, &col.ty);
            write_bool(&mut sec3, col.is_ghost);
            let derived_txt = col
                .derived_expr
                .map(|eid| format_expr_canonical(&module.arena, eid));
            write_opt_str(&mut sec3, derived_txt.as_deref());
        }
    }
    push_section(&mut out, SEC_REGIONS, &sec3);

    // 0x04 SEC_FUNCTIONS (deterministically sorted by function name)
    let mut sec4 = Vec::new();
    let mut fns_map: BTreeMap<&str, &FnDecl> = BTreeMap::new();
    for f in &module.functions {
        if filter.include(&f.name, f.is_pub) {
            fns_map.entry(f.name.as_str()).or_insert(f);
        }
    }
    write_u32(&mut sec4, fns_map.len() as u32);
    for f in fns_map.values() {
        write_str(&mut sec4, &f.name);
        write_bool(&mut sec4, filter.effective_pub(&f.name, f.is_pub));
        write_bool(&mut sec4, f.is_ghost);
        write_u32(&mut sec4, f.params.len() as u32);
        for p in &f.params {
            write_str(&mut sec4, &p.name);
            write_param_mode(&mut sec4, p.mode);
            write_type_ref(&mut sec4, &p.ty);
        }
        write_type_ref(&mut sec4, &f.ret_ty);
        let effects = collect_fn_effects(f, dir);
        write_u32(&mut sec4, effects.len() as u32);
        for eff in &effects {
            write_str(&mut sec4, &eff.region);
            write_str(&mut sec4, &eff.column);
            write_column_access(&mut sec4, eff.access);
        }
        let caps: Vec<String> = fn_caps
            .get(&f.name)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        write_str_list(&mut sec4, &caps);
        write_u32(&mut sec4, f.contracts.len() as u32);
        for c in &f.contracts {
            write_contract_kind(&mut sec4, c.kind);
            write_str(&mut sec4, &c.expr_text);
        }
    }
    push_section(&mut out, SEC_FUNCTIONS, &sec4);

    // 0x05 SEC_PROOF_CHAIN (dep_links deterministically sorted)
    let mut sec5 = Vec::new();
    sec5.extend_from_slice(&own_obligations_merkle_root);
    write_u32(&mut sec5, obligation_count);
    let mut sorted_links: Vec<DmetaDepLink> = dep_links
        .iter()
        .map(|l| {
            let caps: Vec<String> = l
                .capabilities
                .iter()
                .map(|c| strip_cap_prefix(c).to_string())
                .filter(|c| !c.is_empty())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            DmetaDepLink {
                package: l.package.clone(),
                version: l.version.clone(),
                dmeta_sha256: l.dmeta_sha256.clone(),
                proof_merkle_root: l.proof_merkle_root.clone(),
                capabilities: caps,
            }
        })
        .collect();
    sorted_links.sort_by(|a, b| {
        (
            &a.package,
            &a.version,
            &a.dmeta_sha256,
            &a.proof_merkle_root,
            &a.capabilities,
        )
            .cmp(&(
                &b.package,
                &b.version,
                &b.dmeta_sha256,
                &b.proof_merkle_root,
                &b.capabilities,
            ))
    });
    write_u32(&mut sec5, sorted_links.len() as u32);
    for link in &sorted_links {
        write_str(&mut sec5, &link.package);
        write_str(&mut sec5, &link.version);
        write_str(&mut sec5, &link.dmeta_sha256);
        write_str(&mut sec5, &link.proof_merkle_root);
        write_str_list(&mut sec5, &link.capabilities);
    }
    push_section(&mut out, SEC_PROOF_CHAIN, &sec5);

    // 0xFF SEC_TRAILER_SHA256
    let trailer_start = out.len();
    let trailer_digest = sha256(&out[0..trailer_start]);
    push_section(&mut out, SEC_TRAILER_SHA256, &trailer_digest);

    out
}

// ============================================================================
// Public Decoder (`decode_dmeta` — Fail-Closed)
// ============================================================================

/// Decodes and verifies a `DKMETA01` binary `.dmeta` artifact (fail-closed on bad magic/digest).
pub fn decode_dmeta(bytes: &[u8]) -> Result<DmetaArtifact, DmetaError> {
    if bytes.len() < DMETA_MAGIC.len() {
        return Err(DmetaError::Truncated);
    }
    if &bytes[0..DMETA_MAGIC.len()] != DMETA_MAGIC {
        return Err(DmetaError::BadMagic);
    }
    if bytes.len() < DMETA_HEADER_BYTES {
        return Err(DmetaError::Truncated);
    }

    let flags = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let mut ast_sha256 = [0u8; 32];
    ast_sha256.copy_from_slice(&bytes[12..44]);
    let mut interface_sha256 = [0u8; 32];
    interface_sha256.copy_from_slice(&bytes[44..76]);
    let mut proof_merkle_root = [0u8; 32];
    proof_merkle_root.copy_from_slice(&bytes[76..108]);

    // Pass 1: Validate section framing, reject unknown section tags, verify trailing SHA-256.
    let mut sections: BTreeMap<u8, &[u8]> = BTreeMap::new();
    let mut pos = DMETA_HEADER_BYTES;
    let mut saw_trailer = false;

    while pos < bytes.len() {
        let header_end = pos.checked_add(5).ok_or(DmetaError::Truncated)?;
        if header_end > bytes.len() {
            return Err(DmetaError::Truncated);
        }
        let tag = bytes[pos];
        let sec_len = u32::from_le_bytes([
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
            bytes[pos + 4],
        ]) as usize;
        let payload_end = header_end
            .checked_add(sec_len)
            .ok_or(DmetaError::Truncated)?;
        if payload_end > bytes.len() {
            return Err(DmetaError::Truncated);
        }
        let payload = &bytes[header_end..payload_end];

        match tag {
            SEC_PACKAGE_POLICY | SEC_TYPES_LAYOUTS | SEC_REGIONS | SEC_FUNCTIONS
            | SEC_PROOF_CHAIN => {
                if sections.insert(tag, payload).is_some() {
                    return Err(DmetaError::Malformed("duplicate section tag"));
                }
                pos = payload_end;
            }
            SEC_TRAILER_SHA256 => {
                // Reject trailing garbage after trailer section.
                if payload_end != bytes.len() {
                    return Err(DmetaError::Truncated);
                }
                if sec_len != 32 {
                    return Err(DmetaError::ChecksumMismatch);
                }
                let expected = sha256(&bytes[0..pos]);
                if payload != expected.as_slice() {
                    return Err(DmetaError::ChecksumMismatch);
                }
                saw_trailer = true;
                break;
            }
            other => return Err(DmetaError::UnknownSection(other)),
        }
    }

    if !saw_trailer {
        return Err(DmetaError::ChecksumMismatch);
    }

    if (flags & !DMETA_FLAG_KNOWN_MASK) != 0 {
        return Err(DmetaError::Malformed("unsupported header flag bits"));
    }
    let profile = decode_profile_from_flags(flags)?;
    let syntax_style = if (flags & DMETA_FLAG_SYNTAX_CLEAN) != 0 {
        SyntaxStyle::Clean
    } else {
        SyntaxStyle::Classic
    };

    let sec1 = sections
        .get(&SEC_PACKAGE_POLICY)
        .ok_or(DmetaError::Malformed("missing SEC_PACKAGE_POLICY section"))?;
    let sec2 = sections
        .get(&SEC_TYPES_LAYOUTS)
        .ok_or(DmetaError::Malformed("missing SEC_TYPES_LAYOUTS section"))?;
    let sec3 = sections
        .get(&SEC_REGIONS)
        .ok_or(DmetaError::Malformed("missing SEC_REGIONS section"))?;
    let sec4 = sections
        .get(&SEC_FUNCTIONS)
        .ok_or(DmetaError::Malformed("missing SEC_FUNCTIONS section"))?;
    let sec5 = sections
        .get(&SEC_PROOF_CHAIN)
        .ok_or(DmetaError::Malformed("missing SEC_PROOF_CHAIN section"))?;

    // Pass 2: Decode sections and reconstruct body-free contract+effect-carrying `stub_module`.
    let mut stub_module = Module {
        syntax_style,
        profile,
        ..Module::default()
    };

    // Decode 0x01 SEC_PACKAGE_POLICY
    let mut r1 = Reader::new(sec1);
    let package_name = r1.read_str()?;
    let version = r1.read_str()?;
    let namespace = r1.read_str()?;
    let environment = r1.read_str()?;
    let max_stack_bytes = r1.read_opt_u32()?;
    let max_memory_bytes = r1.read_opt_u64()?;
    let max_solver_ms = r1.read_opt_u32()?;
    let capabilities_used = r1.read_str_list()?;
    let forbid_capabilities = r1.read_str_list()?;
    let exports = r1.read_str_list()?;
    r1.expect_eof()?;

    stub_module.namespace = namespace.clone();
    stub_module.exports = exports
        .iter()
        .map(|e| (e.clone(), Span::default()))
        .collect();
    if !environment.is_empty() {
        stub_module.policy.push(AttrArg {
            key: Some("Environment".to_string()),
            value: environment,
        });
    }
    if !forbid_capabilities.is_empty() {
        let caps: Vec<String> = forbid_capabilities
            .iter()
            .map(|c| format!("Capability.{c}"))
            .collect();
        stub_module.policy.push(AttrArg {
            key: Some("ForbidCapabilities".to_string()),
            value: format!("[{}]", caps.join(", ")),
        });
    }
    stub_module.policy.push(AttrArg {
        key: Some("Deterministic".to_string()),
        value: if (flags & DMETA_FLAG_DETERMINISTIC) != 0 {
            "true"
        } else {
            "false"
        }
        .to_string(),
    });
    if (flags & DMETA_FLAG_CONSTANT_TIME) != 0 {
        stub_module.policy.push(AttrArg {
            key: Some("ConstantTime".to_string()),
            value: "true".to_string(),
        });
    }
    stub_module.policy.push(AttrArg {
        key: Some("NoDynamicGrowth".to_string()),
        value: if (flags & DMETA_FLAG_NO_DYNAMIC_GROWTH) != 0 {
            "true"
        } else {
            "false"
        }
        .to_string(),
    });
    if let Some(ms) = max_stack_bytes {
        stub_module.policy.push(AttrArg {
            key: Some("MaxStackBytes".to_string()),
            value: ms.to_string(),
        });
    }
    if let Some(mm) = max_memory_bytes {
        stub_module.policy.push(AttrArg {
            key: Some("MaxMemoryBytes".to_string()),
            value: mm.to_string(),
        });
    }
    if let Some(ms) = max_solver_ms {
        stub_module.policy.push(AttrArg {
            key: Some("MaxSolverMs".to_string()),
            value: ms.to_string(),
        });
    }

    // Decode 0x02 SEC_TYPES_LAYOUTS
    let mut r2 = Reader::new(sec2);
    let unit_count = r2.read_u32()? as usize;
    for _ in 0..unit_count {
        let name = r2.read_str()?;
        let is_pub = r2.read_bool()?;
        let expr = r2.read_opt_str()?;
        stub_module.units.push(UnitDecl {
            is_pub,
            name,
            expr,
            span: Span::default(),
        });
    }

    let alias_count = r2.read_u32()? as usize;
    for _ in 0..alias_count {
        let name = r2.read_str()?;
        let is_pub = r2.read_bool()?;
        let mut base_ty = r2.read_type_ref(0)?;
        let preds = r2.read_str_list()?;
        if base_ty.refinement.is_none() && !preds.is_empty() {
            base_ty.refinement = Some(preds.join(" && "));
        }
        stub_module.type_aliases.push(TypeAliasDecl {
            attrs: Vec::new(),
            is_pub,
            name,
            base_ty,
            span: Span::default(),
        });
    }

    let const_count = r2.read_u32()? as usize;
    for _ in 0..const_count {
        let name = r2.read_str()?;
        let is_pub = r2.read_bool()?;
        let ty = r2.read_type_ref(0)?;
        let init = match r2.read_u8()? {
            0 => {
                let n = r2.read_i128()?;
                alloc_int_const_expr(n, &mut stub_module.arena)
            }
            1 => {
                let b = r2.read_bool()?;
                stub_module
                    .arena
                    .alloc_expr(Expr::BoolLit(b), Span::default())
            }
            2 => {
                let raw = r2.read_str()?;
                parse_expr_into_arena(&raw, &mut stub_module.arena).unwrap_or_else(|| {
                    stub_module
                        .arena
                        .alloc_expr(Expr::IntLit("0".to_string()), Span::default())
                })
            }
            _ => return Err(DmetaError::Malformed("invalid const value kind tag")),
        };
        stub_module.consts.push(ConstDecl {
            is_pub,
            ty,
            name,
            init,
            span: Span::default(),
        });
    }

    let enum_count = r2.read_u32()? as usize;
    for _ in 0..enum_count {
        let name = r2.read_str()?;
        let is_pub = r2.read_bool()?;
        let backing_ty = r2.read_opt_str()?;
        let var_count = r2.read_u32()? as usize;
        let mut variants =
            Vec::with_capacity(var_count.min(r2.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..var_count {
            let vname = r2.read_str()?;
            let val = r2.read_opt_i64()?;
            variants.push(EnumVariant {
                name: vname,
                value: val,
                span: Span::default(),
            });
        }
        stub_module.enums.push(EnumDecl {
            attrs: Vec::new(),
            is_pub,
            name,
            backing_ty,
            variants,
            span: Span::default(),
        });
    }

    let struct_count = r2.read_u32()? as usize;
    for _ in 0..struct_count {
        let name = r2.read_str()?;
        let is_pub = r2.read_bool()?;
        let is_wire = r2.read_bool()?;
        let field_count = r2.read_u32()? as usize;
        let mut fields =
            Vec::with_capacity(field_count.min(r2.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..field_count {
            let fname = r2.read_str()?;
            let fty = r2.read_type_ref(0)?;
            fields.push(FieldDecl {
                attrs: Vec::new(),
                ty: fty,
                name: fname,
                span: Span::default(),
            });
        }
        let mut attrs = Vec::new();
        match r2.read_u8()? {
            0 => {}
            1 => {
                let endian_str = match r2.read_u8()? {
                    0 => "Big",
                    1 => "Little",
                    _ => return Err(DmetaError::Malformed("invalid wire endian tag")),
                };
                let is_packed = r2.read_bool()?;
                let _total_bytes = r2.read_u32()?;
                let wf_count = r2.read_u32()? as usize;
                for _ in 0..wf_count {
                    let _wfname = r2.read_str()?;
                    let _offset = r2.read_u32()?;
                    let _size = r2.read_u32()?;
                }
                attrs.push(Attr {
                    name: "Endian".to_string(),
                    args: vec![AttrArg {
                        key: None,
                        value: endian_str.to_string(),
                    }],
                    span: Span::default(),
                });
                if is_packed {
                    attrs.push(Attr {
                        name: "Packed".to_string(),
                        args: Vec::new(),
                        span: Span::default(),
                    });
                }
            }
            _ => return Err(DmetaError::Malformed("invalid wire layout presence tag")),
        }
        stub_module.structs.push(StructDecl {
            attrs,
            is_pub,
            is_wire,
            name,
            generic_params: Vec::new(),
            fields,
            span: Span::default(),
        });
    }

    let iface_count = r2.read_u32()? as usize;
    for _ in 0..iface_count {
        let name = r2.read_str()?;
        let is_pub = r2.read_bool()?;
        let method_count = r2.read_u32()? as usize;
        let mut methods =
            Vec::with_capacity(method_count.min(r2.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..method_count {
            let mname = r2.read_str()?;
            let ret_ty = r2.read_type_ref(0)?;
            let p_count = r2.read_u32()? as usize;
            let mut params =
                Vec::with_capacity(p_count.min(r2.remaining()).min(MAX_PREALLOC_ELEMS));
            for _ in 0..p_count {
                let pname = r2.read_str()?;
                let mode = r2.read_param_mode()?;
                let pty = r2.read_type_ref(0)?;
                params.push(ParamDecl {
                    mode,
                    ty: pty,
                    name: pname,
                    span: Span::default(),
                });
            }
            let e_count = r2.read_u32()? as usize;
            let mut effects =
                Vec::with_capacity(e_count.min(r2.remaining()).min(MAX_PREALLOC_ELEMS));
            for _ in 0..e_count {
                let kind = r2.read_effect_kind()?;
                let targets = r2.read_str_list()?;
                effects.push(EffectClause {
                    kind,
                    targets,
                    span: Span::default(),
                });
            }
            let c_count = r2.read_u32()? as usize;
            let mut contracts =
                Vec::with_capacity(c_count.min(r2.remaining()).min(MAX_PREALLOC_ELEMS));
            for _ in 0..c_count {
                let kind = r2.read_contract_kind()?;
                let expr_text = r2.read_str()?;
                let expr = parse_expr_into_arena(&expr_text, &mut stub_module.arena);
                contracts.push(ContractClause {
                    kind,
                    expr,
                    extra_exprs: Vec::new(),
                    expr_text,
                    span: Span::default(),
                });
            }
            methods.push(InterfaceMethodSig {
                attrs: Vec::new(),
                ret_ty,
                name: mname,
                params,
                effects,
                contracts,
                span: Span::default(),
            });
        }
        stub_module.interfaces.push(InterfaceDecl {
            attrs: Vec::new(),
            is_pub,
            name,
            methods,
            span: Span::default(),
        });
    }
    r2.expect_eof()?;

    // Decode 0x03 SEC_REGIONS
    let mut r3 = Reader::new(sec3);
    let region_count = r3.read_u32()? as usize;
    for _ in 0..region_count {
        let name = r3.read_str()?;
        let is_pub = r3.read_bool()?;
        let capacity = r3.read_u32()?;
        let is_resizable = r3.read_bool()?;
        let resizable_max_capacity = r3.read_opt_u32()?;
        let is_monotonic = r3.read_bool()?;
        let is_frame = r3.read_bool()?;
        let _schema_hash_u64 = r3.read_u64()?;
        let col_count = r3.read_u32()? as usize;
        let mut members = Vec::with_capacity(col_count.min(r3.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..col_count {
            let cname = r3.read_str()?;
            let cty = r3.read_type_ref(0)?;
            let is_ghost = r3.read_bool()?;
            let derived_txt = r3.read_opt_str()?;
            let derived_expr = derived_txt
                .as_deref()
                .and_then(|s| parse_expr_into_arena(s, &mut stub_module.arena));
            members.push(RegionMember::Column(ColumnDecl {
                attrs: Vec::new(),
                lattice_spec: None,
                is_ghost,
                ty: cty,
                name: cname,
                derived_expr,
                span: Span::default(),
            }));
        }
        let mut attrs = Vec::new();
        if is_resizable {
            let args = match resizable_max_capacity {
                Some(max_cap) => vec![AttrArg {
                    key: Some("Max".to_string()),
                    value: max_cap.to_string(),
                }],
                None => Vec::new(),
            };
            attrs.push(Attr {
                name: "Resizable".to_string(),
                args,
                span: Span::default(),
            });
        }
        if is_monotonic {
            attrs.push(Attr {
                name: "Monotonic".to_string(),
                args: Vec::new(),
                span: Span::default(),
            });
        }
        if is_frame {
            attrs.push(Attr {
                name: "Frame".to_string(),
                args: Vec::new(),
                span: Span::default(),
            });
        }
        stub_module.regions.push(RegionDecl {
            attrs,
            is_pub,
            is_variant: false,
            name,
            generic_params: Vec::new(),
            capacity,
            capacity_const: None,
            phase: None,
            members,
            cases: Vec::new(),
            span: Span::default(),
        });
    }
    r3.expect_eof()?;

    // Decode 0x04 SEC_FUNCTIONS
    let mut r4 = Reader::new(sec4);
    let fn_count = r4.read_u32()? as usize;
    for _ in 0..fn_count {
        let name = r4.read_str()?;
        let is_pub = r4.read_bool()?;
        let is_ghost = r4.read_bool()?;
        let p_count = r4.read_u32()? as usize;
        let mut params = Vec::with_capacity(p_count.min(r4.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..p_count {
            let pname = r4.read_str()?;
            let mode = r4.read_param_mode()?;
            let pty = r4.read_type_ref(0)?;
            params.push(ParamDecl {
                mode,
                ty: pty,
                name: pname,
                span: Span::default(),
            });
        }
        let ret_ty = r4.read_type_ref(0)?;
        let e_count = r4.read_u32()? as usize;
        let mut col_effects =
            Vec::with_capacity(e_count.min(r4.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..e_count {
            let region = r4.read_str()?;
            let column = r4.read_str()?;
            let access = r4.read_column_access()?;
            col_effects.push(ColumnEffect {
                region,
                column,
                access,
            });
        }
        let fn_caps = r4.read_str_list()?;
        let c_count = r4.read_u32()? as usize;
        let mut contracts = Vec::with_capacity(c_count.min(r4.remaining()).min(MAX_PREALLOC_ELEMS));
        for _ in 0..c_count {
            let kind = r4.read_contract_kind()?;
            let expr_text = r4.read_str()?;
            let expr = parse_expr_into_arena(&expr_text, &mut stub_module.arena);
            contracts.push(ContractClause {
                kind,
                expr,
                extra_exprs: Vec::new(),
                expr_text,
                span: Span::default(),
            });
        }

        let mut attrs = Vec::new();
        if !fn_caps.is_empty() {
            attrs.push(Attr {
                name: "Capability".to_string(),
                args: fn_caps
                    .iter()
                    .map(|c| AttrArg {
                        key: None,
                        value: format!("Capability.{c}"),
                    })
                    .collect(),
                span: Span::default(),
            });
            if syntax_style == SyntaxStyle::Clean {
                stub_module
                    .arena
                    .bck_fn_meta
                    .entry(name.clone())
                    .or_default()
                    .using_caps = fn_caps;
            }
        }

        let mut effects = effects_to_clauses(&col_effects);
        if (flags & DMETA_FLAG_PROOF_VERIFIED) != 0 {
            attrs.push(Attr {
                name: DMETA_VERIFIED_EXTERN_ATTR.to_string(),
                args: Vec::new(),
                span: Span::default(),
            });
        }
        let _ = &mut effects;
        stub_module.functions.push(FnDecl {
            attrs,
            is_pub,
            is_ghost,
            ret_ty,
            name,
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params,
            where_preds: Vec::new(),
            effects,
            contracts,
            body: FnBody::Todo,
            span: Span::default(),
        });
    }
    r4.expect_eof()?;

    // Decode 0x05 SEC_PROOF_CHAIN
    let mut r5 = Reader::new(sec5);
    let own_obligations_merkle_root = r5.read_bytes32()?;
    let obligation_count = r5.read_u32()?;
    let link_count = r5.read_u32()? as usize;
    let mut dep_links = Vec::with_capacity(link_count.min(r5.remaining()).min(MAX_PREALLOC_ELEMS));
    for _ in 0..link_count {
        let dep_pkg = r5.read_str()?;
        let dep_ver = r5.read_str()?;
        let dep_sha = r5.read_str()?;
        let dep_root = r5.read_str()?;
        let dep_caps = r5.read_str_list()?;
        dep_links.push(DmetaDepLink {
            package: dep_pkg,
            version: dep_ver,
            dmeta_sha256: dep_sha,
            proof_merkle_root: dep_root,
            capabilities: dep_caps,
        });
    }
    r5.expect_eof()?;

    Ok(DmetaArtifact {
        package_name,
        version,
        namespace,
        flags,
        ast_sha256,
        interface_sha256,
        own_obligations_merkle_root,
        proof_merkle_root,
        obligation_count,
        capabilities_used,
        dep_links,
        stub_module,
    })
}

// ============================================================================
// `.bcki` Outline & Inspection Renderers
// ============================================================================

fn extract_policy_value<'a>(module: &'a Module, key: &str) -> Option<&'a str> {
    module
        .policy
        .iter()
        .find(|a| a.key.as_deref() == Some(key))
        .map(|a| a.value.as_str())
}

fn extract_forbid_caps(module: &Module) -> Vec<String> {
    let Some(raw) = extract_policy_value(module, "ForbidCapabilities") else {
        return Vec::new();
    };
    let trimmed = raw.trim().trim_start_matches('[').trim_end_matches(']');
    let mut set = BTreeSet::new();
    for item in trimmed.split(',') {
        let clean = strip_cap_prefix(item);
        if !clean.is_empty() {
            set.insert(clean.to_string());
        }
    }
    set.into_iter().collect()
}

fn collect_artifact_export_names(artifact: &DmetaArtifact) -> Vec<String> {
    if !artifact.stub_module.exports.is_empty() {
        return artifact
            .stub_module
            .exports
            .iter()
            .map(|(n, _)| n.clone())
            .collect();
    }
    let mut names = BTreeSet::new();
    for u in &artifact.stub_module.units {
        names.insert(u.name.clone());
    }
    for ta in &artifact.stub_module.type_aliases {
        names.insert(ta.name.clone());
    }
    for c in &artifact.stub_module.consts {
        names.insert(c.name.clone());
    }
    for e in &artifact.stub_module.enums {
        names.insert(e.name.clone());
    }
    for s in &artifact.stub_module.structs {
        names.insert(s.name.clone());
    }
    for i in &artifact.stub_module.interfaces {
        names.insert(i.name.clone());
    }
    for r in &artifact.stub_module.regions {
        names.insert(r.name.clone());
    }
    for f in &artifact.stub_module.functions {
        names.insert(f.name.clone());
    }
    names.into_iter().collect()
}

fn format_fn_effect_entries(f: &FnDecl) -> Vec<String> {
    let mut out = Vec::new();
    for eff in &f.effects {
        let kw = match eff.kind {
            EffectKind::Reads => "reads",
            EffectKind::Writes => "writes",
            EffectKind::MutatesLayout => "mutates_layout",
        };
        for target in &eff.targets {
            out.push(format!("{kw}({target})"));
        }
    }
    out
}

fn collect_stub_fn_caps(f: &FnDecl) -> Vec<String> {
    let mut caps = BTreeSet::new();
    collect_attr_caps(&f.attrs, &mut caps);
    caps.into_iter().collect()
}

/// Renders a `.bcki` outline directly from a decoded `.dmeta` artifact.
pub fn emit_bcki_from_dmeta(artifact: &DmetaArtifact) -> String {
    let mut out = String::new();
    let m = &artifact.stub_module;
    let ast_hex = sha256_to_hex(&artifact.ast_sha256);
    let iface_hex = sha256_to_hex(&artifact.interface_sha256);
    let own_root_hex = sha256_to_hex(&artifact.own_obligations_merkle_root);
    let merkle_hex = sha256_to_hex(&artifact.proof_merkle_root);
    let proof_verified = (artifact.flags & DMETA_FLAG_PROOF_VERIFIED) != 0;

    let _ = writeln!(
        out,
        "// .bcki outline from DKMETA01 ({} v{})",
        artifact.package_name, artifact.version
    );
    let _ = writeln!(out, "// ast_sha256: {ast_hex}");
    let _ = writeln!(out, "// interface_sha256: {iface_hex}");
    let _ = writeln!(out, "// own_obligations_merkle_root: {own_root_hex}");
    let _ = writeln!(out, "// proof_merkle_root: {merkle_hex}");
    let _ = writeln!(
        out,
        "// obligations: {} | proof_verified: {}",
        artifact.obligation_count, proof_verified
    );

    // Policy flags summary
    let env_name = extract_policy_value(m, "Environment").unwrap_or("Std.Env.Sys");
    let det = (artifact.flags & DMETA_FLAG_DETERMINISTIC) != 0;
    let ct = (artifact.flags & DMETA_FLAG_CONSTANT_TIME) != 0;
    let ndg = (artifact.flags & DMETA_FLAG_NO_DYNAMIC_GROWTH) != 0;
    let mut pol_parts = vec![
        format!("Environment = {env_name}"),
        format!("Deterministic = {det}"),
        format!("ConstantTime = {ct}"),
        format!("NoDynamicGrowth = {ndg}"),
    ];
    if let Some(v) = extract_policy_value(m, "MaxStackBytes") {
        pol_parts.push(format!("MaxStackBytes = {v}"));
    }
    if let Some(v) = extract_policy_value(m, "MaxMemoryBytes") {
        pol_parts.push(format!("MaxMemoryBytes = {v}"));
    }
    if let Some(v) = extract_policy_value(m, "MaxSolverMs") {
        pol_parts.push(format!("MaxSolverMs = {v}"));
    }
    let forbid = extract_forbid_caps(m);
    if !forbid.is_empty() {
        pol_parts.push(format!("ForbidCapabilities = [{}]", forbid.join(", ")));
    }
    let _ = writeln!(out, "// policy: {}", pol_parts.join(", "));

    if let Some(prof) = m.profile {
        let _ = writeln!(out, "@profile({})", profile_name(prof));
    }

    let exports = collect_artifact_export_names(artifact);
    let _ = write!(
        out,
        "module {} exports [{}]",
        artifact.namespace,
        exports.join(", ")
    );
    if !artifact.capabilities_used.is_empty() {
        let _ = write!(out, " using [{}]", artifact.capabilities_used.join(", "));
    }
    out.push('\n');

    for u in &m.units {
        out.push('\n');
        match &u.expr {
            Some(expr) => {
                let _ = writeln!(out, "unit {} = {expr}", u.name);
            }
            None => {
                let _ = writeln!(out, "unit {}", u.name);
            }
        }
    }

    for ta in &m.type_aliases {
        out.push('\n');
        let _ = writeln!(out, "type {} = {}", ta.name, ta.base_ty.format_dekker());
    }

    for c in &m.consts {
        out.push('\n');
        let _ = writeln!(
            out,
            "const {} : {} = {}",
            c.name,
            c.ty.format_dekker(),
            format_expr_canonical(&m.arena, c.init)
        );
    }

    for en in &m.enums {
        out.push('\n');
        let _ = writeln!(out, "enum {} {{", en.name);
        for v in &en.variants {
            match v.value {
                Some(val) => {
                    let _ = writeln!(out, "    {} = {val}", v.name);
                }
                None => {
                    let _ = writeln!(out, "    {}", v.name);
                }
            }
        }
        out.push_str("}\n");
    }

    for st in &m.structs {
        out.push('\n');
        let kw = if st.is_wire { "wire struct" } else { "struct" };
        let _ = writeln!(out, "{kw} {} {{", st.name);
        for f in &st.fields {
            let _ = writeln!(out, "    {} : {}", f.name, f.ty.format_dekker());
        }
        out.push_str("}\n");
    }

    for iface in &m.interfaces {
        out.push('\n');
        let _ = writeln!(out, "interface {} {{", iface.name);
        for meth in &iface.methods {
            let params: Vec<String> = meth
                .params
                .iter()
                .map(|p| {
                    format!(
                        "{}{} : {}",
                        p.mode.as_prefix(),
                        p.name,
                        p.ty.format_dekker()
                    )
                })
                .collect();
            let _ = writeln!(
                out,
                "    fn {}({}) -> {}",
                meth.name,
                params.join(", "),
                meth.ret_ty.format_dekker()
            );
        }
        out.push_str("}\n");
    }

    for reg in &m.regions {
        out.push('\n');
        let mut r_attrs = Vec::new();
        for a in &reg.attrs {
            if a.args.is_empty() {
                r_attrs.push(format!("[{}]", a.name));
            } else {
                let args: Vec<String> = a
                    .args
                    .iter()
                    .map(|arg| match &arg.key {
                        Some(k) => format!("{k} = {}", arg.value),
                        None => arg.value.clone(),
                    })
                    .collect();
                r_attrs.push(format!("[{}({})]", a.name, args.join(", ")));
            }
        }
        if !r_attrs.is_empty() {
            let _ = writeln!(out, "{}", r_attrs.join(" "));
        }
        let _ = writeln!(out, "region {}[{}] {{", reg.name, reg.capacity);
        for member in &reg.members {
            if let RegionMember::Column(col) = member {
                let ghost_kw = if col.is_ghost { "ghost " } else { "" };
                let _ = writeln!(
                    out,
                    "    {ghost_kw}{} : {}",
                    col.name,
                    col.ty.format_dekker()
                );
            }
        }
        out.push_str("}\n");
    }

    for f in &m.functions {
        out.push('\n');
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                format!(
                    "{}{} : {}",
                    p.mode.as_prefix(),
                    p.name,
                    p.ty.format_dekker()
                )
            })
            .collect();
        let mut using_entries = collect_stub_fn_caps(f);
        for eff in format_fn_effect_entries(f) {
            if !using_entries.contains(&eff) {
                using_entries.push(eff);
            }
        }
        let using_s = if using_entries.is_empty() {
            String::new()
        } else {
            format!(" using [{}]", using_entries.join(", "))
        };
        let ghost_kw = if f.is_ghost { "ghost " } else { "" };
        let _ = writeln!(
            out,
            "{ghost_kw}fn {}({}) -> {}{using_s}",
            f.name,
            params.join(", "),
            f.ret_ty.format_dekker()
        );
        for c in &f.contracts {
            let kw = match c.kind {
                ContractKind::Requires => "require",
                ContractKind::Ensures => "ensure",
                ContractKind::Invariant => "invariant",
                ContractKind::Decreases => "decreases",
            };
            let _ = writeln!(out, "    {kw} {}", c.expr_text);
        }
    }

    out
}

/// Renders a human or JSON inspection report for a decoded `.dmeta` artifact.
pub fn render_dmeta_inspect(artifact: &DmetaArtifact, json: bool) -> String {
    let m = &artifact.stub_module;
    let ast_hex = sha256_to_hex(&artifact.ast_sha256);
    let iface_hex = sha256_to_hex(&artifact.interface_sha256);
    let own_root_hex = sha256_to_hex(&artifact.own_obligations_merkle_root);
    let merkle_hex = sha256_to_hex(&artifact.proof_merkle_root);

    let det = (artifact.flags & DMETA_FLAG_DETERMINISTIC) != 0;
    let ct = (artifact.flags & DMETA_FLAG_CONSTANT_TIME) != 0;
    let ndg = (artifact.flags & DMETA_FLAG_NO_DYNAMIC_GROWTH) != 0;
    let syntax_clean = (artifact.flags & DMETA_FLAG_SYNTAX_CLEAN) != 0;
    let proof_verified = (artifact.flags & DMETA_FLAG_PROOF_VERIFIED) != 0;
    let env_name = extract_policy_value(m, "Environment").unwrap_or("Std.Env.Sys");
    let max_stack = extract_policy_value(m, "MaxStackBytes").and_then(|s| s.parse::<u32>().ok());
    let max_mem = extract_policy_value(m, "MaxMemoryBytes").and_then(|s| s.parse::<u64>().ok());
    let max_solver = extract_policy_value(m, "MaxSolverMs").and_then(|s| s.parse::<u32>().ok());
    let forbid_caps = extract_forbid_caps(m);
    let exports = collect_artifact_export_names(artifact);

    if json {
        let mut out = String::new();
        out.push_str("{\n");
        out.push_str("  \"format\": \"DKMETA01\",\n");
        let _ = writeln!(
            out,
            "  \"package\": \"{}\",",
            json_escape(&artifact.package_name)
        );
        let _ = writeln!(
            out,
            "  \"version\": \"{}\",",
            json_escape(&artifact.version)
        );
        let _ = writeln!(
            out,
            "  \"namespace\": \"{}\",",
            json_escape(&artifact.namespace)
        );
        let _ = writeln!(out, "  \"flags\": {},", artifact.flags);
        out.push_str("  \"hashes\": {\n");
        let _ = writeln!(out, "    \"ast_sha256\": \"{ast_hex}\",");
        let _ = writeln!(out, "    \"interface_sha256\": \"{iface_hex}\",");
        let _ = writeln!(
            out,
            "    \"own_obligations_merkle_root\": \"{own_root_hex}\","
        );
        let _ = writeln!(out, "    \"proof_merkle_root\": \"{merkle_hex}\"");
        out.push_str("  },\n");
        out.push_str("  \"policy\": {\n");
        let _ = writeln!(out, "    \"environment\": \"{}\",", json_escape(env_name));
        let _ = writeln!(out, "    \"deterministic\": {det},");
        let _ = writeln!(out, "    \"constant_time\": {ct},");
        let _ = writeln!(out, "    \"no_dynamic_growth\": {ndg},");
        let _ = writeln!(out, "    \"syntax_clean\": {syntax_clean},");
        match m.profile {
            Some(p) => {
                let _ = writeln!(out, "    \"profile\": \"{}\",", profile_name(p));
            }
            None => out.push_str("    \"profile\": null,\n"),
        }
        let _ = writeln!(out, "    \"proof_verified\": {proof_verified},");
        match max_stack {
            Some(v) => {
                let _ = writeln!(out, "    \"max_stack_bytes\": {v},");
            }
            None => out.push_str("    \"max_stack_bytes\": null,\n"),
        }
        match max_mem {
            Some(v) => {
                let _ = writeln!(out, "    \"max_memory_bytes\": {v},");
            }
            None => out.push_str("    \"max_memory_bytes\": null,\n"),
        }
        match max_solver {
            Some(v) => {
                let _ = writeln!(out, "    \"max_solver_ms\": {v},");
            }
            None => out.push_str("    \"max_solver_ms\": null,\n"),
        }
        let _ = writeln!(
            out,
            "    \"forbid_capabilities\": [{}]",
            format_json_str_list(&forbid_caps)
        );
        out.push_str("  },\n");
        let _ = writeln!(
            out,
            "  \"capabilities_used\": [{}],",
            format_json_str_list(&artifact.capabilities_used)
        );
        let _ = writeln!(out, "  \"exports\": [{}],", format_json_str_list(&exports));

        out.push_str("  \"regions\": [");
        if !m.regions.is_empty() {
            out.push('\n');
        }
        for (idx, reg) in m.regions.iter().enumerate() {
            let is_res = reg.attrs.iter().any(|a| a.name == "Resizable");
            let is_mono = reg.attrs.iter().any(|a| a.name == "Monotonic");
            let is_frame = reg.attrs.iter().any(|a| a.name == "Frame");
            let cols: Vec<String> = reg
                .members
                .iter()
                .filter_map(|mem| {
                    if let RegionMember::Column(c) = mem {
                        Some(format!(
                            "{{ \"name\": \"{}\", \"type\": \"{}\", \"is_ghost\": {} }}",
                            json_escape(&c.name),
                            json_escape(&c.ty.format_dekker()),
                            c.is_ghost
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            let comma = if idx + 1 < m.regions.len() { "," } else { "" };
            let _ = writeln!(
                out,
                "    {{ \"name\": \"{}\", \"capacity\": {}, \"is_resizable\": {is_res}, \"is_monotonic\": {is_mono}, \"is_frame\": {is_frame}, \"columns\": [{}] }}{comma}",
                json_escape(&reg.name),
                reg.capacity,
                cols.join(", ")
            );
        }
        if !m.regions.is_empty() {
            out.push_str("  ],\n");
        } else {
            out.push_str("],\n");
        }

        out.push_str("  \"functions\": [");
        if !m.functions.is_empty() {
            out.push('\n');
        }
        for (idx, f) in m.functions.iter().enumerate() {
            let fcaps = collect_stub_fn_caps(f);
            let feffs = format_fn_effect_entries(f);
            let fcontracts: Vec<String> = f
                .contracts
                .iter()
                .map(|c| format!("{}({})", c.kind.as_str(), c.expr_text))
                .collect();
            let comma = if idx + 1 < m.functions.len() { "," } else { "" };
            let _ = writeln!(
                out,
                "    {{ \"name\": \"{}\", \"is_pub\": {}, \"is_ghost\": {}, \"return_type\": \"{}\", \"capabilities\": [{}], \"effects\": [{}], \"contracts\": [{}] }}{comma}",
                json_escape(&f.name),
                f.is_pub,
                f.is_ghost,
                json_escape(&f.ret_ty.format_dekker()),
                format_json_str_list(&fcaps),
                format_json_str_list(&feffs),
                format_json_str_list(&fcontracts)
            );
        }
        if !m.functions.is_empty() {
            out.push_str("  ],\n");
        } else {
            out.push_str("],\n");
        }

        out.push_str("  \"proof_chain\": {\n");
        let _ = writeln!(
            out,
            "    \"obligation_count\": {},",
            artifact.obligation_count
        );
        let _ = writeln!(
            out,
            "    \"own_obligations_merkle_root\": \"{own_root_hex}\","
        );
        let _ = writeln!(out, "    \"proof_merkle_root\": \"{merkle_hex}\",");
        let _ = writeln!(out, "    \"proof_verified\": {proof_verified},");
        out.push_str("    \"dependencies\": [");
        if !artifact.dep_links.is_empty() {
            out.push('\n');
        }
        for (idx, dep) in artifact.dep_links.iter().enumerate() {
            let comma = if idx + 1 < artifact.dep_links.len() {
                ","
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "      {{ \"package\": \"{}\", \"version\": \"{}\", \"dmeta_sha256\": \"{}\", \"proof_merkle_root\": \"{}\", \"capabilities\": [{}] }}{comma}",
                json_escape(&dep.package),
                json_escape(&dep.version),
                json_escape(&dep.dmeta_sha256),
                json_escape(&dep.proof_merkle_root),
                format_json_str_list(&dep.capabilities)
            );
        }
        if !artifact.dep_links.is_empty() {
            out.push_str("    ]\n");
        } else {
            out.push_str("]\n");
        }
        out.push_str("  }\n");
        out.push_str("}\n");
        return out;
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== Dekker `.dmeta` Artifact (`DKMETA01`) — {} v{} ===",
        artifact.package_name, artifact.version
    );
    let _ = writeln!(out, "Namespace       : {}", artifact.namespace);
    let _ = writeln!(
        out,
        "Flags           : 0x{:08x} (proof_verified={})",
        artifact.flags, proof_verified
    );
    let _ = writeln!(out, "AST SHA-256     : {ast_hex}");
    let _ = writeln!(out, "Interface SHA256: {iface_hex}");
    let _ = writeln!(out, "Own Merkle Root : {own_root_hex}");
    let _ = writeln!(out, "Proof Merkle    : {merkle_hex}");
    let _ = writeln!(
        out,
        "Policy          : env={env_name}, deterministic={det}, constant_time={ct}, no_dynamic_growth={ndg}, max_stack={max_stack:?}, max_memory={max_mem:?}, max_solver_ms={max_solver:?}"
    );
    let _ = writeln!(
        out,
        "Capabilities    : [{}]",
        artifact.capabilities_used.join(", ")
    );
    if !forbid_caps.is_empty() {
        let _ = writeln!(out, "Forbid Caps     : [{}]", forbid_caps.join(", "));
    }
    let _ = writeln!(out, "Exports         : [{}]", exports.join(", "));
    let _ = writeln!(out, "Regions ({}):", m.regions.len());
    for reg in &m.regions {
        let cols: Vec<String> = reg
            .members
            .iter()
            .filter_map(|mem| {
                if let RegionMember::Column(c) = mem {
                    let g = if c.is_ghost { "ghost " } else { "" };
                    Some(format!("{g}{}:{}", c.name, c.ty.format_dekker()))
                } else {
                    None
                }
            })
            .collect();
        let _ = writeln!(
            out,
            "  - {}[{}] ({})",
            reg.name,
            reg.capacity,
            cols.join(", ")
        );
    }
    let _ = writeln!(out, "Functions ({}):", m.functions.len());
    for f in &m.functions {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| format!("{}{} {}", p.mode.as_prefix(), p.ty.format_dekker(), p.name))
            .collect();
        let fcaps = collect_stub_fn_caps(f);
        let feffs = format_fn_effect_entries(f);
        let _ = writeln!(
            out,
            "  - {}{} {}({}) caps=[{}] effects=[{}]",
            if f.is_ghost { "ghost " } else { "" },
            f.ret_ty.format_dekker(),
            f.name,
            params.join(", "),
            fcaps.join(", "),
            feffs.join(", ")
        );
    }
    let _ = writeln!(
        out,
        "Proof Chain     : obligations={}, deps={}",
        artifact.obligation_count,
        artifact.dep_links.len()
    );
    for dep in &artifact.dep_links {
        let _ = writeln!(
            out,
            "  - {} v{} dmeta={} root={} caps=[{}]",
            dep.package,
            dep.version,
            dep.dmeta_sha256,
            dep.proof_merkle_root,
            dep.capabilities.join(", ")
        );
    }
    out
}

fn format_json_str_list(items: &[String]) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "\"{}\"", json_escape(item));
    }
    out
}
