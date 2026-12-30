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
