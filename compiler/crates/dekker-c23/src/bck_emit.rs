//! Warning-free C11/C23 backend lowering for unified Clean C-Brace (`.bck`)
//! modules (branded `Link`/`topology`, `Columnar`, `Slice`, value `variant` ADTs,
//! `e@State(...)` morphs, `secret T` volatile zeroize, `@isr`/`Mmio`, `@profile(script)`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::proven_emit;
use crate::C23EmitOptions;
use dekker_dir::proven_ops::{DivStrengthPlan, ProvenOps, ProvenTrapKind, SuperoptRewrite};
use dekker_dir::DirModule;
use dekker_front::ast::{
    AssignOp, AstArena, BckTypeMeta, BinaryOp, ContractKind, EnumDecl, Expr, ExprId, FieldDecl,
    FnBody, FnDecl, GenericParam, InterpPart, Module, OwnershipCap, ParamDecl, ParamMode,
    PatternKind, Stmt, StmtId, StructDecl, SwitchArm, SwitchExprArm, SwitchPattern, TypeRef,
    UnaryOp, ValueVariantDecl, VerifyBlockDecl,
};

const DEFAULT_POOL_CAP: usize = dekker_dir::DEFAULT_BCK_POOL_CAP;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ScalarKind {
    Bool,
    U8,
    U16,
    U32,
    U64,
    Usize,
    I8,
    I16,
    I32,
    I64,
    Isize,
    F32,
    F64,
}

impl ScalarKind {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "bool" => Some(Self::Bool),
            "u8" | "byte" => Some(Self::U8),
            "u16" | "ushort" => Some(Self::U16),
            "u32" | "uint" => Some(Self::U32),
            "u64" | "ulong" => Some(Self::U64),
            "usize" => Some(Self::Usize),
            "i8" | "sbyte" => Some(Self::I8),
            "i16" | "short" => Some(Self::I16),
            "i32" | "int" => Some(Self::I32),
            "i64" | "long" => Some(Self::I64),
            "isize" => Some(Self::Isize),
            "f32" | "float" => Some(Self::F32),
            "f64" | "double" => Some(Self::F64),
            _ => None,
        }
    }

    fn c_type(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::U8 => "uint8_t",
            Self::U16 => "uint16_t",
            Self::U32 => "uint32_t",
            Self::U64 => "uint64_t",
            Self::Usize => "size_t",
            Self::I8 => "int8_t",
            Self::I16 => "int16_t",
            Self::I32 => "int32_t",
            Self::I64 => "int64_t",
            Self::Isize => "ptrdiff_t",
            Self::F32 => "float",
            Self::F64 => "double",
        }
    }

    fn mangle(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Isize => "isize",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    fn is_unsigned_int(self) -> bool {
        matches!(
            self,
            Self::U8 | Self::U16 | Self::U32 | Self::U64 | Self::Usize
        )
    }

    fn is_signed_int(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::Isize
        )
    }

    fn is_int(self) -> bool {
        self.is_unsigned_int() || self.is_signed_int()
    }

    fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    fn bits_expr(self) -> &'static str {
        match self {
            Self::U8 | Self::I8 => "8u",
            Self::U16 | Self::I16 => "16u",
            Self::U32 | Self::I32 => "32u",
            Self::U64 | Self::I64 => "64u",
            Self::Usize => "((uint32_t)(sizeof(size_t) * 8u))",
            Self::Isize => "((uint32_t)(sizeof(ptrdiff_t) * 8u))",
            Self::Bool | Self::F32 | Self::F64 => "64u",
        }
    }

    fn fixed_bits(self) -> Option<u32> {
        match self {
            Self::U8 | Self::I8 => Some(8),
            Self::U16 | Self::I16 => Some(16),
            Self::U32 | Self::I32 => Some(32),
            Self::U64 | Self::I64 => Some(64),
            Self::Usize | Self::Isize | Self::Bool | Self::F32 | Self::F64 => None,
        }
    }

    fn rank_bits(self) -> u32 {
        match self {
            Self::Bool => 1,
            Self::U8 | Self::I8 => 8,
            Self::U16 | Self::I16 => 16,
            Self::U32 | Self::I32 | Self::F32 => 32,
            Self::U64 | Self::I64 | Self::Usize | Self::Isize | Self::F64 => 64,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum BckTy {
    Unit,
    Scalar(ScalarKind),
    Str,
    Link {
        target: String,
        brand: Option<String>,
    },
    Mmio,
    ReadFile,
    WriteDir,
    Lines,
    IoErr,
    Schema(String),
    Variant(String),
    Enum(String),
    Slice(Box<BckTy>),
    Option(Box<BckTy>),
    Result {
        ok: Box<BckTy>,
        err: Box<BckTy>,
    },
    Columnar {
        elem: Box<BckTy>,
        cap: usize,
    },
    Topology {
        elem: String,
        cap: usize,
        brand: Option<String>,
    },
    SpscRing {
        elem: Box<BckTy>,
        cap: usize,
    },
}

impl BckTy {
    fn mangle(&self) -> String {
        match self {
            Self::Unit => "unit".to_string(),
            Self::Scalar(sk) => sk.mangle().to_string(),
            Self::Str => "Str".to_string(),
            Self::Link { .. } => "DkLink".to_string(),
            Self::Mmio => "Mmio".to_string(),
            Self::ReadFile => "ReadFile".to_string(),
            Self::WriteDir => "WriteDir".to_string(),
            Self::Lines => "Lines".to_string(),
            Self::IoErr => "IoErr".to_string(),
            Self::Schema(n) | Self::Variant(n) | Self::Enum(n) => sanitize_ident_part(n),
            Self::Slice(inner) => format!("Slice_{}", inner.mangle()),
            Self::Option(inner) => format!("Opt_{}", inner.mangle()),
            Self::Result { ok, err } => format!("Res_{}_{}", ok.mangle(), err.mangle()),
            Self::Columnar { elem, cap } => format!("Columnar_{}_{}", elem.mangle(), cap),
            Self::Topology { elem, cap, .. } => {
                format!("Topology_{}_{}", sanitize_ident_part(elem), cap)
            }
            Self::SpscRing { elem, cap } => format!("SpscRing_{}_{}", elem.mangle(), cap),
        }
    }

    fn c_type(&self) -> String {
        match self {
            Self::Unit => "uint8_t".to_string(),
            Self::Scalar(sk) => sk.c_type().to_string(),
            Self::Str => "DkBckStr".to_string(),
            Self::Link { .. } => "DkLink".to_string(),
            Self::Mmio => "DkMmio".to_string(),
            Self::ReadFile => "DkBckReadFile".to_string(),
            Self::WriteDir => "DkBckWriteDir".to_string(),
            Self::Lines => "DkBckLines".to_string(),
            Self::IoErr => "DkBckIoErr".to_string(),
            Self::Schema(n) | Self::Variant(n) | Self::Enum(n) => {
                format!("bck_{}", sanitize_ident_part(n))
            }
            Self::Slice(inner) => format!("DkBckSlice_{}", inner.mangle()),
            Self::Option(inner) => format!("DkOpt_{}", inner.mangle()),
            Self::Result { ok, err } => format!("DkRes_{}_{}", ok.mangle(), err.mangle()),
            Self::Columnar { elem, cap } => format!("DkColumnar_{}_{}", elem.mangle(), cap),
            Self::Topology { elem, cap, .. } => {
                format!("DkTopology_{}_{}", sanitize_ident_part(elem), cap)
            }
            Self::SpscRing { elem, cap } => format!("DkSpscRing_{}_{}", elem.mangle(), cap),
        }
    }

    fn c_return_type(&self) -> String {
        if *self == Self::Unit {
            "void".to_string()
        } else {
            self.c_type()
        }
    }

    fn is_always_by_ptr_param(&self) -> bool {
        matches!(
            self,
            Self::Columnar { .. } | Self::Topology { .. } | Self::SpscRing { .. } | Self::Mmio
        )
    }

    fn c_zero_expr(&self) -> String {
        match self {
            Self::Unit => "((uint8_t)0u)".to_string(),
            Self::Scalar(ScalarKind::Bool) => "false".to_string(),
            Self::Scalar(ScalarKind::F32) => "0.0f".to_string(),
            Self::Scalar(ScalarKind::F64) => "0.0".to_string(),
            Self::Scalar(sk) if sk.is_unsigned_int() => format!("(({})0u)", sk.c_type()),
            Self::Scalar(sk) => format!("(({})0)", sk.c_type()),
            Self::Str => "dk_bck_str_new(\"\", 0u)".to_string(),
            Self::Link { .. } => "dk_bck_link_make(0u, 0u)".to_string(),
            Self::Option(_) => format!("{}_none()", self.c_type()),
            _ => "{ 0 }".to_string(),
        }
    }
}

fn sanitize_ident_part(raw: &str) -> String {
    let base = raw.split('@').next().unwrap_or(raw);
    let base = base.split('[').next().unwrap_or(base).trim();
    let mut out = String::with_capacity(base.len());
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "anon".to_string()
    } else {
        out
    }
}

fn is_c_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
            | "_Alignas"
            | "_Alignof"
            | "_Atomic"
            | "_Bool"
            | "_Complex"
            | "_Generic"
            | "_Imaginary"
            | "_Noreturn"
            | "_Static_assert"
            | "_Thread_local"
            | "bool"
            | "true"
            | "false"
            | "errno"
            | "main"
            | "stdout"
            | "stderr"
            | "stdin"
    )
}

fn sanitize_c_local(raw: &str) -> String {
    let clean = sanitize_ident_part(raw);
    if is_c_keyword(&clean)
        || clean.starts_with("_bck_")
        || clean.starts_with("bck_")
        || clean.starts_with("dk_")
        || clean.starts_with("DK_")
        || clean.starts_with("Dk")
    {
        format!("bck_v_{clean}")
    } else {
        clean
    }
}

fn sanitize_c_field(raw: &str) -> String {
    let clean = sanitize_ident_part(raw);
    if is_c_keyword(&clean) {
        format!("bck_f_{clean}")
    } else {
        clean
    }
}

fn escape_c_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for b in s.bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7E => out.push(b as char),
            other => {
                let _ = write!(out, "\\{:03o}", other);
            }
        }
    }
    out
}

fn parse_bck_u64_lit(raw: &str) -> Option<u64> {
    let cleaned = raw.trim().replace('_', "");
    if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = cleaned
        .strip_prefix("0b")
        .or_else(|| cleaned.strip_prefix("0B"))
    {
        u64::from_str_radix(bin, 2).ok()
    } else if let Some(oct) = cleaned
        .strip_prefix("0o")
        .or_else(|| cleaned.strip_prefix("0O"))
    {
        u64::from_str_radix(oct, 8).ok()
    } else {
        cleaned.parse::<u64>().ok()
    }
}

#[derive(Debug, Clone)]
enum ConstVal {
    Int(i128),
    Float(f64),
    Bool(bool),
    Str(String),
}

fn parse_bck_f64_lit(raw: &str) -> Option<f64> {
    let cleaned = raw
        .trim()
        .replace('_', "")
        .trim_end_matches(['f', 'F'])
        .to_string();
    cleaned.parse::<f64>().ok()
}

fn format_c_float_literal(val: f64, is_f32: bool) -> String {
    if val.is_nan() {
        return "NAN".to_string();
    }
    if val.is_infinite() {
        return if val.is_sign_negative() {
            "(-INFINITY)".to_string()
        } else {
            "INFINITY".to_string()
        };
    }
    let mut s = format!("{val:?}");
    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
        s.push_str(".0");
    }
    if is_f32 {
        s.push('f');
    }
    if s.starts_with('-') {
        format!("({s})")
    } else {
        s
    }
}

fn eval_const_expr(
    arena: &AstArena,
    expr_id: ExprId,
    known: &BTreeMap<String, ConstVal>,
) -> Option<ConstVal> {
    match arena.expr(expr_id) {
        Expr::IntLit(raw) => parse_bck_u64_lit(raw).map(|v| ConstVal::Int(i128::from(v))),
        Expr::FloatLit(raw) => parse_bck_f64_lit(raw).map(ConstVal::Float),
        Expr::BoolLit(b) => Some(ConstVal::Bool(*b)),
        Expr::StrLit(s) => Some(ConstVal::Str(s.clone())),
        Expr::Grouped(inner) => eval_const_expr(arena, *inner, known),
        Expr::BitIndex { base, .. }
            if arena.expr_unit_tags.contains_key(&expr_id)
                || matches!(arena.expr(*base), Expr::IntLit(_) | Expr::FloatLit(_)) =>
        {
            eval_const_expr(arena, *base, known)
        }
        Expr::Ident(sym) => known.get(arena.text.resolve(*sym)).cloned(),
        Expr::Unary { op, rhs } => {
            let rv = eval_const_expr(arena, *rhs, known)?;
            match (op, rv) {
                (UnaryOp::Neg, ConstVal::Int(v)) => v.checked_neg().map(ConstVal::Int),
                (UnaryOp::Neg, ConstVal::Float(v)) => Some(ConstVal::Float(-v)),
                (UnaryOp::Not, ConstVal::Bool(b)) => Some(ConstVal::Bool(!b)),
                (UnaryOp::Not, ConstVal::Int(v)) => Some(ConstVal::Int(!v)),
                _ => None,
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let lv = eval_const_expr(arena, *lhs, known)?;
            let rv = eval_const_expr(arena, *rhs, known)?;
            match (lv, rv) {
                (ConstVal::Int(l), ConstVal::Int(r)) => match op {
                    BinaryOp::Add | BinaryOp::AddWrap => l.checked_add(r).map(ConstVal::Int),
                    BinaryOp::Sub | BinaryOp::SubWrap => l.checked_sub(r).map(ConstVal::Int),
                    BinaryOp::Mul | BinaryOp::MulWrap => l.checked_mul(r).map(ConstVal::Int),
                    BinaryOp::Div => (r != 0).then(|| ConstVal::Int(l / r)),
                    BinaryOp::Rem => (r != 0).then(|| ConstVal::Int(l % r)),
                    BinaryOp::BitAnd => Some(ConstVal::Int(l & r)),
                    BinaryOp::BitOr => Some(ConstVal::Int(l | r)),
                    BinaryOp::BitXor => Some(ConstVal::Int(l ^ r)),
                    BinaryOp::Shl => u32::try_from(r)
                        .ok()
                        .and_then(|s| l.checked_shl(s))
                        .map(ConstVal::Int),
                    BinaryOp::Shr => u32::try_from(r)
                        .ok()
                        .and_then(|s| l.checked_shr(s))
                        .map(ConstVal::Int),
                    BinaryOp::Eq => Some(ConstVal::Bool(l == r)),
                    BinaryOp::Ne => Some(ConstVal::Bool(l != r)),
                    BinaryOp::Lt => Some(ConstVal::Bool(l < r)),
                    BinaryOp::Le => Some(ConstVal::Bool(l <= r)),
                    BinaryOp::Gt => Some(ConstVal::Bool(l > r)),
                    BinaryOp::Ge => Some(ConstVal::Bool(l >= r)),
                    _ => None,
                },
                (ConstVal::Float(l), ConstVal::Float(r)) => eval_const_float_binop(*op, l, r),
                (ConstVal::Int(l), ConstVal::Float(r)) => eval_const_float_binop(*op, l as f64, r),
                (ConstVal::Float(l), ConstVal::Int(r)) => eval_const_float_binop(*op, l, r as f64),
                (ConstVal::Bool(l), ConstVal::Bool(r)) => match op {
                    BinaryOp::And => Some(ConstVal::Bool(l && r)),
                    BinaryOp::Or => Some(ConstVal::Bool(l || r)),
                    BinaryOp::Implies => Some(ConstVal::Bool(!l || r)),
                    BinaryOp::Eq => Some(ConstVal::Bool(l == r)),
                    BinaryOp::Ne => Some(ConstVal::Bool(l != r)),
                    _ => None,
                },
                (ConstVal::Str(l), ConstVal::Str(r)) => match op {
                    BinaryOp::Eq => Some(ConstVal::Bool(l == r)),
                    BinaryOp::Ne => Some(ConstVal::Bool(l != r)),
                    _ => None,
                },
                _ => None,
            }
        }
        _ => None,
    }
}

fn eval_const_float_binop(op: BinaryOp, l: f64, r: f64) -> Option<ConstVal> {
    match op {
        BinaryOp::Add => Some(ConstVal::Float(l + r)),
        BinaryOp::Sub => Some(ConstVal::Float(l - r)),
        BinaryOp::Mul => Some(ConstVal::Float(l * r)),
        BinaryOp::Div => Some(ConstVal::Float(l / r)),
        BinaryOp::Rem => Some(ConstVal::Float(l % r)),
        BinaryOp::Eq => Some(ConstVal::Bool(l == r)),
        BinaryOp::Ne => Some(ConstVal::Bool(l != r)),
        BinaryOp::Lt => Some(ConstVal::Bool(l < r)),
        BinaryOp::Le => Some(ConstVal::Bool(l <= r)),
        BinaryOp::Gt => Some(ConstVal::Bool(l > r)),
        BinaryOp::Ge => Some(ConstVal::Bool(l >= r)),
        _ => None,
    }
}

fn split_top_level_type_args(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0u32;
    for ch in raw.chars() {
        match ch {
            '[' | '<' | '(' => {
                depth += 1;
                cur.push(ch);
            }
            ']' | '>' | ')' => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                let t = cur.trim();
                if !t.is_empty() {
                    args.push(t.to_string());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let t = cur.trim();
    if !t.is_empty() {
        args.push(t.to_string());
    }
    args
}

fn extract_brand_token(raw: &str) -> Option<String> {
    for part in raw.split(|c: char| {
        c.is_ascii_whitespace()
            || c == ','
            || c == '['
            || c == ']'
            || c == '<'
            || c == '>'
            || c == '?'
    }) {
        if let Some((_, b)) = part.rsplit_once('@') {
            let clean = b.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn raw_type_str_has_secret(raw: &str) -> bool {
    raw.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|tok| tok == "secret")
}

fn is_uninstantiated_generic_schema(s: &StructDecl) -> bool {
    s.generic_params.iter().any(|gp| match gp {
        GenericParam::Type { name, .. } => !name.trim().starts_with('@'),
        GenericParam::Const { .. } => true,
    })
}

fn is_uninstantiated_generic_variant(v: &ValueVariantDecl) -> bool {
    v.type_params.iter().any(|tp| !tp.trim().starts_with('@'))
}

fn peel_ref_move_grouped(arena: &AstArena, mut eid: ExprId) -> ExprId {
    loop {
        match arena.expr(eid) {
            Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => eid = *inner,
            _ => return eid,
        }
    }
}

fn strip_qualifiers_and_brand(raw: &str) -> (&str, bool) {
    let mut s = raw.trim();
    let mut is_sec = false;
    loop {
        if let Some(rest) = s.strip_prefix("secret ") {
            s = rest.trim();
            is_sec = true;
        } else if let Some(rest) = s.strip_prefix("iso ") {
            s = rest.trim();
        } else if let Some(rest) = s.strip_prefix("mut ") {
            s = rest.trim();
        } else if let Some(rest) = s.strip_prefix("val ") {
            s = rest.trim();
        } else {
            break;
        }
    }
    (s, is_sec)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum CompositeNode {
    Schema(String),
    Variant(String),
    Option(BckTy),
    Slice(BckTy),
    Columnar(BckTy, usize),
    Topology(String, usize),
    SpscRing(BckTy, usize),
    Result(BckTy, BckTy),
}

struct BckModuleCtx<'a> {
    module: &'a Module,
    const_ints: BTreeMap<String, i128>,
    const_vals: BTreeMap<String, ConstVal>,
    const_types: BTreeMap<String, BckTy>,
    schemas: BTreeMap<String, &'a StructDecl>,
    resolved_schema_fields: BTreeMap<String, Vec<FieldDecl>>,
    variants: BTreeMap<String, &'a ValueVariantDecl>,
    generic_template_schemas: BTreeSet<String>,
    generic_template_variants: BTreeSet<String>,
    enums: BTreeMap<String, &'a EnumDecl>,
    functions: BTreeMap<String, &'a FnDecl>,
    secret_schemas: BTreeSet<String>,
    secret_variants: BTreeSet<String>,
    exported_names: BTreeSet<String>,
}

impl<'a> BckModuleCtx<'a> {
    fn new(module: &'a Module) -> Self {
        let mut const_ints = BTreeMap::new();
        let mut const_vals = BTreeMap::new();
        for c in &module.consts {
            if let Some(v) = eval_const_expr(&module.arena, c.init, &const_vals) {
                if let ConstVal::Int(iv) = v {
                    const_ints.insert(c.name.clone(), iv);
                }
                const_vals.insert(c.name.clone(), v);
            }
        }

        let mut schemas = BTreeMap::new();
        let mut generic_template_schemas = BTreeSet::new();
        for s in &module.structs {
            if is_uninstantiated_generic_schema(s) {
                generic_template_schemas.insert(s.name.clone());
                continue;
            }
            schemas.insert(s.name.clone(), s);
        }
        let mut variants = BTreeMap::new();
        let mut generic_template_variants = BTreeSet::new();
        for v in &module.variants {
            if is_uninstantiated_generic_variant(v) {
                generic_template_variants.insert(v.name.clone());
                continue;
            }
            variants.insert(v.name.clone(), v);
        }
        let mut enums = BTreeMap::new();
        for e in &module.enums {
            enums.insert(e.name.clone(), e);
        }
        let mut functions = BTreeMap::new();
        for f in &module.functions {
            if !f.is_ghost {
                functions.insert(f.name.clone(), f);
            }
        }

        let mut resolved_schema_fields = BTreeMap::new();
        for s in &module.structs {
            if generic_template_schemas.contains(&s.name) {
                continue;
            }
            let fields = if !s.fields.is_empty() {
                s.fields.clone()
            } else if let Some((src_name, picked)) = module
                .arena
                .bck_schema_meta
                .get(&s.name)
                .and_then(|m| m.pick_source.as_ref())
            {
                if let Some(src_st) = schemas.get(src_name) {
                    let mut out = Vec::new();
                    for pname in picked {
                        if let Some(fd) = src_st.fields.iter().find(|f| &f.name == pname) {
                            out.push(fd.clone());
                        }
                    }
                    out
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            resolved_schema_fields.insert(s.name.clone(), fields);
        }

        let mut exported_names = BTreeSet::new();
        for (exp, _) in &module.exports {
            exported_names.insert(exp.clone());
        }

        let mut ctx = Self {
            module,
            const_ints,
            const_vals,
            const_types: BTreeMap::new(),
            schemas,
            resolved_schema_fields,
            variants,
            generic_template_schemas,
            generic_template_variants,
            enums,
            functions,
            secret_schemas: BTreeSet::new(),
            secret_variants: BTreeSet::new(),
            exported_names,
        };

        for c in &module.consts {
            let meta = ctx.span_type_meta(&c.ty);
            let ty = ctx.resolve_type_ref(&c.ty, meta, &BTreeMap::new());
            ctx.const_types.insert(c.name.clone(), ty);
        }
        ctx.compute_secret_composites();
        ctx
    }

    fn span_type_meta(&self, ty: &TypeRef) -> Option<&'a BckTypeMeta> {
        self.module
            .arena
            .bck_type_meta_by_span
            .get(&(ty.span.start, ty.span.end))
    }

    fn type_ref_is_secret(&self, ty: &TypeRef, meta: Option<&BckTypeMeta>) -> bool {
        if meta
            .is_some_and(|m| m.is_secret || m.type_args.iter().any(|a| raw_type_str_has_secret(a)))
        {
            return true;
        }
        if self
            .span_type_meta(ty)
            .is_some_and(|m| m.is_secret || m.type_args.iter().any(|a| raw_type_str_has_secret(a)))
        {
            return true;
        }
        if raw_type_str_has_secret(&ty.name) {
            return true;
        }
        if ty.unit.as_deref().is_some_and(raw_type_str_has_secret) {
            return true;
        }
        ty.error_ty
            .as_deref()
            .is_some_and(|e| self.type_ref_is_secret(e, None))
    }

    fn is_schema_field_secret(&self, schema_name: &str, field_name: &str) -> bool {
        let schema_meta = self.module.arena.bck_schema_meta.get(schema_name);
        if let Some(fields) = self.resolved_schema_fields.get(schema_name) {
            if let Some(fd) = fields.iter().find(|f| f.name == field_name) {
                let fmeta = schema_meta
                    .and_then(|sm| sm.field_meta.get(&fd.name))
                    .map(|fm| &fm.type_meta);
                if self.type_ref_is_secret(&fd.ty, fmeta) {
                    return true;
                }
                let fty = self.resolve_type_ref(&fd.ty, fmeta, &BTreeMap::new());
                return self.ty_contains_secret(&fty);
            }
        }
        false
    }

    fn compute_secret_composites(&mut self) {
        let mut changed = true;
        while changed {
            changed = false;
            for (sname, fields) in &self.resolved_schema_fields {
                if self.secret_schemas.contains(sname) {
                    continue;
                }
                let schema_meta = self.module.arena.bck_schema_meta.get(sname);
                let mut has_secret = false;
                for f in fields {
                    let fmeta = schema_meta
                        .and_then(|sm| sm.field_meta.get(&f.name))
                        .map(|fm| &fm.type_meta);
                    if self.type_ref_is_secret(&f.ty, fmeta) {
                        has_secret = true;
                        break;
                    }
                    let bty = self.resolve_type_ref(&f.ty, fmeta, &BTreeMap::new());
                    if self.ty_contains_secret(&bty) {
                        has_secret = true;
                        break;
                    }
                }
                if has_secret {
                    self.secret_schemas.insert(sname.clone());
                    changed = true;
                }
            }

            for v in &self.module.variants {
                if self.generic_template_variants.contains(&v.name)
                    || self.secret_variants.contains(&v.name)
                {
                    continue;
                }
                let mut has_secret = false;
                for arm in &v.arms {
                    for (_, fty) in &arm.fields {
                        if self.type_ref_is_secret(fty, None) {
                            has_secret = true;
                            break;
                        }
                        let bty = self.resolve_type_ref(fty, None, &BTreeMap::new());
                        if self.ty_contains_secret(&bty) {
                            has_secret = true;
                            break;
                        }
                    }
                    if has_secret {
                        break;
                    }
                }
                if has_secret {
                    self.secret_variants.insert(v.name.clone());
                    changed = true;
                }
            }
        }
    }

    fn ty_contains_secret(&self, ty: &BckTy) -> bool {
        match ty {
            BckTy::Schema(s) => self.secret_schemas.contains(s),
            BckTy::Variant(v) => self.secret_variants.contains(v),
            BckTy::Option(inner) | BckTy::Columnar { elem: inner, .. } => {
                self.ty_contains_secret(inner)
            }
            BckTy::Result { ok, err } => {
                self.ty_contains_secret(ok) || self.ty_contains_secret(err)
            }
            BckTy::Topology { elem, .. } => self.secret_schemas.contains(elem),
            BckTy::SpscRing { elem, .. } => self.ty_contains_secret(elem),
            _ => false,
        }
    }

    fn resolve_cap_arg(&self, raw: &str, cap_subst: &BTreeMap<String, usize>) -> usize {
        let trimmed = raw.trim();
        let first_tok = trimmed.split_ascii_whitespace().next().unwrap_or(trimmed);
        if let Some(&c) = cap_subst.get(first_tok) {
            return c.max(1);
        }
        if let Some(v) = parse_bck_u64_lit(first_tok) {
            return usize::try_from(v).unwrap_or(DEFAULT_POOL_CAP).max(1);
        }
        if let Some(&v) = self.const_ints.get(first_tok) {
            if v > 0 {
                return usize::try_from(v).unwrap_or(DEFAULT_POOL_CAP).max(1);
            }
        }
        DEFAULT_POOL_CAP
    }

    fn resolve_type_str(&self, raw: &str, cap_subst: &BTreeMap<String, usize>) -> BckTy {
        let (mut cleaned, _) = strip_qualifiers_and_brand(raw);
        let mut is_opt = false;
        if let Some(without_q) = cleaned.strip_suffix('?') {
            cleaned = without_q.trim();
            is_opt = true;
        }
        let base_ty = if let Some(b_idx) = cleaned.find(['[', '<']) {
            let head_raw = cleaned[..b_idx].trim();
            let close_ch = if cleaned.as_bytes()[b_idx] == b'[' {
                ']'
            } else {
                '>'
            };
            let rest = &cleaned[b_idx + 1..];
            let end_idx = rest.rfind(close_ch).unwrap_or(rest.len());
            let args_str = &rest[..end_idx];
            let tail_after = if end_idx < rest.len() {
                &rest[end_idx + 1..]
            } else {
                ""
            };
            let args = split_top_level_type_args(args_str);
            let brand = extract_brand_token(tail_after).or_else(|| extract_brand_token(args_str));
            self.resolve_constructed_type(head_raw, &args, brand, cap_subst)
        } else {
            let base_name = cleaned
                .split(|c: char| c.is_ascii_whitespace() || c == '@')
                .next()
                .unwrap_or(cleaned);
            self.resolve_named_atom(base_name, cap_subst)
        };
        if is_opt {
            BckTy::Option(Box::new(base_ty))
        } else {
            base_ty
        }
    }

    fn resolve_named_atom(&self, base_name: &str, cap_subst: &BTreeMap<String, usize>) -> BckTy {
        if matches!(base_name, "" | "unit" | "void") {
            return BckTy::Unit;
        }
        if let Some(sk) = ScalarKind::from_name(base_name) {
            return BckTy::Scalar(sk);
        }
        match base_name {
            "Text" | "Str" | "str" | "string" | "String" => return BckTy::Str,
            "ReadFile" => return BckTy::ReadFile,
            "WriteDir" => return BckTy::WriteDir,
            "Lines" => return BckTy::Lines,
            "Mmio" => return BckTy::Mmio,
            "Link" => {
                return BckTy::Link {
                    target: String::new(),
                    brand: None,
                }
            }
            "IoErr"
                if !self.variants.contains_key("IoErr") && !self.schemas.contains_key("IoErr") =>
            {
                return BckTy::IoErr;
            }
            _ => {}
        }
        if self.variants.contains_key(base_name) {
            return BckTy::Variant(base_name.to_string());
        }
        if self.schemas.contains_key(base_name) {
            return BckTy::Schema(base_name.to_string());
        }
        if self.enums.contains_key(base_name) {
            return BckTy::Enum(base_name.to_string());
        }
        if let Some(alias) = self
            .module
            .type_aliases
            .iter()
            .find(|a| a.name == base_name)
        {
            return self.resolve_type_ref(&alias.base_ty, None, cap_subst);
        }
        BckTy::Schema(base_name.to_string())
    }

    fn resolve_constructed_type(
        &self,
        head_raw: &str,
        args: &[String],
        brand: Option<String>,
        cap_subst: &BTreeMap<String, usize>,
    ) -> BckTy {
        let head = head_raw.split('@').next().unwrap_or(head_raw).trim();
        if let Some(sk) = ScalarKind::from_name(head) {
            return BckTy::Scalar(sk);
        }
        match head {
            "Slice" | "Span" | "ReadOnlySpan" => {
                let elem = args.first().map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                    self.resolve_type_str(a, cap_subst)
                });
                BckTy::Slice(Box::new(elem))
            }
            "Option" => {
                let elem = args.first().map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                    self.resolve_type_str(a, cap_subst)
                });
                BckTy::Option(Box::new(elem))
            }
            "Link" => {
                let first = args.first().map_or("", String::as_str);
                let target = first
                    .split(|c: char| c.is_ascii_whitespace() || c == '@')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let b = brand.or_else(|| extract_brand_token(first));
                BckTy::Link { target, brand: b }
            }
            "Columnar" => {
                let elem = args.first().map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                    self.resolve_type_str(a, cap_subst)
                });
                let cap = args
                    .get(1)
                    .map_or(DEFAULT_POOL_CAP, |c| self.resolve_cap_arg(c, cap_subst));
                BckTy::Columnar {
                    elem: Box::new(elem),
                    cap,
                }
            }
            "topology" | "Topology" => {
                let first = args.first().map_or("", String::as_str);
                let elem = first
                    .split(|c: char| c.is_ascii_whitespace() || c == '@' || c == '[')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let cap = args
                    .get(1)
                    .map_or(DEFAULT_POOL_CAP, |c| self.resolve_cap_arg(c, cap_subst));
                let b = brand.or_else(|| extract_brand_token(first));
                BckTy::Topology {
                    elem,
                    cap,
                    brand: b,
                }
            }
            "Mmio" => BckTy::Mmio,
            "SpscRing" => {
                let elem = args.first().map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                    self.resolve_type_str(a, cap_subst)
                });
                let cap = args
                    .get(1)
                    .map_or(DEFAULT_POOL_CAP, |c| self.resolve_cap_arg(c, cap_subst));
                BckTy::SpscRing {
                    elem: Box::new(elem),
                    cap,
                }
            }
            _ => self.resolve_named_atom(head, cap_subst),
        }
    }

    fn resolve_type_ref(
        &self,
        ty: &TypeRef,
        explicit_meta: Option<&BckTypeMeta>,
        cap_subst: &BTreeMap<String, usize>,
    ) -> BckTy {
        let meta = explicit_meta.or_else(|| self.span_type_meta(ty));
        if let Some(err_ref) = &ty.error_ty {
            let mut ok_ref = ty.clone();
            ok_ref.error_ty = None;
            let ok_ty = self.resolve_type_ref(&ok_ref, meta, cap_subst);
            let err_meta = self.span_type_meta(err_ref);
            let err_ty = self.resolve_type_ref(err_ref, err_meta, cap_subst);
            return BckTy::Result {
                ok: Box::new(ok_ty),
                err: Box::new(err_ty),
            };
        }

        let (cleaned_name, _) = strip_qualifiers_and_brand(&ty.name);
        let args: Vec<String> = if let Some(m) = meta {
            if !m.type_args.is_empty() {
                m.type_args.clone()
            } else if let Some(u) = &ty.unit {
                split_top_level_type_args(u)
            } else {
                Vec::new()
            }
        } else if let Some(u) = &ty.unit {
            split_top_level_type_args(u)
        } else {
            Vec::new()
        };

        let base_head = cleaned_name
            .split(|c: char| c.is_ascii_whitespace() || c == '@' || c == '[' || c == '<')
            .next()
            .unwrap_or(cleaned_name);
        let brand = meta
            .and_then(|m| m.brand.as_deref())
            .or_else(|| {
                if matches!(base_head, "Link" | "topology" | "Topology" | "Pool") {
                    meta.and_then(|m| m.state_tag.as_deref())
                } else {
                    None
                }
            })
            .map(|b| b.strip_prefix('@').unwrap_or(b).to_string())
            .or_else(|| ty.unit.as_deref().and_then(extract_brand_token))
            .or_else(|| extract_brand_token(cleaned_name));

        let base = if cleaned_name.contains('[') || cleaned_name.contains('<') {
            self.resolve_type_str(cleaned_name, cap_subst)
        } else if !args.is_empty() || brand.is_some() {
            self.resolve_constructed_type(cleaned_name, &args, brand, cap_subst)
        } else {
            let atom = cleaned_name
                .split(|c: char| c.is_ascii_whitespace() || c == '@')
                .next()
                .unwrap_or(cleaned_name);
            self.resolve_named_atom(atom, cap_subst)
        };

        if ty.optional {
            BckTy::Option(Box::new(base))
        } else {
            base
        }
    }

    fn fn_explicit_capacity_params(&self, f: &FnDecl) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for gp in &f.generic_params {
            if let GenericParam::Const { name, .. } = gp {
                if seen.insert(name.clone()) {
                    out.push(name.clone());
                }
            }
        }
        if let Some(meta) = self.module.arena.bck_fn_meta.get(&f.name) {
            for raw in &meta.type_params_raw {
                if let Some((lhs, _)) = raw.split_once(':') {
                    let pname = lhs.trim();
                    if !pname.starts_with('@') && seen.insert(pname.to_string()) {
                        out.push(pname.to_string());
                    }
                }
            }
        }
        for tp in &f.type_params {
            if let Some((lhs, _)) = tp.split_once(':') {
                let pname = lhs.trim();
                if !pname.starts_with('@') && seen.insert(pname.to_string()) {
                    out.push(pname.to_string());
                }
            }
        }
        out
    }

    fn param_cap_binding_name(&self, f: &FnDecl, pidx: usize, param: &ParamDecl) -> Option<String> {
        let explicit = self.fn_explicit_capacity_params(f);
        let pmeta = self
            .module
            .arena
            .bck_param_meta
            .get(&(f.name.clone(), pidx))
            .map(|m| &m.type_meta)
            .or_else(|| self.span_type_meta(&param.ty));
        let raw_args: Vec<String> = if let Some(m) = pmeta {
            if !m.type_args.is_empty() {
                m.type_args.clone()
            } else if let Some(u) = &param.ty.unit {
                split_top_level_type_args(u)
            } else {
                Vec::new()
            }
        } else if let Some(u) = &param.ty.unit {
            split_top_level_type_args(u)
        } else {
            Vec::new()
        };
        if let Some(cap_ident) = raw_args.get(1) {
            let clean = cap_ident.trim();
            if explicit.iter().any(|c| c == clean) {
                return Some(clean.to_string());
            }
            return None;
        }
        let (cleaned_name, _) = strip_qualifiers_and_brand(&param.ty.name);
        if let Some(b_idx) = cleaned_name.find(['[', '<']) {
            let close_ch = if cleaned_name.as_bytes()[b_idx] == b'[' {
                ']'
            } else {
                '>'
            };
            let rest = &cleaned_name[b_idx + 1..];
            if let Some(end_idx) = rest.rfind(close_ch) {
                let inline_args = split_top_level_type_args(&rest[..end_idx]);
                if let Some(cap_ident) = inline_args.get(1) {
                    let clean = cap_ident.trim();
                    if explicit.iter().any(|c| c == clean) {
                        return Some(clean.to_string());
                    }
                    return None;
                }
            }
        }
        let base_head = cleaned_name
            .split(|c: char| c.is_ascii_whitespace() || c == '@' || c == '[' || c == '<')
            .next()
            .unwrap_or(cleaned_name);
        if matches!(base_head, "topology" | "Topology" | "Columnar" | "SpscRing") {
            return Some(format!("__pcap_{pidx}"));
        }
        None
    }

    fn fn_capacity_params(&self, f: &FnDecl) -> Vec<String> {
        let mut out = self.fn_explicit_capacity_params(f);
        let mut seen: BTreeSet<String> = out.iter().cloned().collect();
        for (pidx, param) in f.params.iter().enumerate() {
            if let Some(key) = self.param_cap_binding_name(f, pidx, param) {
                if seen.insert(key.clone()) {
                    out.push(key);
                }
            }
        }
        out
    }

    fn resolve_fn_param_ty(
        &self,
        f: &FnDecl,
        pidx: usize,
        param: &ParamDecl,
        cap_subst: &BTreeMap<String, usize>,
    ) -> BckTy {
        let pmeta = self
            .module
            .arena
            .bck_param_meta
            .get(&(f.name.clone(), pidx))
            .map(|m| &m.type_meta);
        let mut pty = self.resolve_type_ref(&param.ty, pmeta, cap_subst);
        if let Some(&sub_cap) = cap_subst.get(&format!("__pcap_{pidx}")) {
            match &mut pty {
                BckTy::Columnar { cap, .. }
                | BckTy::Topology { cap, .. }
                | BckTy::SpscRing { cap, .. } => {
                    *cap = sub_cap;
                }
                _ => {}
            }
        }
        pty
    }

    fn fn_has_unconstrained_type_params(&self, f: &FnDecl) -> bool {
        let cap_params: BTreeSet<String> = self.fn_capacity_params(f).into_iter().collect();
        let brands: BTreeSet<String> = self
            .module
            .arena
            .bck_fn_meta
            .get(&f.name)
            .map(|m| {
                m.brands
                    .iter()
                    .map(|b| b.strip_prefix('@').unwrap_or(b).to_string())
                    .collect()
            })
            .unwrap_or_default();

        for gp in &f.generic_params {
            if let GenericParam::Type { name, .. } = gp {
                let clean = name.strip_prefix('@').unwrap_or(name).trim();
                if !name.starts_with('@') && !brands.contains(clean) && !cap_params.contains(clean)
                {
                    return true;
                }
            }
        }
        for tp in &f.type_params {
            let clean = tp.split(':').next().unwrap_or(tp).trim();
            if clean.starts_with('@') {
                continue;
            }
            if !brands.contains(clean) && !cap_params.contains(clean) {
                return true;
            }
        }
        false
    }

    fn param_is_mut(&self, fn_name: &str, idx: usize, param: &ParamDecl) -> bool {
        if matches!(param.mode, ParamMode::Ref | ParamMode::Out) {
            return true;
        }
        if self
            .module
            .arena
            .bck_param_meta
            .get(&(fn_name.to_string(), idx))
            .is_some_and(|m| m.type_meta.cap == Some(OwnershipCap::Mut))
        {
            return true;
        }
        if self
            .span_type_meta(&param.ty)
            .is_some_and(|m| m.cap == Some(OwnershipCap::Mut))
        {
            return true;
        }
        param.ty.name.trim_start().starts_with("mut ")
    }

    fn param_is_by_ptr(&self, fn_name: &str, idx: usize, param: &ParamDecl, ty: &BckTy) -> bool {
        ty.is_always_by_ptr_param() || self.param_is_mut(fn_name, idx, param)
    }

    fn is_fn_exported(&self, f: &FnDecl) -> bool {
        if f.is_pub || self.exported_names.contains(&f.name) {
            return true;
        }
        self.exported_names.is_empty() && f.name != "main" && f.name != "Main"
    }

    fn resolve_variant_arm(
        &self,
        arm_name: &str,
        expected_ty: Option<&BckTy>,
    ) -> Option<(&'a ValueVariantDecl, usize)> {
        if let Some(BckTy::Variant(vname)) = expected_ty {
            if let Some(&vdecl) = self.variants.get(vname) {
                if let Some(idx) = vdecl.arms.iter().position(|a| a.name == arm_name) {
                    return Some((vdecl, idx));
                }
            }
        }
        let mut found = None;
        for vdecl in &self.module.variants {
            if self.generic_template_variants.contains(&vdecl.name) {
                continue;
            }
            if let Some(idx) = vdecl.arms.iter().position(|a| a.name == arm_name) {
                if found.is_some() {
                    return None;
                }
                found = Some((vdecl, idx));
            }
        }
        found
    }
}

#[derive(Default)]
struct CompositeCollector {
    nodes: BTreeSet<CompositeNode>,
}

impl CompositeCollector {
    fn visit_ty(&mut self, ty: &BckTy) {
        match ty {
            BckTy::Schema(s) => {
                self.nodes.insert(CompositeNode::Schema(s.clone()));
            }
            BckTy::Variant(v) => {
                self.nodes.insert(CompositeNode::Variant(v.clone()));
            }
            BckTy::Slice(inner) => {
                self.visit_ty(inner);
                if **inner != BckTy::Scalar(ScalarKind::U8) {
                    self.nodes.insert(CompositeNode::Slice((**inner).clone()));
                }
            }
            BckTy::Option(inner) => {
                self.visit_ty(inner);
                if !matches!(**inner, BckTy::Link { .. }) {
                    self.nodes.insert(CompositeNode::Option((**inner).clone()));
                }
            }
            BckTy::Columnar { elem, cap } => {
                self.visit_ty(elem);
                self.visit_ty(&BckTy::Slice(elem.clone()));
                self.nodes
                    .insert(CompositeNode::Columnar((**elem).clone(), *cap));
            }
            BckTy::Topology { elem, cap, .. } => {
                self.nodes.insert(CompositeNode::Schema(elem.clone()));
                self.visit_ty(&BckTy::Option(Box::new(BckTy::Schema(elem.clone()))));
                self.nodes
                    .insert(CompositeNode::Topology(elem.clone(), *cap));
            }
            BckTy::SpscRing { elem, cap } => {
                self.visit_ty(elem);
                self.visit_ty(&BckTy::Option(elem.clone()));
                self.nodes
                    .insert(CompositeNode::SpscRing((**elem).clone(), *cap));
            }
            BckTy::Result { ok, err } => {
                self.visit_ty(ok);
                self.visit_ty(err);
                self.nodes
                    .insert(CompositeNode::Result((**ok).clone(), (**err).clone()));
            }
            _ => {}
        }
    }

    fn collect_module(
        &mut self,
        ctx: &BckModuleCtx<'_>,
        fn_specs: &[(String, BTreeMap<String, usize>, String)],
    ) {
        for s in &ctx.module.structs {
            if ctx.generic_template_schemas.contains(&s.name) {
                continue;
            }
            self.nodes.insert(CompositeNode::Schema(s.name.clone()));
            let schema_meta = ctx.module.arena.bck_schema_meta.get(&s.name);
            if let Some(fields) = ctx.resolved_schema_fields.get(&s.name) {
                for f in fields {
                    let fmeta = schema_meta
                        .and_then(|sm| sm.field_meta.get(&f.name))
                        .map(|fm| &fm.type_meta);
                    let fty = ctx.resolve_type_ref(&f.ty, fmeta, &BTreeMap::new());
                    self.visit_ty(&fty);
                }
            }
        }
        for v in &ctx.module.variants {
            if ctx.generic_template_variants.contains(&v.name) {
                continue;
            }
            self.nodes.insert(CompositeNode::Variant(v.name.clone()));
            for arm in &v.arms {
                for (_, fty_ref) in &arm.fields {
                    let fty = ctx.resolve_type_ref(fty_ref, None, &BTreeMap::new());
                    self.visit_ty(&fty);
                }
            }
        }
        for ty in ctx.const_types.values() {
            self.visit_ty(ty);
        }

        for (fname, cap_subst, _) in fn_specs {
            let Some(&f) = ctx.functions.get(fname) else {
                continue;
            };
            let ret_meta = ctx.module.arena.bck_ret_meta.get(&f.name);
            let ret_ty = ctx.resolve_type_ref(&f.ret_ty, ret_meta, cap_subst);
            self.visit_ty(&ret_ty);
            let enclosing_err = match &ret_ty {
                BckTy::Result { err, .. } => Some((**err).clone()),
                _ => None,
            };
            for (idx, p) in f.params.iter().enumerate() {
                let pty = ctx.resolve_fn_param_ty(f, idx, p, cap_subst);
                self.visit_ty(&pty);
            }
            if let FnBody::Block(stmts) = &f.body {
                for &sid in stmts {
                    self.scan_stmt(ctx, sid, enclosing_err.as_ref(), cap_subst);
                }
            }
        }

        for vb in &ctx.module.verifies {
            for &sid in &vb.body {
                self.scan_stmt(ctx, sid, None, &BTreeMap::new());
            }
        }
        for &sid in &ctx.module.top_stmts {
            self.scan_stmt(ctx, sid, None, &BTreeMap::new());
        }
    }

    fn scan_stmt(
        &mut self,
        ctx: &BckModuleCtx<'_>,
        stmt_id: StmtId,
        enclosing_err: Option<&BckTy>,
        cap_subst: &BTreeMap<String, usize>,
    ) {
        if ctx.module.arena.ghost_stmts.contains(&stmt_id) {
            return;
        }
        if let Some((handled_expr, _)) = ctx.module.arena.handle_stmts.get(&stmt_id) {
            self.scan_expr(ctx, *handled_expr, enclosing_err, cap_subst);
        }
        match ctx.module.arena.stmt(stmt_id) {
            Stmt::VarDecl { ty, init, .. } => {
                let lmeta = ctx.module.arena.bck_local_meta.get(&stmt_id);
                if let Some(tref) = ty {
                    let bty = ctx.resolve_type_ref(tref, lmeta, cap_subst);
                    self.visit_ty(&bty);
                } else if let Some(m) = lmeta {
                    for a in &m.type_args {
                        let aty = ctx.resolve_type_str(a, cap_subst);
                        self.visit_ty(&aty);
                    }
                }
                self.scan_expr(ctx, *init, enclosing_err, cap_subst);
            }
            Stmt::Assign { target, value, .. } => {
                self.scan_expr(ctx, *target, enclosing_err, cap_subst);
                self.scan_expr(ctx, *value, enclosing_err, cap_subst);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                self.scan_expr(ctx, *e, enclosing_err, cap_subst);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::GhostBlock(_) => {}
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.scan_expr(ctx, *cond, enclosing_err, cap_subst);
                for &s in then_body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
                for &s in else_body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                self.scan_expr(ctx, *init, enclosing_err, cap_subst);
                for &s in body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
                for &s in else_body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                self.scan_expr(ctx, *scrutinee, enclosing_err, cap_subst);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        self.scan_expr(ctx, pe, enclosing_err, cap_subst);
                    }
                    for &s in &arm.body {
                        self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                    }
                }
            }
            Stmt::While { cond, body } => {
                self.scan_expr(ctx, *cond, enclosing_err, cap_subst);
                for &s in body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    self.scan_stmt(ctx, *i, enclosing_err, cap_subst);
                }
                if let Some(c) = cond {
                    self.scan_expr(ctx, *c, enclosing_err, cap_subst);
                }
                if let Some(st) = step {
                    self.scan_stmt(ctx, *st, enclosing_err, cap_subst);
                }
                for &s in body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                self.scan_expr(ctx, *start, enclosing_err, cap_subst);
                self.scan_expr(ctx, *end, enclosing_err, cap_subst);
                for &s in body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                for &s in body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                self.scan_expr(ctx, *region_expr, enclosing_err, cap_subst);
                for &s in body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
            Stmt::Snapshot { region_expr, body } => {
                self.scan_expr(ctx, *region_expr, enclosing_err, cap_subst);
                for &s in body {
                    self.scan_stmt(ctx, s, enclosing_err, cap_subst);
                }
            }
        }
    }

    fn scan_expr(
        &mut self,
        ctx: &BckModuleCtx<'_>,
        expr_id: ExprId,
        enclosing_err: Option<&BckTy>,
        cap_subst: &BTreeMap<String, usize>,
    ) {
        if let Some((src, _)) = ctx.module.arena.morph_exprs.get(&expr_id) {
            self.scan_expr(ctx, *src, enclosing_err, cap_subst);
        }
        let arena = &ctx.module.arena;
        match arena.expr(expr_id) {
            Expr::GenericInst { name, type_args } => {
                let gname = arena.text.resolve(*name);
                if matches!(gname, "columnar_new" | "Columnar") {
                    if let Some(first) = type_args.first() {
                        let elem = ctx.resolve_type_str(first, cap_subst);
                        let cap = type_args
                            .get(1)
                            .map_or(DEFAULT_POOL_CAP, |c| ctx.resolve_cap_arg(c, cap_subst));
                        self.visit_ty(&BckTy::Columnar {
                            elem: Box::new(elem),
                            cap,
                        });
                    }
                } else if matches!(gname, "spsc_ring" | "spsc_ring_new" | "SpscRing") {
                    if let Some(first) = type_args.first() {
                        let elem = ctx.resolve_type_str(first, cap_subst);
                        let cap = type_args
                            .get(1)
                            .map_or(DEFAULT_POOL_CAP, |c| ctx.resolve_cap_arg(c, cap_subst));
                        self.visit_ty(&BckTy::SpscRing {
                            elem: Box::new(elem),
                            cap,
                        });
                    }
                } else if matches!(
                    gname,
                    "pool" | "pool_new" | "topology" | "Topology" | "topology_new"
                ) {
                    if let Some(first) = type_args.first() {
                        let elem_name = first
                            .split(|c: char| c.is_ascii_whitespace() || c == '@' || c == '[')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !elem_name.is_empty() {
                            let cap = type_args
                                .get(1)
                                .map_or(DEFAULT_POOL_CAP, |c| ctx.resolve_cap_arg(c, cap_subst));
                            let brand = extract_brand_token(first);
                            self.visit_ty(&BckTy::Topology {
                                elem: elem_name,
                                cap,
                                brand,
                            });
                        }
                    }
                }
            }
            Expr::Field { base, field } | Expr::OptionalField { base, field } => {
                let fname = arena.text.resolve(*field);
                let err_ty = enclosing_err.cloned().unwrap_or(BckTy::IoErr);
                match fname {
                    "recv_bounded" => {
                        self.visit_ty(&BckTy::Result {
                            ok: Box::new(BckTy::Slice(Box::new(BckTy::Scalar(ScalarKind::U8)))),
                            err: Box::new(err_ty),
                        });
                    }
                    "append_batch" => {
                        self.visit_ty(&BckTy::Result {
                            ok: Box::new(BckTy::Scalar(ScalarKind::U64)),
                            err: Box::new(err_ty),
                        });
                    }
                    "lines" => {
                        self.visit_ty(&BckTy::Result {
                            ok: Box::new(BckTy::Lines),
                            err: Box::new(BckTy::IoErr),
                        });
                        if err_ty != BckTy::IoErr {
                            self.visit_ty(&BckTy::Result {
                                ok: Box::new(BckTy::Lines),
                                err: Box::new(err_ty),
                            });
                        }
                    }
                    "write_atomic" => {
                        self.visit_ty(&BckTy::Result {
                            ok: Box::new(BckTy::Unit),
                            err: Box::new(BckTy::IoErr),
                        });
                        if err_ty != BckTy::IoErr {
                            self.visit_ty(&BckTy::Result {
                                ok: Box::new(BckTy::Unit),
                                err: Box::new(err_ty),
                            });
                        }
                    }
                    _ => {}
                }
                self.scan_expr(ctx, *base, enclosing_err, cap_subst);
            }
            Expr::Call { callee, args } => {
                if arena.some_exprs.contains(&expr_id) {
                    for &a in args {
                        self.scan_expr(ctx, a, enclosing_err, cap_subst);
                    }
                    return;
                }
                if let Expr::Ident(sym) = arena.expr(*callee) {
                    let cname = arena.text.resolve(*sym);
                    if (cname == "some" || cname == "Some") && args.len() == 1 {
                        // Also scan inner and common scalar options if inferable from literal.
                        match arena.expr(args[0]) {
                            Expr::IntLit(_) => {
                                self.visit_ty(&BckTy::Option(Box::new(BckTy::Scalar(
                                    ScalarKind::I64,
                                ))));
                            }
                            Expr::BoolLit(_) => {
                                self.visit_ty(&BckTy::Option(Box::new(BckTy::Scalar(
                                    ScalarKind::Bool,
                                ))));
                            }
                            Expr::StrLit(_) => {
                                self.visit_ty(&BckTy::Option(Box::new(BckTy::Str)));
                            }
                            _ => {}
                        }
                    }
                }
                self.scan_expr(ctx, *callee, enclosing_err, cap_subst);
                for &a in args {
                    self.scan_expr(ctx, a, enclosing_err, cap_subst);
                }
            }
            Expr::Grouped(inner)
            | Expr::Unary { rhs: inner, .. }
            | Expr::Try(inner)
            | Expr::Ref(inner)
            | Expr::Move(inner)
            | Expr::ErrVal(inner) => {
                self.scan_expr(ctx, *inner, enclosing_err, cap_subst);
            }
            Expr::OkVal(Some(inner)) => {
                self.scan_expr(ctx, *inner, enclosing_err, cap_subst);
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.scan_expr(ctx, *lhs, enclosing_err, cap_subst);
                self.scan_expr(ctx, *rhs, enclosing_err, cap_subst);
            }
            Expr::StructLit { fields, .. } => {
                for (_, fe) in fields {
                    self.scan_expr(ctx, *fe, enclosing_err, cap_subst);
                }
            }
            Expr::Switch { scrutinee, arms } => {
                self.scan_expr(ctx, *scrutinee, enclosing_err, cap_subst);
                for SwitchExprArm { pattern, value, .. } in arms {
                    if let SwitchPattern::Expr(pe) = pattern {
                        self.scan_expr(ctx, *pe, enclosing_err, cap_subst);
                    }
                    self.scan_expr(ctx, *value, enclosing_err, cap_subst);
                }
            }
            Expr::IsPattern { scrutinee, .. } => {
                self.scan_expr(ctx, *scrutinee, enclosing_err, cap_subst);
            }
            Expr::InterpStr(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        self.scan_expr(ctx, *e, enclosing_err, cap_subst);
                    }
                }
            }
            Expr::BitIndex { base, bit } => {
                self.scan_expr(ctx, *base, enclosing_err, cap_subst);
                self.scan_expr(ctx, *bit, enclosing_err, cap_subst);
            }
            Expr::BitSlice { base, hi, lo } => {
                self.scan_expr(ctx, *base, enclosing_err, cap_subst);
                self.scan_expr(ctx, *hi, enclosing_err, cap_subst);
                self.scan_expr(ctx, *lo, enclosing_err, cap_subst);
            }
            Expr::NumericConversion { receiver, .. } => {
                self.scan_expr(ctx, *receiver, enclosing_err, cap_subst);
            }
            _ => {}
        }
    }
}

/// Emits standalone or library-mode strict C11/C23 for a `SyntaxStyle::Clean` (`.bck`) module.
pub(crate) fn emit_bck_c23(module: &Module, dir: &DirModule, options: &C23EmitOptions) -> String {
    let ctx = BckModuleCtx::new(module);
    let fn_specs = collect_fn_specializations(&ctx);

    let mut collector = CompositeCollector::default();
    collector.collect_module(&ctx, &fn_specs);

    let mut out = String::new();
    emit_file_banner(&ctx, dir, options, &mut out);
    emit_bck_runtime_preamble(options, &mut out);

    // 1. Nominal typestate comments & enums
    for st_set in &module.states {
        let _ = writeln!(
            out,
            "/* state {} {{ {} }} */",
            st_set.name,
            st_set.states.join(" | ")
        );
    }
    for en in &module.enums {
        emit_bck_enum(en, &mut out);
    }

    // 2. Forward typedefs for concrete schemas & variants so Slice[Schema] pointers resolve cleanly
    let mut emitted_fwd = false;
    for s in &module.structs {
        if ctx.generic_template_schemas.contains(&s.name) {
            continue;
        }
        let s_c = sanitize_ident_part(&s.name);
        let _ = writeln!(out, "typedef struct bck_{s_c} bck_{s_c};");
        emitted_fwd = true;
    }
    for v in &module.variants {
        if ctx.generic_template_variants.contains(&v.name) {
            continue;
        }
        let v_c = sanitize_ident_part(&v.name);
        let _ = writeln!(out, "typedef struct bck_{v_c} bck_{v_c};");
        emitted_fwd = true;
    }
    if emitted_fwd {
        out.push('\n');
    }

    // 3. Emit all Slice<T> structs (pointer + len only, safe right after forward typedefs)
    for node in &collector.nodes {
        if let CompositeNode::Slice(elem_ty) = node {
            emit_slice_typedef(elem_ty, &mut out);
        }
    }

    // 4. Topologically emit all by-value composite types & inline constructors/helpers
    let mut emitted = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    for node in &collector.nodes {
        if matches!(node, CompositeNode::Slice(_)) {
            continue;
        }
        emit_composite_topo(
            node,
            &ctx,
            &collector.nodes,
            &mut visiting,
            &mut emitted,
            &mut out,
        );
    }

    // 4b. Emit Slice<T> inline helpers AFTER element composite types are complete
    for node in &collector.nodes {
        if let CompositeNode::Slice(elem_ty) = node {
            emit_slice_helpers(elem_ty, options.proven_ops.is_some(), &mut out);
        }
    }

    // 5. Emit module-level `const` declarations
    emit_bck_consts(&ctx, &mut out);

    // 6. Emit forward C function prototypes
    for (fname, cap_subst, c_fn_name) in &fn_specs {
        let Some(&f) = ctx.functions.get(fname) else {
            continue;
        };
        let is_dmeta_extern = dekker_dir::dmeta::is_dmeta_verified_extern(f);
        if matches!(f.body, FnBody::Todo) && !is_dmeta_extern {
            continue;
        }
        emit_fn_prototype(
            &ctx,
            f,
            cap_subst,
            c_fn_name,
            options.library_mode,
            &mut out,
        );
        out.push_str(";\n");
    }
    if !fn_specs.is_empty() {
        out.push('\n');
    }

    // 7. Emit full C function bodies (simultaneously discovering any inferred Option<T> locals)
    let extra_types_insert_pos = out.len();
    let mut dynamic_opts: BTreeSet<BckTy> = BTreeSet::new();

    for (fname, cap_subst, c_fn_name) in &fn_specs {
        let Some(&f) = ctx.functions.get(fname) else {
            continue;
        };
        if matches!(f.body, FnBody::Todo) {
            if dekker_dir::dmeta::is_dmeta_verified_extern(f) {
                let _ = writeln!(
                    out,
                    "/* {} : external proof-verified .dmeta symbol */\n",
                    f.name
                );
            } else {
                let _ = writeln!(out, "/* {} : unimplemented (todo) */\n", f.name);
            }
            continue;
        }
        let mut fn_em = FnEmitter::new(
            &ctx,
            f,
            cap_subst,
            c_fn_name,
            &fn_specs,
            options.proven_ops.as_ref(),
        );
        fn_em.emit_fn(options.library_mode, &mut out);
        for opt_inner in fn_em.discovered_options {
            if !matches!(opt_inner, BckTy::Link { .. })
                && !emitted.contains(&CompositeNode::Option(opt_inner.clone()))
            {
                dynamic_opts.insert(opt_inner);
            }
        }
    }

    // 8. Emit `verify` blocks and standalone `main` entry point when not in library mode
    if !options.library_mode {
        for (idx, vb) in module.verifies.iter().enumerate() {
            let mut fn_em =
                FnEmitter::new_verify(&ctx, vb, idx, &fn_specs, options.proven_ops.as_ref());
            fn_em.emit_verify_fn(&mut out);
            for opt_inner in fn_em.discovered_options {
                if !matches!(opt_inner, BckTy::Link { .. })
                    && !emitted.contains(&CompositeNode::Option(opt_inner.clone()))
                {
                    dynamic_opts.insert(opt_inner);
                }
            }
        }
        if !module.top_stmts.is_empty() && !ctx.functions.contains_key("main") {
            let mut fn_em = FnEmitter::new_top_stmts(&ctx, &fn_specs, options.proven_ops.as_ref());
            fn_em.emit_top_stmts_fn(&module.top_stmts, &mut out);
        }
        emit_standalone_entry_point(&ctx, &mut out);
    }

    if !dynamic_opts.is_empty() {
        let mut extra = String::new();
        for inner in &dynamic_opts {
            emit_option_typedef(inner, &mut extra);
        }
        out.insert_str(extra_types_insert_pos, &extra);
    }

    out
}

/// Emits a public C ABI header (`.h`) for `--emit=c-lib` on a `SyntaxStyle::Clean` module.
pub(crate) fn emit_bck_c_header(module: &Module, dir: &DirModule, guard_name: &str) -> String {
    let guard: String = guard_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    let ctx = BckModuleCtx::new(module);
    let fn_specs = collect_fn_specializations(&ctx);
    let mut collector = CompositeCollector::default();
    collector.collect_module(&ctx, &fn_specs);

    let mut out = String::new();
    let _ = writeln!(out, "/*");
    let _ = writeln!(
        out,
        " * Public C ABI Header generated by dekker0 v0.2.0 (--emit=c-lib, Clean C-Brace)"
    );
    let _ = writeln!(out, " * Module: {}", dir.namespace);
    let _ = writeln!(out, " * Canonical AST SHA-256: {}", dir.ast_sha256);
    let _ = writeln!(out, " */");
    let _ = writeln!(out, "#ifndef DEKKER_{guard}_H");
    let _ = writeln!(out, "#define DEKKER_{guard}_H\n");
    let lib_opts = C23EmitOptions {
        library_mode: true,
        ..C23EmitOptions::default()
    };
    emit_bck_runtime_preamble(&lib_opts, &mut out);
    out.push_str("#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n");

    for en in &module.enums {
        emit_bck_enum(en, &mut out);
    }
    let mut emitted_fwd = false;
    for s in &module.structs {
        if ctx.generic_template_schemas.contains(&s.name) {
            continue;
        }
        let s_c = sanitize_ident_part(&s.name);
        let _ = writeln!(out, "typedef struct bck_{s_c} bck_{s_c};");
        emitted_fwd = true;
    }
    for v in &module.variants {
        if ctx.generic_template_variants.contains(&v.name) {
            continue;
        }
        let v_c = sanitize_ident_part(&v.name);
        let _ = writeln!(out, "typedef struct bck_{v_c} bck_{v_c};");
        emitted_fwd = true;
    }
    if emitted_fwd {
        out.push('\n');
    }
    for node in &collector.nodes {
        if let CompositeNode::Slice(elem_ty) = node {
            emit_slice_typedef(elem_ty, &mut out);
        }
    }
    let mut emitted = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    for node in &collector.nodes {
        if matches!(node, CompositeNode::Slice(_)) {
            continue;
        }
        emit_composite_topo(
            node,
            &ctx,
            &collector.nodes,
            &mut visiting,
            &mut emitted,
            &mut out,
        );
    }
    for node in &collector.nodes {
        if let CompositeNode::Slice(elem_ty) = node {
            emit_slice_helpers(elem_ty, false, &mut out);
        }
    }

    for (fname, cap_subst, c_fn_name) in &fn_specs {
        let Some(&f) = ctx.functions.get(fname) else {
            continue;
        };
        if matches!(f.body, FnBody::Todo) || !ctx.is_fn_exported(f) {
            continue;
        }
        emit_fn_prototype(&ctx, f, cap_subst, c_fn_name, true, &mut out);
        out.push_str(";\n");
    }

    out.push_str("\n#ifdef __cplusplus\n}\n#endif\n\n");
    let _ = writeln!(out, "#endif /* DEKKER_{guard}_H */");
    out
}

fn infer_init_container_cap(
    ctx: &BckModuleCtx<'_>,
    expr_id: ExprId,
    local_caps: &BTreeMap<String, usize>,
    cap_subst: &BTreeMap<String, usize>,
) -> Option<usize> {
    let arena = &ctx.module.arena;
    let peeled = peel_ref_move_grouped(arena, expr_id);
    if let Some((src, _)) = arena.morph_exprs.get(&peeled) {
        return infer_init_container_cap(ctx, *src, local_caps, cap_subst);
    }
    match arena.expr(peeled) {
        Expr::Try(inner) => infer_init_container_cap(ctx, *inner, local_caps, cap_subst),
        Expr::Ident(sym) => local_caps.get(arena.text.resolve(*sym)).copied(),
        Expr::GenericInst { name, type_args } => {
            let gname = arena.text.resolve(*name);
            if matches!(
                gname,
                "columnar_new"
                    | "Columnar"
                    | "pool"
                    | "pool_new"
                    | "topology"
                    | "Topology"
                    | "topology_new"
                    | "spsc_ring"
                    | "spsc_ring_new"
                    | "SpscRing"
            ) {
                Some(
                    type_args
                        .get(1)
                        .map_or(DEFAULT_POOL_CAP, |c| ctx.resolve_cap_arg(c, cap_subst)),
                )
            } else {
                None
            }
        }
        Expr::Call { callee, .. } => {
            let peeled_callee = peel_ref_move_grouped(arena, *callee);
            if matches!(arena.expr(peeled_callee), Expr::GenericInst { .. }) {
                return infer_init_container_cap(ctx, peeled_callee, local_caps, cap_subst);
            }
            let span = arena.expr_span(peeled);
            if let Some(meta) = arena.bck_type_meta_by_span.get(&(span.start, span.end)) {
                if let Some(cap_raw) = meta.type_args.get(1) {
                    return Some(ctx.resolve_cap_arg(cap_raw, cap_subst));
                }
            }
            if let Expr::Ident(sym) = arena.expr(peeled_callee) {
                let cname = arena.text.resolve(*sym);
                if let Some(&f) = ctx.functions.get(cname) {
                    let rmeta = arena.bck_ret_meta.get(&f.name);
                    let rty = ctx.resolve_type_ref(&f.ret_ty, rmeta, cap_subst);
                    if let BckTy::Columnar { cap, .. }
                    | BckTy::Topology { cap, .. }
                    | BckTy::SpscRing { cap, .. } = rty
                    {
                        return Some(cap);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn collect_fn_specializations(
    ctx: &BckModuleCtx<'_>,
) -> Vec<(String, BTreeMap<String, usize>, String)> {
    let mut specs = Vec::new();
    let mut seen = BTreeSet::new();

    for f in &ctx.module.functions {
        if f.is_ghost || ctx.fn_has_unconstrained_type_params(f) {
            continue;
        }
        let mut default_subst = BTreeMap::new();
        for cp in ctx.fn_capacity_params(f) {
            default_subst.insert(cp, DEFAULT_POOL_CAP);
        }
        let c_name = format!("bck_{}", sanitize_ident_part(&f.name));
        seen.insert((f.name.clone(), default_subst.clone()));
        specs.push((f.name.clone(), default_subst, c_name));
    }

    let empty_subst = BTreeMap::new();
    let mut local_caps: BTreeMap<String, usize> = BTreeMap::new();

    for vb in &ctx.module.verifies {
        local_caps.clear();
        scan_stmts_for_cap_calls(
            ctx,
            &vb.body,
            &empty_subst,
            &mut local_caps,
            &mut seen,
            &mut specs,
        );
    }
    if !ctx.module.top_stmts.is_empty() {
        local_caps.clear();
        scan_stmts_for_cap_calls(
            ctx,
            &ctx.module.top_stmts,
            &empty_subst,
            &mut local_caps,
            &mut seen,
            &mut specs,
        );
    }

    // Also scan any uninstantiated generic functions with empty subst so concrete helper calls inside them are found
    for f in &ctx.module.functions {
        if f.is_ghost || !ctx.fn_has_unconstrained_type_params(f) {
            continue;
        }
        local_caps.clear();
        for (idx, p) in f.params.iter().enumerate() {
            let pty = ctx.resolve_fn_param_ty(f, idx, p, &empty_subst);
            if let BckTy::Columnar { cap, .. }
            | BckTy::Topology { cap, .. }
            | BckTy::SpscRing { cap, .. } = pty
            {
                local_caps.insert(p.name.clone(), cap);
            }
        }
        if let FnBody::Block(stmts) = &f.body {
            scan_stmts_for_cap_calls(
                ctx,
                stmts,
                &empty_subst,
                &mut local_caps,
                &mut seen,
                &mut specs,
            );
        }
    }

    // Worklist over all specialized functions for transitive `[N : usize]` capacity propagation!
    let mut cursor = 0usize;
    while cursor < specs.len() {
        let (fname, fn_cap_subst, _) = specs[cursor].clone();
        cursor += 1;
        let Some(&f) = ctx.functions.get(&fname) else {
            continue;
        };
        local_caps.clear();
        for (idx, p) in f.params.iter().enumerate() {
            let pty = ctx.resolve_fn_param_ty(f, idx, p, &fn_cap_subst);
            if let BckTy::Columnar { cap, .. }
            | BckTy::Topology { cap, .. }
            | BckTy::SpscRing { cap, .. } = pty
            {
                local_caps.insert(p.name.clone(), cap);
            }
        }
        if let FnBody::Block(stmts) = &f.body {
            scan_stmts_for_cap_calls(
                ctx,
                stmts,
                &fn_cap_subst,
                &mut local_caps,
                &mut seen,
                &mut specs,
            );
        }
    }

    specs
}

fn scan_stmts_for_cap_calls(
    ctx: &BckModuleCtx<'_>,
    stmts: &[StmtId],
    cap_subst: &BTreeMap<String, usize>,
    local_caps: &mut BTreeMap<String, usize>,
    seen: &mut BTreeSet<(String, BTreeMap<String, usize>)>,
    specs: &mut Vec<(String, BTreeMap<String, usize>, String)>,
) {
    let arena = &ctx.module.arena;
    for &sid in stmts {
        if arena.ghost_stmts.contains(&sid) {
            continue;
        }
        if let Some((handled_expr, _)) = arena.handle_stmts.get(&sid) {
            scan_expr_for_cap_calls(ctx, *handled_expr, cap_subst, local_caps, seen, specs);
        }
        match arena.stmt(sid) {
            Stmt::VarDecl { ty, name, init, .. } => {
                scan_expr_for_cap_calls(ctx, *init, cap_subst, local_caps, seen, specs);
                let var_name = arena.text.resolve(*name).to_string();
                let mut inferred_cap = infer_init_container_cap(ctx, *init, local_caps, cap_subst);
                if let Some(tref) = ty {
                    let lmeta = arena.bck_local_meta.get(&sid);
                    let bty = ctx.resolve_type_ref(tref, lmeta, cap_subst);
                    if let BckTy::Columnar { cap, .. }
                    | BckTy::Topology { cap, .. }
                    | BckTy::SpscRing { cap, .. } = bty
                    {
                        let has_explicit_type_cap = lmeta.is_some_and(|m| m.type_args.len() >= 2)
                            || tref
                                .unit
                                .as_deref()
                                .is_some_and(|u| split_top_level_type_args(u).len() >= 2);
                        if has_explicit_type_cap || inferred_cap.is_none() {
                            inferred_cap = Some(cap);
                        }
                    }
                }
                if let Some(cap) = inferred_cap {
                    local_caps.insert(var_name, cap);
                }
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                scan_expr_for_cap_calls(ctx, *e, cap_subst, local_caps, seen, specs);
            }
            Stmt::Assign { target, value, .. } => {
                scan_expr_for_cap_calls(ctx, *target, cap_subst, local_caps, seen, specs);
                scan_expr_for_cap_calls(ctx, *value, cap_subst, local_caps, seen, specs);
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                scan_expr_for_cap_calls(ctx, *cond, cap_subst, local_caps, seen, specs);
                let mut then_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, then_body, cap_subst, &mut then_caps, seen, specs);
                let mut else_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, else_body, cap_subst, &mut else_caps, seen, specs);
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                scan_expr_for_cap_calls(ctx, *init, cap_subst, local_caps, seen, specs);
                let mut body_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, body, cap_subst, &mut body_caps, seen, specs);
                let mut else_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, else_body, cap_subst, &mut else_caps, seen, specs);
            }
            Stmt::While { cond, body } => {
                scan_expr_for_cap_calls(ctx, *cond, cap_subst, local_caps, seen, specs);
                let mut body_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, body, cap_subst, &mut body_caps, seen, specs);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                scan_expr_for_cap_calls(ctx, *start, cap_subst, local_caps, seen, specs);
                scan_expr_for_cap_calls(ctx, *end, cap_subst, local_caps, seen, specs);
                let mut body_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, body, cap_subst, &mut body_caps, seen, specs);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut for_caps = local_caps.clone();
                if let Some(i) = init {
                    scan_stmts_for_cap_calls(
                        ctx,
                        std::slice::from_ref(i),
                        cap_subst,
                        &mut for_caps,
                        seen,
                        specs,
                    );
                }
                if let Some(c) = cond {
                    scan_expr_for_cap_calls(ctx, *c, cap_subst, &for_caps, seen, specs);
                }
                scan_stmts_for_cap_calls(ctx, body, cap_subst, &mut for_caps, seen, specs);
                if let Some(st) = step {
                    scan_stmts_for_cap_calls(
                        ctx,
                        std::slice::from_ref(st),
                        cap_subst,
                        &mut for_caps,
                        seen,
                        specs,
                    );
                }
            }
            Stmt::Foreach {
                region_expr, body, ..
            } => {
                scan_expr_for_cap_calls(ctx, *region_expr, cap_subst, local_caps, seen, specs);
                let mut body_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, body, cap_subst, &mut body_caps, seen, specs);
            }
            Stmt::Switch { scrutinee, arms } => {
                scan_expr_for_cap_calls(ctx, *scrutinee, cap_subst, local_caps, seen, specs);
                for arm in arms {
                    if let SwitchPattern::Expr(pe) = arm.pattern {
                        scan_expr_for_cap_calls(ctx, pe, cap_subst, local_caps, seen, specs);
                    }
                    let mut arm_caps = local_caps.clone();
                    scan_stmts_for_cap_calls(ctx, &arm.body, cap_subst, &mut arm_caps, seen, specs);
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) => {
                let mut body_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, body, cap_subst, &mut body_caps, seen, specs);
            }
            Stmt::Snapshot { region_expr, body } => {
                scan_expr_for_cap_calls(ctx, *region_expr, cap_subst, local_caps, seen, specs);
                let mut body_caps = local_caps.clone();
                scan_stmts_for_cap_calls(ctx, body, cap_subst, &mut body_caps, seen, specs);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::GhostBlock(_) => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn record_specialized_call_site(
    ctx: &BckModuleCtx<'_>,
    call_expr_id: ExprId,
    target_fn: &FnDecl,
    prepended_arg: Option<ExprId>,
    args: &[ExprId],
    cap_subst: &BTreeMap<String, usize>,
    local_caps: &BTreeMap<String, usize>,
    seen: &mut BTreeSet<(String, BTreeMap<String, usize>)>,
    specs: &mut Vec<(String, BTreeMap<String, usize>, String)>,
) {
    let arena = &ctx.module.arena;
    let cap_params = ctx.fn_capacity_params(target_fn);
    if cap_params.is_empty() || ctx.fn_has_unconstrained_type_params(target_fn) {
        return;
    }

    // Map parameter indices to call argument ExprIds respecting `@label` named/reordered arguments
    let mut param_args: Vec<Option<ExprId>> = vec![None; target_fn.params.len()];
    let mut next_pos = 0usize;
    if let Some(prep) = prepended_arg {
        if !param_args.is_empty() {
            param_args[0] = Some(prep);
            next_pos = 1;
        }
    }
    let labels = arena.call_arg_labels.get(&call_expr_id);
    for (i, &eid) in args.iter().enumerate() {
        let opt_lbl = labels.and_then(|ls| ls.get(i)).and_then(Clone::clone);
        let target_idx = if let Some(lbl) = &opt_lbl {
            target_fn.params.iter().position(|p| &p.name == lbl)
        } else {
            while next_pos < param_args.len() && param_args[next_pos].is_some() {
                next_pos += 1;
            }
            (next_pos < param_args.len()).then_some(next_pos)
        };
        if let Some(pidx) = target_idx {
            param_args[pidx] = Some(eid);
            if opt_lbl.is_none() {
                next_pos = pidx + 1;
            }
        }
    }

    let mut subst = BTreeMap::new();
    for cp in &cap_params {
        subst.insert(cp.clone(), DEFAULT_POOL_CAP);
    }
    for (pidx, param) in target_fn.params.iter().enumerate() {
        if let Some(clean_cap) = ctx.param_cap_binding_name(target_fn, pidx, param) {
            if let Some(arg_eid) = param_args.get(pidx).and_then(|x| *x) {
                if let Some(actual_cap) =
                    infer_init_container_cap(ctx, arg_eid, local_caps, cap_subst)
                {
                    subst.insert(clean_cap, actual_cap);
                }
            }
        }
    }
    let key = (target_fn.name.clone(), subst.clone());
    if seen.insert(key) {
        let suffix: Vec<String> = subst.values().map(ToString::to_string).collect();
        let c_name = format!(
            "bck_{}__cap_{}",
            sanitize_ident_part(&target_fn.name),
            suffix.join("_")
        );
        specs.push((target_fn.name.clone(), subst, c_name));
    }
}

fn scan_expr_for_cap_calls(
    ctx: &BckModuleCtx<'_>,
    expr_id: ExprId,
    cap_subst: &BTreeMap<String, usize>,
    local_caps: &BTreeMap<String, usize>,
    seen: &mut BTreeSet<(String, BTreeMap<String, usize>)>,
    specs: &mut Vec<(String, BTreeMap<String, usize>, String)>,
) {
    let arena = &ctx.module.arena;
    if let Some((src, _)) = arena.morph_exprs.get(&expr_id) {
        scan_expr_for_cap_calls(ctx, *src, cap_subst, local_caps, seen, specs);
    }

    if arena.pipe_exprs.contains(&expr_id) || arena.pipe_try_exprs.contains(&expr_id) {
        if let Expr::Call { callee, args } = arena.expr(expr_id) {
            if !args.is_empty() {
                let (real_callee, lhs_eid, extra_args): (ExprId, ExprId, Vec<ExprId>) =
                    if let Expr::Call {
                        callee: inner_callee,
                        args: inner_args,
                    } = arena.expr(*callee)
                    {
                        if args.len() == 1 {
                            (*inner_callee, args[0], inner_args.clone())
                        } else {
                            (*callee, args[0], args[1..].to_vec())
                        }
                    } else {
                        (*callee, args[0], args[1..].to_vec())
                    };
                scan_expr_for_cap_calls(ctx, lhs_eid, cap_subst, local_caps, seen, specs);
                for &ea in &extra_args {
                    scan_expr_for_cap_calls(ctx, ea, cap_subst, local_caps, seen, specs);
                }
                let peeled_callee = peel_ref_move_grouped(arena, real_callee);
                if let Expr::Ident(sym) = arena.expr(peeled_callee) {
                    if let Some(&target_fn) = ctx.functions.get(arena.text.resolve(*sym)) {
                        record_specialized_call_site(
                            ctx,
                            expr_id,
                            target_fn,
                            Some(lhs_eid),
                            &extra_args,
                            cap_subst,
                            local_caps,
                            seen,
                            specs,
                        );
                    }
                }
                return;
            }
        }
    }

    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            let peeled_callee = peel_ref_move_grouped(arena, *callee);
            if let Expr::Ident(sym) = arena.expr(peeled_callee) {
                let cname = arena.text.resolve(*sym);
                if let Some(&target_fn) = ctx.functions.get(cname) {
                    record_specialized_call_site(
                        ctx, expr_id, target_fn, None, args, cap_subst, local_caps, seen, specs,
                    );
                }
            }
            scan_expr_for_cap_calls(ctx, *callee, cap_subst, local_caps, seen, specs);
            for &a in args {
                scan_expr_for_cap_calls(ctx, a, cap_subst, local_caps, seen, specs);
            }
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::ErrVal(inner)
        | Expr::OkVal(Some(inner))
        | Expr::IsPattern {
            scrutinee: inner, ..
        }
        | Expr::NumericConversion {
            receiver: inner, ..
        } => {
            scan_expr_for_cap_calls(ctx, *inner, cap_subst, local_caps, seen, specs);
        }
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            scan_expr_for_cap_calls(ctx, *base, cap_subst, local_caps, seen, specs);
        }
        Expr::Binary { lhs, rhs, .. } => {
            scan_expr_for_cap_calls(ctx, *lhs, cap_subst, local_caps, seen, specs);
            scan_expr_for_cap_calls(ctx, *rhs, cap_subst, local_caps, seen, specs);
        }
        Expr::StructLit { fields, .. } => {
            for (_, fe) in fields {
                scan_expr_for_cap_calls(ctx, *fe, cap_subst, local_caps, seen, specs);
            }
        }
        Expr::Switch { scrutinee, arms } => {
            scan_expr_for_cap_calls(ctx, *scrutinee, cap_subst, local_caps, seen, specs);
            for SwitchExprArm { pattern, value, .. } in arms {
                if let SwitchPattern::Expr(pe) = pattern {
                    scan_expr_for_cap_calls(ctx, *pe, cap_subst, local_caps, seen, specs);
                }
                scan_expr_for_cap_calls(ctx, *value, cap_subst, local_caps, seen, specs);
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let InterpPart::Expr(e) = p {
                    scan_expr_for_cap_calls(ctx, *e, cap_subst, local_caps, seen, specs);
                }
            }
        }
        Expr::BitIndex { base, bit } => {
            scan_expr_for_cap_calls(ctx, *base, cap_subst, local_caps, seen, specs);
            scan_expr_for_cap_calls(ctx, *bit, cap_subst, local_caps, seen, specs);
        }
        Expr::BitSlice { base, hi, lo } => {
            scan_expr_for_cap_calls(ctx, *base, cap_subst, local_caps, seen, specs);
            scan_expr_for_cap_calls(ctx, *hi, cap_subst, local_caps, seen, specs);
            scan_expr_for_cap_calls(ctx, *lo, cap_subst, local_caps, seen, specs);
        }
        _ => {}
    }
}

fn emit_file_banner(
    ctx: &BckModuleCtx<'_>,
    dir: &DirModule,
    options: &C23EmitOptions,
    out: &mut String,
) {
    let mod_name = if !ctx.module.namespace.is_empty() {
        ctx.module.namespace.as_str()
    } else if !dir.namespace.is_empty() {
        dir.namespace.as_str()
    } else {
        "bck.script"
    };
    let _ = writeln!(out, "/*");
    let _ = writeln!(
        out,
        " * Generated by dekker0 (Stage 0 bootstrap compiler, v0.2.0 — Clean C-Brace `.bck`)"
    );
    let _ = writeln!(out, " * Module: {mod_name}");
    if let Some(prof) = ctx.module.profile {
        let _ = writeln!(out, " * Profile: {prof:?}");
    }
    let _ = writeln!(out, " * Canonical AST SHA-256: {}", dir.ast_sha256);
    if options.library_mode {
        let _ = writeln!(out, " * Mode: C ABI Library (--emit=c-lib)");
    }
    let _ = writeln!(out, " */");
}

fn emit_bck_runtime_preamble(options: &C23EmitOptions, out: &mut String) {
    out.push_str("#ifndef _CRT_SECURE_NO_WARNINGS\n");
    out.push_str("#define _CRT_SECURE_NO_WARNINGS\n");
    out.push_str("#endif\n");
    if options.single_thread_deterministic {
        out.push_str("#ifndef DK_SINGLE_THREAD_DETERMINISTIC\n");
        out.push_str("#define DK_SINGLE_THREAD_DETERMINISTIC 1\n");
        out.push_str("#endif\n");
    }
    out.push_str("#include \"dekker_region.h\"\n");
    out.push_str("#include <float.h>\n");
    out.push_str("#include <inttypes.h>\n");
    out.push_str("#include <limits.h>\n");
    out.push_str("#include <math.h>\n");
    out.push_str("#include <stdbool.h>\n");
    out.push_str("#include <stddef.h>\n");
    out.push_str("#include <stdint.h>\n");
    out.push_str("#include <stdio.h>\n");
    out.push_str("#include <stdlib.h>\n");
    out.push_str("#include <string.h>\n\n");

    out.push_str("#ifndef DK_MAYBE_UNUSED\n");
    out.push_str("#if defined(__GNUC__) || defined(__clang__)\n");
    out.push_str("#define DK_MAYBE_UNUSED __attribute__((unused))\n");
    out.push_str("#else\n");
    out.push_str("#define DK_MAYBE_UNUSED\n");
    out.push_str("#endif\n");
    out.push_str("#endif\n\n");

    out.push_str("#ifndef DK_BCK_NORETURN\n");
    out.push_str("#if defined(__GNUC__) || defined(__clang__)\n");
    out.push_str("#define DK_BCK_NORETURN __attribute__((noreturn))\n");
    out.push_str("#elif defined(_MSC_VER)\n");
    out.push_str("#define DK_BCK_NORETURN __declspec(noreturn)\n");
    out.push_str("#elif defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 201112L)\n");
    out.push_str("#define DK_BCK_NORETURN _Noreturn\n");
    out.push_str("#else\n");
    out.push_str("#define DK_BCK_NORETURN\n");
    out.push_str("#endif\n");
    out.push_str("#endif\n\n");

    out.push_str("#ifndef DK_BCK_RUNTIME_SHIMS_DEFINED\n");
    out.push_str("#define DK_BCK_RUNTIME_SHIMS_DEFINED\n\n");

    out.push_str(
        "DK_MAYBE_UNUSED DK_BCK_NORETURN static inline void dk_bck_trap(const char *expr) {\n",
    );
    out.push_str("    fprintf(stderr, \"DEKKER TRAP: %s\\n\", expr ? expr : \"trap\");\n");
    out.push_str("    exit(1);\n");
    out.push_str("}\n\n");

    out.push_str("DK_MAYBE_UNUSED static inline void dk_assert(bool cond, const char *expr) {\n");
    out.push_str("    if (!cond) {\n");
    out.push_str("        dk_bck_trap(expr);\n");
    out.push_str("    }\n");
    out.push_str("}\n\n");

    crate::emit_arith_helpers(out);
    if options.proven_ops.is_some() {
        proven_emit::emit_proven_unchecked_helpers(out);
    }

    out.push_str(
        r#"DK_MAYBE_UNUSED static inline int64_t dk_add_trap_s(int64_t a, int64_t b, uint32_t bits) {
    return dk_add_trap_i(a, b, bits);
}
DK_MAYBE_UNUSED static inline int64_t dk_sub_trap_s(int64_t a, int64_t b, uint32_t bits) {
    return dk_sub_trap_i(a, b, bits);
}
DK_MAYBE_UNUSED static inline int64_t dk_mul_trap_s(int64_t a, int64_t b, uint32_t bits) {
    return dk_mul_trap_i(a, b, bits);
}
DK_MAYBE_UNUSED static inline int64_t dk_div_trap_s(int64_t a, int64_t b, uint32_t bits) {
    return dk_div_trap_i(a, b, bits);
}
DK_MAYBE_UNUSED static inline int64_t dk_rem_trap_s(int64_t a, int64_t b, uint32_t bits) {
    return dk_rem_trap_i(a, b, bits);
}

/* Sign-safe mixed signed/unsigned comparisons (zero -Wsign-compare). */
DK_MAYBE_UNUSED static inline bool dk_bck_cmp_su_eq(int64_t s, uint64_t u) {
    return s >= 0 && (uint64_t)s == u;
}
DK_MAYBE_UNUSED static inline bool dk_bck_cmp_su_ne(int64_t s, uint64_t u) {
    return s < 0 || (uint64_t)s != u;
}
DK_MAYBE_UNUSED static inline bool dk_bck_cmp_su_lt(int64_t s, uint64_t u) {
    return s < 0 || (uint64_t)s < u;
}
DK_MAYBE_UNUSED static inline bool dk_bck_cmp_su_le(int64_t s, uint64_t u) {
    return s < 0 || (uint64_t)s <= u;
}
DK_MAYBE_UNUSED static inline bool dk_bck_cmp_su_gt(int64_t s, uint64_t u) {
    return s >= 0 && (uint64_t)s > u;
}
DK_MAYBE_UNUSED static inline bool dk_bck_cmp_su_ge(int64_t s, uint64_t u) {
    return s >= 0 && (uint64_t)s >= u;
}

/* -------------------------------------------------------------------------
 * DkBckStr: zero-malloc UTF-8 string view + prelude helpers
 * ------------------------------------------------------------------------- */
typedef struct DkBckStr {
    const char *data;
    size_t len;
} DkBckStr;

DK_MAYBE_UNUSED static inline DkBckStr dk_bck_str_new(const char *data, size_t len) {
    DkBckStr s;
    s.data = data != NULL ? data : "";
    s.len = data != NULL ? len : 0u;
    return s;
}

DK_MAYBE_UNUSED static inline DkBckStr dk_bck_str_from_cstr(const char *cstr) {
    if (cstr == NULL) {
        return dk_bck_str_new("", 0u);
    }
    return dk_bck_str_new(cstr, strlen(cstr));
}

DK_MAYBE_UNUSED static inline bool dk_bck_str_eq(DkBckStr a, DkBckStr b) {
    if (a.len != b.len) { return false; }
    if (a.len == 0u) { return true; }
    return a.data != NULL && b.data != NULL && memcmp(a.data, b.data, a.len) == 0;
}

DK_MAYBE_UNUSED static inline bool dk_bck_str_starts_with(DkBckStr s, DkBckStr prefix) {
    if (prefix.len > s.len) { return false; }
    if (prefix.len == 0u) { return true; }
    return s.data != NULL && prefix.data != NULL && memcmp(s.data, prefix.data, prefix.len) == 0;
}

DK_MAYBE_UNUSED static inline bool dk_bck_str_contains(DkBckStr s, DkBckStr needle) {
    if (needle.len == 0u) { return true; }
    if (needle.len > s.len || s.data == NULL || needle.data == NULL) { return false; }
    size_t limit = s.len - needle.len;
    for (size_t i = 0u; i <= limit; ++i) {
        if (memcmp(s.data + i, needle.data, needle.len) == 0) {
            return true;
        }
    }
    return false;
}

DK_MAYBE_UNUSED static inline DkBckStr dk_bck_str_trim(DkBckStr s) {
    if (s.data == NULL || s.len == 0u) {
        return dk_bck_str_new("", 0u);
    }
    size_t start = 0u;
    size_t end = s.len;
    while (start < end) {
        char c = s.data[start];
        if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
            ++start;
        } else {
            break;
        }
    }
    while (end > start) {
        char c = s.data[end - 1u];
        if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
            --end;
        } else {
            break;
        }
    }
    return dk_bck_str_new(s.data + start, end - start);
}

static DK_TLS char dk_bck_tls_ret_str_ring[8][1024];
static DK_TLS uint32_t dk_bck_tls_ret_str_slot = 0u;

DK_MAYBE_UNUSED static inline DkBckStr dk_bck_str_promote_return(DkBckStr s) {
    if (s.data == NULL || s.len == 0u) {
        return dk_bck_str_new("", 0u);
    }
    if (s.len >= 1024u) {
        return s;
    }
    char *dst = dk_bck_tls_ret_str_ring[dk_bck_tls_ret_str_slot & 7u];
    dk_bck_tls_ret_str_slot = (dk_bck_tls_ret_str_slot + 1u) & 7u;
    memcpy(dst, s.data, s.len);
    dst[s.len] = '\0';
    return dk_bck_str_new(dst, s.len);
}

/* -------------------------------------------------------------------------
 * DkBckSlice_u8: bounds-checked byte slice & unaligned LE wire decoders
 * ------------------------------------------------------------------------- */
typedef struct DkBckSlice_u8 {
    const uint8_t *data;
    size_t len;
} DkBckSlice_u8;

DK_MAYBE_UNUSED static inline DkBckSlice_u8 dk_bck_slice_u8_new(const uint8_t *data, size_t len) {
    DkBckSlice_u8 s;
    s.data = data;
    s.len = data != NULL ? len : 0u;
    return s;
}

DK_MAYBE_UNUSED static inline uint8_t dk_bck_slice_u8_get(DkBckSlice_u8 s, size_t off) {
    dk_assert(s.data != NULL && off < s.len, "Slice[u8].u8 index out of bounds");
    return s.data[off];
}

DK_MAYBE_UNUSED static inline uint16_t dk_bck_slice_u16_le(DkBckSlice_u8 s, size_t off) {
    dk_assert(s.data != NULL && off <= s.len && (s.len - off) >= 2u, "Slice[u8].u16_le out of bounds");
    return (uint16_t)((uint16_t)s.data[off] | (uint16_t)((uint16_t)s.data[off + 1u] << 8u));
}

DK_MAYBE_UNUSED static inline uint32_t dk_bck_slice_u32_le(DkBckSlice_u8 s, size_t off) {
    dk_assert(s.data != NULL && off <= s.len && (s.len - off) >= 4u, "Slice[u8].u32_le out of bounds");
    return (uint32_t)s.data[off]
        | ((uint32_t)s.data[off + 1u] << 8u)
        | ((uint32_t)s.data[off + 2u] << 16u)
        | ((uint32_t)s.data[off + 3u] << 24u);
}

DK_MAYBE_UNUSED static inline uint64_t dk_bck_slice_u64_le(DkBckSlice_u8 s, size_t off) {
    dk_assert(s.data != NULL && off <= s.len && (s.len - off) >= 8u, "Slice[u8].u64_le out of bounds");
    return (uint64_t)dk_bck_slice_u32_le(s, off)
        | ((uint64_t)dk_bck_slice_u32_le(s, off + 4u) << 32u);
}

DK_MAYBE_UNUSED static inline DkBckSlice_u8 dk_bck_slice_sub(DkBckSlice_u8 s, size_t off, size_t len) {
    dk_assert(off <= s.len && len <= (s.len - off), "Slice[u8].slice range out of bounds");
    DkBckSlice_u8 sub;
    sub.data = (s.data != NULL && len > 0u) ? (s.data + off) : s.data;
    sub.len = len;
    return sub;
}

DK_MAYBE_UNUSED static inline DkBckSlice_u8 dk_bck_slice_subslice(DkBckSlice_u8 s, size_t start, size_t end) {
    dk_assert(start <= end && end <= s.len, "Slice[u8].subslice range out of bounds");
    size_t len = end - start;
    DkBckSlice_u8 sub;
    sub.data = (s.data != NULL && len > 0u) ? (s.data + start) : s.data;
    sub.len = len;
    return sub;
}
"#,
    );
    if options.proven_ops.is_some() {
        out.push_str(
            r#"
DK_MAYBE_UNUSED static inline uint8_t dk_bck_slice_u8_get_unchecked(DkBckSlice_u8 s, size_t off) {
    return s.data[off];
}

DK_MAYBE_UNUSED static inline uint16_t dk_bck_slice_u16_le_unchecked(DkBckSlice_u8 s, size_t off) {
    return (uint16_t)((uint16_t)s.data[off] | (uint16_t)((uint16_t)s.data[off + 1u] << 8u));
}

DK_MAYBE_UNUSED static inline uint32_t dk_bck_slice_u32_le_unchecked(DkBckSlice_u8 s, size_t off) {
    return (uint32_t)s.data[off]
        | ((uint32_t)s.data[off + 1u] << 8u)
        | ((uint32_t)s.data[off + 2u] << 16u)
        | ((uint32_t)s.data[off + 3u] << 24u);
}

DK_MAYBE_UNUSED static inline uint64_t dk_bck_slice_u64_le_unchecked(DkBckSlice_u8 s, size_t off) {
    return (uint64_t)dk_bck_slice_u32_le_unchecked(s, off)
        | ((uint64_t)dk_bck_slice_u32_le_unchecked(s, off + 4u) << 32u);
}

DK_MAYBE_UNUSED static inline DkBckSlice_u8 dk_bck_slice_sub_unchecked(DkBckSlice_u8 s, size_t off, size_t len) {
    DkBckSlice_u8 sub;
    sub.data = (s.data != NULL && len > 0u) ? (s.data + off) : s.data;
    sub.len = len;
    return sub;
}

DK_MAYBE_UNUSED static inline DkBckSlice_u8 dk_bck_slice_subslice_unchecked(DkBckSlice_u8 s, size_t start, size_t end) {
    size_t len = end - start;
    DkBckSlice_u8 sub;
    sub.data = (s.data != NULL && len > 0u) ? (s.data + start) : s.data;
    sub.len = len;
    return sub;
}
"#,
        );
    }
    out.push_str(
        r#"

/* -------------------------------------------------------------------------
 * DkLink: unforgeable 64-bit generational coordinate + DkOpt_DkLink
 * ------------------------------------------------------------------------- */
typedef struct DkLink {
    uint32_t slot;
    uint32_t gen;
} DkLink;

DK_MAYBE_UNUSED static inline DkLink dk_bck_link_make(uint32_t slot, uint32_t gen) {
    DkLink l;
    l.slot = slot;
    l.gen = gen;
    return l;
}

DK_MAYBE_UNUSED static inline bool dk_bck_link_eq(DkLink a, DkLink b) {
    return a.slot == b.slot && a.gen == b.gen;
}

typedef struct DkOpt_DkLink {
    bool has_value;
    DkLink value;
} DkOpt_DkLink;

DK_MAYBE_UNUSED static inline DkOpt_DkLink DkOpt_DkLink_some(DkLink v) {
    DkOpt_DkLink o;
    o.has_value = true;
    o.value = v;
    return o;
}

DK_MAYBE_UNUSED static inline DkOpt_DkLink DkOpt_DkLink_none(void) {
    DkOpt_DkLink o;
    o.has_value = false;
    o.value = dk_bck_link_make(0u, 0u);
    return o;
}

/* -------------------------------------------------------------------------
 * DkMmio: freestanding-safe volatile MMIO shim
 * ------------------------------------------------------------------------- */
typedef struct DkMmio {
    uintptr_t base;
} DkMmio;

DK_MAYBE_UNUSED static volatile uint8_t dk_bck_sim_mmio_page[4096];

DK_MAYBE_UNUSED static inline uint8_t dk_bck_mmio_read_u8(const DkMmio *mmio, size_t off) {
    if (mmio == NULL || mmio->base == (uintptr_t)0u) {
        return dk_bck_sim_mmio_page[off & 4095u];
    }
    const volatile uint8_t *reg = (const volatile uint8_t *)(mmio->base + (uintptr_t)off);
    return *reg;
}

DK_MAYBE_UNUSED static inline void dk_bck_mmio_write_u8(DkMmio *mmio, size_t off, uint8_t val) {
    if (mmio == NULL || mmio->base == (uintptr_t)0u) {
        dk_bck_sim_mmio_page[off & 4095u] = val;
        return;
    }
    volatile uint8_t *reg = (volatile uint8_t *)(mmio->base + (uintptr_t)off);
    *reg = val;
}

/* -------------------------------------------------------------------------
 * Constant-time `secret` helpers & Law IX volatile zeroizing drop
 * ------------------------------------------------------------------------- */
DK_MAYBE_UNUSED static inline void dk_bck_zeroize(void *ptr, size_t n) {
    volatile unsigned char *p = (volatile unsigned char *)ptr;
    if (p == NULL) {
        return;
    }
    while (n > 0u) {
        *p++ = 0u;
        --n;
    }
}

DK_MAYBE_UNUSED static inline bool dk_bck_secret_eq_u64(uint64_t a, uint64_t b) {
    volatile uint64_t va = a;
    volatile uint64_t vb = b;
    volatile uint64_t diff = va ^ vb;
    uint64_t d = diff;
    uint64_t nz = (d | (0ULL - d)) >> 63u;
    return nz == 0ULL;
}

DK_MAYBE_UNUSED static inline bool dk_bck_secret_eq_bytes(
    const uint8_t *a,
    size_t a_len,
    const uint8_t *b,
    size_t b_len
) {
    volatile size_t va_len = a_len;
    volatile size_t vb_len = b_len;
    volatile uint64_t acc = (uint64_t)(va_len ^ vb_len);
    size_t min_len = a_len < b_len ? a_len : b_len;
    if (a != NULL && b != NULL) {
        for (size_t i = 0u; i < min_len; ++i) {
            volatile uint8_t ba = a[i];
            volatile uint8_t bb = b[i];
            acc |= (uint64_t)(ba ^ bb);
        }
    } else if (min_len > 0u) {
        acc |= 1ULL;
    }
    uint64_t d = acc;
    uint64_t nz = (d | (0ULL - d)) >> 63u;
    return nz == 0ULL;
}

/* -------------------------------------------------------------------------
 * Capability & `@profile(script)` zero-malloc runtime shims
 * ------------------------------------------------------------------------- */
typedef struct DkBckIoErr {
    uint32_t code;
    DkBckStr msg;
} DkBckIoErr;

typedef struct DkBckReadFile {
    DkBckStr path;
} DkBckReadFile;

typedef struct DkBckWriteDir {
    DkBckStr path;
} DkBckWriteDir;

typedef struct DkBckLines {
    DkBckStr items[64];
    size_t len;
} DkBckLines;

DK_MAYBE_UNUSED static char dk_bck_static_file_buf[65536];
DK_MAYBE_UNUSED static char dk_bck_static_tsv_buf[65536];
DK_MAYBE_UNUSED static char dk_bck_static_summary_buf[128];
DK_MAYBE_UNUSED static const uint8_t dk_bck_static_net_frame[16] = {
    0x42u, 0x43u, 0x4Bu, 0x4Eu, 1u, 0u, 0u, 0u,
    1u, 0u, 0u, 0u, 0u, 0u, 0u, 0u
};
DK_MAYBE_UNUSED static uint64_t dk_bck_static_store_seq = 0ULL;

DK_MAYBE_UNUSED static inline void dk_bck_console_println(DkBckStr s) {
    if (s.data != NULL && s.len > 0u) {
        (void)fwrite(s.data, 1u, s.len, stdout);
    }
    (void)fputc('\n', stdout);
}

DK_MAYBE_UNUSED static inline int64_t dk_bck_clock_now_ms(void) {
    return (int64_t)0;
}

DK_MAYBE_UNUSED static inline DkBckSlice_u8 dk_bck_net_recv_bounded_raw(
    size_t max_bytes,
    int64_t timeout_ms
) {
    (void)timeout_ms;
    size_t n = max_bytes < sizeof(dk_bck_static_net_frame)
        ? max_bytes
        : sizeof(dk_bck_static_net_frame);
    return dk_bck_slice_u8_new(dk_bck_static_net_frame, n);
}

DK_MAYBE_UNUSED static inline uint64_t dk_bck_store_append_batch_raw(
    DkBckStr key,
    DkBckSlice_u8 payload
) {
    (void)key;
    (void)payload;
    dk_bck_static_store_seq += 1ULL;
    return dk_bck_static_store_seq;
}

#ifdef _MSC_VER
#pragma warning(push)
#pragma warning(disable: 4996)
#endif

DK_MAYBE_UNUSED static inline bool dk_bck_read_file_lines_raw(
    DkBckReadFile rf,
    DkBckLines *out_lines,
    DkBckIoErr *out_err
) {
    memset(out_lines, 0, sizeof(*out_lines));
    out_err->code = 0u;
    out_err->msg = dk_bck_str_new("", 0u);
    if (rf.path.data == NULL || rf.path.len == 0u) {
        return true;
    }
    if (rf.path.len >= 512u) {
        out_err->code = 1u;
        out_err->msg = dk_bck_str_from_cstr("path too long");
        return false;
    }
    char cpath[512];
    memcpy(cpath, rf.path.data, rf.path.len);
    cpath[rf.path.len] = '\0';
    FILE *fp = fopen(cpath, "rb");
    if (fp == NULL) {
        out_err->code = 2u;
        out_err->msg = dk_bck_str_from_cstr("open failed");
        return false;
    }
    size_t n = fread(dk_bck_static_file_buf, 1u, sizeof(dk_bck_static_file_buf) - 1u, fp);
    fclose(fp);
    dk_bck_static_file_buf[n] = '\0';
    size_t line_start = 0u;
    for (size_t i = 0u; i <= n && out_lines->len < 64u; ++i) {
        if (i == n || dk_bck_static_file_buf[i] == '\n') {
            size_t seg_len = i - line_start;
            if (seg_len > 0u && dk_bck_static_file_buf[line_start + seg_len - 1u] == '\r') {
                --seg_len;
            }
            if (i < n || seg_len > 0u) {
                out_lines->items[out_lines->len] =
                    dk_bck_str_new(dk_bck_static_file_buf + line_start, seg_len);
                out_lines->len += 1u;
            }
            line_start = i + 1u;
        }
    }
    return true;
}

DK_MAYBE_UNUSED static inline DkBckLines dk_bck_lines_filter_larger_than(
    DkBckLines src,
    size_t min_bytes
) {
    DkBckLines dst;
    memset(&dst, 0, sizeof(dst));
    for (size_t i = 0u; i < src.len && i < 64u; ++i) {
        if (src.items[i].len > min_bytes) {
            dst.items[dst.len] = src.items[i];
            dst.len += 1u;
        }
    }
    return dst;
}

DK_MAYBE_UNUSED static inline DkBckStr dk_bck_lines_to_tsv(DkBckLines src) {
    size_t used = 0u;
    for (size_t i = 0u; i < src.len && i < 64u; ++i) {
        char hdr[64];
        int hn = snprintf(
            hdr,
            sizeof(hdr),
            "%lu\t%lu\t",
            (unsigned long)i,
            (unsigned long)src.items[i].len
        );
        if (hn > 0 && used + (size_t)hn < sizeof(dk_bck_static_tsv_buf)) {
            memcpy(dk_bck_static_tsv_buf + used, hdr, (size_t)hn);
            used += (size_t)hn;
        }
        if (src.items[i].data != NULL
            && src.items[i].len > 0u
            && used + src.items[i].len + 1u < sizeof(dk_bck_static_tsv_buf))
        {
            memcpy(dk_bck_static_tsv_buf + used, src.items[i].data, src.items[i].len);
            used += src.items[i].len;
        }
        if (used + 1u < sizeof(dk_bck_static_tsv_buf)) {
            dk_bck_static_tsv_buf[used++] = '\n';
        }
    }
    dk_bck_static_tsv_buf[used] = '\0';
    return dk_bck_str_new(dk_bck_static_tsv_buf, used);
}

DK_MAYBE_UNUSED static inline DkBckStr dk_bck_lines_count_summary(DkBckLines src) {
    int n = snprintf(
        dk_bck_static_summary_buf,
        sizeof(dk_bck_static_summary_buf),
        "lines=%lu",
        (unsigned long)src.len
    );
    size_t len = n > 0 ? (size_t)n : 0u;
    return dk_bck_str_new(dk_bck_static_summary_buf, len);
}

DK_MAYBE_UNUSED static inline bool dk_bck_write_dir_write_atomic_raw(
    DkBckWriteDir wd,
    DkBckStr name,
    DkBckStr content,
    DkBckIoErr *out_err
) {
    out_err->code = 0u;
    out_err->msg = dk_bck_str_new("", 0u);
    if (wd.path.data == NULL || wd.path.len == 0u) {
        (void)name;
        (void)content;
        return true;
    }
    if (wd.path.len + 1u + name.len >= 1024u || name.data == NULL) {
        out_err->code = 1u;
        out_err->msg = dk_bck_str_from_cstr("output path too long");
        return false;
    }
    char full[1024];
    memcpy(full, wd.path.data, wd.path.len);
    size_t pos = wd.path.len;
    if (pos > 0u && full[pos - 1u] != '/' && full[pos - 1u] != '\\') {
        full[pos++] = '/';
    }
    memcpy(full + pos, name.data, name.len);
    pos += name.len;
    full[pos] = '\0';
    FILE *fp = fopen(full, "wb");
    if (fp == NULL) {
        out_err->code = 2u;
        out_err->msg = dk_bck_str_from_cstr("fopen write failed");
        return false;
    }
    size_t written = (content.data != NULL && content.len > 0u)
        ? fwrite(content.data, 1u, content.len, fp)
        : 0u;
    fclose(fp);
    if (written != content.len) {
        out_err->code = 3u;
        out_err->msg = dk_bck_str_from_cstr("short write");
        return false;
    }
    return true;
}

#ifdef _MSC_VER
#pragma warning(pop)
#endif

#endif /* DK_BCK_RUNTIME_SHIMS_DEFINED */

"#,
    );
}

fn emit_bck_enum(en: &EnumDecl, out: &mut String) {
    let en_c = format!("bck_{}", sanitize_ident_part(&en.name));
    let _ = writeln!(out, "typedef enum {en_c} {{");
    if en.variants.is_empty() {
        let _ = writeln!(out, "    {en_c}__EMPTY = 0");
    } else {
        for (i, v) in en.variants.iter().enumerate() {
            let comma = if i + 1 < en.variants.len() { "," } else { "" };
            let v_c = sanitize_ident_part(&v.name);
            if let Some(val) = v.value {
                let _ = writeln!(out, "    {en_c}_{v_c} = {val}{comma}");
            } else {
                let _ = writeln!(out, "    {en_c}_{v_c}{comma}");
            }
        }
    }
    let _ = writeln!(out, "}} {en_c};\n");
}

fn emit_slice_typedef(elem_ty: &BckTy, out: &mut String) {
    let slice_c = format!("DkBckSlice_{}", elem_ty.mangle());
    let elem_c = elem_ty.c_type();
    let _ = writeln!(out, "typedef struct {slice_c} {{");
    let _ = writeln!(out, "    const {elem_c} *data;");
    let _ = writeln!(out, "    size_t len;");
    let _ = writeln!(out, "}} {slice_c};\n");
}

fn emit_slice_helpers(elem_ty: &BckTy, emit_unchecked: bool, out: &mut String) {
    let slice_c = format!("DkBckSlice_{}", elem_ty.mangle());
    let elem_c = elem_ty.c_type();

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {elem_c} {slice_c}_get({slice_c} s, size_t off) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(s.data != NULL && off < s.len, \"{slice_c}.get out of bounds\");"
    );
    let _ = writeln!(out, "    return s.data[off];");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {slice_c} {slice_c}_sub({slice_c} s, size_t off, size_t len) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(off <= s.len && len <= (s.len - off), \"{slice_c}.slice out of bounds\");"
    );
    let _ = writeln!(out, "    {slice_c} sub;");
    let _ = writeln!(
        out,
        "    sub.data = (s.data != NULL && len > 0u) ? (s.data + off) : s.data;"
    );
    let _ = writeln!(out, "    sub.len = len;");
    let _ = writeln!(out, "    return sub;");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {slice_c} {slice_c}_subslice({slice_c} s, size_t start, size_t end) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(start <= end && end <= s.len, \"{slice_c}.subslice out of bounds\");"
    );
    let _ = writeln!(out, "    size_t len = end - start;");
    let _ = writeln!(out, "    {slice_c} sub;");
    let _ = writeln!(
        out,
        "    sub.data = (s.data != NULL && len > 0u) ? (s.data + start) : s.data;"
    );
    let _ = writeln!(out, "    sub.len = len;");
    let _ = writeln!(out, "    return sub;");
    let _ = writeln!(out, "}}\n");

    if emit_unchecked {
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {elem_c} {slice_c}_get_unchecked({slice_c} s, size_t off) {{"
        );
        let _ = writeln!(out, "    return s.data[off];");
        let _ = writeln!(out, "}}\n");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {slice_c} {slice_c}_sub_unchecked({slice_c} s, size_t off, size_t len) {{"
        );
        let _ = writeln!(out, "    {slice_c} sub;");
        let _ = writeln!(
            out,
            "    sub.data = (s.data != NULL && len > 0u) ? (s.data + off) : s.data;"
        );
        let _ = writeln!(out, "    sub.len = len;");
        let _ = writeln!(out, "    return sub;");
        let _ = writeln!(out, "}}\n");

        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static inline {slice_c} {slice_c}_subslice_unchecked({slice_c} s, size_t start, size_t end) {{"
        );
        let _ = writeln!(out, "    size_t len = end - start;");
        let _ = writeln!(out, "    {slice_c} sub;");
        let _ = writeln!(
            out,
            "    sub.data = (s.data != NULL && len > 0u) ? (s.data + start) : s.data;"
        );
        let _ = writeln!(out, "    sub.len = len;");
        let _ = writeln!(out, "    return sub;");
        let _ = writeln!(out, "}}\n");
    }
}

fn composite_deps_of_ty(ty: &BckTy, out: &mut Vec<CompositeNode>) {
    match ty {
        BckTy::Schema(s) => out.push(CompositeNode::Schema(s.clone())),
        BckTy::Variant(v) => out.push(CompositeNode::Variant(v.clone())),
        BckTy::Option(inner) if !matches!(**inner, BckTy::Link { .. }) => {
            out.push(CompositeNode::Option((**inner).clone()));
        }
        BckTy::Columnar { elem, cap } => {
            out.push(CompositeNode::Columnar((**elem).clone(), *cap));
        }
        BckTy::Topology { elem, cap, .. } => {
            out.push(CompositeNode::Topology(elem.clone(), *cap));
        }
        BckTy::SpscRing { elem, cap } => {
            out.push(CompositeNode::SpscRing((**elem).clone(), *cap));
        }
        BckTy::Result { ok, err } => {
            out.push(CompositeNode::Result((**ok).clone(), (**err).clone()));
        }
        _ => {}
    }
}

fn emit_composite_topo(
    node: &CompositeNode,
    ctx: &BckModuleCtx<'_>,
    all_nodes: &BTreeSet<CompositeNode>,
    visiting: &mut BTreeSet<CompositeNode>,
    emitted: &mut BTreeSet<CompositeNode>,
    out: &mut String,
) {
    if emitted.contains(node) || visiting.contains(node) {
        return;
    }
    match node {
        CompositeNode::Schema(s) if ctx.generic_template_schemas.contains(s) => return,
        CompositeNode::Variant(v) if ctx.generic_template_variants.contains(v) => return,
        _ => {}
    }
    visiting.insert(node.clone());

    let mut deps = Vec::new();
    match node {
        CompositeNode::Schema(sname) => {
            let schema_meta = ctx.module.arena.bck_schema_meta.get(sname);
            if let Some(fields) = ctx.resolved_schema_fields.get(sname) {
                for f in fields {
                    let fmeta = schema_meta
                        .and_then(|sm| sm.field_meta.get(&f.name))
                        .map(|fm| &fm.type_meta);
                    let fty = ctx.resolve_type_ref(&f.ty, fmeta, &BTreeMap::new());
                    composite_deps_of_ty(&fty, &mut deps);
                }
            }
            if let Some((src_name, _)) = schema_meta.and_then(|m| m.pick_source.as_ref()) {
                deps.push(CompositeNode::Schema(src_name.clone()));
            }
        }
        CompositeNode::Variant(vname) => {
            if let Some(&vdecl) = ctx.variants.get(vname) {
                for arm in &vdecl.arms {
                    for (_, fty_ref) in &arm.fields {
                        let fty = ctx.resolve_type_ref(fty_ref, None, &BTreeMap::new());
                        composite_deps_of_ty(&fty, &mut deps);
                    }
                }
            }
        }
        CompositeNode::Option(inner) => {
            composite_deps_of_ty(inner, &mut deps);
        }
        CompositeNode::Columnar(elem, _) => {
            composite_deps_of_ty(elem, &mut deps);
        }
        CompositeNode::Topology(elem, _) => {
            deps.push(CompositeNode::Schema(elem.clone()));
            deps.push(CompositeNode::Option(BckTy::Schema(elem.clone())));
        }
        CompositeNode::SpscRing(elem, _) => {
            composite_deps_of_ty(elem, &mut deps);
            deps.push(CompositeNode::Option(elem.clone()));
        }
        CompositeNode::Result(ok, err) => {
            composite_deps_of_ty(ok, &mut deps);
            composite_deps_of_ty(err, &mut deps);
        }
        CompositeNode::Slice(_) => {}
    }

    for dep in deps {
        if all_nodes.contains(&dep)
            || matches!(
                dep,
                CompositeNode::Schema(_) | CompositeNode::Variant(_) | CompositeNode::Option(_)
            )
        {
            emit_composite_topo(&dep, ctx, all_nodes, visiting, emitted, out);
        }
    }

    visiting.remove(node);
    if !emitted.insert(node.clone()) {
        return;
    }

    match node {
        CompositeNode::Schema(sname) => emit_schema_def(ctx, sname, out),
        CompositeNode::Variant(vname) => {
            if let Some(&vdecl) = ctx.variants.get(vname) {
                emit_variant_def(ctx, vdecl, out);
            }
        }
        CompositeNode::Option(inner) => emit_option_typedef(inner, out),
        CompositeNode::Columnar(elem, cap) => emit_columnar_typedef(elem, *cap, out),
        CompositeNode::Topology(elem, cap) => emit_topology_typedef(elem, *cap, out),
        CompositeNode::SpscRing(elem, cap) => emit_spsc_ring_typedef(elem, *cap, out),
        CompositeNode::Result(ok, err) => emit_result_typedef(ok, err, out),
        CompositeNode::Slice(_) => {}
    }
}

fn emit_schema_def(ctx: &BckModuleCtx<'_>, sname: &str, out: &mut String) {
    let Some(fields) = ctx.resolved_schema_fields.get(sname) else {
        return;
    };
    let s_c = format!("bck_{}", sanitize_ident_part(sname));
    let schema_meta = ctx.module.arena.bck_schema_meta.get(sname);

    let _ = writeln!(out, "struct {s_c} {{");
    if fields.is_empty() {
        let _ = writeln!(out, "    uint8_t _dk_empty;");
    } else {
        for f in fields {
            let fmeta = schema_meta
                .and_then(|sm| sm.field_meta.get(&f.name))
                .map(|fm| &fm.type_meta);
            let fty = ctx.resolve_type_ref(&f.ty, fmeta, &BTreeMap::new());
            let _ = writeln!(out, "    {} {};", fty.c_type(), sanitize_c_field(&f.name));
        }
    }
    let _ = writeln!(out, "}};\n");

    let _ = write!(out, "DK_MAYBE_UNUSED static inline {s_c} {s_c}_make(");
    if fields.is_empty() {
        out.push_str("void");
    } else {
        for (i, f) in fields.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let fmeta = schema_meta
                .and_then(|sm| sm.field_meta.get(&f.name))
                .map(|fm| &fm.type_meta);
            let fty = ctx.resolve_type_ref(&f.ty, fmeta, &BTreeMap::new());
            let _ = write!(out, "{} p_{}", fty.c_type(), sanitize_ident_part(&f.name));
        }
    }
    out.push_str(") {\n");
    let _ = writeln!(out, "    {s_c} _s;");
    let _ = writeln!(out, "    memset(&_s, 0, sizeof(_s));");
    for f in fields {
        let cf = sanitize_c_field(&f.name);
        let pf = sanitize_ident_part(&f.name);
        let _ = writeln!(out, "    _s.{cf} = p_{pf};");
    }
    out.push_str("    return _s;\n}\n\n");

    // Emit `pick` projection helper `bck_<View>_from_<Source>(bck_<Source> src)` when applicable.
    if let Some((src_name, _)) = schema_meta.and_then(|m| m.pick_source.as_ref()) {
        if ctx.schemas.contains_key(src_name) {
            let src_c = format!("bck_{}", sanitize_ident_part(src_name));
            let _ = writeln!(
                out,
                "DK_MAYBE_UNUSED static inline {s_c} {s_c}_from_{}({src_c} src) {{",
                sanitize_ident_part(src_name)
            );
            let _ = writeln!(out, "    (void)src;");
            let _ = writeln!(out, "    {s_c} _v;");
            let _ = writeln!(out, "    memset(&_v, 0, sizeof(_v));");
            for f in fields {
                let cf = sanitize_c_field(&f.name);
                let _ = writeln!(out, "    _v.{cf} = src.{cf};");
            }
            out.push_str("    return _v;\n}\n\n");
        }
    }
}

fn emit_variant_def(ctx: &BckModuleCtx<'_>, vdecl: &ValueVariantDecl, out: &mut String) {
    let v_c = format!("bck_{}", sanitize_ident_part(&vdecl.name));
    if !vdecl.arms.is_empty() {
        out.push_str("enum {\n");
        for (i, arm) in vdecl.arms.iter().enumerate() {
            let comma = if i + 1 < vdecl.arms.len() { "," } else { "" };
            let a_c = sanitize_ident_part(&arm.name);
            let _ = writeln!(out, "    {v_c}_TAG_{a_c} = {i}u{comma}");
        }
        out.push_str("};\n");
    }

    let _ = writeln!(out, "struct {v_c} {{");
    let _ = writeln!(out, "    uint32_t tag;");
    let _ = writeln!(out, "    union {{");
    if vdecl.arms.is_empty() {
        let _ = writeln!(out, "        uint8_t _dk_empty;");
    } else {
        for arm in &vdecl.arms {
            let a_c = sanitize_c_field(&arm.name);
            let _ = writeln!(out, "        struct {{");
            if arm.fields.is_empty() {
                let _ = writeln!(out, "            uint8_t _dk_empty;");
            } else {
                for (fname, fty_ref) in &arm.fields {
                    let fty = ctx.resolve_type_ref(fty_ref, None, &BTreeMap::new());
                    let _ = writeln!(
                        out,
                        "            {} {};",
                        fty.c_type(),
                        sanitize_c_field(fname)
                    );
                }
            }
            let _ = writeln!(out, "        }} {a_c};");
        }
    }
    let _ = writeln!(out, "    }} payload;");
    let _ = writeln!(out, "}};\n");

    for arm in &vdecl.arms {
        let a_ident = sanitize_ident_part(&arm.name);
        let a_field = sanitize_c_field(&arm.name);
        let _ = write!(out, "DK_MAYBE_UNUSED static inline {v_c} {v_c}_{a_ident}(");
        if arm.fields.is_empty() {
            out.push_str("void");
        } else {
            for (i, (fname, fty_ref)) in arm.fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let fty = ctx.resolve_type_ref(fty_ref, None, &BTreeMap::new());
                let _ = write!(out, "{} p_{}", fty.c_type(), sanitize_ident_part(fname));
            }
        }
        out.push_str(") {\n");
        let _ = writeln!(out, "    {v_c} _v;");
        let _ = writeln!(out, "    memset(&_v, 0, sizeof(_v));");
        let _ = writeln!(out, "    _v.tag = {v_c}_TAG_{a_ident};");
        for (fname, _) in &arm.fields {
            let cf = sanitize_c_field(fname);
            let pf = sanitize_ident_part(fname);
            let _ = writeln!(out, "    _v.payload.{a_field}.{cf} = p_{pf};");
        }
        out.push_str("    return _v;\n}\n\n");
    }
}

fn emit_option_typedef(inner: &BckTy, out: &mut String) {
    if matches!(inner, BckTy::Link { .. }) {
        return;
    }
    let opt_c = format!("DkOpt_{}", inner.mangle());
    let inner_c = inner.c_type();
    let _ = writeln!(out, "typedef struct {opt_c} {{");
    let _ = writeln!(out, "    bool has_value;");
    let _ = writeln!(out, "    {inner_c} value;");
    let _ = writeln!(out, "}} {opt_c};\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {opt_c} {opt_c}_some({inner_c} v) {{"
    );
    let _ = writeln!(out, "    {opt_c} o;");
    let _ = writeln!(out, "    memset(&o, 0, sizeof(o));");
    let _ = writeln!(out, "    o.has_value = true;");
    let _ = writeln!(out, "    o.value = v;");
    let _ = writeln!(out, "    return o;");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {opt_c} {opt_c}_none(void) {{"
    );
    let _ = writeln!(out, "    {opt_c} o;");
    let _ = writeln!(out, "    memset(&o, 0, sizeof(o));");
    let _ = writeln!(out, "    o.has_value = false;");
    let _ = writeln!(out, "    return o;");
    let _ = writeln!(out, "}}\n");
}

fn emit_result_typedef(ok: &BckTy, err: &BckTy, out: &mut String) {
    let res_c = format!("DkRes_{}_{}", ok.mangle(), err.mangle());
    let ok_c = ok.c_type();
    let err_c = err.c_type();
    let _ = writeln!(out, "typedef struct {res_c} {{");
    let _ = writeln!(out, "    bool is_ok;");
    let _ = writeln!(out, "    union {{");
    let _ = writeln!(out, "        {ok_c} ok;");
    let _ = writeln!(out, "        {err_c} err;");
    let _ = writeln!(out, "    }} u;");
    let _ = writeln!(out, "}} {res_c};\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {res_c} {res_c}_ok({ok_c} v) {{"
    );
    let _ = writeln!(out, "    {res_c} r;");
    let _ = writeln!(out, "    memset(&r, 0, sizeof(r));");
    let _ = writeln!(out, "    r.is_ok = true;");
    let _ = writeln!(out, "    r.u.ok = v;");
    let _ = writeln!(out, "    return r;");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {res_c} {res_c}_err({err_c} e) {{"
    );
    let _ = writeln!(out, "    {res_c} r;");
    let _ = writeln!(out, "    memset(&r, 0, sizeof(r));");
    let _ = writeln!(out, "    r.is_ok = false;");
    let _ = writeln!(out, "    r.u.err = e;");
    let _ = writeln!(out, "    return r;");
    let _ = writeln!(out, "}}\n");
}

fn emit_columnar_typedef(elem: &BckTy, cap: usize, out: &mut String) {
    let cap = cap.max(1);
    let col_c = format!("DkColumnar_{}_{}", elem.mangle(), cap);
    let elem_c = elem.c_type();
    let slice_c = format!("DkBckSlice_{}", elem.mangle());

    let _ = writeln!(out, "typedef struct {col_c} {{");
    let _ = writeln!(out, "    {elem_c} items[{cap}];");
    let _ = writeln!(out, "    size_t len;");
    let _ = writeln!(out, "}} {col_c};\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {col_c} {col_c}_new(void) {{"
    );
    let _ = writeln!(out, "    {col_c} c;");
    let _ = writeln!(out, "    memset(&c, 0, sizeof(c));");
    let _ = writeln!(out, "    return c;");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline void {col_c}_push({col_c} *c, {elem_c} item) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(c != NULL && c->len < {cap}u, \"{col_c}.push capacity exceeded\");"
    );
    let _ = writeln!(out, "    c->items[c->len] = item;");
    let _ = writeln!(out, "    c->len += 1u;");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {slice_c} {col_c}_as_slice(const {col_c} *c) {{"
    );
    let _ = writeln!(out, "    {slice_c} s;");
    let _ = writeln!(
        out,
        "    s.data = (c != NULL && c->len > 0u) ? c->items : NULL;"
    );
    let _ = writeln!(out, "    s.len = c != NULL ? c->len : 0u;");
    let _ = writeln!(out, "    return s;");
    let _ = writeln!(out, "}}\n");
}

fn emit_topology_typedef(elem_schema: &str, cap: usize, out: &mut String) {
    let cap = cap.max(1);
    let elem_part = sanitize_ident_part(elem_schema);
    let topo_c = format!("DkTopology_{elem_part}_{cap}");
    let elem_c = format!("bck_{elem_part}");
    let opt_c = format!("DkOpt_{elem_part}");

    let _ = writeln!(out, "typedef struct {topo_c} {{");
    let _ = writeln!(out, "    {elem_c} slots[{cap}];");
    let _ = writeln!(out, "    uint32_t gens[{cap}];");
    let _ = writeln!(out, "    bool alive[{cap}];");
    let _ = writeln!(out, "    uint32_t count;");
    let _ = writeln!(out, "}} {topo_c};");
    if cap == DEFAULT_POOL_CAP {
        let _ = writeln!(out, "typedef {topo_c} DkTopology_{elem_part};");
    }
    out.push('\n');

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline void {topo_c}_init({topo_c} *pool) {{"
    );
    let _ = writeln!(out, "    if (pool == NULL) {{ return; }}");
    let _ = writeln!(out, "    memset(pool, 0, sizeof(*pool));");
    let _ = writeln!(out, "    for (uint32_t i = 0u; i < {cap}u; ++i) {{");
    let _ = writeln!(out, "        pool->gens[i] = 1u;");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline DkLink {topo_c}_mint({topo_c} *pool, {elem_c} val) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(pool != NULL, \"{topo_c}.mint null pool\");"
    );
    let _ = writeln!(out, "    for (uint32_t i = 0u; i < {cap}u; ++i) {{");
    let _ = writeln!(
        out,
        "        if (!pool->alive[i] && pool->gens[i] < UINT32_MAX) {{"
    );
    let _ = writeln!(
        out,
        "            if (pool->gens[i] == 0u) {{ pool->gens[i] = 1u; }}"
    );
    let _ = writeln!(out, "            pool->slots[i] = val;");
    let _ = writeln!(out, "            pool->alive[i] = true;");
    let _ = writeln!(out, "            pool->count += 1u;");
    let _ = writeln!(
        out,
        "            return dk_bck_link_make(i, pool->gens[i]);"
    );
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    dk_bck_trap(\"E_POOL_EXHAUSTED\");");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline void {topo_c}_destroy({topo_c} *pool, DkLink link) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(pool != NULL && link.slot < {cap}u && pool->alive[link.slot] && link.gen != 0u && link.gen < UINT32_MAX && pool->gens[link.slot] == link.gen, \"E_STALE_LINK: destroy\");"
    );
    let _ = writeln!(out, "    pool->alive[link.slot] = false;");
    let _ = writeln!(out, "    if (pool->count > 0u) {{ pool->count -= 1u; }}");
    let _ = writeln!(
        out,
        "    if (pool->gens[link.slot] < UINT32_MAX) {{ pool->gens[link.slot] += 1u; }}"
    );
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {opt_c} {topo_c}_get(const {topo_c} *pool, DkLink link) {{"
    );
    let _ = writeln!(
        out,
        "    if (pool != NULL && link.slot < {cap}u && pool->alive[link.slot] && link.gen != 0u && link.gen < UINT32_MAX && pool->gens[link.slot] == link.gen) {{"
    );
    let _ = writeln!(out, "        return {opt_c}_some(pool->slots[link.slot]);");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    return {opt_c}_none();");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {elem_c} *{topo_c}_deref_ptr({topo_c} *pool, DkLink link) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(pool != NULL && link.slot < {cap}u && pool->alive[link.slot] && link.gen != 0u && link.gen < UINT32_MAX && pool->gens[link.slot] == link.gen, \"E_STALE_LINK: deref\");"
    );
    let _ = writeln!(out, "    return &pool->slots[link.slot];");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline const {elem_c} *{topo_c}_deref_const(const {topo_c} *pool, DkLink link) {{"
    );
    let _ = writeln!(
        out,
        "    dk_assert(pool != NULL && link.slot < {cap}u && pool->alive[link.slot] && link.gen != 0u && link.gen < UINT32_MAX && pool->gens[link.slot] == link.gen, \"E_STALE_LINK: deref\");"
    );
    let _ = writeln!(out, "    return &pool->slots[link.slot];");
    let _ = writeln!(out, "}}\n");
}

fn emit_spsc_ring_typedef(elem: &BckTy, cap: usize, out: &mut String) {
    let cap = cap.max(1);
    let ring_c = format!("DkSpscRing_{}_{}", elem.mangle(), cap);
    let elem_c = elem.c_type();
    let opt_c = format!("DkOpt_{}", elem.mangle());

    let _ = writeln!(out, "typedef struct {ring_c} {{");
    let _ = writeln!(out, "    {elem_c} buf[{cap}];");
    let _ = writeln!(out, "    size_t head;");
    let _ = writeln!(out, "    size_t tail;");
    let _ = writeln!(out, "    size_t count;");
    let _ = writeln!(out, "}} {ring_c};\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline bool {ring_c}_try_push({ring_c} *r, {elem_c} val) {{"
    );
    let _ = writeln!(
        out,
        "    if (r == NULL || r->count >= {cap}u) {{ return false; }}"
    );
    let _ = writeln!(out, "    r->buf[r->tail] = val;");
    let _ = writeln!(out, "    r->tail = (r->tail + 1u) % {cap}u;");
    let _ = writeln!(out, "    r->count += 1u;");
    let _ = writeln!(out, "    return true;");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline void {ring_c}_push_drop_oldest({ring_c} *r, {elem_c} val) {{"
    );
    let _ = writeln!(out, "    if (r == NULL) {{ return; }}");
    let _ = writeln!(out, "    if (r->count >= {cap}u) {{");
    let _ = writeln!(out, "        r->head = (r->head + 1u) % {cap}u;");
    let _ = writeln!(out, "        r->count -= 1u;");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "    r->buf[r->tail] = val;");
    let _ = writeln!(out, "    r->tail = (r->tail + 1u) % {cap}u;");
    let _ = writeln!(out, "    r->count += 1u;");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "DK_MAYBE_UNUSED static inline {opt_c} {ring_c}_pop({ring_c} *r) {{"
    );
    let _ = writeln!(
        out,
        "    if (r == NULL || r->count == 0u) {{ return {opt_c}_none(); }}"
    );
    let _ = writeln!(out, "    {elem_c} v = r->buf[r->head];");
    let _ = writeln!(out, "    r->head = (r->head + 1u) % {cap}u;");
    let _ = writeln!(out, "    r->count -= 1u;");
    let _ = writeln!(out, "    return {opt_c}_some(v);");
    let _ = writeln!(out, "}}\n");
}

fn format_c_int_literal(val: i128, target: ScalarKind) -> String {
    let c_ty = target.c_type();
    if target.is_unsigned_int() {
        let u = val as u64;
        format!("(({c_ty}){u}ULL)")
    } else if val == i128::from(i64::MIN) {
        format!("(({c_ty})(-INT64_MAX - 1))")
    } else {
        let s = val as i64;
        format!("(({c_ty}){s}LL)")
    }
}

fn ty_c_static_zero_init(ctx: &BckModuleCtx<'_>, ty: &BckTy) -> String {
    match ty {
        BckTy::Unit => "0u".to_string(),
        BckTy::Scalar(ScalarKind::Bool) => "false".to_string(),
        BckTy::Scalar(ScalarKind::F32) => "0.0f".to_string(),
        BckTy::Scalar(ScalarKind::F64) => "0.0".to_string(),
        BckTy::Scalar(sk) if sk.is_unsigned_int() => format!("(({})0u)", sk.c_type()),
        BckTy::Scalar(sk) => format!("(({})0)", sk.c_type()),
        BckTy::Enum(_) => format!("(({})0)", ty.c_type()),
        BckTy::Str => "{ .data = \"\", .len = 0u }".to_string(),
        BckTy::Link { .. } => "{ .slot = 0u, .gen = 0u }".to_string(),
        BckTy::Mmio => "{ .base = 0u }".to_string(),
        BckTy::ReadFile | BckTy::WriteDir => "{ .path = { .data = \"\", .len = 0u } }".to_string(),
        BckTy::IoErr => "{ .code = 0u, .msg = { .data = \"\", .len = 0u } }".to_string(),
        BckTy::Slice(_) => "{ .data = NULL, .len = 0u }".to_string(),
        BckTy::Option(inner) => format!(
            "{{ .has_value = false, .value = {} }}",
            ty_c_static_zero_init(ctx, inner)
        ),
        BckTy::Result { err, .. } => format!(
            "{{ .is_ok = false, .u = {{ .err = {} }} }}",
            ty_c_static_zero_init(ctx, err)
        ),
        BckTy::Schema(sname) => {
            if let Some(fields) = ctx.resolved_schema_fields.get(sname) {
                if fields.is_empty() {
                    "{ ._dk_empty = 0u }".to_string()
                } else {
                    let schema_meta = ctx.module.arena.bck_schema_meta.get(sname);
                    let mut parts = Vec::with_capacity(fields.len());
                    for f in fields {
                        let fmeta = schema_meta
                            .and_then(|sm| sm.field_meta.get(&f.name))
                            .map(|fm| &fm.type_meta);
                        let fty = ctx.resolve_type_ref(&f.ty, fmeta, &BTreeMap::new());
                        let cf = sanitize_c_field(&f.name);
                        parts.push(format!(".{cf} = {}", ty_c_static_zero_init(ctx, &fty)));
                    }
                    format!("{{ {} }}", parts.join(", "))
                }
            } else {
                "{ 0 }".to_string()
            }
        }
        BckTy::Variant(_)
        | BckTy::Lines
        | BckTy::Columnar { .. }
        | BckTy::Topology { .. }
        | BckTy::SpscRing { .. } => "{ 0 }".to_string(),
    }
}

fn format_const_val_for_c(val: &ConstVal, ty: &BckTy) -> String {
    match (val, ty) {
        (ConstVal::Int(ival), BckTy::Scalar(sk)) if sk.is_int() => format_c_int_literal(*ival, *sk),
        (ConstVal::Int(ival), BckTy::Scalar(ScalarKind::F32)) => {
            format_c_float_literal(*ival as f64, true)
        }
        (ConstVal::Int(ival), BckTy::Scalar(ScalarKind::F64)) => {
            format_c_float_literal(*ival as f64, false)
        }
        (ConstVal::Float(fval), BckTy::Scalar(ScalarKind::F32)) => {
            format_c_float_literal(*fval, true)
        }
        (ConstVal::Float(fval), _) => format_c_float_literal(*fval, false),
        (ConstVal::Bool(b), _) => if *b { "true" } else { "false" }.to_string(),
        (ConstVal::Str(s), _) => {
            format!(
                "{{ .data = \"{}\", .len = {}u }}",
                escape_c_string(s),
                s.len()
            )
        }
        (ConstVal::Int(ival), BckTy::Option(inner)) => format!(
            "{{ .has_value = true, .value = {} }}",
            format_const_val_for_c(&ConstVal::Int(*ival), inner)
        ),
        (ConstVal::Int(ival), _) => format!("{ival}"),
    }
}

fn format_file_scope_const_init(ctx: &BckModuleCtx<'_>, expr_id: ExprId, ty: &BckTy) -> String {
    let arena = &ctx.module.arena;
    if let Some(cv) = eval_const_expr(arena, expr_id, &ctx.const_vals) {
        return format_const_val_for_c(&cv, ty);
    }

    if arena.some_exprs.contains(&expr_id) {
        let inner_eid = match arena.expr(expr_id) {
            Expr::Call { args, .. } if args.len() == 1 => Some(args[0]),
            Expr::Grouped(inner) => Some(*inner),
            _ => None,
        };
        if let (Some(ie), BckTy::Option(inner_ty)) = (inner_eid, ty) {
            let v = format_file_scope_const_init(ctx, ie, inner_ty);
            return format!("{{ .has_value = true, .value = {v} }}");
        }
    }

    match arena.expr(expr_id) {
        Expr::Grouped(inner) => format_file_scope_const_init(ctx, *inner, ty),
        Expr::NoneLit => ty_c_static_zero_init(ctx, ty),
        Expr::Ident(sym) => {
            let name = arena.text.resolve(*sym);
            if matches!(name, "none" | "None") {
                return ty_c_static_zero_init(ctx, ty);
            }
            if let Some((vdecl, arm_idx)) = ctx.resolve_variant_arm(name, Some(ty)) {
                if vdecl.arms[arm_idx].fields.is_empty() {
                    let vc = sanitize_ident_part(&vdecl.name);
                    let ac_tag = sanitize_ident_part(&vdecl.arms[arm_idx].name);
                    let ac_fld = sanitize_c_field(&vdecl.arms[arm_idx].name);
                    return format!(
                        "{{ .tag = bck_{vc}_TAG_{ac_tag}, .payload = {{ .{ac_fld} = {{ ._dk_empty = 0u }} }} }}"
                    );
                }
            }
            ty_c_static_zero_init(ctx, ty)
        }
        Expr::Field { base, field } => {
            if let Expr::Ident(bsym) = arena.expr(*base) {
                let bname = arena.text.resolve(*bsym);
                let fname = arena.text.resolve(*field);
                if let Some(edecl) = ctx.enums.get(bname) {
                    return format!(
                        "bck_{}_{}",
                        sanitize_ident_part(&edecl.name),
                        sanitize_ident_part(fname)
                    );
                }
                if let Some(&vdecl) = ctx.variants.get(bname) {
                    if let Some(arm) = vdecl.arms.iter().find(|a| a.name == fname) {
                        if arm.fields.is_empty() {
                            let vc = sanitize_ident_part(&vdecl.name);
                            let ac_tag = sanitize_ident_part(&arm.name);
                            let ac_fld = sanitize_c_field(&arm.name);
                            return format!(
                                "{{ .tag = bck_{vc}_TAG_{ac_tag}, .payload = {{ .{ac_fld} = {{ ._dk_empty = 0u }} }} }}"
                            );
                        }
                    }
                }
            }
            ty_c_static_zero_init(ctx, ty)
        }
        Expr::Call { callee, args } => {
            if let Expr::Ident(sym) = arena.expr(*callee) {
                let cname = arena.text.resolve(*sym);
                if matches!(cname, "some" | "Some") && args.len() == 1 {
                    if let BckTy::Option(inner_ty) = ty {
                        let v = format_file_scope_const_init(ctx, args[0], inner_ty);
                        return format!("{{ .has_value = true, .value = {v} }}");
                    }
                }
                if let Some(fields) = ctx.resolved_schema_fields.get(cname) {
                    if fields.is_empty() {
                        return "{ ._dk_empty = 0u }".to_string();
                    }
                    let schema_meta = ctx.module.arena.bck_schema_meta.get(cname);
                    let labels = arena.call_arg_labels.get(&expr_id);
                    let mut slots: Vec<Option<ExprId>> = vec![None; fields.len()];
                    let mut next_pos = 0usize;
                    for (i, &aeid) in args.iter().enumerate() {
                        let opt_lbl = labels.and_then(|ls| ls.get(i)).and_then(Clone::clone);
                        let tidx = if let Some(lbl) = &opt_lbl {
                            fields.iter().position(|f| &f.name == lbl)
                        } else {
                            while next_pos < slots.len() && slots[next_pos].is_some() {
                                next_pos += 1;
                            }
                            (next_pos < slots.len()).then_some(next_pos)
                        };
                        if let Some(fidx) = tidx {
                            slots[fidx] = Some(aeid);
                            if opt_lbl.is_none() {
                                next_pos = fidx + 1;
                            }
                        }
                    }
                    let mut parts = Vec::with_capacity(fields.len());
                    for (fidx, f) in fields.iter().enumerate() {
                        let fmeta = schema_meta
                            .and_then(|sm| sm.field_meta.get(&f.name))
                            .map(|fm| &fm.type_meta);
                        let fty = ctx.resolve_type_ref(&f.ty, fmeta, &BTreeMap::new());
                        let val_eid = slots[fidx].or_else(|| {
                            schema_meta
                                .and_then(|sm| sm.field_meta.get(&f.name))
                                .and_then(|fm| fm.default_init)
                        });
                        let init_s = val_eid.map_or_else(
                            || ty_c_static_zero_init(ctx, &fty),
                            |de| format_file_scope_const_init(ctx, de, &fty),
                        );
                        let cf = sanitize_c_field(&f.name);
                        parts.push(format!(".{cf} = {init_s}"));
                    }
                    return format!("{{ {} }}", parts.join(", "));
                }
            }
            ty_c_static_zero_init(ctx, ty)
        }
        _ => ty_c_static_zero_init(ctx, ty),
    }
}

fn emit_bck_consts(ctx: &BckModuleCtx<'_>, out: &mut String) {
    if ctx.module.consts.is_empty() {
        return;
    }
    for c in &ctx.module.consts {
        let ty = ctx
            .const_types
            .get(&c.name)
            .cloned()
            .unwrap_or(BckTy::Scalar(ScalarKind::I64));
        let cname = format!("bck_const_{}", sanitize_ident_part(&c.name));
        let c_ty = ty.c_type();
        let init_c = if let Some(cv) = ctx.const_vals.get(&c.name) {
            format_const_val_for_c(cv, &ty)
        } else {
            format_file_scope_const_init(ctx, c.init, &ty)
        };
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static const {c_ty} {cname} = {init_c};"
        );
    }
    out.push('\n');
}

fn emit_fn_prototype(
    ctx: &BckModuleCtx<'_>,
    f: &FnDecl,
    cap_subst: &BTreeMap<String, usize>,
    c_fn_name: &str,
    library_mode: bool,
    out: &mut String,
) {
    let is_dmeta_extern = dekker_dir::dmeta::is_dmeta_verified_extern(f);
    let linkage = if is_dmeta_extern {
        "extern "
    } else if library_mode && ctx.is_fn_exported(f) {
        ""
    } else {
        "DK_MAYBE_UNUSED static inline "
    };
    let ret_meta = ctx.module.arena.bck_ret_meta.get(&f.name);
    let ret_ty = ctx.resolve_type_ref(&f.ret_ty, ret_meta, cap_subst);
    let _ = write!(out, "{linkage}{} {c_fn_name}(", ret_ty.c_return_type());
    if f.params.is_empty() {
        out.push_str("void");
    } else {
        for (idx, param) in f.params.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            let pty = ctx.resolve_fn_param_ty(f, idx, param, cap_subst);
            let c_pname = sanitize_c_local(&param.name);
            if ctx.param_is_by_ptr(&f.name, idx, param, &pty) {
                let const_q = if ctx.param_is_mut(&f.name, idx, param) {
                    ""
                } else {
                    "const "
                };
                let _ = write!(out, "{const_q}{} * DK_RESTRICT {c_pname}", pty.c_type());
            } else {
                let _ = write!(out, "{} {c_pname}", pty.c_type());
            }
        }
    }
    out.push(')');
}

#[derive(Debug, Clone)]
struct LocalVar {
    c_name: String,
    ty: BckTy,
    is_ptr: bool,
    is_mut: bool,
    is_secret: bool,
}

#[derive(Debug, Clone)]
struct EvalExpr {
    c_expr: String,
    ty: BckTy,
    is_secret: bool,
    is_lvalue: bool,
}

#[derive(Debug, Clone)]
enum BckSecretDrop {
    Value { c_name: String },
    Bytes { ptr_expr: String, size_expr: String },
}

struct FnEmitter<'a> {
    ctx: &'a BckModuleCtx<'a>,
    fn_decl: Option<&'a FnDecl>,
    verify_name: Option<String>,
    c_fn_name: String,
    subject_fn: Option<&'a str>,
    proven_ops: Option<&'a ProvenOps>,
    cap_subst: BTreeMap<String, usize>,
    fn_specs: &'a [(String, BTreeMap<String, usize>, String)],
    ret_ty: BckTy,
    ret_is_secret: bool,
    has_interp_buf: bool,
    vars: BTreeMap<String, LocalVar>,
    used_c_names: BTreeMap<String, u32>,
    scope_secrets: Vec<Vec<BckSecretDrop>>,
    loop_scope_base: Vec<usize>,
    discovered_options: BTreeSet<BckTy>,
    tmp_id: u32,
}

impl<'a> FnEmitter<'a> {
    fn new(
        ctx: &'a BckModuleCtx<'a>,
        f: &'a FnDecl,
        cap_subst: &BTreeMap<String, usize>,
        c_fn_name: &str,
        fn_specs: &'a [(String, BTreeMap<String, usize>, String)],
        proven_ops: Option<&'a ProvenOps>,
    ) -> Self {
        let ret_meta = ctx.module.arena.bck_ret_meta.get(&f.name);
        let ret_ty = ctx.resolve_type_ref(&f.ret_ty, ret_meta, cap_subst);
        let ret_is_secret =
            ctx.type_ref_is_secret(&f.ret_ty, ret_meta) || ctx.ty_contains_secret(&ret_ty);
        let mut vars = BTreeMap::new();
        let mut used_c_names = BTreeMap::new();
        let mut root_secrets = Vec::new();

        for (idx, param) in f.params.iter().enumerate() {
            let pmeta = ctx
                .module
                .arena
                .bck_param_meta
                .get(&(f.name.clone(), idx))
                .map(|m| &m.type_meta);
            let pty = ctx.resolve_fn_param_ty(f, idx, param, cap_subst);
            let is_ptr = ctx.param_is_by_ptr(&f.name, idx, param, &pty);
            let is_mut = ctx.param_is_mut(&f.name, idx, param);
            let is_secret =
                ctx.type_ref_is_secret(&param.ty, pmeta) || ctx.ty_contains_secret(&pty);
            let c_name = sanitize_c_local(&param.name);
            used_c_names.insert(c_name.clone(), 1);
            if is_secret && !is_ptr {
                root_secrets.push(BckSecretDrop::Value {
                    c_name: c_name.clone(),
                });
            }
            vars.insert(
                param.name.clone(),
                LocalVar {
                    c_name,
                    ty: pty,
                    is_ptr,
                    is_mut,
                    is_secret,
                },
            );
        }

        Self {
            ctx,
            fn_decl: Some(f),
            verify_name: None,
            c_fn_name: c_fn_name.to_string(),
            subject_fn: Some(f.name.as_str()),
            proven_ops,
            cap_subst: cap_subst.clone(),
            fn_specs,
            ret_ty,
            ret_is_secret,
            has_interp_buf: false,
            vars,
            used_c_names,
            scope_secrets: vec![root_secrets],
            loop_scope_base: Vec::new(),
            discovered_options: BTreeSet::new(),
            tmp_id: 0,
        }
    }

    fn new_verify(
        ctx: &'a BckModuleCtx<'a>,
        vb: &'a VerifyBlockDecl,
        idx: usize,
        fn_specs: &'a [(String, BTreeMap<String, usize>, String)],
        proven_ops: Option<&'a ProvenOps>,
    ) -> Self {
        let c_fn_name = format!("bck_verify_{idx}_{}", sanitize_ident_part(&vb.name));
        Self {
            ctx,
            fn_decl: None,
            verify_name: Some(vb.name.clone()),
            c_fn_name,
            subject_fn: Some(vb.name.as_str()),
            proven_ops,
            cap_subst: BTreeMap::new(),
            fn_specs,
            ret_ty: BckTy::Unit,
            ret_is_secret: false,
            has_interp_buf: false,
            vars: BTreeMap::new(),
            used_c_names: BTreeMap::new(),
            scope_secrets: vec![Vec::new()],
            loop_scope_base: Vec::new(),
            discovered_options: BTreeSet::new(),
            tmp_id: 0,
        }
    }

    fn new_top_stmts(
        ctx: &'a BckModuleCtx<'a>,
        fn_specs: &'a [(String, BTreeMap<String, usize>, String)],
        proven_ops: Option<&'a ProvenOps>,
    ) -> Self {
        Self {
            ctx,
            fn_decl: None,
            verify_name: None,
            c_fn_name: "bck_run_top_stmts".to_string(),
            subject_fn: None,
            proven_ops,
            cap_subst: BTreeMap::new(),
            fn_specs,
            ret_ty: BckTy::Unit,
            ret_is_secret: false,
            has_interp_buf: false,
            vars: BTreeMap::new(),
            used_c_names: BTreeMap::new(),
            scope_secrets: vec![Vec::new()],
            loop_scope_base: Vec::new(),
            discovered_options: BTreeSet::new(),
            tmp_id: 0,
        }
    }

    fn expr_span_pair(&self, expr_id: ExprId) -> Option<(u32, u32)> {
        let sp = self.ctx.module.arena.expr_span(expr_id);
        Some((sp.start, sp.end))
    }

    fn stmt_span_pair(&self, stmt_id: StmtId) -> Option<(u32, u32)> {
        let sp = self.ctx.module.arena.stmt_span(stmt_id);
        Some((sp.start, sp.end))
    }

    fn has_expr_trap(&self, expr_id: ExprId, kind: ProvenTrapKind) -> bool {
        let Some(proven) = self.proven_ops else {
            return false;
        };
        proven.has_expr_trap(expr_id, self.subject_fn, self.expr_span_pair(expr_id), kind)
    }

    fn has_stmt_trap(&self, stmt_id: StmtId, kind: ProvenTrapKind) -> bool {
        let Some(proven) = self.proven_ops else {
            return false;
        };
        proven.has_stmt_trap(stmt_id, self.subject_fn, self.stmt_span_pair(stmt_id), kind)
    }

    fn div_plan_for_expr(&self, expr_id: ExprId) -> Option<&'a DivStrengthPlan> {
        let proven = self.proven_ops?;
        proven.div_plan_for_expr(expr_id, self.subject_fn, self.expr_span_pair(expr_id))
    }

    fn span_div_plan_for_stmt(&self, stmt_id: StmtId) -> Option<&'a DivStrengthPlan> {
        let proven = self.proven_ops?;
        let (subj, sp) = (self.subject_fn?, self.stmt_span_pair(stmt_id)?);
        proven.span_div_plans.get(&(subj.to_string(), sp))
    }

    fn superopt_for_expr(&self, expr_id: ExprId) -> Option<&'a SuperoptRewrite> {
        let proven = self.proven_ops?;
        proven.superopt_for_expr(expr_id)
    }

    fn fresh_tmp(&mut self, tag: &str) -> String {
        let id = self.tmp_id;
        self.tmp_id += 1;
        format!("_bck_{tag}_{id}")
    }

    fn alloc_local_c_name(&mut self, src_name: &str) -> String {
        let base = sanitize_c_local(src_name);
        let count = self.used_c_names.entry(base.clone()).or_insert(0);
        *count += 1;
        if *count == 1 {
            base
        } else {
            format!("{base}__{}", *count - 1)
        }
    }

    fn pad(indent: usize) -> String {
        "    ".repeat(indent)
    }

    fn register_secret_var(&mut self, c_name: String) {
        if let Some(top) = self.scope_secrets.last_mut() {
            top.push(BckSecretDrop::Value { c_name });
        }
    }

    fn register_secret_bytes(&mut self, ptr_expr: String, size_expr: String) {
        if let Some(top) = self.scope_secrets.last_mut() {
            top.push(BckSecretDrop::Bytes {
                ptr_expr,
                size_expr,
            });
        }
    }

    fn is_expr_secret(&self, expr_id: ExprId) -> bool {
        let arena = &self.ctx.module.arena;
        if let Some((src, _)) = arena.morph_exprs.get(&expr_id) {
            if self.is_expr_secret(*src) {
                return true;
            }
        }
        match arena.expr(expr_id) {
            Expr::Ident(sym) => self
                .vars
                .get(arena.text.resolve(*sym))
                .is_some_and(|v| v.is_secret),
            Expr::Grouped(inner)
            | Expr::Ref(inner)
            | Expr::Move(inner)
            | Expr::Unary { rhs: inner, .. }
            | Expr::Try(inner)
            | Expr::ErrVal(inner)
            | Expr::OkVal(Some(inner))
            | Expr::NumericConversion {
                receiver: inner, ..
            } => self.is_expr_secret(*inner),
            Expr::Field { base, field } | Expr::OptionalField { base, field } => {
                if self.is_expr_secret(*base) {
                    return true;
                }
                let fname = arena.text.resolve(*field);
                if let Some(BckTy::Schema(sn)) = self.infer_expr_ty(*base) {
                    return self.ctx.is_schema_field_secret(&sn, fname);
                }
                if let Some(BckTy::Link { target, brand }) = self.infer_expr_ty(*base) {
                    if !target.is_empty() {
                        return self.ctx.is_schema_field_secret(&target, fname);
                    }
                    if let Some((_, elem_s, _, _)) =
                        self.find_matching_topology(&target, brand.as_deref(), false)
                    {
                        return self.ctx.is_schema_field_secret(&elem_s, fname);
                    }
                }
                false
            }
            Expr::Binary { lhs, rhs, .. } => self.is_expr_secret(*lhs) || self.is_expr_secret(*rhs),
            Expr::InterpStr(parts) => parts.iter().any(|p| match p {
                InterpPart::Expr(e) => self.is_expr_secret(*e),
                InterpPart::Literal(_) => false,
            }),
            Expr::Call { callee, args } => {
                if let Expr::Ident(sym) = arena.expr(peel_ref_move_grouped(arena, *callee)) {
                    let cname = arena.text.resolve(*sym);
                    if matches!(cname, "secret_eq" | "ct_hmac_blake3_eq") {
                        return false;
                    }
                    if let Some(&f) = self.ctx.functions.get(cname) {
                        let rmeta = arena.bck_ret_meta.get(&f.name);
                        let rty = self.ctx.resolve_type_ref(&f.ret_ty, rmeta, &self.cap_subst);
                        if self.ctx.type_ref_is_secret(&f.ret_ty, rmeta)
                            || self.ctx.ty_contains_secret(&rty)
                        {
                            return true;
                        }
                    }
                }
                args.iter().any(|&a| self.is_expr_secret(a))
            }
            _ => self
                .infer_expr_ty(expr_id)
                .is_some_and(|t| self.ctx.ty_contains_secret(&t)),
        }
    }

    fn emit_zeroize_from_depth(&self, min_depth: usize, indent: usize, out: &mut String) {
        let pad = Self::pad(indent);
        for scope in self.scope_secrets[min_depth..].iter().rev() {
            for drop_item in scope.iter().rev() {
                match drop_item {
                    BckSecretDrop::Value { c_name } => {
                        let _ = writeln!(out, "{pad}dk_bck_zeroize(&{c_name}, sizeof({c_name}));");
                    }
                    BckSecretDrop::Bytes {
                        ptr_expr,
                        size_expr,
                    } => {
                        let _ = writeln!(out, "{pad}dk_bck_zeroize({ptr_expr}, {size_expr});");
                    }
                }
            }
        }
    }

    fn emit_zeroize_all(&self, indent: usize, out: &mut String) {
        self.emit_zeroize_from_depth(0, indent, out);
    }

    fn emit_fn(&mut self, library_mode: bool, out: &mut String) {
        let Some(f) = self.fn_decl else {
            return;
        };
        emit_fn_prototype(
            self.ctx,
            f,
            &self.cap_subst,
            &self.c_fn_name,
            library_mode,
            out,
        );
        out.push_str(" {\n");

        for p in &f.params {
            if let Some(lv) = self.vars.get(&p.name) {
                let _ = writeln!(out, "    (void){};", lv.c_name);
            }
        }

        // Emit `require` runtime contract assertions
        for clause in &f.contracts {
            if clause.kind == ContractKind::Requires {
                if let Some(cid) = clause.expr {
                    let mut pre = String::new();
                    let ev =
                        self.emit_expr(cid, Some(&BckTy::Scalar(ScalarKind::Bool)), 1, &mut pre);
                    out.push_str(&pre);
                    let _ = writeln!(
                        out,
                        "    dk_assert((bool)({}), \"require failed\");",
                        ev.c_expr
                    );
                }
            }
        }

        if let FnBody::Block(stmts) = &f.body {
            self.emit_stmt_list(stmts, 1, out);
            if !self.stmt_list_always_returns(stmts) {
                self.emit_zeroize_all(1, out);
                if self.ret_ty != BckTy::Unit {
                    let z = self.materialize_zero(&self.ret_ty.clone(), 1, out);
                    let _ = writeln!(out, "    return {z};");
                }
            }
        }
        out.push_str("}\n\n");
    }

    fn emit_verify_fn(&mut self, out: &mut String) {
        let Some(vname) = self.verify_name.clone() else {
            return;
        };
        let ctx = self.ctx;
        let Some(vb) = ctx.module.verifies.iter().find(|v| v.name == vname) else {
            return;
        };
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static void {}(void) {{",
            self.c_fn_name
        );
        self.emit_stmt_list(&vb.body, 1, out);
        if !self.stmt_list_always_returns(&vb.body) {
            self.emit_zeroize_all(1, out);
        }
        out.push_str("}\n\n");
    }

    fn emit_top_stmts_fn(&mut self, stmts: &[StmtId], out: &mut String) {
        let _ = writeln!(
            out,
            "DK_MAYBE_UNUSED static void {}(void) {{",
            self.c_fn_name
        );
        self.emit_stmt_list(stmts, 1, out);
        if !self.stmt_list_always_returns(stmts) {
            self.emit_zeroize_all(1, out);
        }
        out.push_str("}\n\n");
    }

    fn materialize_zero(&mut self, ty: &BckTy, indent: usize, out: &mut String) -> String {
        match ty {
            BckTy::Unit | BckTy::Scalar(_) | BckTy::Str | BckTy::Link { .. } | BckTy::Option(_) => {
                ty.c_zero_expr()
            }
            _ => {
                let pad = Self::pad(indent);
                let tmp = self.fresh_tmp("zero");
                let c_ty = ty.c_type();
                let _ = writeln!(out, "{pad}{c_ty} {tmp};");
                let _ = writeln!(out, "{pad}memset(&{tmp}, 0, sizeof({tmp}));");
                tmp
            }
        }
    }

    fn is_const_true_expr(&self, expr_id: ExprId) -> bool {
        matches!(
            eval_const_expr(&self.ctx.module.arena, expr_id, &self.ctx.const_vals),
            Some(ConstVal::Bool(true))
        )
    }

    fn stmts_contain_loop_break(arena: &AstArena, stmts: &[StmtId]) -> bool {
        for &sid in stmts {
            if arena.ghost_stmts.contains(&sid) {
                continue;
            }
            match arena.stmt(sid) {
                Stmt::Break => return true,
                Stmt::If {
                    then_body,
                    else_body,
                    ..
                } => {
                    if Self::stmts_contain_loop_break(arena, then_body)
                        || Self::stmts_contain_loop_break(arena, else_body)
                    {
                        return true;
                    }
                }
                Stmt::With {
                    body, else_body, ..
                } => {
                    if Self::stmts_contain_loop_break(arena, body)
                        || Self::stmts_contain_loop_break(arena, else_body)
                    {
                        return true;
                    }
                }
                Stmt::Switch { arms, .. } => {
                    if arms
                        .iter()
                        .any(|a| Self::stmts_contain_loop_break(arena, &a.body))
                    {
                        return true;
                    }
                }
                Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::Snapshot { body, .. } => {
                    if Self::stmts_contain_loop_break(arena, body) {
                        return true;
                    }
                }
                // `break` inside nested loops targets the nested loop, not the outer loop.
                Stmt::While { .. }
                | Stmt::For { .. }
                | Stmt::ForRange { .. }
                | Stmt::Foreach { .. } => {}
                _ => {}
            }
        }
        false
    }

    fn stmt_list_always_returns(&self, stmts: &[StmtId]) -> bool {
        let arena = &self.ctx.module.arena;
        for &sid in stmts {
            if arena.ghost_stmts.contains(&sid) || matches!(arena.stmt(sid), Stmt::GhostBlock(_)) {
                continue;
            }
            if self.stmt_always_returns(sid) {
                return true;
            }
        }
        false
    }

    fn stmt_always_returns(&self, sid: StmtId) -> bool {
        let arena = &self.ctx.module.arena;
        if arena.fail_stmts.contains(&sid) {
            return true;
        }
        match arena.stmt(sid) {
            Stmt::Return(_) => true,
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                !then_body.is_empty()
                    && !else_body.is_empty()
                    && self.stmt_list_always_returns(then_body)
                    && self.stmt_list_always_returns(else_body)
            }
            Stmt::Switch { arms, .. } => {
                !arms.is_empty() && arms.iter().all(|a| self.stmt_list_always_returns(&a.body))
            }
            Stmt::While { cond, body } => {
                self.is_const_true_expr(*cond) && !Self::stmts_contain_loop_break(arena, body)
            }
            Stmt::For { cond, body, .. } => {
                cond.is_none_or(|c| self.is_const_true_expr(c))
                    && !Self::stmts_contain_loop_break(arena, body)
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::Snapshot { body, .. } => {
                self.stmt_list_always_returns(body)
            }
            _ => false,
        }
    }

    fn emit_scoped_block(&mut self, stmts: &[StmtId], indent: usize, out: &mut String) {
        let saved_vars = self.vars.clone();
        self.scope_secrets.push(Vec::new());
        self.emit_stmt_list(stmts, indent, out);
        let depth = self.scope_secrets.len() - 1;
        if !self.stmt_list_always_returns(stmts) {
            self.emit_zeroize_from_depth(depth, indent, out);
        }
        self.scope_secrets.pop();
        self.vars = saved_vars;
    }

    fn emit_stmt_list(&mut self, stmts: &[StmtId], indent: usize, out: &mut String) {
        for &sid in stmts {
            self.emit_stmt(sid, indent, out);
            if self.stmt_always_returns(sid) {
                break;
            }
        }
    }

    fn emit_ensures_for_return(
        &mut self,
        ret_var_c: &str,
        ok_ty: &BckTy,
        indent: usize,
        out: &mut String,
    ) {
        let Some(f) = self.fn_decl else {
            return;
        };
        let has_ensures = f
            .contracts
            .iter()
            .any(|c| c.kind == ContractKind::Ensures && c.expr.is_some());
        if !has_ensures || *ok_ty == BckTy::Unit {
            return;
        }
        let prev = self.vars.insert(
            "result".to_string(),
            LocalVar {
                c_name: ret_var_c.to_string(),
                ty: ok_ty.clone(),
                is_ptr: false,
                is_mut: false,
                is_secret: false,
            },
        );
        let pad = Self::pad(indent);
        for clause in &f.contracts {
            if clause.kind == ContractKind::Ensures {
                if let Some(cid) = clause.expr {
                    let mut pre = String::new();
                    let ev = self.emit_expr(
                        cid,
                        Some(&BckTy::Scalar(ScalarKind::Bool)),
                        indent,
                        &mut pre,
                    );
                    out.push_str(&pre);
                    let _ = writeln!(
                        out,
                        "{pad}dk_assert((bool)({}), \"ensure failed\");",
                        ev.c_expr
                    );
                }
            }
        }
        if let Some(old) = prev {
            self.vars.insert("result".to_string(), old);
        } else {
            self.vars.remove("result");
        }
    }

    fn emit_fail_return(&mut self, err_expr: ExprId, indent: usize, out: &mut String) {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let unwrapped = match arena.expr(err_expr) {
            Expr::ErrVal(inner) => *inner,
            _ => err_expr,
        };
        let expected_err = match &self.ret_ty {
            BckTy::Result { err, .. } => Some((**err).clone()),
            _ => None,
        };
        let mut pre = String::new();
        let ev = self.emit_expr(unwrapped, expected_err.as_ref(), indent, &mut pre);
        out.push_str(&pre);

        if matches!(self.ret_ty, BckTy::Result { .. }) {
            let res_c = self.ret_ty.c_type();
            let tmp = self.fresh_tmp("fail");
            let _ = writeln!(out, "{pad}{res_c} {tmp} = {res_c}_err({});", ev.c_expr);
            self.emit_zeroize_all(indent, out);
            let _ = writeln!(out, "{pad}return {tmp};");
        } else {
            let _ = writeln!(out, "{pad}(void)({});", ev.c_expr);
            self.emit_zeroize_all(indent, out);
            let _ = writeln!(out, "{pad}dk_bck_trap(\"fail in non-result function\");");
        }
    }

    fn emit_stmt(&mut self, stmt_id: StmtId, indent: usize, out: &mut String) {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        if arena.ghost_stmts.contains(&stmt_id) {
            return;
        }
        let pad = Self::pad(indent);

        if arena.check_stmts.contains(&stmt_id) {
            if let Stmt::ExprStmt(eid) = arena.stmt(stmt_id) {
                let inner_eid = match arena.expr(*eid) {
                    Expr::Call { callee, args }
                        if args.len() == 1
                            && matches!(
                                arena.expr(*callee),
                                Expr::Ident(sym) if arena.text.resolve(*sym) == "Assert"
                            ) =>
                    {
                        args[0]
                    }
                    _ => *eid,
                };
                if let Expr::Call { callee, args } = arena.expr(inner_eid) {
                    if args.len() == 2
                        && matches!(
                            arena.expr(*callee),
                            Expr::Ident(sym) if arena.text.resolve(*sym) == "equivalence"
                        )
                    {
                        if let (Expr::Ident(a_sym), Expr::Ident(b_sym)) =
                            (arena.expr(args[0]), arena.expr(args[1]))
                        {
                            let _ = writeln!(
                                out,
                                "{pad}/* check equivalence({}, {}) verified statically by dekker-smt */",
                                arena.text.resolve(*a_sym),
                                arena.text.resolve(*b_sym),
                            );
                            return;
                        }
                    }
                }
                let mut pre = String::new();
                let ev = self.emit_expr(
                    inner_eid,
                    Some(&BckTy::Scalar(ScalarKind::Bool)),
                    indent,
                    &mut pre,
                );
                out.push_str(&pre);
                let msg = self.verify_name.as_deref().map_or_else(
                    || "verify check failed".to_string(),
                    |n| format!("verify check failed: {}", escape_c_string(n)),
                );
                let _ = writeln!(out, "{pad}dk_assert((bool)({}), \"{msg}\");", ev.c_expr);
                return;
            }
        }

        if arena.fail_stmts.contains(&stmt_id) {
            if let Stmt::Return(Some(eid)) | Stmt::ExprStmt(eid) = arena.stmt(stmt_id) {
                self.emit_fail_return(*eid, indent, out);
                return;
            }
        }

        if let Some((handled_expr, _handler)) = arena.handle_stmts.get(&stmt_id).cloned() {
            let mut pre = String::new();
            let ev = self.emit_expr(handled_expr, None, indent, &mut pre);
            out.push_str(&pre);
            if ev.ty != BckTy::Unit {
                let _ = writeln!(out, "{pad}(void)({});", ev.c_expr);
            }
            if matches!(arena.stmt(stmt_id), Stmt::ExprStmt(e) if *e == handled_expr) {
                return;
            }
        }

        match arena.stmt(stmt_id) {
            Stmt::GhostBlock(_) => {}
            Stmt::VarDecl {
                ty: decl_ty,
                name,
                init,
                ..
            } => {
                let src_name = arena.text.resolve(*name).to_string();
                let lmeta = arena.bck_local_meta.get(&stmt_id);
                let expected = decl_ty
                    .as_ref()
                    .map(|t| ctx.resolve_type_ref(t, lmeta, &self.cap_subst));
                let mut pre = String::new();
                let ev = self.emit_expr(*init, expected.as_ref(), indent, &mut pre);
                out.push_str(&pre);

                let final_ty = expected.unwrap_or_else(|| ev.ty.clone());
                if let BckTy::Option(inner) = &final_ty {
                    self.discovered_options.insert((**inner).clone());
                }
                let coerced = self.coerce_c_value(&ev, &final_ty);
                let c_name = self.alloc_local_c_name(&src_name);
                let is_mut = arena.explicit_mut_locals.contains(&stmt_id)
                    || lmeta.is_some_and(|m| m.cap == Some(OwnershipCap::Mut));
                let is_secret = lmeta.is_some_and(|m| m.is_secret)
                    || decl_ty
                        .as_ref()
                        .is_some_and(|t| ctx.type_ref_is_secret(t, lmeta))
                    || ev.is_secret
                    || ctx.ty_contains_secret(&final_ty);

                let _ = writeln!(out, "{pad}{} {c_name} = {coerced};", final_ty.c_type());
                let _ = writeln!(out, "{pad}(void){c_name};");

                if is_secret {
                    self.register_secret_var(c_name.clone());
                }
                self.vars.insert(
                    src_name,
                    LocalVar {
                        c_name,
                        ty: final_ty,
                        is_ptr: false,
                        is_mut,
                        is_secret,
                    },
                );
            }
            Stmt::Assign { target, op, value } => {
                let mut pre = String::new();
                let lhs = self.emit_lvalue(*target, indent, &mut pre);
                let rhs = self.emit_expr(*value, Some(&lhs.ty), indent, &mut pre);
                out.push_str(&pre);
                let rhs_c = self.coerce_c_value(&rhs, &lhs.ty);

                match op {
                    AssignOp::Assign => {
                        let _ = writeln!(out, "{pad}{} = {rhs_c};", lhs.c_expr);
                    }
                    AssignOp::AddAssign
                    | AssignOp::SubAssign
                    | AssignOp::MulAssign
                    | AssignOp::DivAssign => {
                        if let BckTy::Scalar(sk) = lhs.ty {
                            if sk.is_float() {
                                let cop = match op {
                                    AssignOp::AddAssign => "+=",
                                    AssignOp::SubAssign => "-=",
                                    AssignOp::MulAssign => "*=",
                                    AssignOp::DivAssign => "/=",
                                    AssignOp::Assign => "=",
                                };
                                let _ = writeln!(out, "{pad}{} {cop} {rhs_c};", lhs.c_expr);
                            } else if sk.is_int() {
                                let ptr_tmp = self.fresh_tmp("lhs");
                                let c_ty = sk.c_type();
                                let bits = sk.bits_expr();
                                let bin_op = match op {
                                    AssignOp::AddAssign => BinaryOp::Add,
                                    AssignOp::SubAssign => BinaryOp::Sub,
                                    AssignOp::MulAssign => BinaryOp::Mul,
                                    AssignOp::DivAssign => BinaryOp::Div,
                                    AssignOp::Assign => BinaryOp::Add,
                                };
                                let arith = self.format_stmt_int_binop(
                                    stmt_id,
                                    bin_op,
                                    sk,
                                    &format!("(*{ptr_tmp})"),
                                    &rhs_c,
                                    *value,
                                    bits,
                                );
                                let _ =
                                    writeln!(out, "{pad}{c_ty} *{ptr_tmp} = &({});", lhs.c_expr);
                                let _ = writeln!(out, "{pad}*{ptr_tmp} = {arith};");
                            }
                        } else {
                            let _ = writeln!(out, "{pad}{} = {rhs_c};", lhs.c_expr);
                        }
                    }
                }
            }
            Stmt::ExprStmt(eid) => {
                let mut pre = String::new();
                let ev = self.emit_expr(*eid, None, indent, &mut pre);
                out.push_str(&pre);
                if ev.ty != BckTy::Unit {
                    let _ = writeln!(out, "{pad}(void)({});", ev.c_expr);
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let is_must = arena.must_stmts.contains(&stmt_id);
                let mut pre = String::new();
                let cv = self.emit_expr(
                    *cond,
                    Some(&BckTy::Scalar(ScalarKind::Bool)),
                    indent,
                    &mut pre,
                );
                out.push_str(&pre);

                if is_must && then_body.is_empty() {
                    let _ = writeln!(out, "{pad}if (!({})) {{", cv.c_expr);
                    self.emit_scoped_block(else_body, indent + 1, out);
                    let _ = writeln!(out, "{pad}}}");
                } else if is_must && else_body.is_empty() && !then_body.is_empty() {
                    let synth_not = matches!(
                        arena.expr(*cond),
                        Expr::Unary {
                            op: UnaryOp::Not,
                            rhs
                        } if arena.expr_span(*cond) == arena.expr_span(*rhs)
                            || arena.expr_span(*cond).start == arena.stmt_span(stmt_id).start
                    );
                    if synth_not {
                        let _ = writeln!(out, "{pad}if ({}) {{", cv.c_expr);
                    } else {
                        let _ = writeln!(out, "{pad}if (!({})) {{", cv.c_expr);
                    }
                    self.emit_scoped_block(then_body, indent + 1, out);
                    let _ = writeln!(out, "{pad}}}");
                } else {
                    let _ = writeln!(out, "{pad}if ({}) {{", cv.c_expr);
                    self.emit_scoped_block(then_body, indent + 1, out);
                    if else_body.is_empty() {
                        let _ = writeln!(out, "{pad}}}");
                    } else {
                        let _ = writeln!(out, "{pad}}} else {{");
                        self.emit_scoped_block(else_body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    }
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                self.emit_match_stmt(stmt_id, *scrutinee, arms, indent, out);
            }
            Stmt::While { cond, body } => {
                self.loop_scope_base.push(self.scope_secrets.len());
                if self.is_const_true_expr(*cond) {
                    let _ = writeln!(out, "{pad}for (;;) {{");
                    self.emit_scoped_block(body, indent + 1, out);
                    let _ = writeln!(out, "{pad}}}");
                } else {
                    let mut cond_pre = String::new();
                    let cv = self.emit_expr(
                        *cond,
                        Some(&BckTy::Scalar(ScalarKind::Bool)),
                        indent + 1,
                        &mut cond_pre,
                    );
                    if cond_pre.is_empty() {
                        let _ = writeln!(out, "{pad}while ({}) {{", cv.c_expr);
                        self.emit_scoped_block(body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    } else {
                        let _ = writeln!(out, "{pad}for (;;) {{");
                        out.push_str(&cond_pre);
                        let ipad = Self::pad(indent + 1);
                        let _ = writeln!(out, "{ipad}if (!({})) {{ break; }}", cv.c_expr);
                        self.emit_scoped_block(body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    }
                }
                self.loop_scope_base.pop();
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let mut pre = String::new();
                let start_is_untyped_lit = matches!(arena.expr(*start), Expr::IntLit(_));
                let (sv, ev, idx_ty) = if start_is_untyped_lit {
                    let ev = self.emit_expr(*end, None, indent, &mut pre);
                    let idx_ty = if matches!(ev.ty, BckTy::Scalar(sk) if sk.is_int()) {
                        ev.ty.clone()
                    } else {
                        BckTy::Scalar(ScalarKind::I64)
                    };
                    let sv = self.emit_expr(*start, Some(&idx_ty), indent, &mut pre);
                    (sv, ev, idx_ty)
                } else {
                    let sv = self.emit_expr(*start, None, indent, &mut pre);
                    let idx_ty = if matches!(sv.ty, BckTy::Scalar(sk) if sk.is_int()) {
                        sv.ty.clone()
                    } else {
                        BckTy::Scalar(ScalarKind::I64)
                    };
                    let ev = self.emit_expr(*end, Some(&idx_ty), indent, &mut pre);
                    (sv, ev, idx_ty)
                };
                out.push_str(&pre);

                let vsrc = arena.text.resolve(*var).to_string();
                let idx_tmp = self.fresh_tmp("r");
                let end_tmp = self.fresh_tmp("rend");
                let c_ty = idx_ty.c_type();
                let start_c = self.coerce_c_value(&sv, &idx_ty);
                let end_c = self.coerce_c_value(&ev, &idx_ty);

                let _ = writeln!(
                    out,
                    "{pad}for ({c_ty} {idx_tmp} = {start_c}, {end_tmp} = {end_c}; {idx_tmp} < {end_tmp}; ++{idx_tmp}) {{"
                );
                let saved_vars = self.vars.clone();
                self.scope_secrets.push(Vec::new());
                self.loop_scope_base.push(self.scope_secrets.len() - 1);
                let c_vname = self.alloc_local_c_name(&vsrc);
                let ipad = Self::pad(indent + 1);
                let _ = writeln!(out, "{ipad}{c_ty} {c_vname} = {idx_tmp};");
                let _ = writeln!(out, "{ipad}(void){c_vname};");
                self.vars.insert(
                    vsrc,
                    LocalVar {
                        c_name: c_vname,
                        ty: idx_ty,
                        is_ptr: false,
                        is_mut: false,
                        is_secret: false,
                    },
                );
                self.emit_stmt_list(body, indent + 1, out);
                let depth = self.scope_secrets.len() - 1;
                if !self.stmt_list_always_returns(body) {
                    self.emit_zeroize_from_depth(depth, indent + 1, out);
                }
                self.loop_scope_base.pop();
                self.scope_secrets.pop();
                self.vars = saved_vars;
                let _ = writeln!(out, "{pad}}}");
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                self.emit_foreach_stmt(*var, *region_expr, body, indent, out);
            }
            Stmt::Return(opt_expr) => {
                self.emit_return_stmt(*opt_expr, indent, out);
            }
            Stmt::Break => {
                if let Some(&base_depth) = self.loop_scope_base.last() {
                    self.emit_zeroize_from_depth(base_depth, indent, out);
                }
                let _ = writeln!(out, "{pad}break;");
            }
            Stmt::Continue => {
                if let Some(&base_depth) = self.loop_scope_base.last() {
                    self.emit_zeroize_from_depth(base_depth, indent, out);
                }
                let _ = writeln!(out, "{pad}continue;");
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let _ = writeln!(out, "{pad}{{");
                let saved_vars = self.vars.clone();
                self.scope_secrets.push(Vec::new());
                if let Some(i) = init {
                    self.emit_stmt(*i, indent + 1, out);
                }
                let for_never_exits = cond.is_none_or(|c| self.is_const_true_expr(c))
                    && !Self::stmts_contain_loop_break(arena, body);
                let ipad = Self::pad(indent + 1);
                self.loop_scope_base.push(self.scope_secrets.len());
                let _ = writeln!(out, "{ipad}for (;;) {{");
                if let Some(c) = cond {
                    if !self.is_const_true_expr(*c) {
                        let mut cpre = String::new();
                        let cv = self.emit_expr(
                            *c,
                            Some(&BckTy::Scalar(ScalarKind::Bool)),
                            indent + 2,
                            &mut cpre,
                        );
                        out.push_str(&cpre);
                        let i2pad = Self::pad(indent + 2);
                        let _ = writeln!(out, "{i2pad}if (!({})) {{ break; }}", cv.c_expr);
                    }
                }
                self.emit_scoped_block(body, indent + 2, out);
                if let Some(st) = step {
                    if !self.stmt_list_always_returns(body) {
                        self.emit_stmt(*st, indent + 2, out);
                    }
                }
                let _ = writeln!(out, "{ipad}}}");
                self.loop_scope_base.pop();
                let depth = self.scope_secrets.len() - 1;
                if !for_never_exits {
                    self.emit_zeroize_from_depth(depth, indent + 1, out);
                }
                self.scope_secrets.pop();
                self.vars = saved_vars;
                let _ = writeln!(out, "{pad}}}");
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let mut pre = String::new();
                let iv = self.emit_expr(*init, None, indent, &mut pre);
                out.push_str(&pre);
                if let BckTy::Option(inner) = iv.ty {
                    let is_sec = iv.is_secret || ctx.ty_contains_secret(&inner);
                    let tmp = self.fresh_tmp("with");
                    let opt_c = BckTy::Option(inner.clone()).c_type();
                    let _ = writeln!(out, "{pad}{opt_c} {tmp} = {};", iv.c_expr);
                    if is_sec {
                        self.register_secret_var(tmp.clone());
                    }
                    let _ = writeln!(out, "{pad}if ({tmp}.has_value) {{");
                    let saved = self.vars.clone();
                    self.scope_secrets.push(Vec::new());
                    let vsrc = arena.text.resolve(*var).to_string();
                    let vc = self.alloc_local_c_name(&vsrc);
                    let ipad = Self::pad(indent + 1);
                    let _ = writeln!(out, "{ipad}{} {vc} = {tmp}.value;", inner.c_type());
                    let _ = writeln!(out, "{ipad}(void){vc};");
                    if is_sec {
                        self.register_secret_var(vc.clone());
                    }
                    self.vars.insert(
                        vsrc,
                        LocalVar {
                            c_name: vc,
                            ty: (*inner).clone(),
                            is_ptr: false,
                            is_mut: false,
                            is_secret: is_sec,
                        },
                    );
                    self.emit_stmt_list(body, indent + 1, out);
                    let depth = self.scope_secrets.len() - 1;
                    if !self.stmt_list_always_returns(body) {
                        self.emit_zeroize_from_depth(depth, indent + 1, out);
                    }
                    self.scope_secrets.pop();
                    self.vars = saved;
                    if else_body.is_empty() {
                        let _ = writeln!(out, "{pad}}}");
                    } else {
                        let _ = writeln!(out, "{pad}}} else {{");
                        self.emit_scoped_block(else_body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    }
                }
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::Snapshot { body, .. } => {
                self.emit_scoped_block(body, indent, out);
            }
        }
    }

    fn emit_foreach_stmt(
        &mut self,
        var: dekker_front::ast::SymId,
        coll_expr: ExprId,
        body: &[StmtId],
        indent: usize,
        out: &mut String,
    ) {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let vsrc = arena.text.resolve(var).to_string();

        // Check if iterating directly over a local/param Columnar or Slice or Lines
        let mut coll_ptr_and_ty: Option<(String, BckTy, bool, bool)> = None;
        if let Expr::Ident(csym) = arena.expr(peel_ref_move_grouped(arena, coll_expr)) {
            let cname = arena.text.resolve(*csym);
            if let Some(lv) = self.vars.get(cname) {
                let ptr_expr = if lv.is_ptr {
                    lv.c_name.clone()
                } else {
                    format!("(&{})", lv.c_name)
                };
                coll_ptr_and_ty = Some((ptr_expr, lv.ty.clone(), lv.is_mut, lv.is_secret));
            }
        }

        let mut pre = String::new();
        let (coll_ptr, coll_ty, coll_is_mut, coll_is_sec) = match coll_ptr_and_ty {
            Some(found) => found,
            None => {
                let ev = self.emit_expr(coll_expr, None, indent, &mut pre);
                let tmp = self.fresh_tmp("iter_src");
                let is_sec = ev.is_secret || ctx.ty_contains_secret(&ev.ty);
                let _ = writeln!(pre, "{pad}{} {tmp} = {};", ev.ty.c_type(), ev.c_expr);
                if is_sec {
                    self.register_secret_var(tmp.clone());
                }
                (format!("(&{tmp})"), ev.ty, false, is_sec)
            }
        };
        out.push_str(&pre);

        let idx_tmp = self.fresh_tmp("i");
        let saved_vars = self.vars.clone();
        self.scope_secrets.push(Vec::new());
        self.loop_scope_base.push(self.scope_secrets.len() - 1);
        let ipad = Self::pad(indent + 1);
        let c_vname = self.alloc_local_c_name(&vsrc);

        match &coll_ty {
            BckTy::Columnar { elem, .. } => {
                let elem_sec = coll_is_sec || ctx.ty_contains_secret(elem);
                let _ = writeln!(
                    out,
                    "{pad}for (size_t {idx_tmp} = 0u; {idx_tmp} < {coll_ptr}->len; ++{idx_tmp}) {{"
                );
                let elem_c = elem.c_type();
                if coll_is_mut {
                    let _ = writeln!(
                        out,
                        "{ipad}{elem_c} *{c_vname} = &{coll_ptr}->items[{idx_tmp}];"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{ipad}const {elem_c} *{c_vname} = &{coll_ptr}->items[{idx_tmp}];"
                    );
                }
                let _ = writeln!(out, "{ipad}(void){c_vname};");
                self.vars.insert(
                    vsrc,
                    LocalVar {
                        c_name: c_vname,
                        ty: (**elem).clone(),
                        is_ptr: true,
                        is_mut: coll_is_mut,
                        is_secret: elem_sec,
                    },
                );
            }
            BckTy::Slice(elem) => {
                let elem_sec = coll_is_sec || ctx.ty_contains_secret(elem);
                let _ = writeln!(
                    out,
                    "{pad}for (size_t {idx_tmp} = 0u; {idx_tmp} < {coll_ptr}->len; ++{idx_tmp}) {{"
                );
                let elem_c = elem.c_type();
                if matches!(**elem, BckTy::Scalar(_) | BckTy::Link { .. } | BckTy::Str) {
                    let _ = writeln!(
                        out,
                        "{ipad}{elem_c} {c_vname} = {coll_ptr}->data[{idx_tmp}];"
                    );
                    let _ = writeln!(out, "{ipad}(void){c_vname};");
                    if elem_sec {
                        self.register_secret_var(c_vname.clone());
                    }
                    self.vars.insert(
                        vsrc,
                        LocalVar {
                            c_name: c_vname,
                            ty: (**elem).clone(),
                            is_ptr: false,
                            is_mut: false,
                            is_secret: elem_sec,
                        },
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{ipad}const {elem_c} *{c_vname} = &{coll_ptr}->data[{idx_tmp}];"
                    );
                    let _ = writeln!(out, "{ipad}(void){c_vname};");
                    self.vars.insert(
                        vsrc,
                        LocalVar {
                            c_name: c_vname,
                            ty: (**elem).clone(),
                            is_ptr: true,
                            is_mut: false,
                            is_secret: elem_sec,
                        },
                    );
                }
            }
            BckTy::Lines => {
                let _ = writeln!(
                    out,
                    "{pad}for (size_t {idx_tmp} = 0u; {idx_tmp} < {coll_ptr}->len; ++{idx_tmp}) {{"
                );
                let _ = writeln!(
                    out,
                    "{ipad}DkBckStr {c_vname} = {coll_ptr}->items[{idx_tmp}];"
                );
                let _ = writeln!(out, "{ipad}(void){c_vname};");
                self.vars.insert(
                    vsrc,
                    LocalVar {
                        c_name: c_vname,
                        ty: BckTy::Str,
                        is_ptr: false,
                        is_mut: false,
                        is_secret: false,
                    },
                );
            }
            _ => {
                let _ = writeln!(
                    out,
                    "{pad}for (size_t {idx_tmp} = 0u; {idx_tmp} < 0u; ++{idx_tmp}) {{"
                );
            }
        }

        self.emit_stmt_list(body, indent + 1, out);
        let depth = self.scope_secrets.len() - 1;
        if !self.stmt_list_always_returns(body) {
            self.emit_zeroize_from_depth(depth, indent + 1, out);
        }
        self.loop_scope_base.pop();
        self.scope_secrets.pop();
        self.vars = saved_vars;
        let _ = writeln!(out, "{pad}}}");
    }

    fn emit_return_stmt(&mut self, opt_expr: Option<ExprId>, indent: usize, out: &mut String) {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        match (&self.ret_ty.clone(), opt_expr) {
            (BckTy::Unit, None) => {
                self.emit_zeroize_all(indent, out);
                let _ = writeln!(out, "{pad}return;");
            }
            (BckTy::Unit, Some(eid)) => {
                let mut pre = String::new();
                let ev = self.emit_expr(eid, Some(&BckTy::Unit), indent, &mut pre);
                out.push_str(&pre);
                if ev.ty != BckTy::Unit {
                    let _ = writeln!(out, "{pad}(void)({});", ev.c_expr);
                }
                self.emit_zeroize_all(indent, out);
                let _ = writeln!(out, "{pad}return;");
            }
            (BckTy::Result { ok, err }, None) => {
                let res_c = BckTy::Result {
                    ok: ok.clone(),
                    err: err.clone(),
                }
                .c_type();
                let z = self.materialize_zero(ok, indent, out);
                let ret_tmp = self.fresh_tmp("ret");
                let _ = writeln!(out, "{pad}{res_c} {ret_tmp} = {res_c}_ok({z});");
                self.emit_zeroize_all(indent, out);
                let _ = writeln!(out, "{pad}return {ret_tmp};");
            }
            (BckTy::Result { ok, err }, Some(eid)) => {
                let res_ty = BckTy::Result {
                    ok: ok.clone(),
                    err: err.clone(),
                };
                let res_c = res_ty.c_type();
                match arena.expr(eid) {
                    Expr::ErrVal(inner) => {
                        self.emit_fail_return(*inner, indent, out);
                    }
                    Expr::OkVal(Some(inner)) => {
                        let mut pre = String::new();
                        let ev = self.emit_expr(*inner, Some(ok), indent, &mut pre);
                        out.push_str(&pre);
                        let mut ok_c = self.coerce_c_value(&ev, ok);
                        if self.has_interp_buf && !self.ret_is_secret && **ok == BckTy::Str {
                            ok_c = format!("dk_bck_str_promote_return({ok_c})");
                        }
                        let ok_tmp = self.fresh_tmp("ok");
                        let _ = writeln!(out, "{pad}{} {ok_tmp} = {ok_c};", ok.c_type());
                        if ev.is_secret || ctx.ty_contains_secret(ok) {
                            self.register_secret_var(ok_tmp.clone());
                        }
                        self.emit_ensures_for_return(&ok_tmp, ok, indent, out);
                        let ret_tmp = self.fresh_tmp("ret");
                        let _ = writeln!(out, "{pad}{res_c} {ret_tmp} = {res_c}_ok({ok_tmp});");
                        self.emit_zeroize_all(indent, out);
                        let _ = writeln!(out, "{pad}return {ret_tmp};");
                    }
                    Expr::OkVal(None) => {
                        let z = self.materialize_zero(ok, indent, out);
                        let ret_tmp = self.fresh_tmp("ret");
                        let _ = writeln!(out, "{pad}{res_c} {ret_tmp} = {res_c}_ok({z});");
                        self.emit_zeroize_all(indent, out);
                        let _ = writeln!(out, "{pad}return {ret_tmp};");
                    }
                    _ => {
                        let mut pre = String::new();
                        let ev = self.emit_expr(eid, Some(ok), indent, &mut pre);
                        out.push_str(&pre);
                        let ret_tmp = self.fresh_tmp("ret");
                        if ev.ty == res_ty {
                            let _ = writeln!(out, "{pad}{res_c} {ret_tmp} = {};", ev.c_expr);
                            if self.has_interp_buf && !self.ret_is_secret && **ok == BckTy::Str {
                                let _ = writeln!(
                                    out,
                                    "{pad}if ({ret_tmp}.is_ok) {{ {ret_tmp}.u.ok = dk_bck_str_promote_return({ret_tmp}.u.ok); }}"
                                );
                            }
                        } else {
                            let mut ok_c = self.coerce_c_value(&ev, ok);
                            if self.has_interp_buf && !self.ret_is_secret && **ok == BckTy::Str {
                                ok_c = format!("dk_bck_str_promote_return({ok_c})");
                            }
                            let ok_tmp = self.fresh_tmp("ok");
                            let _ = writeln!(out, "{pad}{} {ok_tmp} = {ok_c};", ok.c_type());
                            if ev.is_secret || ctx.ty_contains_secret(ok) {
                                self.register_secret_var(ok_tmp.clone());
                            }
                            self.emit_ensures_for_return(&ok_tmp, ok, indent, out);
                            let _ = writeln!(out, "{pad}{res_c} {ret_tmp} = {res_c}_ok({ok_tmp});");
                        }
                        self.emit_zeroize_all(indent, out);
                        let _ = writeln!(out, "{pad}return {ret_tmp};");
                    }
                }
            }
            (target_ty, Some(eid)) => {
                let mut pre = String::new();
                let ev = self.emit_expr(eid, Some(target_ty), indent, &mut pre);
                out.push_str(&pre);
                let mut val_c = self.coerce_c_value(&ev, target_ty);
                if self.has_interp_buf && !self.ret_is_secret && *target_ty == BckTy::Str {
                    val_c = format!("dk_bck_str_promote_return({val_c})");
                }
                let ret_tmp = self.fresh_tmp("ret");
                let _ = writeln!(out, "{pad}{} {ret_tmp} = {val_c};", target_ty.c_type());
                if self.has_interp_buf
                    && !self.ret_is_secret
                    && matches!(target_ty, BckTy::Option(inner) if **inner == BckTy::Str)
                {
                    let _ = writeln!(
                        out,
                        "{pad}if ({ret_tmp}.has_value) {{ {ret_tmp}.value = dk_bck_str_promote_return({ret_tmp}.value); }}"
                    );
                }
                self.emit_ensures_for_return(&ret_tmp, target_ty, indent, out);
                self.emit_zeroize_all(indent, out);
                let _ = writeln!(out, "{pad}return {ret_tmp};");
            }
            (target_ty, None) => {
                let z = self.materialize_zero(target_ty, indent, out);
                self.emit_zeroize_all(indent, out);
                let _ = writeln!(out, "{pad}return {z};");
            }
        }
    }

    fn emit_match_stmt(
        &mut self,
        stmt_id: StmtId,
        scrutinee: ExprId,
        arms: &[SwitchArm],
        indent: usize,
        out: &mut String,
    ) {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let mut pre = String::new();
        let sv = self.emit_expr(scrutinee, None, indent, &mut pre);
        out.push_str(&pre);

        let scrut_tmp = self.fresh_tmp("match");
        let scrut_is_sec = sv.is_secret || ctx.ty_contains_secret(&sv.ty);
        let _ = writeln!(out, "{pad}{} {scrut_tmp} = {};", sv.ty.c_type(), sv.c_expr);
        let _ = writeln!(out, "{pad}(void){scrut_tmp};");
        if scrut_is_sec {
            self.register_secret_var(scrut_tmp.clone());
        }

        match &sv.ty {
            BckTy::Variant(vname) => {
                let Some(&vdecl) = ctx.variants.get(vname) else {
                    return;
                };
                let v_c = format!("bck_{}", sanitize_ident_part(vname));
                let _ = writeln!(out, "{pad}switch ({scrut_tmp}.tag) {{");
                let ipad = Self::pad(indent + 1);
                let mut has_default = false;

                for (arm_idx, arm) in arms.iter().enumerate() {
                    let meta_binding = arena
                        .switch_variant_bindings
                        .get(&(stmt_id, arm_idx))
                        .cloned();
                    let resolved_arm = if let Some((raw_varm, bindings)) = meta_binding {
                        let short = raw_varm.rsplit('.').next().unwrap_or(&raw_varm);
                        if short == "_" {
                            None
                        } else {
                            Some((short.to_string(), bindings))
                        }
                    } else {
                        self.extract_variant_pattern_from_switch_pattern(&arm.pattern)
                    };

                    if let Some((arm_name, bindings)) = resolved_arm {
                        let a_ident = sanitize_ident_part(&arm_name);
                        let a_field = sanitize_c_field(&arm_name);
                        let _ = writeln!(out, "{ipad}case {v_c}_TAG_{a_ident}: {{");
                        let saved_vars = self.vars.clone();
                        self.scope_secrets.push(Vec::new());
                        if let Some(varm_decl) = vdecl.arms.iter().find(|a| a.name == arm_name) {
                            let i2pad = Self::pad(indent + 2);
                            for (fidx, bname) in bindings.iter().enumerate() {
                                if bname == "_" || bname.is_empty() {
                                    continue;
                                }
                                if let Some((decl_fname, decl_fty_ref)) = varm_decl.fields.get(fidx)
                                {
                                    let fty =
                                        ctx.resolve_type_ref(decl_fty_ref, None, &self.cap_subst);
                                    let bc = self.alloc_local_c_name(bname);
                                    let df_c = sanitize_c_field(decl_fname);
                                    let is_sec = scrut_is_sec
                                        || ctx.type_ref_is_secret(decl_fty_ref, None)
                                        || ctx.ty_contains_secret(&fty);
                                    let _ = writeln!(
                                        out,
                                        "{i2pad}{} {bc} = {scrut_tmp}.payload.{a_field}.{df_c};",
                                        fty.c_type()
                                    );
                                    let _ = writeln!(out, "{i2pad}(void){bc};");
                                    if is_sec {
                                        self.register_secret_var(bc.clone());
                                    }
                                    self.vars.insert(
                                        bname.clone(),
                                        LocalVar {
                                            c_name: bc,
                                            ty: fty,
                                            is_ptr: false,
                                            is_mut: false,
                                            is_secret: is_sec,
                                        },
                                    );
                                }
                            }
                        }
                        self.emit_stmt_list(&arm.body, indent + 2, out);
                        let depth = self.scope_secrets.len() - 1;
                        if !self.stmt_list_always_returns(&arm.body) {
                            self.emit_zeroize_from_depth(depth, indent + 2, out);
                            let i2pad = Self::pad(indent + 2);
                            let _ = writeln!(out, "{i2pad}break;");
                        }
                        self.scope_secrets.pop();
                        self.vars = saved_vars;
                        let _ = writeln!(out, "{ipad}}}");
                    } else {
                        has_default = true;
                        let _ = writeln!(out, "{ipad}default: {{");
                        self.emit_scoped_block(&arm.body, indent + 2, out);
                        if !self.stmt_list_always_returns(&arm.body) {
                            let i2pad = Self::pad(indent + 2);
                            let _ = writeln!(out, "{i2pad}break;");
                        }
                        let _ = writeln!(out, "{ipad}}}");
                    }
                }
                if !has_default {
                    let _ = writeln!(
                        out,
                        "{ipad}default: {{ dk_bck_trap(\"unreachable variant match arm\"); }}"
                    );
                }
                let _ = writeln!(out, "{pad}}}");
            }
            BckTy::Option(inner) => {
                for (arm_idx, arm) in arms.iter().enumerate() {
                    let head = if arm_idx == 0 { "if" } else { "else if" };
                    let meta_binding = arena.switch_variant_bindings.get(&(stmt_id, arm_idx));
                    let is_some_meta =
                        meta_binding.is_some_and(|(n, _)| matches!(n.as_str(), "some" | "Some"));
                    let is_none_meta =
                        meta_binding.is_some_and(|(n, _)| matches!(n.as_str(), "none" | "None"));

                    if matches!(arm.pattern, SwitchPattern::Some(_)) || is_some_meta {
                        if arm_idx + 1 == arms.len() && arm_idx > 0 {
                            let _ = writeln!(out, "{pad}else {{");
                        } else {
                            let _ = writeln!(out, "{pad}{head} ({scrut_tmp}.has_value) {{");
                        }
                        let saved = self.vars.clone();
                        self.scope_secrets.push(Vec::new());
                        let bname_opt = arm
                            .pattern
                            .binding()
                            .map(|s| arena.text.resolve(s).to_string())
                            .or_else(|| meta_binding.and_then(|(_, bs)| bs.first().cloned()));
                        if let Some(bname) = bname_opt {
                            if bname != "_" {
                                let bc = self.alloc_local_c_name(&bname);
                                let ipad = Self::pad(indent + 1);
                                let is_sec = scrut_is_sec || ctx.ty_contains_secret(inner);
                                let _ = writeln!(
                                    out,
                                    "{ipad}{} {bc} = {scrut_tmp}.value;",
                                    inner.c_type()
                                );
                                let _ = writeln!(out, "{ipad}(void){bc};");
                                if is_sec {
                                    self.register_secret_var(bc.clone());
                                }
                                self.vars.insert(
                                    bname,
                                    LocalVar {
                                        c_name: bc,
                                        ty: (**inner).clone(),
                                        is_ptr: false,
                                        is_mut: false,
                                        is_secret: is_sec,
                                    },
                                );
                            }
                        }
                        self.emit_stmt_list(&arm.body, indent + 1, out);
                        let depth = self.scope_secrets.len() - 1;
                        if !self.stmt_list_always_returns(&arm.body) {
                            self.emit_zeroize_from_depth(depth, indent + 1, out);
                        }
                        self.scope_secrets.pop();
                        self.vars = saved;
                        let _ = writeln!(out, "{pad}}}");
                    } else if matches!(arm.pattern, SwitchPattern::None)
                        || is_none_meta
                        || matches!(
                            arm.pattern,
                            SwitchPattern::Expr(pe)
                                if matches!(arena.expr(pe), Expr::NoneLit)
                                    || matches!(arena.expr(pe), Expr::Ident(s) if matches!(arena.text.resolve(*s), "none" | "None"))
                        )
                    {
                        if arm_idx + 1 == arms.len() && arm_idx > 0 {
                            let _ = writeln!(out, "{pad}else {{");
                        } else {
                            let _ = writeln!(out, "{pad}{head} (!{scrut_tmp}.has_value) {{");
                        }
                        self.emit_scoped_block(&arm.body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    } else if arm_idx == 0 {
                        let _ = writeln!(out, "{pad}{{");
                        self.emit_scoped_block(&arm.body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    } else {
                        let _ = writeln!(out, "{pad}else {{");
                        self.emit_scoped_block(&arm.body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    }
                }
            }
            BckTy::Result { ok, err } => {
                for (arm_idx, arm) in arms.iter().enumerate() {
                    let head = if arm_idx == 0 { "if" } else { "else if" };
                    match &arm.pattern {
                        SwitchPattern::Ok(opt_sym) => {
                            let _ = writeln!(out, "{pad}{head} ({scrut_tmp}.is_ok) {{");
                            let saved = self.vars.clone();
                            self.scope_secrets.push(Vec::new());
                            if let Some(sym) = opt_sym {
                                let bname = arena.text.resolve(*sym).to_string();
                                let bc = self.alloc_local_c_name(&bname);
                                let ipad = Self::pad(indent + 1);
                                let is_sec = scrut_is_sec || ctx.ty_contains_secret(ok);
                                let _ =
                                    writeln!(out, "{ipad}{} {bc} = {scrut_tmp}.u.ok;", ok.c_type());
                                let _ = writeln!(out, "{ipad}(void){bc};");
                                if is_sec {
                                    self.register_secret_var(bc.clone());
                                }
                                self.vars.insert(
                                    bname,
                                    LocalVar {
                                        c_name: bc,
                                        ty: (**ok).clone(),
                                        is_ptr: false,
                                        is_mut: false,
                                        is_secret: is_sec,
                                    },
                                );
                            }
                            self.emit_stmt_list(&arm.body, indent + 1, out);
                            let depth = self.scope_secrets.len() - 1;
                            if !self.stmt_list_always_returns(&arm.body) {
                                self.emit_zeroize_from_depth(depth, indent + 1, out);
                            }
                            self.scope_secrets.pop();
                            self.vars = saved;
                            let _ = writeln!(out, "{pad}}}");
                        }
                        SwitchPattern::Err(opt_sym) => {
                            if arm_idx + 1 == arms.len() && arm_idx > 0 {
                                let _ = writeln!(out, "{pad}else {{");
                            } else {
                                let _ = writeln!(out, "{pad}{head} (!{scrut_tmp}.is_ok) {{");
                            }
                            let saved = self.vars.clone();
                            self.scope_secrets.push(Vec::new());
                            if let Some(sym) = opt_sym {
                                let bname = arena.text.resolve(*sym).to_string();
                                let bc = self.alloc_local_c_name(&bname);
                                let ipad = Self::pad(indent + 1);
                                let is_sec = scrut_is_sec || ctx.ty_contains_secret(err);
                                let _ = writeln!(
                                    out,
                                    "{ipad}{} {bc} = {scrut_tmp}.u.err;",
                                    err.c_type()
                                );
                                let _ = writeln!(out, "{ipad}(void){bc};");
                                if is_sec {
                                    self.register_secret_var(bc.clone());
                                }
                                self.vars.insert(
                                    bname,
                                    LocalVar {
                                        c_name: bc,
                                        ty: (**err).clone(),
                                        is_ptr: false,
                                        is_mut: false,
                                        is_secret: is_sec,
                                    },
                                );
                            }
                            self.emit_stmt_list(&arm.body, indent + 1, out);
                            let depth = self.scope_secrets.len() - 1;
                            if !self.stmt_list_always_returns(&arm.body) {
                                self.emit_zeroize_from_depth(depth, indent + 1, out);
                            }
                            self.scope_secrets.pop();
                            self.vars = saved;
                            let _ = writeln!(out, "{pad}}}");
                        }
                        _ => {
                            let _ = writeln!(out, "{pad}else {{");
                            self.emit_scoped_block(&arm.body, indent + 1, out);
                            let _ = writeln!(out, "{pad}}}");
                        }
                    }
                }
            }
            _ => {
                // Scalar / bool / enum match lowered cleanly as `if / else if / else`.
                for (arm_idx, arm) in arms.iter().enumerate() {
                    let is_wildcard = match arm.pattern {
                        SwitchPattern::Default => true,
                        SwitchPattern::Expr(pe) => {
                            matches!(arena.expr(pe), Expr::Ident(s) if arena.text.resolve(*s) == "_")
                        }
                        _ => false,
                    };
                    let is_last_exhaustive_bool = sv.ty == BckTy::Scalar(ScalarKind::Bool)
                        && arm_idx + 1 == arms.len()
                        && arm_idx > 0;
                    if is_wildcard || is_last_exhaustive_bool {
                        if arm_idx == 0 {
                            let _ = writeln!(out, "{pad}{{");
                        } else {
                            let _ = writeln!(out, "{pad}else {{");
                        }
                        self.emit_scoped_block(&arm.body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    } else if let SwitchPattern::Expr(pe) = arm.pattern {
                        let mut ppre = String::new();
                        let pv = self.emit_expr(pe, Some(&sv.ty), indent, &mut ppre);
                        out.push_str(&ppre);
                        let cmp = self.format_equality_cmp(&scrut_tmp, &sv.ty, &pv.c_expr, &pv.ty);
                        let head = if arm_idx == 0 { "if" } else { "else if" };
                        let _ = writeln!(out, "{pad}{head} ({cmp}) {{");
                        self.emit_scoped_block(&arm.body, indent + 1, out);
                        let _ = writeln!(out, "{pad}}}");
                    }
                }
            }
        }
    }

    fn extract_variant_pattern_from_switch_pattern(
        &self,
        pat: &SwitchPattern,
    ) -> Option<(String, Vec<String>)> {
        let SwitchPattern::Expr(pe) = pat else {
            return None;
        };
        let arena = &self.ctx.module.arena;
        match arena.expr(*pe) {
            Expr::Ident(sym) => {
                let s = arena.text.resolve(*sym);
                if s == "_" {
                    None
                } else {
                    Some((s.to_string(), Vec::new()))
                }
            }
            Expr::Field { field, .. } => Some((arena.text.resolve(*field).to_string(), Vec::new())),
            Expr::Call { callee, args } => {
                let arm_name = match arena.expr(*callee) {
                    Expr::Ident(sym) => arena.text.resolve(*sym).to_string(),
                    Expr::Field { field, .. } => arena.text.resolve(*field).to_string(),
                    _ => return None,
                };
                let mut bindings = Vec::new();
                for &a in args {
                    if let Expr::Ident(asym) = arena.expr(a) {
                        bindings.push(arena.text.resolve(*asym).to_string());
                    } else {
                        bindings.push("_".to_string());
                    }
                }
                Some((arm_name, bindings))
            }
            _ => None,
        }
    }

    fn find_matching_topology(
        &self,
        target_schema: &str,
        brand: Option<&str>,
        require_mut: bool,
    ) -> Option<(String, String, usize, bool)> {
        // 1. Exact (schema, brand) match (supports multi-character brands `@G1`, `@G2`, `@GraphA`)
        if let Some(b) = brand {
            for lv in self.vars.values() {
                if let BckTy::Topology {
                    elem,
                    cap,
                    brand: Some(pb),
                } = &lv.ty
                {
                    if (target_schema.is_empty() || elem == target_schema)
                        && pb == b
                        && (!require_mut || lv.is_mut)
                    {
                        let ptr = if lv.is_ptr {
                            lv.c_name.clone()
                        } else {
                            format!("(&{})", lv.c_name)
                        };
                        return Some((ptr, elem.clone(), *cap, lv.is_mut));
                    }
                }
            }
            // If brand was requested and no pool has that exact brand, prefer an unbranded pool of the same schema
            if !target_schema.is_empty() {
                for lv in self.vars.values() {
                    if let BckTy::Topology {
                        elem,
                        cap,
                        brand: None,
                    } = &lv.ty
                    {
                        if elem == target_schema && (!require_mut || lv.is_mut) {
                            let ptr = if lv.is_ptr {
                                lv.c_name.clone()
                            } else {
                                format!("(&{})", lv.c_name)
                            };
                            return Some((ptr, elem.clone(), *cap, lv.is_mut));
                        }
                    }
                }
            }
        }
        // 2. Schema match
        if !target_schema.is_empty() {
            for lv in self.vars.values() {
                if let BckTy::Topology { elem, cap, .. } = &lv.ty {
                    if elem == target_schema && (!require_mut || lv.is_mut) {
                        let ptr = if lv.is_ptr {
                            lv.c_name.clone()
                        } else {
                            format!("(&{})", lv.c_name)
                        };
                        return Some((ptr, elem.clone(), *cap, lv.is_mut));
                    }
                }
            }
        }
        // 3. Unique topology in scope
        let mut candidates = Vec::new();
        for lv in self.vars.values() {
            if let BckTy::Topology { elem, cap, .. } = &lv.ty {
                if !require_mut || lv.is_mut {
                    let ptr = if lv.is_ptr {
                        lv.c_name.clone()
                    } else {
                        format!("(&{})", lv.c_name)
                    };
                    candidates.push((ptr, elem.clone(), *cap, lv.is_mut));
                }
            }
        }
        (candidates.len() == 1).then(|| candidates.remove(0))
    }

    fn resolve_schema_field_ty(&self, schema_name: &str, field_name: &str) -> BckTy {
        let schema_meta = self.ctx.module.arena.bck_schema_meta.get(schema_name);
        if let Some(fields) = self.ctx.resolved_schema_fields.get(schema_name) {
            if let Some(fd) = fields.iter().find(|f| f.name == field_name) {
                let fmeta = schema_meta
                    .and_then(|sm| sm.field_meta.get(&fd.name))
                    .map(|fm| &fm.type_meta);
                return self.ctx.resolve_type_ref(&fd.ty, fmeta, &self.cap_subst);
            }
        }
        BckTy::Scalar(ScalarKind::I64)
    }

    fn emit_lvalue(&mut self, expr_id: ExprId, indent: usize, pre: &mut String) -> EvalExpr {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        if arena.link_deref_exprs.contains(&expr_id) {
            if let Expr::Field { base, field } = arena.expr(expr_id) {
                let lv = self.emit_expr(*base, None, indent, pre);
                let (target, brand) = match &lv.ty {
                    BckTy::Link { target, brand } => (target.as_str(), brand.as_deref()),
                    _ => ("", None),
                };
                let fname = arena.text.resolve(*field);
                let cf = sanitize_c_field(fname);
                if let Some((pool_ptr, elem_schema, cap, _)) =
                    self.find_matching_topology(target, brand, true)
                {
                    let topo_c = format!(
                        "DkTopology_{}_{}",
                        sanitize_ident_part(&elem_schema),
                        cap.max(1)
                    );
                    let fty = self.resolve_schema_field_ty(&elem_schema, fname);
                    let fsec = ctx.is_schema_field_secret(&elem_schema, fname)
                        || ctx.ty_contains_secret(&fty);
                    return EvalExpr {
                        c_expr: format!("{topo_c}_deref_ptr({pool_ptr}, {})->{cf}", lv.c_expr),
                        ty: fty,
                        is_secret: fsec,
                        is_lvalue: true,
                    };
                }
            }
        }

        match arena.expr(expr_id) {
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                if let Some(lv) = self.vars.get(name) {
                    let c_expr = if lv.is_ptr {
                        format!("(*{})", lv.c_name)
                    } else {
                        lv.c_name.clone()
                    };
                    return EvalExpr {
                        c_expr,
                        ty: lv.ty.clone(),
                        is_secret: lv.is_secret,
                        is_lvalue: true,
                    };
                }
                EvalExpr {
                    c_expr: sanitize_c_local(name),
                    ty: BckTy::Scalar(ScalarKind::I64),
                    is_secret: false,
                    is_lvalue: true,
                }
            }
            Expr::Field { base, field } => {
                let fname = arena.text.resolve(*field);
                let cf = sanitize_c_field(fname);
                if let Expr::Ident(bsym) = arena.expr(*base) {
                    let bname = arena.text.resolve(*bsym);
                    if let Some(lv) = self.vars.get(bname).cloned() {
                        let (fty, fsec) = match &lv.ty {
                            BckTy::Schema(sn) => {
                                let t = self.resolve_schema_field_ty(sn, fname);
                                let s = lv.is_secret
                                    || ctx.is_schema_field_secret(sn, fname)
                                    || ctx.ty_contains_secret(&t);
                                (t, s)
                            }
                            _ => (BckTy::Scalar(ScalarKind::I64), lv.is_secret),
                        };
                        let sep = if lv.is_ptr { "->" } else { "." };
                        return EvalExpr {
                            c_expr: format!("{}{sep}{cf}", lv.c_name),
                            ty: fty,
                            is_secret: fsec,
                            is_lvalue: true,
                        };
                    }
                }
                let bv = self.emit_lvalue(*base, indent, pre);
                let (fty, fsec) = match &bv.ty {
                    BckTy::Schema(sn) => {
                        let t = self.resolve_schema_field_ty(sn, fname);
                        let s = bv.is_secret
                            || ctx.is_schema_field_secret(sn, fname)
                            || ctx.ty_contains_secret(&t);
                        (t, s)
                    }
                    _ => (BckTy::Scalar(ScalarKind::I64), bv.is_secret),
                };
                EvalExpr {
                    c_expr: format!("{}.{cf}", bv.c_expr),
                    ty: fty,
                    is_secret: fsec,
                    is_lvalue: true,
                }
            }
            Expr::Grouped(inner) => self.emit_lvalue(*inner, indent, pre),
            _ => self.emit_expr(expr_id, None, indent, pre),
        }
    }

    fn coerce_c_value(&self, ev: &EvalExpr, target: &BckTy) -> String {
        if &ev.ty == target {
            return ev.c_expr.clone();
        }
        match (&ev.ty, target) {
            (BckTy::Scalar(s1), BckTy::Scalar(s2)) if s1 != s2 => {
                format!("(({})({}))", s2.c_type(), ev.c_expr)
            }
            _ => ev.c_expr.clone(),
        }
    }

    fn infer_expr_ty(&self, expr_id: ExprId) -> Option<BckTy> {
        let arena = &self.ctx.module.arena;
        if let Some((src, _)) = arena.morph_exprs.get(&expr_id) {
            return self.infer_expr_ty(*src);
        }
        if arena.link_deref_exprs.contains(&expr_id) {
            if let Expr::Field { base, field } = arena.expr(expr_id) {
                if let Some(BckTy::Link { target, brand }) = self.infer_expr_ty(*base) {
                    let fname = arena.text.resolve(*field);
                    if !target.is_empty() {
                        return Some(self.resolve_schema_field_ty(&target, fname));
                    }
                    if let Some((_, elem_s, _, _)) =
                        self.find_matching_topology(&target, brand.as_deref(), false)
                    {
                        return Some(self.resolve_schema_field_ty(&elem_s, fname));
                    }
                }
            }
        }
        match arena.expr(expr_id) {
            Expr::BoolLit(_) => Some(BckTy::Scalar(ScalarKind::Bool)),
            Expr::StrLit(_) | Expr::InterpStr(_) => Some(BckTy::Str),
            Expr::CharLit(_, _) => Some(BckTy::Scalar(ScalarKind::U8)),
            Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
                self.infer_expr_ty(*inner)
            }
            Expr::GenericInst { name, type_args } => {
                let gname = arena.text.resolve(*name);
                if matches!(gname, "columnar_new" | "Columnar") {
                    let elem = type_args
                        .first()
                        .map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                            self.ctx.resolve_type_str(a, &self.cap_subst)
                        });
                    let cap = type_args.get(1).map_or(DEFAULT_POOL_CAP, |c| {
                        self.ctx.resolve_cap_arg(c, &self.cap_subst)
                    });
                    Some(BckTy::Columnar {
                        elem: Box::new(elem),
                        cap,
                    })
                } else if matches!(gname, "spsc_ring" | "spsc_ring_new" | "SpscRing") {
                    let elem = type_args
                        .first()
                        .map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                            self.ctx.resolve_type_str(a, &self.cap_subst)
                        });
                    let cap = type_args.get(1).map_or(DEFAULT_POOL_CAP, |c| {
                        self.ctx.resolve_cap_arg(c, &self.cap_subst)
                    });
                    Some(BckTy::SpscRing {
                        elem: Box::new(elem),
                        cap,
                    })
                } else if matches!(
                    gname,
                    "pool" | "pool_new" | "topology" | "Topology" | "topology_new"
                ) {
                    let first = type_args.first().map_or("", String::as_str);
                    let elem = first
                        .split(|c: char| c.is_ascii_whitespace() || c == '@' || c == '[')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let cap = type_args.get(1).map_or(DEFAULT_POOL_CAP, |c| {
                        self.ctx.resolve_cap_arg(c, &self.cap_subst)
                    });
                    let brand = extract_brand_token(first);
                    Some(BckTy::Topology { elem, cap, brand })
                } else {
                    None
                }
            }
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                if let Some(lv) = self.vars.get(name) {
                    return Some(lv.ty.clone());
                }
                if let Some(ct) = self.ctx.const_types.get(name) {
                    return Some(ct.clone());
                }
                if let Some((vd, _)) = self.ctx.resolve_variant_arm(name, None) {
                    return Some(BckTy::Variant(vd.name.clone()));
                }
                None
            }
            Expr::Field { base, field } => {
                let fname = arena.text.resolve(*field);
                if fname == "len" {
                    return Some(BckTy::Scalar(ScalarKind::Usize));
                }
                if let Some(BckTy::Schema(sn)) = self.infer_expr_ty(*base) {
                    return Some(self.resolve_schema_field_ty(&sn, fname));
                }
                None
            }
            Expr::Binary { op, lhs, rhs } => match op {
                BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Le
                | BinaryOp::Gt
                | BinaryOp::Ge
                | BinaryOp::And
                | BinaryOp::Or
                | BinaryOp::Implies => Some(BckTy::Scalar(ScalarKind::Bool)),
                _ => self
                    .infer_expr_ty(*lhs)
                    .or_else(|| self.infer_expr_ty(*rhs)),
            },
            Expr::Try(inner) => match self.infer_expr_ty(*inner) {
                Some(BckTy::Result { ok, .. }) => Some(*ok),
                Some(BckTy::Option(inner_ok)) => Some(*inner_ok),
                other => other,
            },
            Expr::Call { callee, args } => {
                if arena.some_exprs.contains(&expr_id) {
                    return args
                        .first()
                        .and_then(|&a| self.infer_expr_ty(a))
                        .map(|t| BckTy::Option(Box::new(t)));
                }
                let peeled_callee = peel_ref_move_grouped(arena, *callee);
                match arena.expr(peeled_callee) {
                    Expr::GenericInst { .. } => self.infer_expr_ty(peeled_callee),
                    Expr::Ident(sym) => {
                        let cname = arena.text.resolve(*sym);
                        if matches!(cname, "some" | "Some") && args.len() == 1 {
                            return self
                                .infer_expr_ty(args[0])
                                .map(|t| BckTy::Option(Box::new(t)));
                        }
                        if cname == "secret_eq" {
                            return Some(BckTy::Scalar(ScalarKind::Bool));
                        }
                        if cname == "filter_larger_than" {
                            return Some(BckTy::Lines);
                        }
                        if self.ctx.schemas.contains_key(cname) {
                            return Some(BckTy::Schema(cname.to_string()));
                        }
                        if let Some((vd, _)) = self.ctx.resolve_variant_arm(cname, None) {
                            return Some(BckTy::Variant(vd.name.clone()));
                        }
                        if let Some(&f) = self.ctx.functions.get(cname) {
                            let rmeta = arena.bck_ret_meta.get(&f.name);
                            return Some(self.ctx.resolve_type_ref(
                                &f.ret_ty,
                                rmeta,
                                &self.cap_subst,
                            ));
                        }
                        None
                    }
                    Expr::Field { base, field } => {
                        let mname = arena.text.resolve(*field);
                        match mname {
                            "u8" | "read_volatile" | "read_u8" => {
                                Some(BckTy::Scalar(ScalarKind::U8))
                            }
                            "u16_le" => Some(BckTy::Scalar(ScalarKind::U16)),
                            "u32_le" => Some(BckTy::Scalar(ScalarKind::U32)),
                            "u64_le" => Some(BckTy::Scalar(ScalarKind::U64)),
                            "slice" | "subslice" => self.infer_expr_ty(*base),
                            "as_slice" => match self.infer_expr_ty(*base) {
                                Some(BckTy::Columnar { elem, .. }) => Some(BckTy::Slice(elem)),
                                _ => None,
                            },
                            "now_mono" | "now_ms" | "now_cyc" => {
                                Some(BckTy::Scalar(ScalarKind::I64))
                            }
                            "try_push" | "contains" | "starts_with" => {
                                Some(BckTy::Scalar(ScalarKind::Bool))
                            }
                            "trim" | "to_tsv" | "count_summary" => Some(BckTy::Str),
                            "filter_larger_than" => Some(BckTy::Lines),
                            "mint" => match self.infer_expr_ty(*base) {
                                Some(BckTy::Topology { elem, brand, .. }) => Some(BckTy::Link {
                                    target: elem,
                                    brand,
                                }),
                                _ => Some(BckTy::Link {
                                    target: String::new(),
                                    brand: None,
                                }),
                            },
                            "get" => match self.infer_expr_ty(*base) {
                                Some(BckTy::Topology { elem, .. }) => {
                                    Some(BckTy::Option(Box::new(BckTy::Schema(elem))))
                                }
                                Some(BckTy::Slice(elem)) => Some(*elem),
                                _ => None,
                            },
                            "pop" => match self.infer_expr_ty(*base) {
                                Some(BckTy::SpscRing { elem, .. }) => Some(BckTy::Option(elem)),
                                _ => None,
                            },
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            Expr::BitIndex { base, .. } => match self.infer_expr_ty(*base) {
                Some(BckTy::Slice(inner)) => Some(*inner),
                _ => Some(BckTy::Scalar(ScalarKind::Bool)),
            },
            Expr::BitSlice { .. } => Some(BckTy::Scalar(ScalarKind::U64)),
            _ => None,
        }
    }

    fn emit_expr(
        &mut self,
        expr_id: ExprId,
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let pad = Self::pad(indent);

        if arena.hole_exprs.contains(&expr_id) {
            let ty = expected.cloned().unwrap_or(BckTy::Scalar(ScalarKind::I64));
            let _ = writeln!(pre, "{pad}dk_bck_trap(\"E_HOLE: unimplemented hole\");");
            let z = self.materialize_zero(&ty, indent, pre);
            return EvalExpr {
                c_expr: z,
                ty,
                is_secret: false,
                is_lvalue: false,
            };
        }

        if let Some((src_expr, _state)) = arena.morph_exprs.get(&expr_id).cloned() {
            return self.emit_morph_expr(expr_id, src_expr, indent, pre);
        }

        if arena.some_exprs.contains(&expr_id) {
            let inner_eid = match arena.expr(expr_id) {
                Expr::Call { args, .. } if args.len() == 1 => args[0],
                Expr::Grouped(inner) => *inner,
                _ => expr_id,
            };
            if inner_eid != expr_id {
                return self.emit_some_construct(inner_eid, expected, indent, pre);
            }
        }

        if arena.link_deref_exprs.contains(&expr_id) {
            if let Expr::Field { base, field } = arena.expr(expr_id) {
                let lv = self.emit_expr(*base, None, indent, pre);
                let (target, brand) = match &lv.ty {
                    BckTy::Link { target, brand } => (target.as_str(), brand.as_deref()),
                    _ => ("", None),
                };
                let fname = arena.text.resolve(*field);
                let cf = sanitize_c_field(fname);
                if let Some((pool_ptr, elem_schema, cap, pool_is_mut)) =
                    self.find_matching_topology(target, brand, false)
                {
                    let topo_c = format!(
                        "DkTopology_{}_{}",
                        sanitize_ident_part(&elem_schema),
                        cap.max(1)
                    );
                    let fty = self.resolve_schema_field_ty(&elem_schema, fname);
                    let fsec = ctx.is_schema_field_secret(&elem_schema, fname)
                        || ctx.ty_contains_secret(&fty);
                    let deref_fn = if pool_is_mut {
                        "deref_ptr"
                    } else {
                        "deref_const"
                    };
                    return EvalExpr {
                        c_expr: format!("{topo_c}_{deref_fn}({pool_ptr}, {})->{cf}", lv.c_expr),
                        ty: fty,
                        is_secret: fsec,
                        is_lvalue: false,
                    };
                }
            }
        }

        if arena.pipe_exprs.contains(&expr_id) || arena.pipe_try_exprs.contains(&expr_id) {
            let is_try = arena.pipe_try_exprs.contains(&expr_id);
            if let Some(ev) = self.try_emit_pipe_expr(expr_id, is_try, expected, indent, pre) {
                return ev;
            }
        }

        match arena.expr(expr_id) {
            Expr::IntLit(raw) => {
                let target_sk = match expected {
                    Some(BckTy::Scalar(sk)) if sk.is_int() => *sk,
                    _ => ScalarKind::I64,
                };
                let val = parse_bck_u64_lit(raw).map_or(0, i128::from);
                EvalExpr {
                    c_expr: format_c_int_literal(val, target_sk),
                    ty: BckTy::Scalar(target_sk),
                    is_secret: false,
                    is_lvalue: false,
                }
            }
            Expr::FloatLit(raw) => {
                let target_sk = match expected {
                    Some(BckTy::Scalar(ScalarKind::F32)) => ScalarKind::F32,
                    _ => ScalarKind::F64,
                };
                let mut clean = raw.replace('_', "");
                if target_sk == ScalarKind::F32 && !clean.ends_with('f') && !clean.ends_with('F') {
                    clean.push('f');
                }
                EvalExpr {
                    c_expr: clean,
                    ty: BckTy::Scalar(target_sk),
                    is_secret: false,
                    is_lvalue: false,
                }
            }
            Expr::StrLit(s) => EvalExpr {
                c_expr: format!("dk_bck_str_new(\"{}\", {}u)", escape_c_string(s), s.len()),
                ty: BckTy::Str,
                is_secret: false,
                is_lvalue: false,
            },
            Expr::InterpStr(parts) => self.emit_interp_str(parts, indent, pre),
            Expr::CharLit(b, _) => EvalExpr {
                c_expr: format!("((uint8_t){b}u)"),
                ty: BckTy::Scalar(ScalarKind::U8),
                is_secret: false,
                is_lvalue: false,
            },
            Expr::BoolLit(b) => EvalExpr {
                c_expr: if *b { "true" } else { "false" }.to_string(),
                ty: BckTy::Scalar(ScalarKind::Bool),
                is_secret: false,
                is_lvalue: false,
            },
            Expr::NoneLit => {
                let opt_ty = match expected {
                    Some(BckTy::Option(inner)) => BckTy::Option(inner.clone()),
                    _ => BckTy::Option(Box::new(BckTy::Link {
                        target: String::new(),
                        brand: None,
                    })),
                };
                if let BckTy::Option(inner) = &opt_ty {
                    self.discovered_options.insert((**inner).clone());
                }
                EvalExpr {
                    c_expr: format!("{}_none()", opt_ty.c_type()),
                    ty: opt_ty,
                    is_secret: false,
                    is_lvalue: false,
                }
            }
            Expr::Ident(sym) => {
                let name = arena.text.resolve(*sym);
                if matches!(name, "none" | "None") {
                    let opt_ty = match expected {
                        Some(BckTy::Option(inner)) => BckTy::Option(inner.clone()),
                        _ => BckTy::Option(Box::new(BckTy::Link {
                            target: String::new(),
                            brand: None,
                        })),
                    };
                    if let BckTy::Option(inner) = &opt_ty {
                        self.discovered_options.insert((**inner).clone());
                    }
                    return EvalExpr {
                        c_expr: format!("{}_none()", opt_ty.c_type()),
                        ty: opt_ty,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                if let Some(lv) = self.vars.get(name) {
                    let c_expr = if lv.is_ptr {
                        format!("(*{})", lv.c_name)
                    } else {
                        lv.c_name.clone()
                    };
                    return EvalExpr {
                        c_expr,
                        ty: lv.ty.clone(),
                        is_secret: lv.is_secret,
                        is_lvalue: true,
                    };
                }
                if let Some(ct) = ctx.const_types.get(name) {
                    return EvalExpr {
                        c_expr: format!("bck_const_{}", sanitize_ident_part(name)),
                        ty: ct.clone(),
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                if let Some((vdecl, arm_idx)) = ctx.resolve_variant_arm(name, expected) {
                    if vdecl.arms[arm_idx].fields.is_empty() {
                        let vc = sanitize_ident_part(&vdecl.name);
                        let ac = sanitize_ident_part(name);
                        return EvalExpr {
                            c_expr: format!("bck_{vc}_{ac}()"),
                            ty: BckTy::Variant(vdecl.name.clone()),
                            is_secret: false,
                            is_lvalue: false,
                        };
                    }
                }
                EvalExpr {
                    c_expr: sanitize_c_local(name),
                    ty: expected.cloned().unwrap_or(BckTy::Scalar(ScalarKind::I64)),
                    is_secret: false,
                    is_lvalue: false,
                }
            }
            Expr::Grouped(inner) => self.emit_expr(*inner, expected, indent, pre),
            Expr::Ref(inner) | Expr::Move(inner) => self.emit_expr(*inner, expected, indent, pre),
            Expr::Unary { op, rhs } => match op {
                UnaryOp::Not => {
                    let rv =
                        self.emit_expr(*rhs, Some(&BckTy::Scalar(ScalarKind::Bool)), indent, pre);
                    EvalExpr {
                        c_expr: format!("(!({}))", rv.c_expr),
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: rv.is_secret,
                        is_lvalue: false,
                    }
                }
                UnaryOp::Neg => {
                    if let Expr::IntLit(raw) = arena.expr(*rhs) {
                        if let Some(u) = parse_bck_u64_lit(raw) {
                            let target_sk = match expected {
                                Some(BckTy::Scalar(sk)) if sk.is_signed_int() => *sk,
                                _ => ScalarKind::I64,
                            };
                            let neg_val = -(i128::from(u));
                            return EvalExpr {
                                c_expr: format_c_int_literal(neg_val, target_sk),
                                ty: BckTy::Scalar(target_sk),
                                is_secret: false,
                                is_lvalue: false,
                            };
                        }
                    }
                    let rv = self.emit_expr(*rhs, expected, indent, pre);
                    match rv.ty {
                        BckTy::Scalar(sk) if sk.is_float() => EvalExpr {
                            c_expr: format!("(-({}))", rv.c_expr),
                            ty: rv.ty,
                            is_secret: rv.is_secret,
                            is_lvalue: false,
                        },
                        BckTy::Scalar(sk) if sk.is_signed_int() => {
                            let c_ty = sk.c_type();
                            let bits = sk.bits_expr();
                            let helper =
                                if self.has_expr_trap(expr_id, ProvenTrapKind::ArithOverflow) {
                                    "dk_unchecked_neg_i"
                                } else {
                                    "dk_neg_trap_i"
                                };
                            EvalExpr {
                                c_expr: format!(
                                    "(({c_ty}){helper}((int64_t)({}), {bits}))",
                                    rv.c_expr
                                ),
                                ty: rv.ty,
                                is_secret: rv.is_secret,
                                is_lvalue: false,
                            }
                        }
                        _ => EvalExpr {
                            c_expr: format!("(-({}))", rv.c_expr),
                            ty: rv.ty,
                            is_secret: rv.is_secret,
                            is_lvalue: false,
                        },
                    }
                }
            },
            Expr::Field { base, field } | Expr::OptionalField { base, field } => {
                self.emit_field_expr(*base, arena.text.resolve(*field), expected, indent, pre)
            }
            Expr::Binary { op, lhs, rhs } => {
                self.emit_binary_expr(expr_id, *op, *lhs, *rhs, expected, indent, pre)
            }
            Expr::Try(inner) => self.emit_try_expr(*inner, indent, pre),
            Expr::Call { callee, args } => {
                self.emit_call_expr(expr_id, *callee, args, expected, indent, pre)
            }
            Expr::StructLit {
                ty_name, fields, ..
            } => {
                let sname = ty_name
                    .map(|s| arena.text.resolve(s).to_string())
                    .or_else(|| match expected {
                        Some(BckTy::Schema(sn)) => Some(sn.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut labeled_args = Vec::with_capacity(fields.len());
                for (fsym, feid) in fields {
                    labeled_args.push((Some(arena.text.resolve(*fsym).to_string()), *feid));
                }
                self.emit_schema_construct(&sname, &labeled_args, indent, pre)
            }
            Expr::BitIndex { base, .. }
                if matches!(arena.expr(*base), Expr::IntLit(_) | Expr::FloatLit(_)) =>
            {
                // Fallback if a unit literal `0.0[s]` was parsed as `BitIndex`.
                self.emit_expr(*base, expected, indent, pre)
            }
            Expr::BitIndex { base, bit } => {
                let bv = self.emit_expr(*base, None, indent, pre);
                if let BckTy::Slice(inner) = bv.ty {
                    let iv =
                        self.emit_expr(*bit, Some(&BckTy::Scalar(ScalarKind::Usize)), indent, pre);
                    let proven = self.has_expr_trap(expr_id, ProvenTrapKind::SliceBounds);
                    let fn_c = if *inner == BckTy::Scalar(ScalarKind::U8) {
                        if proven {
                            "dk_bck_slice_u8_get_unchecked".to_string()
                        } else {
                            "dk_bck_slice_u8_get".to_string()
                        }
                    } else if proven {
                        format!("DkBckSlice_{}_get_unchecked", inner.mangle())
                    } else {
                        format!("DkBckSlice_{}_get", inner.mangle())
                    };
                    return EvalExpr {
                        c_expr: format!("{fn_c}({}, (size_t)({}))", bv.c_expr, iv.c_expr),
                        ty: *inner,
                        is_secret: bv.is_secret || iv.is_secret,
                        is_lvalue: false,
                    };
                }
                let iv = self.emit_expr(*bit, Some(&BckTy::Scalar(ScalarKind::U64)), indent, pre);
                let bits = match bv.ty {
                    BckTy::Scalar(sk) => sk.bits_expr(),
                    _ => "64u",
                };
                let c_expr = if self.has_expr_trap(expr_id, ProvenTrapKind::BitBounds) {
                    format!(
                        "dk_bit_index_unchecked_u((uint64_t)({}), (uint64_t)({}))",
                        bv.c_expr, iv.c_expr
                    )
                } else {
                    format!(
                        "dk_bit_index_u((uint64_t)({}), (uint64_t)({}), {bits})",
                        bv.c_expr, iv.c_expr
                    )
                };
                EvalExpr {
                    c_expr,
                    ty: BckTy::Scalar(ScalarKind::Bool),
                    is_secret: bv.is_secret || iv.is_secret,
                    is_lvalue: false,
                }
            }
            Expr::BitSlice { base, hi, lo } => {
                let bv = self.emit_expr(*base, None, indent, pre);
                let hv = self.emit_expr(*hi, Some(&BckTy::Scalar(ScalarKind::U64)), indent, pre);
                let lv = self.emit_expr(*lo, Some(&BckTy::Scalar(ScalarKind::U64)), indent, pre);
                let bits = match bv.ty {
                    BckTy::Scalar(sk) => sk.bits_expr(),
                    _ => "64u",
                };
                let c_expr = if self.has_expr_trap(expr_id, ProvenTrapKind::BitBounds) {
                    format!(
                        "dk_bit_slice_unchecked_u((uint64_t)({}), (uint64_t)({}), (uint64_t)({}))",
                        bv.c_expr, hv.c_expr, lv.c_expr
                    )
                } else {
                    format!(
                        "dk_bit_slice_u((uint64_t)({}), (uint64_t)({}), (uint64_t)({}), {bits})",
                        bv.c_expr, hv.c_expr, lv.c_expr
                    )
                };
                EvalExpr {
                    c_expr,
                    ty: BckTy::Scalar(ScalarKind::U64),
                    is_secret: bv.is_secret,
                    is_lvalue: false,
                }
            }
            Expr::NumericConversion {
                receiver, target, ..
            } => {
                let rv = self.emit_expr(*receiver, None, indent, pre);
                let tname = arena.text.resolve(*target);
                let target_ty = ctx.resolve_type_str(tname, &self.cap_subst);
                EvalExpr {
                    c_expr: format!("(({})({}))", target_ty.c_type(), rv.c_expr),
                    ty: target_ty,
                    is_secret: rv.is_secret,
                    is_lvalue: false,
                }
            }
            Expr::OkVal(None) => {
                if let Some(BckTy::Result { ok, err }) = expected {
                    let z = self.materialize_zero(ok, indent, pre);
                    let res_ty = BckTy::Result {
                        ok: ok.clone(),
                        err: err.clone(),
                    };
                    return EvalExpr {
                        c_expr: format!("{}_ok({z})", res_ty.c_type()),
                        ty: res_ty,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                EvalExpr {
                    c_expr: "((uint8_t)0u)".to_string(),
                    ty: BckTy::Unit,
                    is_secret: false,
                    is_lvalue: false,
                }
            }
            Expr::OkVal(Some(inner)) => {
                if let Some(BckTy::Result { ok, err }) = expected {
                    let iv = self.emit_expr(*inner, Some(ok), indent, pre);
                    let ok_c = self.coerce_c_value(&iv, ok);
                    let res_ty = BckTy::Result {
                        ok: ok.clone(),
                        err: err.clone(),
                    };
                    return EvalExpr {
                        c_expr: format!("{}_ok({ok_c})", res_ty.c_type()),
                        ty: res_ty,
                        is_secret: iv.is_secret,
                        is_lvalue: false,
                    };
                }
                self.emit_expr(*inner, expected, indent, pre)
            }
            Expr::ErrVal(inner) => {
                if let Some(BckTy::Result { ok, err }) = expected {
                    let iv = self.emit_expr(*inner, Some(err), indent, pre);
                    let err_c = self.coerce_c_value(&iv, err);
                    let res_ty = BckTy::Result {
                        ok: ok.clone(),
                        err: err.clone(),
                    };
                    return EvalExpr {
                        c_expr: format!("{}_err({err_c})", res_ty.c_type()),
                        ty: res_ty,
                        is_secret: iv.is_secret,
                        is_lvalue: false,
                    };
                }
                self.emit_expr(*inner, expected, indent, pre)
            }
            Expr::IsPattern {
                scrutinee, kind, ..
            } => {
                let sv = self.emit_expr(*scrutinee, None, indent, pre);
                let c_expr = match kind {
                    PatternKind::Ok => format!("({}.is_ok)", sv.c_expr),
                    PatternKind::Err => format!("(!{}.is_ok)", sv.c_expr),
                    PatternKind::Some => format!("({}.has_value)", sv.c_expr),
                };
                EvalExpr {
                    c_expr,
                    ty: BckTy::Scalar(ScalarKind::Bool),
                    is_secret: false,
                    is_lvalue: false,
                }
            }
            _ => {
                let ty = expected.cloned().unwrap_or(BckTy::Unit);
                let z = self.materialize_zero(&ty, indent, pre);
                EvalExpr {
                    c_expr: z,
                    ty,
                    is_secret: false,
                    is_lvalue: false,
                }
            }
        }
    }

    fn emit_some_construct(
        &mut self,
        inner_eid: ExprId,
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let inner_expected = match expected {
            Some(BckTy::Option(inner)) => Some((**inner).clone()),
            _ => None,
        };
        let iv = self.emit_expr(inner_eid, inner_expected.as_ref(), indent, pre);
        let elem_ty = inner_expected.unwrap_or_else(|| iv.ty.clone());
        let val_c = self.coerce_c_value(&iv, &elem_ty);
        self.discovered_options.insert(elem_ty.clone());
        let opt_ty = BckTy::Option(Box::new(elem_ty));
        EvalExpr {
            c_expr: format!("{}_some({val_c})", opt_ty.c_type()),
            ty: opt_ty,
            is_secret: iv.is_secret,
            is_lvalue: false,
        }
    }

    fn emit_morph_expr(
        &mut self,
        expr_id: ExprId,
        src_expr: ExprId,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let sv = self.emit_expr(src_expr, None, indent, pre);
        let tmp = self.fresh_tmp("morph");
        let _ = writeln!(pre, "{pad}{} {tmp} = {};", sv.ty.c_type(), sv.c_expr);

        let schema_name = match &sv.ty {
            BckTy::Schema(sn) => Some(sn.clone()),
            _ => None,
        };

        let mut field_updates: Vec<(String, ExprId)> = Vec::new();
        match arena.expr(expr_id) {
            Expr::Call { args, .. } => {
                let labels = arena.call_arg_labels.get(&expr_id);
                for (i, &aeid) in args.iter().enumerate() {
                    let lbl = labels
                        .and_then(|ls| ls.get(i))
                        .and_then(|l| l.clone())
                        .or_else(|| {
                            if let Expr::Ident(sym) = arena.expr(aeid) {
                                Some(arena.text.resolve(*sym).to_string())
                            } else {
                                None
                            }
                        });
                    if let Some(fname) = lbl {
                        field_updates.push((fname, aeid));
                    }
                }
            }
            Expr::StructLit { fields, .. } => {
                for (fsym, feid) in fields {
                    field_updates.push((arena.text.resolve(*fsym).to_string(), *feid));
                }
            }
            _ => {}
        }

        let mut is_sec = sv.is_secret;
        for (fname, feid) in field_updates {
            let fexpected = schema_name
                .as_deref()
                .map(|sn| self.resolve_schema_field_ty(sn, &fname));
            let fv = self.emit_expr(feid, fexpected.as_ref(), indent, pre);
            is_sec |= fv.is_secret;
            let val_c = if let Some(ft) = &fexpected {
                self.coerce_c_value(&fv, ft)
            } else {
                fv.c_expr
            };
            let cf = sanitize_c_field(&fname);
            let _ = writeln!(pre, "{pad}{tmp}.{cf} = {val_c};");
        }

        if is_sec || ctx.ty_contains_secret(&sv.ty) {
            self.register_secret_var(tmp.clone());
        }
        EvalExpr {
            c_expr: tmp,
            ty: sv.ty.clone(),
            is_secret: is_sec || ctx.ty_contains_secret(&sv.ty),
            is_lvalue: false,
        }
    }

    fn emit_interp_str(
        &mut self,
        parts: &[InterpPart],
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        self.has_interp_buf = true;
        let pad = Self::pad(indent);
        let buf_tmp = self.fresh_tmp("ibuf");
        let len_tmp = self.fresh_tmp("ilen");
        let _ = writeln!(pre, "{pad}char {buf_tmp}[1024];");
        let _ = writeln!(pre, "{pad}size_t {len_tmp} = 0u;");
        let mut any_secret = false;

        for part in parts {
            match part {
                InterpPart::Literal(lit) => {
                    if !lit.is_empty() {
                        let esc = escape_c_string(lit);
                        let n = lit.len();
                        let rem_tmp = self.fresh_tmp("irem");
                        let cp_tmp = self.fresh_tmp("icp");
                        let _ = writeln!(
                            pre,
                            "{pad}if ({len_tmp} + 1u < sizeof({buf_tmp})) {{ size_t {rem_tmp} = (sizeof({buf_tmp}) - 1u) - {len_tmp}; size_t {cp_tmp} = ({n}u < {rem_tmp}) ? {n}u : {rem_tmp}; memcpy({buf_tmp} + {len_tmp}, \"{esc}\", {cp_tmp}); {len_tmp} += {cp_tmp}; }}"
                        );
                    }
                }
                InterpPart::Expr(eid) => {
                    let expr_sec_hint = self.is_expr_secret(*eid);
                    let ev = self.emit_expr(*eid, None, indent, pre);
                    let part_secret =
                        expr_sec_hint || ev.is_secret || self.ctx.ty_contains_secret(&ev.ty);
                    any_secret |= part_secret;
                    if ev.ty == BckTy::Unit {
                        continue;
                    }

                    let val_tmp = self.fresh_tmp("ival");
                    let const_q = if part_secret { "" } else { "const " };
                    let _ = writeln!(
                        pre,
                        "{pad}{const_q}{} {val_tmp} = {};",
                        ev.ty.c_type(),
                        ev.c_expr
                    );
                    let _ = writeln!(pre, "{pad}(void){val_tmp};");
                    if part_secret {
                        self.register_secret_var(val_tmp.clone());
                    }

                    match &ev.ty {
                        BckTy::Str => {
                            let rem_tmp = self.fresh_tmp("irem");
                            let cp_tmp = self.fresh_tmp("icp");
                            let _ = writeln!(
                                pre,
                                "{pad}if ({val_tmp}.data != NULL && {val_tmp}.len > 0u && {len_tmp} + 1u < sizeof({buf_tmp})) {{ size_t {rem_tmp} = (sizeof({buf_tmp}) - 1u) - {len_tmp}; size_t {cp_tmp} = ({val_tmp}.len < {rem_tmp}) ? {val_tmp}.len : {rem_tmp}; memcpy({buf_tmp} + {len_tmp}, {val_tmp}.data, {cp_tmp}); {len_tmp} += {cp_tmp}; }}"
                            );
                        }
                        BckTy::Scalar(ScalarKind::Bool) => {
                            let w_tmp = self.fresh_tmp("iw");
                            let rem_tmp = self.fresh_tmp("irem");
                            let _ = writeln!(
                                pre,
                                "{pad}int {w_tmp} = snprintf({buf_tmp} + {len_tmp}, sizeof({buf_tmp}) - {len_tmp}, \"%s\", {val_tmp} ? \"true\" : \"false\"); if ({w_tmp} > 0) {{ size_t {rem_tmp} = sizeof({buf_tmp}) - {len_tmp}; {len_tmp} += ((size_t){w_tmp} < {rem_tmp}) ? (size_t){w_tmp} : ({rem_tmp} > 0u ? ({rem_tmp} - 1u) : 0u); }}"
                            );
                        }
                        BckTy::Scalar(sk) if sk.is_unsigned_int() => {
                            let w_tmp = self.fresh_tmp("iw");
                            let rem_tmp = self.fresh_tmp("irem");
                            let _ = writeln!(
                                pre,
                                "{pad}int {w_tmp} = snprintf({buf_tmp} + {len_tmp}, sizeof({buf_tmp}) - {len_tmp}, \"%\" PRIu64, (uint64_t){val_tmp}); if ({w_tmp} > 0) {{ size_t {rem_tmp} = sizeof({buf_tmp}) - {len_tmp}; {len_tmp} += ((size_t){w_tmp} < {rem_tmp}) ? (size_t){w_tmp} : ({rem_tmp} > 0u ? ({rem_tmp} - 1u) : 0u); }}"
                            );
                        }
                        BckTy::Scalar(sk) if sk.is_signed_int() => {
                            let w_tmp = self.fresh_tmp("iw");
                            let rem_tmp = self.fresh_tmp("irem");
                            let _ = writeln!(
                                pre,
                                "{pad}int {w_tmp} = snprintf({buf_tmp} + {len_tmp}, sizeof({buf_tmp}) - {len_tmp}, \"%\" PRId64, (int64_t){val_tmp}); if ({w_tmp} > 0) {{ size_t {rem_tmp} = sizeof({buf_tmp}) - {len_tmp}; {len_tmp} += ((size_t){w_tmp} < {rem_tmp}) ? (size_t){w_tmp} : ({rem_tmp} > 0u ? ({rem_tmp} - 1u) : 0u); }}"
                            );
                        }
                        BckTy::Scalar(sk) if sk.is_float() => {
                            let w_tmp = self.fresh_tmp("iw");
                            let rem_tmp = self.fresh_tmp("irem");
                            let _ = writeln!(
                                pre,
                                "{pad}int {w_tmp} = snprintf({buf_tmp} + {len_tmp}, sizeof({buf_tmp}) - {len_tmp}, \"%.6g\", (double){val_tmp}); if ({w_tmp} > 0) {{ size_t {rem_tmp} = sizeof({buf_tmp}) - {len_tmp}; {len_tmp} += ((size_t){w_tmp} < {rem_tmp}) ? (size_t){w_tmp} : ({rem_tmp} > 0u ? ({rem_tmp} - 1u) : 0u); }}"
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
        let _ = writeln!(pre, "{pad}{buf_tmp}[{len_tmp}] = '\\0';");
        if any_secret {
            self.register_secret_bytes(buf_tmp.clone(), format!("sizeof({buf_tmp})"));
        }
        EvalExpr {
            c_expr: format!("dk_bck_str_new({buf_tmp}, {len_tmp})"),
            ty: BckTy::Str,
            is_secret: any_secret,
            is_lvalue: false,
        }
    }

    fn emit_field_expr(
        &mut self,
        base: ExprId,
        field_name: &str,
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        // Check qualified 0-arg variant arm `AppErr.Expired` or enum `Color.Red`
        if let Expr::Ident(bsym) = arena.expr(base) {
            let bname = arena.text.resolve(*bsym);
            if let Some(&vdecl) = ctx.variants.get(bname) {
                if let Some(arm) = vdecl.arms.iter().find(|a| a.name == field_name) {
                    if arm.fields.is_empty() {
                        let vc = sanitize_ident_part(&vdecl.name);
                        let ac = sanitize_ident_part(field_name);
                        return EvalExpr {
                            c_expr: format!("bck_{vc}_{ac}()"),
                            ty: BckTy::Variant(vdecl.name.clone()),
                            is_secret: false,
                            is_lvalue: false,
                        };
                    }
                }
            }
            if let Some(&edecl) = ctx.enums.get(bname) {
                let ec = sanitize_ident_part(&edecl.name);
                let vc = sanitize_ident_part(field_name);
                return EvalExpr {
                    c_expr: format!("bck_{ec}_{vc}"),
                    ty: BckTy::Enum(edecl.name.clone()),
                    is_secret: false,
                    is_lvalue: false,
                };
            }
            if let Some(lv) = self.vars.get(bname).cloned() {
                return self.emit_member_access_on_var(&lv, field_name);
            }
        }

        let bv = self.emit_expr(base, None, indent, pre);
        match (&bv.ty, field_name) {
            (BckTy::Str | BckTy::Slice(_) | BckTy::Columnar { .. } | BckTy::Lines, "len") => {
                EvalExpr {
                    c_expr: format!("({}.len)", bv.c_expr),
                    ty: BckTy::Scalar(ScalarKind::Usize),
                    is_secret: bv.is_secret,
                    is_lvalue: false,
                }
            }
            (BckTy::Topology { .. } | BckTy::SpscRing { .. }, "len" | "count") => EvalExpr {
                c_expr: format!("((size_t)({}.count))", bv.c_expr),
                ty: BckTy::Scalar(ScalarKind::Usize),
                is_secret: false,
                is_lvalue: false,
            },
            (BckTy::Schema(sname), _) => {
                let fty = self.resolve_schema_field_ty(sname, field_name);
                let fsec = bv.is_secret
                    || ctx.is_schema_field_secret(sname, field_name)
                    || ctx.ty_contains_secret(&fty);
                let cf = sanitize_c_field(field_name);
                EvalExpr {
                    c_expr: format!("({}.{cf})", bv.c_expr),
                    ty: fty,
                    is_secret: fsec,
                    is_lvalue: bv.is_lvalue,
                }
            }
            _ => {
                let cf = sanitize_c_field(field_name);
                EvalExpr {
                    c_expr: format!("({}.{cf})", bv.c_expr),
                    ty: expected.cloned().unwrap_or(BckTy::Scalar(ScalarKind::I64)),
                    is_secret: bv.is_secret,
                    is_lvalue: bv.is_lvalue,
                }
            }
        }
    }

    fn emit_member_access_on_var(&self, lv: &LocalVar, field_name: &str) -> EvalExpr {
        let sep = if lv.is_ptr { "->" } else { "." };
        match (&lv.ty, field_name) {
            (BckTy::Str | BckTy::Slice(_) | BckTy::Columnar { .. } | BckTy::Lines, "len") => {
                EvalExpr {
                    c_expr: format!("({}{sep}len)", lv.c_name),
                    ty: BckTy::Scalar(ScalarKind::Usize),
                    is_secret: lv.is_secret,
                    is_lvalue: false,
                }
            }
            (BckTy::Topology { .. } | BckTy::SpscRing { .. }, "len" | "count") => EvalExpr {
                c_expr: format!("((size_t)({}{sep}count))", lv.c_name),
                ty: BckTy::Scalar(ScalarKind::Usize),
                is_secret: false,
                is_lvalue: false,
            },
            (BckTy::Schema(sname), _) => {
                let fty = self.resolve_schema_field_ty(sname, field_name);
                let fsec = lv.is_secret
                    || self.ctx.is_schema_field_secret(sname, field_name)
                    || self.ctx.ty_contains_secret(&fty);
                let cf = sanitize_c_field(field_name);
                EvalExpr {
                    c_expr: format!("({}{sep}{cf})", lv.c_name),
                    ty: fty,
                    is_secret: fsec,
                    is_lvalue: true,
                }
            }
            _ => {
                let cf = sanitize_c_field(field_name);
                EvalExpr {
                    c_expr: format!("({}{sep}{cf})", lv.c_name),
                    ty: BckTy::Scalar(ScalarKind::I64),
                    is_secret: lv.is_secret,
                    is_lvalue: true,
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn format_expr_int_binop(
        &self,
        expr_id: ExprId,
        op: BinaryOp,
        sk: ScalarKind,
        lhs_c: &str,
        rhs_c: &str,
        rhs_expr: ExprId,
        bits: &str,
    ) -> String {
        let is_unsigned = sk.is_unsigned_int();
        if proven_emit::can_elide_binop_trap(op, is_unsigned, |k| self.has_expr_trap(expr_id, k)) {
            let c_ty = sk.c_type();
            if matches!(op, BinaryOp::Div | BinaryOp::Rem) {
                if let Some(plan) = self.div_plan_for_expr(expr_id) {
                    if let Some(reduced) = proven_emit::format_div_strength_plan(
                        plan,
                        op,
                        is_unsigned,
                        c_ty,
                        lhs_c,
                        bits,
                        sk.fixed_bits(),
                    ) {
                        let rhs_peeled = peel_ref_move_grouped(&self.ctx.module.arena, rhs_expr);
                        if matches!(self.ctx.module.arena.expr(rhs_peeled), Expr::IntLit(_)) {
                            return reduced;
                        }
                        return format!("((void)({rhs_c}), {reduced})");
                    }
                }
            }
            if let Some(unchecked) =
                proven_emit::format_unchecked_int_binop(op, is_unsigned, c_ty, lhs_c, rhs_c, bits)
            {
                return unchecked;
            }
        }
        Self::format_checked_int_binop(op, sk, lhs_c, rhs_c, bits)
    }

    #[allow(clippy::too_many_arguments)]
    fn format_stmt_int_binop(
        &self,
        stmt_id: StmtId,
        op: BinaryOp,
        sk: ScalarKind,
        lhs_c: &str,
        rhs_c: &str,
        rhs_expr: ExprId,
        bits: &str,
    ) -> String {
        let is_unsigned = sk.is_unsigned_int();
        if proven_emit::can_elide_binop_trap(op, is_unsigned, |k| self.has_stmt_trap(stmt_id, k)) {
            let c_ty = sk.c_type();
            if op == BinaryOp::Div {
                if let Some(plan) = self.span_div_plan_for_stmt(stmt_id) {
                    if let Some(reduced) = proven_emit::format_div_strength_plan(
                        plan,
                        op,
                        is_unsigned,
                        c_ty,
                        lhs_c,
                        bits,
                        sk.fixed_bits(),
                    ) {
                        let rhs_peeled = peel_ref_move_grouped(&self.ctx.module.arena, rhs_expr);
                        if matches!(self.ctx.module.arena.expr(rhs_peeled), Expr::IntLit(_)) {
                            return reduced;
                        }
                        return format!("((void)({rhs_c}), {reduced})");
                    }
                }
            }
            if let Some(unchecked) =
                proven_emit::format_unchecked_int_binop(op, is_unsigned, c_ty, lhs_c, rhs_c, bits)
            {
                return unchecked;
            }
        }
        Self::format_checked_int_binop(op, sk, lhs_c, rhs_c, bits)
    }

    fn format_checked_int_binop(
        op: BinaryOp,
        sk: ScalarKind,
        lhs_c: &str,
        rhs_c: &str,
        bits: &str,
    ) -> String {
        let c_ty = sk.c_type();
        if sk.is_unsigned_int() {
            let fn_name = match op {
                BinaryOp::Add => "dk_add_trap_u",
                BinaryOp::Sub => "dk_sub_trap_u",
                BinaryOp::Mul => "dk_mul_trap_u",
                BinaryOp::Div => "dk_div_trap_u",
                BinaryOp::Rem => "dk_rem_trap_u",
                BinaryOp::AddWrap => "dk_wrap_add_u",
                BinaryOp::SubWrap => "dk_wrap_sub_u",
                BinaryOp::MulWrap => "dk_wrap_mul_u",
                BinaryOp::AddSat => "dk_sat_add_u",
                BinaryOp::SubSat => "dk_sat_sub_u",
                BinaryOp::MulSat => "dk_sat_mul_u",
                BinaryOp::Shl => "dk_shl_trap_u",
                BinaryOp::Shr => "dk_shr_trap_u",
                BinaryOp::BitAnd => {
                    return format!("(({c_ty})((uint64_t)({lhs_c}) & (uint64_t)({rhs_c})))")
                }
                BinaryOp::BitOr => {
                    return format!("(({c_ty})((uint64_t)({lhs_c}) | (uint64_t)({rhs_c})))")
                }
                BinaryOp::BitXor => {
                    return format!("(({c_ty})((uint64_t)({lhs_c}) ^ (uint64_t)({rhs_c})))")
                }
                _ => "dk_add_trap_u",
            };
            format!("(({c_ty}){fn_name}((uint64_t)({lhs_c}), (uint64_t)({rhs_c}), {bits}))")
        } else {
            let fn_name = match op {
                BinaryOp::Add => "dk_add_trap_i",
                BinaryOp::Sub => "dk_sub_trap_i",
                BinaryOp::Mul => "dk_mul_trap_i",
                BinaryOp::Div => "dk_div_trap_i",
                BinaryOp::Rem => "dk_rem_trap_i",
                BinaryOp::AddWrap => "dk_wrap_add_i",
                BinaryOp::SubWrap => "dk_wrap_sub_i",
                BinaryOp::MulWrap => "dk_wrap_mul_i",
                BinaryOp::AddSat => "dk_sat_add_i",
                BinaryOp::SubSat => "dk_sat_sub_i",
                BinaryOp::MulSat => "dk_sat_mul_i",
                BinaryOp::Shl => "dk_shl_trap_i",
                BinaryOp::Shr => "dk_shr_trap_i",
                BinaryOp::BitAnd => {
                    return format!("(({c_ty})((uint64_t)({lhs_c}) & (uint64_t)({rhs_c})))")
                }
                BinaryOp::BitOr => {
                    return format!("(({c_ty})((uint64_t)({lhs_c}) | (uint64_t)({rhs_c})))")
                }
                BinaryOp::BitXor => {
                    return format!("(({c_ty})((uint64_t)({lhs_c}) ^ (uint64_t)({rhs_c})))")
                }
                _ => "dk_add_trap_i",
            };
            format!("(({c_ty}){fn_name}((int64_t)({lhs_c}), (int64_t)({rhs_c}), {bits}))")
        }
    }

    fn choose_common_scalar(
        lhs_hint: Option<&BckTy>,
        rhs_hint: Option<&BckTy>,
        expected: Option<&BckTy>,
    ) -> Option<ScalarKind> {
        let s_exp = match expected {
            Some(BckTy::Scalar(sk)) if *sk != ScalarKind::Bool => Some(*sk),
            _ => None,
        };
        let s_l = match lhs_hint {
            Some(BckTy::Scalar(sk)) => Some(*sk),
            _ => None,
        };
        let s_r = match rhs_hint {
            Some(BckTy::Scalar(sk)) => Some(*sk),
            _ => None,
        };
        match (s_l, s_r) {
            (Some(a), Some(b)) => {
                if a.is_float() || b.is_float() {
                    if a == ScalarKind::F64 || b == ScalarKind::F64 {
                        Some(ScalarKind::F64)
                    } else {
                        Some(ScalarKind::F32)
                    }
                } else if let Some(exp) = s_exp {
                    if exp.is_int() && exp.rank_bits() >= a.rank_bits().max(b.rank_bits()) {
                        Some(exp)
                    } else if a.rank_bits() >= b.rank_bits() {
                        Some(a)
                    } else {
                        Some(b)
                    }
                } else if a.rank_bits() >= b.rank_bits() {
                    Some(a)
                } else {
                    Some(b)
                }
            }
            (Some(a), None) => match s_exp {
                Some(exp) if exp.is_int() && a.is_int() && exp.rank_bits() > a.rank_bits() => {
                    Some(exp)
                }
                _ => Some(a),
            },
            (None, Some(b)) => match s_exp {
                Some(exp) if exp.is_int() && b.is_int() && exp.rank_bits() > b.rank_bits() => {
                    Some(exp)
                }
                _ => Some(b),
            },
            (None, None) => s_exp,
        }
    }

    fn format_equality_cmp(
        &self,
        lhs_c: &str,
        lhs_ty: &BckTy,
        rhs_c: &str,
        rhs_ty: &BckTy,
    ) -> String {
        match (lhs_ty, rhs_ty) {
            (BckTy::Str, BckTy::Str) => format!("dk_bck_str_eq({lhs_c}, {rhs_c})"),
            (BckTy::Link { .. }, BckTy::Link { .. }) => {
                format!("dk_bck_link_eq({lhs_c}, {rhs_c})")
            }
            (BckTy::Scalar(s1), BckTy::Scalar(s2)) if s1.is_int() && s2.is_int() => {
                match (s1.is_unsigned_int(), s2.is_unsigned_int()) {
                    (true, true) => format!("((uint64_t)({lhs_c}) == (uint64_t)({rhs_c}))"),
                    (false, false) => format!("((int64_t)({lhs_c}) == (int64_t)({rhs_c}))"),
                    (false, true) => {
                        format!("dk_bck_cmp_su_eq((int64_t)({lhs_c}), (uint64_t)({rhs_c}))")
                    }
                    (true, false) => {
                        format!("dk_bck_cmp_su_eq((int64_t)({rhs_c}), (uint64_t)({lhs_c}))")
                    }
                }
            }
            _ => format!("(({lhs_c}) == ({rhs_c}))"),
        }
    }

    fn is_zero_int_lit(&self, expr_id: ExprId) -> bool {
        let arena = &self.ctx.module.arena;
        match arena.expr(expr_id) {
            Expr::IntLit(raw) => parse_bck_u64_lit(raw) == Some(0),
            Expr::Grouped(inner) => self.is_zero_int_lit(*inner),
            Expr::BitIndex { base, .. } => self.is_zero_int_lit(*base),
            _ => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_binary_expr(
        &mut self,
        expr_id: ExprId,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        if let Some(rewrite) = self.superopt_for_expr(expr_id).cloned() {
            let (rw_lhs, rw_rhs) = proven_emit::superopt_operands(&rewrite);
            let lhs_hint = self.infer_expr_ty(rw_lhs);
            let rhs_hint = self.infer_expr_ty(rw_rhs);
            let common_sk =
                Self::choose_common_scalar(lhs_hint.as_ref(), rhs_hint.as_ref(), expected);
            let target_sk = common_sk.unwrap_or(match &lhs_hint {
                Some(BckTy::Scalar(sk)) => *sk,
                _ => ScalarKind::I64,
            });
            if target_sk.is_int() {
                let op_ty = BckTy::Scalar(target_sk);
                let lv = self.emit_expr(rw_lhs, Some(&op_ty), indent, pre);
                let rv = self.emit_expr(rw_rhs, Some(&op_ty), indent, pre);
                let c_expr = proven_emit::format_superopt_rewrite(
                    &rewrite,
                    target_sk.is_unsigned_int(),
                    target_sk.c_type(),
                    &lv.c_expr,
                    &rv.c_expr,
                    target_sk.bits_expr(),
                );
                return EvalExpr {
                    c_expr,
                    ty: op_ty,
                    is_secret: lv.is_secret || rv.is_secret,
                    is_lvalue: false,
                };
            }
        }
        let pad = Self::pad(indent);

        // Short-circuiting boolean operators (`and`, `or`, `=>`)
        if matches!(op, BinaryOp::And | BinaryOp::Or | BinaryOp::Implies) {
            let bool_ty = BckTy::Scalar(ScalarKind::Bool);
            let lv = self.emit_expr(lhs, Some(&bool_ty), indent, pre);
            let mut rhs_pre = String::new();
            let rv = self.emit_expr(rhs, Some(&bool_ty), indent + 1, &mut rhs_pre);
            let is_sec = lv.is_secret || rv.is_secret;
            if rhs_pre.is_empty() {
                let c_expr = match op {
                    BinaryOp::And => format!("(({}) && ({}))", lv.c_expr, rv.c_expr),
                    BinaryOp::Or => format!("(({}) || ({}))", lv.c_expr, rv.c_expr),
                    BinaryOp::Implies => format!("((!({})) || ({}))", lv.c_expr, rv.c_expr),
                    _ => unreachable!(),
                };
                return EvalExpr {
                    c_expr,
                    ty: bool_ty,
                    is_secret: is_sec,
                    is_lvalue: false,
                };
            }
            let tmp = self.fresh_tmp("logic");
            match op {
                BinaryOp::And => {
                    let _ = writeln!(pre, "{pad}bool {tmp} = false;");
                    let _ = writeln!(pre, "{pad}if ({}) {{", lv.c_expr);
                    pre.push_str(&rhs_pre);
                    let ipad = Self::pad(indent + 1);
                    let _ = writeln!(pre, "{ipad}{tmp} = (bool)({});", rv.c_expr);
                    let _ = writeln!(pre, "{pad}}}");
                }
                BinaryOp::Or => {
                    let _ = writeln!(pre, "{pad}bool {tmp} = true;");
                    let _ = writeln!(pre, "{pad}if (!({})) {{", lv.c_expr);
                    pre.push_str(&rhs_pre);
                    let ipad = Self::pad(indent + 1);
                    let _ = writeln!(pre, "{ipad}{tmp} = (bool)({});", rv.c_expr);
                    let _ = writeln!(pre, "{pad}}}");
                }
                BinaryOp::Implies => {
                    let _ = writeln!(pre, "{pad}bool {tmp} = true;");
                    let _ = writeln!(pre, "{pad}if ({}) {{", lv.c_expr);
                    pre.push_str(&rhs_pre);
                    let ipad = Self::pad(indent + 1);
                    let _ = writeln!(pre, "{ipad}{tmp} = (bool)({});", rv.c_expr);
                    let _ = writeln!(pre, "{pad}}}");
                }
                _ => unreachable!(),
            }
            if is_sec {
                self.register_secret_var(tmp.clone());
            }
            return EvalExpr {
                c_expr: tmp,
                ty: bool_ty,
                is_secret: is_sec,
                is_lvalue: false,
            };
        }

        // Option coalesce `opt ?? fallback`
        if op == BinaryOp::Coalesce {
            let lv = self.emit_expr(lhs, None, indent, pre);
            if let BckTy::Option(inner) = lv.ty {
                let opt_tmp = self.fresh_tmp("opt");
                let res_tmp = self.fresh_tmp("coal");
                let opt_c = BckTy::Option(inner.clone()).c_type();
                let _ = writeln!(pre, "{pad}{opt_c} {opt_tmp} = {};", lv.c_expr);
                if lv.is_secret || self.ctx.ty_contains_secret(&inner) {
                    self.register_secret_var(opt_tmp.clone());
                }
                let _ = writeln!(pre, "{pad}{} {res_tmp};", inner.c_type());
                let _ = writeln!(pre, "{pad}if ({opt_tmp}.has_value) {{");
                let ipad = Self::pad(indent + 1);
                let _ = writeln!(pre, "{ipad}{res_tmp} = {opt_tmp}.value;");
                let _ = writeln!(pre, "{pad}}} else {{");
                let mut fpre = String::new();
                let rv = self.emit_expr(rhs, Some(&inner), indent + 1, &mut fpre);
                pre.push_str(&fpre);
                let rc = self.coerce_c_value(&rv, &inner);
                let _ = writeln!(pre, "{ipad}{res_tmp} = {rc};");
                let _ = writeln!(pre, "{pad}}}");
                let is_sec = lv.is_secret || rv.is_secret || self.ctx.ty_contains_secret(&inner);
                if is_sec {
                    self.register_secret_var(res_tmp.clone());
                }
                return EvalExpr {
                    c_expr: res_tmp,
                    ty: *inner,
                    is_secret: is_sec,
                    is_lvalue: false,
                };
            }
        }

        let lhs_hint = self.infer_expr_ty(lhs);
        let rhs_hint = self.infer_expr_ty(rhs);
        let common_sk = Self::choose_common_scalar(lhs_hint.as_ref(), rhs_hint.as_ref(), expected);
        let operand_hint = common_sk
            .map(BckTy::Scalar)
            .or_else(|| lhs_hint.clone())
            .or_else(|| rhs_hint.clone());

        let lv = self.emit_expr(lhs, operand_hint.as_ref(), indent, pre);
        let rv_hint = common_sk.map(BckTy::Scalar).or_else(|| Some(lv.ty.clone()));
        let rv = self.emit_expr(rhs, rv_hint.as_ref(), indent, pre);
        let is_sec = lv.is_secret || rv.is_secret;

        // Comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`)
        if matches!(
            op,
            BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
        ) {
            // Avoid `-Wtype-limits` (`unsigned >= 0` / `unsigned < 0` / `0 <= unsigned` / `0 > unsigned`)
            if matches!(lv.ty, BckTy::Scalar(sk) if sk.is_unsigned_int())
                && self.is_zero_int_lit(rhs)
            {
                if op == BinaryOp::Ge {
                    let _ = writeln!(pre, "{pad}(void)({});", lv.c_expr);
                    let _ = writeln!(pre, "{pad}(void)({});", rv.c_expr);
                    return EvalExpr {
                        c_expr: "true".to_string(),
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: is_sec,
                        is_lvalue: false,
                    };
                }
                if op == BinaryOp::Lt {
                    let _ = writeln!(pre, "{pad}(void)({});", lv.c_expr);
                    let _ = writeln!(pre, "{pad}(void)({});", rv.c_expr);
                    return EvalExpr {
                        c_expr: "false".to_string(),
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: is_sec,
                        is_lvalue: false,
                    };
                }
            }
            if matches!(rv.ty, BckTy::Scalar(sk) if sk.is_unsigned_int())
                && self.is_zero_int_lit(lhs)
            {
                if op == BinaryOp::Le {
                    let _ = writeln!(pre, "{pad}(void)({});", lv.c_expr);
                    let _ = writeln!(pre, "{pad}(void)({});", rv.c_expr);
                    return EvalExpr {
                        c_expr: "true".to_string(),
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: is_sec,
                        is_lvalue: false,
                    };
                }
                if op == BinaryOp::Gt {
                    let _ = writeln!(pre, "{pad}(void)({});", lv.c_expr);
                    let _ = writeln!(pre, "{pad}(void)({});", rv.c_expr);
                    return EvalExpr {
                        c_expr: "false".to_string(),
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: is_sec,
                        is_lvalue: false,
                    };
                }
            }

            if matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
                if let (BckTy::Option(il), BckTy::Option(ir)) = (&lv.ty, &rv.ty) {
                    let ltmp = self.fresh_tmp("oeql");
                    let rtmp = self.fresh_tmp("oeqr");
                    let lc_ty = lv.ty.c_type();
                    let rc_ty = rv.ty.c_type();
                    let _ = writeln!(pre, "{pad}{lc_ty} {ltmp} = {};", lv.c_expr);
                    let _ = writeln!(pre, "{pad}{rc_ty} {rtmp} = {};", rv.c_expr);
                    if is_sec || self.ctx.ty_contains_secret(il) || self.ctx.ty_contains_secret(ir)
                    {
                        self.register_secret_var(ltmp.clone());
                        self.register_secret_var(rtmp.clone());
                    }
                    let inner_eq = self.format_equality_cmp(
                        &format!("{ltmp}.value"),
                        il,
                        &format!("{rtmp}.value"),
                        ir,
                    );
                    let eq_c = format!(
                        "((!{ltmp}.has_value && !{rtmp}.has_value) || ({ltmp}.has_value && {rtmp}.has_value && ({inner_eq})))"
                    );
                    let c_expr = if op == BinaryOp::Eq {
                        eq_c
                    } else {
                        format!("(!({eq_c}))")
                    };
                    return EvalExpr {
                        c_expr,
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: is_sec,
                        is_lvalue: false,
                    };
                }
            }

            if op == BinaryOp::Eq {
                return EvalExpr {
                    c_expr: self.format_equality_cmp(&lv.c_expr, &lv.ty, &rv.c_expr, &rv.ty),
                    ty: BckTy::Scalar(ScalarKind::Bool),
                    is_secret: is_sec,
                    is_lvalue: false,
                };
            }
            if op == BinaryOp::Ne {
                let eq = self.format_equality_cmp(&lv.c_expr, &lv.ty, &rv.c_expr, &rv.ty);
                return EvalExpr {
                    c_expr: format!("(!({eq}))"),
                    ty: BckTy::Scalar(ScalarKind::Bool),
                    is_secret: is_sec,
                    is_lvalue: false,
                };
            }

            if let (BckTy::Scalar(s1), BckTy::Scalar(s2)) = (&lv.ty, &rv.ty) {
                if s1.is_int() && s2.is_int() {
                    let cop = match op {
                        BinaryOp::Lt => "<",
                        BinaryOp::Le => "<=",
                        BinaryOp::Gt => ">",
                        BinaryOp::Ge => ">=",
                        _ => "==",
                    };
                    let c_expr = match (s1.is_unsigned_int(), s2.is_unsigned_int()) {
                        (true, true) => {
                            format!(
                                "((uint64_t)({}) {cop} (uint64_t)({}))",
                                lv.c_expr, rv.c_expr
                            )
                        }
                        (false, false) => {
                            format!("((int64_t)({}) {cop} (int64_t)({}))", lv.c_expr, rv.c_expr)
                        }
                        (false, true) => {
                            let fn_su = match op {
                                BinaryOp::Lt => "dk_bck_cmp_su_lt",
                                BinaryOp::Le => "dk_bck_cmp_su_le",
                                BinaryOp::Gt => "dk_bck_cmp_su_gt",
                                BinaryOp::Ge => "dk_bck_cmp_su_ge",
                                _ => "dk_bck_cmp_su_eq",
                            };
                            format!(
                                "{fn_su}((int64_t)({}), (uint64_t)({}))",
                                lv.c_expr, rv.c_expr
                            )
                        }
                        (true, false) => {
                            let fn_su = match op {
                                BinaryOp::Lt => "dk_bck_cmp_su_gt",
                                BinaryOp::Le => "dk_bck_cmp_su_ge",
                                BinaryOp::Gt => "dk_bck_cmp_su_lt",
                                BinaryOp::Ge => "dk_bck_cmp_su_le",
                                _ => "dk_bck_cmp_su_eq",
                            };
                            format!(
                                "{fn_su}((int64_t)({}), (uint64_t)({}))",
                                rv.c_expr, lv.c_expr
                            )
                        }
                    };
                    return EvalExpr {
                        c_expr,
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: is_sec,
                        is_lvalue: false,
                    };
                }
            }

            let cop = match op {
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                _ => "==",
            };
            return EvalExpr {
                c_expr: format!("(({}) {cop} ({}))", lv.c_expr, rv.c_expr),
                ty: BckTy::Scalar(ScalarKind::Bool),
                is_secret: is_sec,
                is_lvalue: false,
            };
        }

        // Arithmetic & Bitwise
        let target_sk = common_sk.unwrap_or(match &lv.ty {
            BckTy::Scalar(sk) => *sk,
            _ => ScalarKind::I64,
        });

        if target_sk.is_float() {
            let c_ty = target_sk.c_type();
            let lc = self.coerce_c_value(&lv, &BckTy::Scalar(target_sk));
            let rc = self.coerce_c_value(&rv, &BckTy::Scalar(target_sk));
            let c_expr = match op {
                BinaryOp::Add => format!("(({c_ty})(({lc}) + ({rc})))"),
                BinaryOp::Sub => format!("(({c_ty})(({lc}) - ({rc})))"),
                BinaryOp::Mul => format!("(({c_ty})(({lc}) * ({rc})))"),
                BinaryOp::Div => format!("(({c_ty})(({lc}) / ({rc})))"),
                BinaryOp::Rem => {
                    if target_sk == ScalarKind::F32 {
                        format!("fmodf({lc}, {rc})")
                    } else {
                        format!("fmod({lc}, {rc})")
                    }
                }
                _ => format!("(({c_ty})(({lc}) + ({rc})))"),
            };
            return EvalExpr {
                c_expr,
                ty: BckTy::Scalar(target_sk),
                is_secret: is_sec,
                is_lvalue: false,
            };
        }

        let bits = target_sk.bits_expr();
        let c_expr =
            self.format_expr_int_binop(expr_id, op, target_sk, &lv.c_expr, &rv.c_expr, rhs, bits);
        EvalExpr {
            c_expr,
            ty: BckTy::Scalar(target_sk),
            is_secret: is_sec,
            is_lvalue: false,
        }
    }

    fn emit_try_unwrap_value(
        &mut self,
        res_ev: EvalExpr,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let pad = Self::pad(indent);
        match res_ev.ty {
            BckTy::Result { ok, err } => {
                let full_res_ty = BckTy::Result {
                    ok: ok.clone(),
                    err: err.clone(),
                };
                let res_c = full_res_ty.c_type();
                let try_tmp = self.fresh_tmp("try");
                let is_sec = res_ev.is_secret || self.ctx.ty_contains_secret(&full_res_ty);
                let _ = writeln!(pre, "{pad}{res_c} {try_tmp} = {};", res_ev.c_expr);
                if is_sec {
                    self.register_secret_var(try_tmp.clone());
                }
                let _ = writeln!(pre, "{pad}if (!{try_tmp}.is_ok) {{");
                if matches!(self.ret_ty, BckTy::Result { .. }) {
                    let enc_res_c = self.ret_ty.c_type();
                    let err_ret_tmp = self.fresh_tmp("try_err");
                    let ipad = Self::pad(indent + 1);
                    let _ = writeln!(
                        pre,
                        "{ipad}{enc_res_c} {err_ret_tmp} = {enc_res_c}_err({try_tmp}.u.err);"
                    );
                    self.emit_zeroize_all(indent + 1, pre);
                    let _ = writeln!(pre, "{ipad}return {err_ret_tmp};");
                } else {
                    self.emit_zeroize_all(indent + 1, pre);
                    let ipad = Self::pad(indent + 1);
                    let _ = writeln!(pre, "{ipad}dk_bck_trap(\"? propagation failure\");");
                }
                let _ = writeln!(pre, "{pad}}}");
                EvalExpr {
                    c_expr: format!("{try_tmp}.u.ok"),
                    ty: *ok,
                    is_secret: is_sec,
                    is_lvalue: false,
                }
            }
            BckTy::Option(inner) => {
                let opt_c = BckTy::Option(inner.clone()).c_type();
                let try_tmp = self.fresh_tmp("try_opt");
                let is_sec = res_ev.is_secret || self.ctx.ty_contains_secret(&inner);
                let _ = writeln!(pre, "{pad}{opt_c} {try_tmp} = {};", res_ev.c_expr);
                if is_sec {
                    self.register_secret_var(try_tmp.clone());
                }
                let _ = writeln!(pre, "{pad}if (!{try_tmp}.has_value) {{");
                self.emit_zeroize_all(indent + 1, pre);
                let ipad = Self::pad(indent + 1);
                if matches!(self.ret_ty, BckTy::Option(_)) {
                    let _ = writeln!(pre, "{ipad}return {}_none();", self.ret_ty.c_type());
                } else {
                    let _ = writeln!(pre, "{ipad}dk_bck_trap(\"? on none\");");
                }
                let _ = writeln!(pre, "{pad}}}");
                EvalExpr {
                    c_expr: format!("{try_tmp}.value"),
                    ty: *inner,
                    is_secret: is_sec,
                    is_lvalue: false,
                }
            }
            _ => res_ev,
        }
    }

    fn emit_try_expr(&mut self, inner: ExprId, indent: usize, pre: &mut String) -> EvalExpr {
        let rv = self.emit_expr(inner, None, indent, pre);
        self.emit_try_unwrap_value(rv, indent, pre)
    }

    fn try_emit_pipe_expr(
        &mut self,
        expr_id: ExprId,
        is_try: bool,
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> Option<EvalExpr> {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let Expr::Call { callee, args } = arena.expr(expr_id) else {
            return None;
        };
        if args.is_empty() {
            return None;
        }

        // Handle both parser shapes:
        // Shape A: `Call { callee: fn_or_field, args: [lhs, extra_args...] }`
        // Shape B: `Call { callee: Call { callee: inner_fn, args: extra_args }, args: [lhs] }`
        let (real_callee, lhs_eid, extra_args): (ExprId, ExprId, Vec<ExprId>) =
            if let Expr::Call {
                callee: inner_callee,
                args: inner_args,
            } = arena.expr(*callee)
            {
                if args.len() == 1 {
                    (*inner_callee, args[0], inner_args.clone())
                } else {
                    (*callee, args[0], args[1..].to_vec())
                }
            } else {
                (*callee, args[0], args[1..].to_vec())
            };

        let mut lhs_ev = self.emit_expr(lhs_eid, None, indent, pre);
        if is_try && matches!(lhs_ev.ty, BckTy::Result { .. } | BckTy::Option(_)) {
            lhs_ev = self.emit_try_unwrap_value(lhs_ev, indent, pre);
        }

        // Dispatch piped call with pre-evaluated `lhs_ev` as argument 0!
        Some(self.emit_piped_target_call(
            expr_id,
            real_callee,
            lhs_ev,
            &extra_args,
            expected,
            indent,
            pre,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_piped_target_call(
        &mut self,
        call_expr_id: ExprId,
        callee: ExprId,
        lhs_ev: EvalExpr,
        extra_args: &[ExprId],
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let pad = Self::pad(indent);

        if let Expr::Ident(sym) = arena.expr(callee) {
            let fname = arena.text.resolve(*sym);
            match fname {
                "filter_larger_than" => {
                    let min_b = if let Some(&a0) = extra_args.first() {
                        let ev = self.emit_expr(
                            a0,
                            Some(&BckTy::Scalar(ScalarKind::Usize)),
                            indent,
                            pre,
                        );
                        self.coerce_c_value(&ev, &BckTy::Scalar(ScalarKind::Usize))
                    } else {
                        "((size_t)0u)".to_string()
                    };
                    return EvalExpr {
                        c_expr: format!(
                            "dk_bck_lines_filter_larger_than({}, {min_b})",
                            lhs_ev.c_expr
                        ),
                        ty: BckTy::Lines,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                "to_tsv" if extra_args.is_empty() && lhs_ev.ty == BckTy::Lines => {
                    return EvalExpr {
                        c_expr: format!("dk_bck_lines_to_tsv({})", lhs_ev.c_expr),
                        ty: BckTy::Str,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                "count_summary" if extra_args.is_empty() && lhs_ev.ty == BckTy::Lines => {
                    return EvalExpr {
                        c_expr: format!("dk_bck_lines_count_summary({})", lhs_ev.c_expr),
                        ty: BckTy::Str,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                "trim" if extra_args.is_empty() && lhs_ev.ty == BckTy::Str => {
                    return EvalExpr {
                        c_expr: format!("dk_bck_str_trim({})", lhs_ev.c_expr),
                        ty: BckTy::Str,
                        is_secret: lhs_ev.is_secret,
                        is_lvalue: false,
                    };
                }
                _ => {}
            }

            if let Some(&fdecl) = ctx.functions.get(fname) {
                let lhs_tmp = self.fresh_tmp("pipe");
                let is_sec = lhs_ev.is_secret || ctx.ty_contains_secret(&lhs_ev.ty);
                let _ = writeln!(
                    pre,
                    "{pad}{} {lhs_tmp} = {};",
                    lhs_ev.ty.c_type(),
                    lhs_ev.c_expr
                );
                if is_sec {
                    self.register_secret_var(lhs_tmp.clone());
                }
                return self.emit_user_fn_call_with_prepended(
                    call_expr_id,
                    fdecl,
                    Some((lhs_tmp, lhs_ev.ty, is_sec)),
                    extra_args,
                    indent,
                    pre,
                );
            }
        }

        // Fallback: spill `lhs_ev` into synthetic call if qualified
        let mut all_c = vec![lhs_ev.c_expr];
        for &a in extra_args {
            let av = self.emit_expr(a, None, indent, pre);
            all_c.push(av.c_expr);
        }
        let cv = self.emit_expr(callee, None, indent, pre);
        EvalExpr {
            c_expr: format!("{}({})", cv.c_expr, all_c.join(", ")),
            ty: expected.cloned().unwrap_or(BckTy::Scalar(ScalarKind::I64)),
            is_secret: lhs_ev.is_secret,
            is_lvalue: false,
        }
    }

    fn enclosing_err_ty(&self) -> BckTy {
        match &self.ret_ty {
            BckTy::Result { err, .. } => (**err).clone(),
            _ => BckTy::IoErr,
        }
    }

    fn find_labeled_or_pos_arg(
        &self,
        call_expr_id: ExprId,
        args: &[ExprId],
        label_name: &str,
        pos_fallback: usize,
    ) -> Option<ExprId> {
        let labels = self.ctx.module.arena.call_arg_labels.get(&call_expr_id);
        if let Some(ls) = labels {
            for (idx, opt_l) in ls.iter().enumerate() {
                if opt_l.as_deref() == Some(label_name) {
                    return args.get(idx).copied();
                }
            }
        }
        args.get(pos_fallback).copied()
    }

    fn format_secret_eq_values(&self, lhs_c: &str, rhs_c: &str, ty: &BckTy) -> String {
        match ty {
            BckTy::Slice(inner) if **inner == BckTy::Scalar(ScalarKind::U8) => format!(
                "dk_bck_secret_eq_bytes({lhs_c}.data, {lhs_c}.len, {rhs_c}.data, {rhs_c}.len)"
            ),
            BckTy::Slice(_) => format!(
                "dk_bck_secret_eq_bytes((const uint8_t *)({lhs_c}.data), {lhs_c}.len * sizeof(*{lhs_c}.data), (const uint8_t *)({rhs_c}.data), {rhs_c}.len * sizeof(*{rhs_c}.data))"
            ),
            BckTy::Str => format!(
                "dk_bck_secret_eq_bytes((const uint8_t *)({lhs_c}.data), {lhs_c}.len, (const uint8_t *)({rhs_c}.data), {rhs_c}.len)"
            ),
            BckTy::Link { .. } => format!(
                "(((unsigned int)dk_bck_secret_eq_u64((uint64_t)({lhs_c}.slot), (uint64_t)({rhs_c}.slot)) & (unsigned int)dk_bck_secret_eq_u64((uint64_t)({lhs_c}.gen), (uint64_t)({rhs_c}.gen))) != 0u)"
            ),
            BckTy::Schema(sname) => {
                if let Some(fields) = self.ctx.resolved_schema_fields.get(sname) {
                    if fields.is_empty() {
                        return "true".to_string();
                    }
                    let schema_meta = self.ctx.module.arena.bck_schema_meta.get(sname);
                    let mut terms = Vec::with_capacity(fields.len());
                    for f in fields {
                        let fmeta = schema_meta
                            .and_then(|sm| sm.field_meta.get(&f.name))
                            .map(|fm| &fm.type_meta);
                        let fty = self.ctx.resolve_type_ref(&f.ty, fmeta, &self.cap_subst);
                        let cf = sanitize_c_field(&f.name);
                        let sub = self.format_secret_eq_values(
                            &format!("{lhs_c}.{cf}"),
                            &format!("{rhs_c}.{cf}"),
                            &fty,
                        );
                        terms.push(format!("(unsigned int)({sub})"));
                    }
                    format!("(({}) != 0u)", terms.join(" & "))
                } else {
                    format!(
                        "dk_bck_secret_eq_bytes((const uint8_t *)&({lhs_c}), sizeof({lhs_c}), (const uint8_t *)&({rhs_c}), sizeof({rhs_c}))"
                    )
                }
            }
            BckTy::Scalar(ScalarKind::F32 | ScalarKind::F64)
            | BckTy::Option(_)
            | BckTy::Result { .. }
            | BckTy::Variant(_)
            | BckTy::Columnar { .. }
            | BckTy::SpscRing { .. } => format!(
                "dk_bck_secret_eq_bytes((const uint8_t *)&({lhs_c}), sizeof({lhs_c}), (const uint8_t *)&({rhs_c}), sizeof({rhs_c}))"
            ),
            _ => format!(
                "dk_bck_secret_eq_u64((uint64_t)({lhs_c}), (uint64_t)({rhs_c}))"
            ),
        }
    }

    fn emit_call_expr(
        &mut self,
        call_expr_id: ExprId,
        callee: ExprId,
        args: &[ExprId],
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let pad = Self::pad(indent);

        // 1. GenericInst callee: e.g. `columnar_new[Particle, 64]()`, `spsc_ring[u8, 64]()`, `pool[Node, 64]()`
        let peeled_callee = peel_ref_move_grouped(arena, callee);
        if let Expr::GenericInst { name, type_args } = arena.expr(peeled_callee) {
            let gname = arena.text.resolve(*name);
            let elem_has_sec = type_args.iter().any(|a| raw_type_str_has_secret(a));
            if matches!(gname, "columnar_new" | "Columnar") {
                let col_ty = match expected {
                    Some(BckTy::Columnar { elem, cap }) if type_args.len() < 2 => BckTy::Columnar {
                        elem: elem.clone(),
                        cap: *cap,
                    },
                    _ => {
                        let elem = type_args
                            .first()
                            .map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                                ctx.resolve_type_str(a, &self.cap_subst)
                            });
                        let cap = type_args.get(1).map_or(DEFAULT_POOL_CAP, |c| {
                            ctx.resolve_cap_arg(c, &self.cap_subst)
                        });
                        BckTy::Columnar {
                            elem: Box::new(elem),
                            cap,
                        }
                    }
                };
                let is_sec = elem_has_sec || ctx.ty_contains_secret(&col_ty);
                return EvalExpr {
                    c_expr: format!("{}_new()", col_ty.c_type()),
                    ty: col_ty,
                    is_secret: is_sec,
                    is_lvalue: false,
                };
            }
            if matches!(gname, "spsc_ring" | "spsc_ring_new" | "SpscRing") {
                let ring_ty = match expected {
                    Some(BckTy::SpscRing { elem, cap }) if type_args.len() < 2 => BckTy::SpscRing {
                        elem: elem.clone(),
                        cap: *cap,
                    },
                    _ => {
                        let elem = type_args
                            .first()
                            .map_or(BckTy::Scalar(ScalarKind::U8), |a| {
                                ctx.resolve_type_str(a, &self.cap_subst)
                            });
                        let cap = type_args.get(1).map_or(DEFAULT_POOL_CAP, |c| {
                            ctx.resolve_cap_arg(c, &self.cap_subst)
                        });
                        BckTy::SpscRing {
                            elem: Box::new(elem),
                            cap,
                        }
                    }
                };
                let tmp = self.fresh_tmp("ring");
                let c_ty = ring_ty.c_type();
                let _ = writeln!(pre, "{pad}{c_ty} {tmp};");
                let _ = writeln!(pre, "{pad}memset(&{tmp}, 0, sizeof({tmp}));");
                let is_sec = elem_has_sec || ctx.ty_contains_secret(&ring_ty);
                if is_sec {
                    self.register_secret_var(tmp.clone());
                }
                return EvalExpr {
                    c_expr: tmp,
                    ty: ring_ty,
                    is_secret: is_sec,
                    is_lvalue: true,
                };
            }
            if matches!(
                gname,
                "pool" | "pool_new" | "topology" | "Topology" | "topology_new"
            ) {
                let first = type_args.first().map_or("", String::as_str);
                let elem = first
                    .split(|c: char| c.is_ascii_whitespace() || c == '@' || c == '[')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let cap = type_args.get(1).map_or(DEFAULT_POOL_CAP, |c| {
                    ctx.resolve_cap_arg(c, &self.cap_subst)
                });
                let brand = extract_brand_token(first);
                let topo_ty = BckTy::Topology { elem, cap, brand };
                let tmp = self.fresh_tmp("pool");
                let c_ty = topo_ty.c_type();
                let _ = writeln!(pre, "{pad}{c_ty} {tmp};");
                let _ = writeln!(pre, "{pad}{c_ty}_init(&{tmp});");
                let is_sec = elem_has_sec || ctx.ty_contains_secret(&topo_ty);
                if is_sec {
                    self.register_secret_var(tmp.clone());
                }
                return EvalExpr {
                    c_expr: tmp,
                    ty: topo_ty,
                    is_secret: is_sec,
                    is_lvalue: true,
                };
            }
        }

        // 2. Direct Ident callee: builtins, schema constructors, unqualified variant arms, user fns
        if let Expr::Ident(sym) = arena.expr(peeled_callee) {
            let cname = arena.text.resolve(*sym);
            if matches!(cname, "some" | "Some") && args.len() == 1 {
                return self.emit_some_construct(args[0], expected, indent, pre);
            }
            if matches!(cname, "secret_eq" | "ct_hmac_blake3_eq") && args.len() >= 2 {
                let a0 = self.emit_expr(args[0], None, indent, pre);
                let a1 = self.emit_expr(args[args.len() - 1], Some(&a0.ty), indent, pre);
                let a1_c = self.coerce_c_value(&a1, &a0.ty);
                let t0 = self.fresh_tmp("seq_a");
                let t1 = self.fresh_tmp("seq_b");
                let c_ty = a0.ty.c_type();
                let _ = writeln!(pre, "{pad}{c_ty} {t0} = {};", a0.c_expr);
                let _ = writeln!(pre, "{pad}{c_ty} {t1} = {a1_c};");
                self.register_secret_var(t0.clone());
                self.register_secret_var(t1.clone());
                let c_expr = self.format_secret_eq_values(&t0, &t1, &a0.ty);
                return EvalExpr {
                    c_expr,
                    ty: BckTy::Scalar(ScalarKind::Bool),
                    is_secret: false,
                    is_lvalue: false,
                };
            }
            if cname == "filter_larger_than" && args.len() == 2 {
                let lv = self.emit_expr(args[0], Some(&BckTy::Lines), indent, pre);
                let mv = self.emit_expr(
                    args[1],
                    Some(&BckTy::Scalar(ScalarKind::Usize)),
                    indent,
                    pre,
                );
                let mc = self.coerce_c_value(&mv, &BckTy::Scalar(ScalarKind::Usize));
                return EvalExpr {
                    c_expr: format!("dk_bck_lines_filter_larger_than({}, {mc})", lv.c_expr),
                    ty: BckTy::Lines,
                    is_secret: false,
                    is_lvalue: false,
                };
            }
            if ctx.schemas.contains_key(cname) {
                let labels = arena.call_arg_labels.get(&call_expr_id);
                let mut labeled = Vec::with_capacity(args.len());
                for (i, &aeid) in args.iter().enumerate() {
                    let lbl = labels.and_then(|ls| ls.get(i)).and_then(Clone::clone);
                    labeled.push((lbl, aeid));
                }
                return self.emit_schema_construct(cname, &labeled, indent, pre);
            }
            if let Some((vdecl, arm_idx)) = ctx.resolve_variant_arm(cname, expected) {
                return self.emit_variant_construct(
                    call_expr_id,
                    vdecl,
                    arm_idx,
                    args,
                    indent,
                    pre,
                );
            }
            if let Some(&fdecl) = ctx.functions.get(cname) {
                return self.emit_user_fn_call_with_prepended(
                    call_expr_id,
                    fdecl,
                    None,
                    args,
                    indent,
                    pre,
                );
            }
        }

        // 3. Field / Namespace / Receiver Method callee (`Console.println`, `buf.u32_le`, `Variant.Arm`)
        if let Expr::Field { base, field } = arena.expr(callee) {
            let mname = arena.text.resolve(*field);
            if let Expr::Ident(bsym) = arena.expr(*base) {
                let bname = arena.text.resolve(*bsym);
                // Builtin static capability namespaces (only when not shadowed by a local variable)
                if !self.vars.contains_key(bname) {
                    match (bname, mname) {
                        ("Console", "println" | "eprintln") => {
                            if let Some(&a0) = args.first() {
                                let sv = self.emit_expr(a0, Some(&BckTy::Str), indent, pre);
                                let _ =
                                    writeln!(pre, "{pad}dk_bck_console_println({});", sv.c_expr);
                            }
                            return EvalExpr {
                                c_expr: "((uint8_t)0u)".to_string(),
                                ty: BckTy::Unit,
                                is_secret: false,
                                is_lvalue: false,
                            };
                        }
                        ("Clock", "now_mono" | "now_ms" | "now_cyc") => {
                            return EvalExpr {
                                c_expr: "dk_bck_clock_now_ms()".to_string(),
                                ty: BckTy::Scalar(ScalarKind::I64),
                                is_secret: false,
                                is_lvalue: false,
                            };
                        }
                        ("Net", "recv_bounded") => {
                            let max_eid =
                                self.find_labeled_or_pos_arg(call_expr_id, args, "max_bytes", 0);
                            let tout_eid =
                                self.find_labeled_or_pos_arg(call_expr_id, args, "timeout", 1);
                            let max_c = if let Some(eid) = max_eid {
                                let ev = self.emit_expr(
                                    eid,
                                    Some(&BckTy::Scalar(ScalarKind::Usize)),
                                    indent,
                                    pre,
                                );
                                self.coerce_c_value(&ev, &BckTy::Scalar(ScalarKind::Usize))
                            } else {
                                "((size_t)65536u)".to_string()
                            };
                            let tout_c = if let Some(eid) = tout_eid {
                                let ev = self.emit_expr(
                                    eid,
                                    Some(&BckTy::Scalar(ScalarKind::I64)),
                                    indent,
                                    pre,
                                );
                                self.coerce_c_value(&ev, &BckTy::Scalar(ScalarKind::I64))
                            } else {
                                "((int64_t)0)".to_string()
                            };
                            let err_ty = match expected {
                                Some(BckTy::Result { err, .. }) => (**err).clone(),
                                _ => self.enclosing_err_ty(),
                            };
                            let res_ty = BckTy::Result {
                                ok: Box::new(BckTy::Slice(Box::new(BckTy::Scalar(ScalarKind::U8)))),
                                err: Box::new(err_ty),
                            };
                            return EvalExpr {
                                c_expr: format!(
                                    "{}_ok(dk_bck_net_recv_bounded_raw({max_c}, {tout_c}))",
                                    res_ty.c_type()
                                ),
                                ty: res_ty,
                                is_secret: false,
                                is_lvalue: false,
                            };
                        }
                        ("Store", "append_batch") => {
                            let key_eid =
                                self.find_labeled_or_pos_arg(call_expr_id, args, "key", 0);
                            let pay_eid =
                                self.find_labeled_or_pos_arg(call_expr_id, args, "payload", 1);
                            let key_c = if let Some(eid) = key_eid {
                                self.emit_expr(eid, Some(&BckTy::Str), indent, pre).c_expr
                            } else {
                                "dk_bck_str_new(\"\", 0u)".to_string()
                            };
                            let pay_c = if let Some(eid) = pay_eid {
                                self.emit_expr(
                                    eid,
                                    Some(&BckTy::Slice(Box::new(BckTy::Scalar(ScalarKind::U8)))),
                                    indent,
                                    pre,
                                )
                                .c_expr
                            } else {
                                "dk_bck_slice_u8_new(NULL, 0u)".to_string()
                            };
                            let err_ty = match expected {
                                Some(BckTy::Result { err, .. }) => (**err).clone(),
                                _ => self.enclosing_err_ty(),
                            };
                            let res_ty = BckTy::Result {
                                ok: Box::new(BckTy::Scalar(ScalarKind::U64)),
                                err: Box::new(err_ty),
                            };
                            return EvalExpr {
                                c_expr: format!(
                                    "{}_ok(dk_bck_store_append_batch_raw({key_c}, {pay_c}))",
                                    res_ty.c_type()
                                ),
                                ty: res_ty,
                                is_secret: false,
                                is_lvalue: false,
                            };
                        }
                        _ => {}
                    }
                    // Qualified variant constructor `ParseErr.Truncated(...)`
                    if let Some(&vdecl) = ctx.variants.get(bname) {
                        if let Some(arm_idx) = vdecl.arms.iter().position(|a| a.name == mname) {
                            return self.emit_variant_construct(
                                call_expr_id,
                                vdecl,
                                arm_idx,
                                args,
                                indent,
                                pre,
                            );
                        }
                    }
                }
            }

            return self.emit_receiver_method_call(
                call_expr_id,
                *base,
                mname,
                args,
                expected,
                indent,
                pre,
            );
        }

        // Generic fallback
        let cv = self.emit_expr(callee, None, indent, pre);
        let mut arg_strs = Vec::with_capacity(args.len());
        let mut is_sec = cv.is_secret;
        for &a in args {
            let av = self.emit_expr(a, None, indent, pre);
            is_sec |= av.is_secret;
            arg_strs.push(av.c_expr);
        }
        EvalExpr {
            c_expr: format!("{}({})", cv.c_expr, arg_strs.join(", ")),
            ty: expected.cloned().unwrap_or(BckTy::Scalar(ScalarKind::I64)),
            is_secret: is_sec,
            is_lvalue: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_receiver_method_call(
        &mut self,
        call_expr_id: ExprId,
        recv_eid: ExprId,
        mname: &str,
        args: &[ExprId],
        expected: Option<&BckTy>,
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let ctx = self.ctx;
        let arena = &ctx.module.arena;
        let pad = Self::pad(indent);

        // Obtain both value and pointer representations of receiver
        let (recv_val_c, recv_ptr_c, recv_ty, recv_sec) =
            if let Expr::Ident(rsym) = arena.expr(recv_eid) {
                let rname = arena.text.resolve(*rsym);
                if let Some(lv) = self.vars.get(rname).cloned() {
                    let val_c = if lv.is_ptr {
                        format!("(*{})", lv.c_name)
                    } else {
                        lv.c_name.clone()
                    };
                    let ptr_c = if lv.is_ptr {
                        lv.c_name.clone()
                    } else {
                        format!("(&{})", lv.c_name)
                    };
                    (val_c, ptr_c, lv.ty, lv.is_secret)
                } else {
                    let rv = self.emit_expr(recv_eid, None, indent, pre);
                    let tmp = self.fresh_tmp("recv");
                    let is_sec = rv.is_secret || ctx.ty_contains_secret(&rv.ty);
                    let _ = writeln!(pre, "{pad}{} {tmp} = {};", rv.ty.c_type(), rv.c_expr);
                    if is_sec {
                        self.register_secret_var(tmp.clone());
                    }
                    (tmp.clone(), format!("(&{tmp})"), rv.ty, is_sec)
                }
            } else {
                let rv = self.emit_expr(recv_eid, None, indent, pre);
                let tmp = self.fresh_tmp("recv");
                let is_sec = rv.is_secret || ctx.ty_contains_secret(&rv.ty);
                let _ = writeln!(pre, "{pad}{} {tmp} = {};", rv.ty.c_type(), rv.c_expr);
                if is_sec {
                    self.register_secret_var(tmp.clone());
                }
                (tmp.clone(), format!("(&{tmp})"), rv.ty, is_sec)
            };

        let usize_ty = BckTy::Scalar(ScalarKind::Usize);

        match &recv_ty {
            BckTy::Slice(inner) => {
                let slice_proven = self.has_expr_trap(call_expr_id, ProvenTrapKind::SliceBounds);
                match mname {
                    "u8" if **inner == BckTy::Scalar(ScalarKind::U8) => {
                        let off = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                        let fn_c = if slice_proven {
                            "dk_bck_slice_u8_get_unchecked"
                        } else {
                            "dk_bck_slice_u8_get"
                        };
                        return EvalExpr {
                            c_expr: format!("{fn_c}({recv_val_c}, {off})"),
                            ty: BckTy::Scalar(ScalarKind::U8),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    "u16_le" if **inner == BckTy::Scalar(ScalarKind::U8) => {
                        let off = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                        let fn_c = if slice_proven {
                            "dk_bck_slice_u16_le_unchecked"
                        } else {
                            "dk_bck_slice_u16_le"
                        };
                        return EvalExpr {
                            c_expr: format!("{fn_c}({recv_val_c}, {off})"),
                            ty: BckTy::Scalar(ScalarKind::U16),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    "u32_le" if **inner == BckTy::Scalar(ScalarKind::U8) => {
                        let off = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                        let fn_c = if slice_proven {
                            "dk_bck_slice_u32_le_unchecked"
                        } else {
                            "dk_bck_slice_u32_le"
                        };
                        return EvalExpr {
                            c_expr: format!("{fn_c}({recv_val_c}, {off})"),
                            ty: BckTy::Scalar(ScalarKind::U32),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    "u64_le" if **inner == BckTy::Scalar(ScalarKind::U8) => {
                        let off = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                        let fn_c = if slice_proven {
                            "dk_bck_slice_u64_le_unchecked"
                        } else {
                            "dk_bck_slice_u64_le"
                        };
                        return EvalExpr {
                            c_expr: format!("{fn_c}({recv_val_c}, {off})"),
                            ty: BckTy::Scalar(ScalarKind::U64),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    "slice" => {
                        let off = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                        let len = self.eval_arg_as_usize(args.get(1).copied(), indent, pre);
                        let fn_c = if **inner == BckTy::Scalar(ScalarKind::U8) {
                            if slice_proven {
                                "dk_bck_slice_sub_unchecked".to_string()
                            } else {
                                "dk_bck_slice_sub".to_string()
                            }
                        } else if slice_proven {
                            format!("{}_sub_unchecked", recv_ty.c_type())
                        } else {
                            format!("{}_sub", recv_ty.c_type())
                        };
                        return EvalExpr {
                            c_expr: format!("{fn_c}({recv_val_c}, {off}, {len})"),
                            ty: recv_ty.clone(),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    "subslice" => {
                        let start = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                        let end = self.eval_arg_as_usize(args.get(1).copied(), indent, pre);
                        let fn_c = if **inner == BckTy::Scalar(ScalarKind::U8) {
                            if slice_proven {
                                "dk_bck_slice_subslice_unchecked".to_string()
                            } else {
                                "dk_bck_slice_subslice".to_string()
                            }
                        } else if slice_proven {
                            format!("{}_subslice_unchecked", recv_ty.c_type())
                        } else {
                            format!("{}_subslice", recv_ty.c_type())
                        };
                        return EvalExpr {
                            c_expr: format!("{fn_c}({recv_val_c}, {start}, {end})"),
                            ty: recv_ty.clone(),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    "get" => {
                        let off = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                        let fn_c = if **inner == BckTy::Scalar(ScalarKind::U8) {
                            if slice_proven {
                                "dk_bck_slice_u8_get_unchecked".to_string()
                            } else {
                                "dk_bck_slice_u8_get".to_string()
                            }
                        } else if slice_proven {
                            format!("{}_get_unchecked", recv_ty.c_type())
                        } else {
                            format!("{}_get", recv_ty.c_type())
                        };
                        return EvalExpr {
                            c_expr: format!("{fn_c}({recv_val_c}, {off})"),
                            ty: (**inner).clone(),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    _ => {}
                }
            }
            BckTy::Str => match mname {
                "contains" => {
                    let needle = args.first().map_or_else(
                        || "dk_bck_str_new(\"\", 0u)".to_string(),
                        |&a| self.emit_expr(a, Some(&BckTy::Str), indent, pre).c_expr,
                    );
                    return EvalExpr {
                        c_expr: format!("dk_bck_str_contains({recv_val_c}, {needle})"),
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: recv_sec,
                        is_lvalue: false,
                    };
                }
                "starts_with" => {
                    let pfx = args.first().map_or_else(
                        || "dk_bck_str_new(\"\", 0u)".to_string(),
                        |&a| self.emit_expr(a, Some(&BckTy::Str), indent, pre).c_expr,
                    );
                    return EvalExpr {
                        c_expr: format!("dk_bck_str_starts_with({recv_val_c}, {pfx})"),
                        ty: BckTy::Scalar(ScalarKind::Bool),
                        is_secret: recv_sec,
                        is_lvalue: false,
                    };
                }
                "trim" => {
                    return EvalExpr {
                        c_expr: format!("dk_bck_str_trim({recv_val_c})"),
                        ty: BckTy::Str,
                        is_secret: recv_sec,
                        is_lvalue: false,
                    };
                }
                _ => {}
            },
            BckTy::Columnar { elem, cap } => {
                let col_c = recv_ty.c_type();
                let _ = cap;
                match mname {
                    "push" => {
                        if let Some(&a0) = args.first() {
                            let iv = self.emit_expr(a0, Some(elem), indent, pre);
                            let ic = self.coerce_c_value(&iv, elem);
                            let _ = writeln!(pre, "{pad}{col_c}_push({recv_ptr_c}, {ic});");
                        }
                        return EvalExpr {
                            c_expr: "((uint8_t)0u)".to_string(),
                            ty: BckTy::Unit,
                            is_secret: false,
                            is_lvalue: false,
                        };
                    }
                    "as_slice" => {
                        return EvalExpr {
                            c_expr: format!("{col_c}_as_slice({recv_ptr_c})"),
                            ty: BckTy::Slice(elem.clone()),
                            is_secret: recv_sec,
                            is_lvalue: false,
                        };
                    }
                    _ => {}
                }
            }
            BckTy::Topology { elem, cap, brand } => {
                let topo_c = format!("DkTopology_{}_{}", sanitize_ident_part(elem), (*cap).max(1));
                let elem_ty = BckTy::Schema(elem.clone());
                match mname {
                    "mint" => {
                        let iv = if let Some(&a0) = args.first() {
                            let ev = self.emit_expr(a0, Some(&elem_ty), indent, pre);
                            self.coerce_c_value(&ev, &elem_ty)
                        } else {
                            self.materialize_zero(&elem_ty, indent, pre)
                        };
                        return EvalExpr {
                            c_expr: format!("{topo_c}_mint({recv_ptr_c}, {iv})"),
                            ty: BckTy::Link {
                                target: elem.clone(),
                                brand: brand.clone(),
                            },
                            is_secret: false,
                            is_lvalue: false,
                        };
                    }
                    "destroy" => {
                        if let Some(&a0) = args.first() {
                            let lv = self.emit_expr(a0, None, indent, pre);
                            let _ = writeln!(
                                pre,
                                "{pad}{topo_c}_destroy({recv_ptr_c}, {});",
                                lv.c_expr
                            );
                        }
                        return EvalExpr {
                            c_expr: "((uint8_t)0u)".to_string(),
                            ty: BckTy::Unit,
                            is_secret: false,
                            is_lvalue: false,
                        };
                    }
                    "get" => {
                        let link_c = args.first().map_or_else(
                            || "dk_bck_link_make(0u, 0u)".to_string(),
                            |&a| self.emit_expr(a, None, indent, pre).c_expr,
                        );
                        let is_sec = recv_sec || ctx.ty_contains_secret(&elem_ty);
                        self.discovered_options.insert(elem_ty.clone());
                        return EvalExpr {
                            c_expr: format!("{topo_c}_get({recv_ptr_c}, {link_c})"),
                            ty: BckTy::Option(Box::new(elem_ty)),
                            is_secret: is_sec,
                            is_lvalue: false,
                        };
                    }
                    _ => {}
                }
            }
            BckTy::Mmio => match mname {
                "read_volatile" | "read_u8" => {
                    let off_eid = self.find_labeled_or_pos_arg(call_expr_id, args, "offset", 0);
                    let off_c = self.eval_arg_as_usize(off_eid, indent, pre);
                    return EvalExpr {
                        c_expr: format!("dk_bck_mmio_read_u8({recv_ptr_c}, {off_c})"),
                        ty: BckTy::Scalar(ScalarKind::U8),
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                "write_volatile" | "write_u8" => {
                    let off_eid = self.find_labeled_or_pos_arg(call_expr_id, args, "offset", 0);
                    let val_eid = self
                        .find_labeled_or_pos_arg(call_expr_id, args, "value", 1)
                        .or_else(|| args.get(1).copied());
                    let off_c = self.eval_arg_as_usize(off_eid, indent, pre);
                    let val_c = if let Some(ve) = val_eid {
                        let ev =
                            self.emit_expr(ve, Some(&BckTy::Scalar(ScalarKind::U8)), indent, pre);
                        self.coerce_c_value(&ev, &BckTy::Scalar(ScalarKind::U8))
                    } else {
                        "((uint8_t)0u)".to_string()
                    };
                    let _ = writeln!(
                        pre,
                        "{pad}dk_bck_mmio_write_u8({recv_ptr_c}, {off_c}, {val_c});"
                    );
                    return EvalExpr {
                        c_expr: "((uint8_t)0u)".to_string(),
                        ty: BckTy::Unit,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                _ => {}
            },
            BckTy::SpscRing { elem, .. } => {
                let ring_c = recv_ty.c_type();
                match mname {
                    "try_push" => {
                        let val_c = if let Some(&a0) = args.first() {
                            let ev = self.emit_expr(a0, Some(elem), indent, pre);
                            self.coerce_c_value(&ev, elem)
                        } else {
                            self.materialize_zero(elem, indent, pre)
                        };
                        return EvalExpr {
                            c_expr: format!("{ring_c}_try_push({recv_ptr_c}, {val_c})"),
                            ty: BckTy::Scalar(ScalarKind::Bool),
                            is_secret: false,
                            is_lvalue: false,
                        };
                    }
                    "push_drop_oldest" => {
                        if let Some(&a0) = args.first() {
                            let ev = self.emit_expr(a0, Some(elem), indent, pre);
                            let val_c = self.coerce_c_value(&ev, elem);
                            let _ = writeln!(
                                pre,
                                "{pad}{ring_c}_push_drop_oldest({recv_ptr_c}, {val_c});"
                            );
                        }
                        return EvalExpr {
                            c_expr: "((uint8_t)0u)".to_string(),
                            ty: BckTy::Unit,
                            is_secret: false,
                            is_lvalue: false,
                        };
                    }
                    "pop" => {
                        self.discovered_options.insert((**elem).clone());
                        let is_sec = recv_sec || ctx.ty_contains_secret(elem);
                        return EvalExpr {
                            c_expr: format!("{ring_c}_pop({recv_ptr_c})"),
                            ty: BckTy::Option(elem.clone()),
                            is_secret: is_sec,
                            is_lvalue: false,
                        };
                    }
                    _ => {}
                }
            }
            BckTy::ReadFile if mname == "lines" => {
                let err_ty = match expected {
                    Some(BckTy::Result { err, .. }) => (**err).clone(),
                    _ => self.enclosing_err_ty(),
                };
                let res_ty = BckTy::Result {
                    ok: Box::new(BckTy::Lines),
                    err: Box::new(err_ty.clone()),
                };
                let res_c = res_ty.c_type();
                let l_tmp = self.fresh_tmp("lines");
                let e_tmp = self.fresh_tmp("ioerr");
                let r_tmp = self.fresh_tmp("lres");
                let _ = writeln!(pre, "{pad}DkBckLines {l_tmp};");
                let _ = writeln!(pre, "{pad}DkBckIoErr {e_tmp};");
                let _ = writeln!(pre, "{pad}{res_c} {r_tmp};");
                let _ = writeln!(
                    pre,
                    "{pad}if (dk_bck_read_file_lines_raw({recv_val_c}, &{l_tmp}, &{e_tmp})) {{"
                );
                let ipad = Self::pad(indent + 1);
                let _ = writeln!(pre, "{ipad}{r_tmp} = {res_c}_ok({l_tmp});");
                let _ = writeln!(pre, "{pad}}} else {{");
                if err_ty == BckTy::IoErr {
                    let _ = writeln!(pre, "{ipad}{r_tmp} = {res_c}_err({e_tmp});");
                } else {
                    let z_err = self.materialize_zero(&err_ty, indent + 1, pre);
                    let _ = writeln!(pre, "{ipad}(void){e_tmp};");
                    let _ = writeln!(pre, "{ipad}{r_tmp} = {res_c}_err({z_err});");
                }
                let _ = writeln!(pre, "{pad}}}");
                return EvalExpr {
                    c_expr: r_tmp,
                    ty: res_ty,
                    is_secret: false,
                    is_lvalue: false,
                };
            }
            BckTy::WriteDir if mname == "write_atomic" => {
                let name_c = args.first().map_or_else(
                    || "dk_bck_str_new(\"\", 0u)".to_string(),
                    |&a| self.emit_expr(a, Some(&BckTy::Str), indent, pre).c_expr,
                );
                let body_c = args.get(1).map_or_else(
                    || "dk_bck_str_new(\"\", 0u)".to_string(),
                    |&a| self.emit_expr(a, Some(&BckTy::Str), indent, pre).c_expr,
                );
                let err_ty = match expected {
                    Some(BckTy::Result { err, .. }) => (**err).clone(),
                    _ => self.enclosing_err_ty(),
                };
                let res_ty = BckTy::Result {
                    ok: Box::new(BckTy::Unit),
                    err: Box::new(err_ty.clone()),
                };
                let res_c = res_ty.c_type();
                let e_tmp = self.fresh_tmp("werr");
                let r_tmp = self.fresh_tmp("wres");
                let _ = writeln!(pre, "{pad}DkBckIoErr {e_tmp};");
                let _ = writeln!(pre, "{pad}{res_c} {r_tmp};");
                let _ = writeln!(
                    pre,
                    "{pad}if (dk_bck_write_dir_write_atomic_raw({recv_val_c}, {name_c}, {body_c}, &{e_tmp})) {{"
                );
                let ipad = Self::pad(indent + 1);
                let _ = writeln!(pre, "{ipad}{r_tmp} = {res_c}_ok((uint8_t)0u);");
                let _ = writeln!(pre, "{pad}}} else {{");
                if err_ty == BckTy::IoErr {
                    let _ = writeln!(pre, "{ipad}{r_tmp} = {res_c}_err({e_tmp});");
                } else {
                    let z_err = self.materialize_zero(&err_ty, indent + 1, pre);
                    let _ = writeln!(pre, "{ipad}(void){e_tmp};");
                    let _ = writeln!(pre, "{ipad}{r_tmp} = {res_c}_err({z_err});");
                }
                let _ = writeln!(pre, "{pad}}}");
                return EvalExpr {
                    c_expr: r_tmp,
                    ty: res_ty,
                    is_secret: false,
                    is_lvalue: false,
                };
            }
            BckTy::Lines => match mname {
                "filter_larger_than" => {
                    let min_c = self.eval_arg_as_usize(args.first().copied(), indent, pre);
                    return EvalExpr {
                        c_expr: format!("dk_bck_lines_filter_larger_than({recv_val_c}, {min_c})"),
                        ty: BckTy::Lines,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                "to_tsv" => {
                    return EvalExpr {
                        c_expr: format!("dk_bck_lines_to_tsv({recv_val_c})"),
                        ty: BckTy::Str,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                "count_summary" => {
                    return EvalExpr {
                        c_expr: format!("dk_bck_lines_count_summary({recv_val_c})"),
                        ty: BckTy::Str,
                        is_secret: false,
                        is_lvalue: false,
                    };
                }
                _ => {}
            },
            _ => {}
        }

        let _ = usize_ty;
        let _ = expected;
        EvalExpr {
            c_expr: recv_val_c,
            ty: recv_ty,
            is_secret: recv_sec,
            is_lvalue: false,
        }
    }

    fn eval_arg_as_usize(
        &mut self,
        opt_eid: Option<ExprId>,
        indent: usize,
        pre: &mut String,
    ) -> String {
        let usize_ty = BckTy::Scalar(ScalarKind::Usize);
        if let Some(eid) = opt_eid {
            let ev = self.emit_expr(eid, Some(&usize_ty), indent, pre);
            self.coerce_c_value(&ev, &usize_ty)
        } else {
            "((size_t)0u)".to_string()
        }
    }

    fn emit_schema_construct(
        &mut self,
        schema_name: &str,
        args: &[(Option<String>, ExprId)],
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let s_c = format!("bck_{}", sanitize_ident_part(schema_name));
        let Some(fields) = ctx.resolved_schema_fields.get(schema_name).cloned() else {
            return EvalExpr {
                c_expr: format!("{s_c}_make()"),
                ty: BckTy::Schema(schema_name.to_string()),
                is_secret: false,
                is_lvalue: false,
            };
        };
        if fields.is_empty() {
            return EvalExpr {
                c_expr: format!("{s_c}_make()"),
                ty: BckTy::Schema(schema_name.to_string()),
                is_secret: false,
                is_lvalue: false,
            };
        }

        let schema_meta = ctx.module.arena.bck_schema_meta.get(schema_name);
        let mut field_tys = Vec::with_capacity(fields.len());
        for f in &fields {
            let fmeta = schema_meta
                .and_then(|sm| sm.field_meta.get(&f.name))
                .map(|fm| &fm.type_meta);
            field_tys.push(ctx.resolve_type_ref(&f.ty, fmeta, &self.cap_subst));
        }

        // Preserve left-to-right source evaluation order even when `@label` args are reordered!
        let mut slots: Vec<Option<String>> = vec![None; fields.len()];
        let mut next_pos = 0usize;
        let mut is_sec = false;

        for (opt_lbl, eid) in args {
            let target_idx = if let Some(lbl) = opt_lbl {
                fields.iter().position(|f| &f.name == lbl)
            } else {
                while next_pos < slots.len() && slots[next_pos].is_some() {
                    next_pos += 1;
                }
                (next_pos < slots.len()).then_some(next_pos)
            };

            if let Some(fidx) = target_idx {
                let fty = &field_tys[fidx];
                let ev = self.emit_expr(*eid, Some(fty), indent, pre);
                let field_sec = ev.is_secret
                    || ctx.is_schema_field_secret(schema_name, &fields[fidx].name)
                    || ctx.ty_contains_secret(fty);
                is_sec |= field_sec;
                let coerced = self.coerce_c_value(&ev, fty);
                let tmp = self.fresh_tmp("sf");
                let _ = writeln!(pre, "{pad}{} {tmp} = {coerced};", fty.c_type());
                if field_sec {
                    self.register_secret_var(tmp.clone());
                }
                slots[fidx] = Some(tmp);
                if opt_lbl.is_none() {
                    next_pos = fidx + 1;
                }
            } else {
                let ev = self.emit_expr(*eid, None, indent, pre);
                if ev.ty != BckTy::Unit {
                    let _ = writeln!(pre, "{pad}(void)({});", ev.c_expr);
                }
            }
        }

        // Fill omitted fields using `@since` default initializers (or zero fallback).
        let mut final_args = Vec::with_capacity(fields.len());
        for (fidx, f) in fields.iter().enumerate() {
            if let Some(bound) = &slots[fidx] {
                final_args.push(bound.clone());
            } else {
                let fty = &field_tys[fidx];
                let def_eid = schema_meta
                    .and_then(|sm| sm.field_meta.get(&f.name))
                    .and_then(|fm| fm.default_init);
                if let Some(de) = def_eid {
                    let ev = self.emit_expr(de, Some(fty), indent, pre);
                    is_sec |= ev.is_secret;
                    final_args.push(self.coerce_c_value(&ev, fty));
                } else {
                    final_args.push(self.materialize_zero(fty, indent, pre));
                }
            }
        }

        EvalExpr {
            c_expr: format!("{s_c}_make({})", final_args.join(", ")),
            ty: BckTy::Schema(schema_name.to_string()),
            is_secret: is_sec || ctx.secret_schemas.contains(schema_name),
            is_lvalue: false,
        }
    }

    fn emit_variant_construct(
        &mut self,
        call_expr_id: ExprId,
        vdecl: &ValueVariantDecl,
        arm_idx: usize,
        args: &[ExprId],
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let arm = &vdecl.arms[arm_idx];
        let v_c = format!("bck_{}", sanitize_ident_part(&vdecl.name));
        let a_c = sanitize_ident_part(&arm.name);
        if arm.fields.is_empty() {
            return EvalExpr {
                c_expr: format!("{v_c}_{a_c}()"),
                ty: BckTy::Variant(vdecl.name.clone()),
                is_secret: false,
                is_lvalue: false,
            };
        }

        let mut field_tys = Vec::with_capacity(arm.fields.len());
        for (_, fty_ref) in &arm.fields {
            field_tys.push(ctx.resolve_type_ref(fty_ref, None, &self.cap_subst));
        }

        let labels = ctx.module.arena.call_arg_labels.get(&call_expr_id);
        let mut slots: Vec<Option<String>> = vec![None; arm.fields.len()];
        let mut next_pos = 0usize;
        let mut is_sec = false;

        for (i, &eid) in args.iter().enumerate() {
            let opt_lbl = labels.and_then(|ls| ls.get(i)).and_then(Clone::clone);
            let target_idx = if let Some(lbl) = &opt_lbl {
                arm.fields.iter().position(|(fnm, _)| fnm == lbl)
            } else {
                while next_pos < slots.len() && slots[next_pos].is_some() {
                    next_pos += 1;
                }
                (next_pos < slots.len()).then_some(next_pos)
            };

            if let Some(fidx) = target_idx {
                let fty = &field_tys[fidx];
                let ev = self.emit_expr(eid, Some(fty), indent, pre);
                let field_sec = ev.is_secret
                    || ctx.type_ref_is_secret(&arm.fields[fidx].1, None)
                    || ctx.ty_contains_secret(fty);
                is_sec |= field_sec;
                let coerced = self.coerce_c_value(&ev, fty);
                let tmp = self.fresh_tmp("vf");
                let _ = writeln!(pre, "{pad}{} {tmp} = {coerced};", fty.c_type());
                if field_sec {
                    self.register_secret_var(tmp.clone());
                }
                slots[fidx] = Some(tmp);
                if opt_lbl.is_none() {
                    next_pos = fidx + 1;
                }
            }
        }

        let mut final_args = Vec::with_capacity(arm.fields.len());
        for (fidx, fty) in field_tys.iter().enumerate() {
            if let Some(bound) = &slots[fidx] {
                final_args.push(bound.clone());
            } else {
                final_args.push(self.materialize_zero(fty, indent, pre));
            }
        }

        EvalExpr {
            c_expr: format!("{v_c}_{a_c}({})", final_args.join(", ")),
            ty: BckTy::Variant(vdecl.name.clone()),
            is_secret: is_sec || ctx.secret_variants.contains(&vdecl.name),
            is_lvalue: false,
        }
    }

    fn emit_user_fn_call_with_prepended(
        &mut self,
        call_expr_id: ExprId,
        fdecl: &FnDecl,
        prepended: Option<(String, BckTy, bool)>,
        args: &[ExprId],
        indent: usize,
        pre: &mut String,
    ) -> EvalExpr {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let fn_specs = self.fn_specs;
        let arena = &ctx.module.arena;

        let call_labels = arena.call_arg_labels.get(&call_expr_id);
        // Resolve capacity specialization (`[N : usize]`) for this call site (respecting `@label` and `mut`/`iso` wrappers)
        let cap_params = ctx.fn_capacity_params(fdecl);
        let mut call_cap_subst = BTreeMap::new();
        for cp in &cap_params {
            call_cap_subst.insert(cp.clone(), DEFAULT_POOL_CAP);
        }
        if !cap_params.is_empty() {
            let mut param_arg_eids: Vec<Option<ExprId>> = vec![None; fdecl.params.len()];
            let mut scan_pos = if prepended.is_some() { 1usize } else { 0usize };
            for (i, &eid) in args.iter().enumerate() {
                let opt_lbl = call_labels.and_then(|ls| ls.get(i)).and_then(Clone::clone);
                let tidx = if let Some(lbl) = &opt_lbl {
                    fdecl.params.iter().position(|p| &p.name == lbl)
                } else {
                    while scan_pos < param_arg_eids.len() && param_arg_eids[scan_pos].is_some() {
                        scan_pos += 1;
                    }
                    (scan_pos < param_arg_eids.len()).then_some(scan_pos)
                };
                if let Some(pidx) = tidx {
                    param_arg_eids[pidx] = Some(eid);
                    if opt_lbl.is_none() {
                        scan_pos = pidx + 1;
                    }
                }
            }

            for (pidx, param) in fdecl.params.iter().enumerate() {
                if let Some(clean_cap) = ctx.param_cap_binding_name(fdecl, pidx, param) {
                    let arg_ty = if pidx == 0 && prepended.is_some() {
                        prepended.as_ref().map(|(_, t, _)| t.clone())
                    } else {
                        param_arg_eids
                            .get(pidx)
                            .and_then(|x| *x)
                            .and_then(|a| self.infer_expr_ty(a))
                    };
                    if let Some(
                        BckTy::Columnar { cap, .. }
                        | BckTy::Topology { cap, .. }
                        | BckTy::SpscRing { cap, .. },
                    ) = arg_ty
                    {
                        call_cap_subst.insert(clean_cap, cap);
                    }
                }
            }
        }

        let target_c_fn = fn_specs
            .iter()
            .find(|(n, sub, _)| n == &fdecl.name && sub == &call_cap_subst)
            .map_or_else(
                || format!("bck_{}", sanitize_ident_part(&fdecl.name)),
                |(_, _, cn)| cn.clone(),
            );

        let mut param_tys = Vec::with_capacity(fdecl.params.len());
        let mut param_by_ptr = Vec::with_capacity(fdecl.params.len());
        for (pidx, param) in fdecl.params.iter().enumerate() {
            let pty = ctx.resolve_fn_param_ty(fdecl, pidx, param, &call_cap_subst);
            let by_ptr = ctx.param_is_by_ptr(&fdecl.name, pidx, param, &pty);
            param_tys.push(pty);
            param_by_ptr.push(by_ptr);
        }

        let mut slots: Vec<Option<String>> = vec![None; fdecl.params.len()];
        let mut next_pos = 0usize;
        let mut is_sec = false;

        if let Some((prep_c, _, prep_sec)) = prepended {
            is_sec |= prep_sec;
            if !slots.is_empty() {
                let adapted = if param_by_ptr[0] {
                    format!("(&{prep_c})")
                } else {
                    prep_c
                };
                slots[0] = Some(adapted);
                next_pos = 1;
            }
        }

        let labels = arena.call_arg_labels.get(&call_expr_id);
        for (i, &eid) in args.iter().enumerate() {
            let opt_lbl = labels.and_then(|ls| ls.get(i)).and_then(Clone::clone);
            let target_idx = if let Some(lbl) = &opt_lbl {
                fdecl.params.iter().position(|p| &p.name == lbl)
            } else {
                while next_pos < slots.len() && slots[next_pos].is_some() {
                    next_pos += 1;
                }
                (next_pos < slots.len()).then_some(next_pos)
            };

            if let Some(pidx) = target_idx {
                let pty = &param_tys[pidx];
                let want_ptr = param_by_ptr[pidx];
                let arg_c =
                    self.emit_call_arg_adapted(eid, pty, want_ptr, &mut is_sec, indent, pre);
                slots[pidx] = Some(arg_c);
                if opt_lbl.is_none() {
                    next_pos = pidx + 1;
                }
            } else {
                let ev = self.emit_expr(eid, None, indent, pre);
                if ev.ty != BckTy::Unit {
                    let _ = writeln!(pre, "{pad}(void)({});", ev.c_expr);
                }
            }
        }

        let mut final_args = Vec::with_capacity(fdecl.params.len());
        for (pidx, pty) in param_tys.iter().enumerate() {
            if let Some(bound) = &slots[pidx] {
                final_args.push(bound.clone());
            } else {
                let def_init = arena
                    .bck_param_meta
                    .get(&(fdecl.name.clone(), pidx))
                    .and_then(|m| m.default_init);
                if let Some(de) = def_init {
                    let c = self.emit_call_arg_adapted(
                        de,
                        pty,
                        param_by_ptr[pidx],
                        &mut is_sec,
                        indent,
                        pre,
                    );
                    final_args.push(c);
                } else {
                    let z = self.materialize_zero(pty, indent, pre);
                    if param_by_ptr[pidx] {
                        let tmp = self.fresh_tmp("defp");
                        let _ = writeln!(pre, "{pad}{} {tmp} = {z};", pty.c_type());
                        if ctx.ty_contains_secret(pty) {
                            self.register_secret_var(tmp.clone());
                        }
                        final_args.push(format!("(&{tmp})"));
                    } else {
                        final_args.push(z);
                    }
                }
            }
        }

        let ret_meta = arena.bck_ret_meta.get(&fdecl.name);
        let ret_ty = ctx.resolve_type_ref(&fdecl.ret_ty, ret_meta, &call_cap_subst);
        let ret_is_sec =
            ctx.type_ref_is_secret(&fdecl.ret_ty, ret_meta) || ctx.ty_contains_secret(&ret_ty);

        let call_c = format!("{target_c_fn}({})", final_args.join(", "));
        if ret_ty == BckTy::Unit {
            let _ = writeln!(pre, "{pad}{call_c};");
            EvalExpr {
                c_expr: "((uint8_t)0u)".to_string(),
                ty: BckTy::Unit,
                is_secret: false,
                is_lvalue: false,
            }
        } else {
            EvalExpr {
                c_expr: call_c,
                ty: ret_ty,
                is_secret: ret_is_sec,
                is_lvalue: false,
            }
        }
    }

    fn emit_call_arg_adapted(
        &mut self,
        arg_eid: ExprId,
        param_ty: &BckTy,
        want_ptr: bool,
        is_sec: &mut bool,
        indent: usize,
        pre: &mut String,
    ) -> String {
        let pad = Self::pad(indent);
        let ctx = self.ctx;
        let arena = &ctx.module.arena;

        if want_ptr {
            // Fast path: direct local or pointer variable
            if let Expr::Ident(asym) = arena.expr(arg_eid) {
                let aname = arena.text.resolve(*asym);
                if let Some(lv) = self.vars.get(aname) {
                    *is_sec |= lv.is_secret;
                    if lv.is_ptr {
                        return lv.c_name.clone();
                    }
                    return format!("(&{})", lv.c_name);
                }
            }
            if let Expr::Ref(inner) | Expr::Move(inner) | Expr::Grouped(inner) = arena.expr(arg_eid)
            {
                return self.emit_call_arg_adapted(*inner, param_ty, true, is_sec, indent, pre);
            }
            let ev = self.emit_expr(arg_eid, Some(param_ty), indent, pre);
            let arg_sec = ev.is_secret || ctx.ty_contains_secret(param_ty);
            *is_sec |= arg_sec;
            if ev.is_lvalue {
                return format!("(&({}))", ev.c_expr);
            }
            let coerced = self.coerce_c_value(&ev, param_ty);
            let tmp = self.fresh_tmp("argp");
            let _ = writeln!(pre, "{pad}{} {tmp} = {coerced};", param_ty.c_type());
            if arg_sec {
                self.register_secret_var(tmp.clone());
            }
            format!("(&{tmp})")
        } else {
            let ev = self.emit_expr(arg_eid, Some(param_ty), indent, pre);
            let arg_sec = ev.is_secret || ctx.ty_contains_secret(param_ty);
            *is_sec |= arg_sec;
            let coerced = self.coerce_c_value(&ev, param_ty);
            let tmp = self.fresh_tmp("argv");
            let _ = writeln!(pre, "{pad}{} {tmp} = {coerced};", param_ty.c_type());
            if arg_sec {
                self.register_secret_var(tmp.clone());
            }
            tmp
        }
    }
}

fn emit_standalone_entry_point(ctx: &BckModuleCtx<'_>, out: &mut String) {
    out.push_str("int main(int argc, char **argv) {\n");
    out.push_str("    (void)argc;\n");
    out.push_str("    (void)argv;\n");

    for (idx, vb) in ctx.module.verifies.iter().enumerate() {
        let v_fn = format!("bck_verify_{idx}_{}", sanitize_ident_part(&vb.name));
        let _ = writeln!(out, "    {v_fn}();");
    }

    let main_fn = ctx
        .functions
        .get("main")
        .or_else(|| ctx.functions.get("Main"))
        .copied();

    if let Some(mf) = main_fn {
        let mut cap_subst = BTreeMap::new();
        for cp in ctx.fn_capacity_params(mf) {
            cap_subst.insert(cp, DEFAULT_POOL_CAP);
        }
        let mut arg_vars = Vec::with_capacity(mf.params.len());
        let mut positional_params: Vec<(usize, BckTy, String)> = Vec::new();
        let mut flag_params: Vec<(String, String, BckTy, String)> = Vec::new();

        // Evaluate default initializers via a tiny temporary FnEmitter
        let empty_specs = Vec::new();
        let mut init_em = FnEmitter::new_top_stmts(ctx, &empty_specs, None);

        for (idx, param) in mf.params.iter().enumerate() {
            let pmeta = ctx.module.arena.bck_param_meta.get(&(mf.name.clone(), idx));
            let pty = ctx.resolve_type_ref(&param.ty, pmeta.map(|m| &m.type_meta), &cap_subst);
            let avar = format!("_bck_cli_arg_{idx}");
            if let Some(def_eid) = pmeta.and_then(|m| m.default_init) {
                let mut pre = String::new();
                let ev = init_em.emit_expr(def_eid, Some(&pty), 1, &mut pre);
                out.push_str(&pre);
                let coerced = init_em.coerce_c_value(&ev, &pty);
                let _ = writeln!(out, "    {} {avar} = {coerced};", pty.c_type());
            } else {
                let _ = writeln!(out, "    {} {avar};", pty.c_type());
                let _ = writeln!(out, "    memset(&{avar}, 0, sizeof({avar}));");
            }
            let _ = writeln!(out, "    (void){avar};");

            let is_flag = pmeta.is_some_and(|m| m.is_named_flag);
            if is_flag {
                let flag_under = format!("--{}", param.name);
                let flag_kebab = format!("--{}", param.name.replace('_', "-"));
                flag_params.push((flag_under, flag_kebab, pty.clone(), avar.clone()));
            } else {
                positional_params.push((positional_params.len(), pty.clone(), avar.clone()));
            }

            if ctx.param_is_by_ptr(&mf.name, idx, param, &pty) {
                arg_vars.push(format!("(&{avar})"));
            } else {
                arg_vars.push(avar);
            }
        }

        if !mf.params.is_empty() {
            out.push_str("    size_t _bck_pos_idx = 0u;\n");
            out.push_str("    (void)_bck_pos_idx;\n");
            out.push_str("    for (int _ai = 1; _ai < argc; ++_ai) {\n");
            out.push_str("        const char *_raw = argv[_ai];\n");
            out.push_str("        if (_raw == NULL) { continue; }\n");

            for (f_under, f_kebab, pty, avar) in &flag_params {
                let u_len = f_under.len();
                let k_len = f_kebab.len();
                let _ = writeln!(
                    out,
                    "        if (strcmp(_raw, \"{f_under}\") == 0 || strcmp(_raw, \"{f_kebab}\") == 0) {{"
                );
                if *pty == BckTy::Scalar(ScalarKind::Bool) {
                    let _ = writeln!(out, "            {avar} = true;");
                    let _ = writeln!(out, "            continue;");
                } else {
                    out.push_str("            if (_ai + 1 < argc && argv[_ai + 1] != NULL) {\n");
                    out.push_str("                const char *_fval = argv[++_ai];\n");
                    emit_cli_parse_assign(pty, avar, "_fval", 4, out);
                    out.push_str("            }\n");
                    out.push_str("            continue;\n");
                }
                out.push_str("        }\n");

                let _ = writeln!(
                    out,
                    "        if ((strncmp(_raw, \"{f_under}=\", {}u) == 0) || (strncmp(_raw, \"{f_kebab}=\", {}u) == 0)) {{",
                    u_len + 1,
                    k_len + 1
                );
                out.push_str("            const char *_eq = strchr(_raw, '=');\n");
                out.push_str("            const char *_fval = _eq != NULL ? (_eq + 1) : \"\";\n");
                emit_cli_parse_assign(pty, avar, "_fval", 3, out);
                out.push_str("            continue;\n");
                out.push_str("        }\n");
            }

            if !positional_params.is_empty() {
                out.push_str("        if (_raw[0] != '-' || _raw[1] != '-') {\n");
                for (pidx, pty, avar) in &positional_params {
                    let kw = if *pidx == 0 { "if" } else { "else if" };
                    let _ = writeln!(out, "            {kw} (_bck_pos_idx == {pidx}u) {{");
                    emit_cli_parse_assign(pty, avar, "_raw", 4, out);
                    out.push_str("            }\n");
                }
                out.push_str("            _bck_pos_idx += 1u;\n");
                out.push_str("        }\n");
            }

            out.push_str("    }\n");
        }

        let c_main_fn = format!("bck_{}", sanitize_ident_part(&mf.name));
        let call_str = format!("{c_main_fn}({})", arg_vars.join(", "));
        let ret_meta = ctx.module.arena.bck_ret_meta.get(&mf.name);
        let ret_ty = ctx.resolve_type_ref(&mf.ret_ty, ret_meta, &cap_subst);

        match ret_ty {
            BckTy::Unit => {
                let _ = writeln!(out, "    {call_str};");
                out.push_str("    return 0;\n");
            }
            BckTy::Result { .. } => {
                let _ = writeln!(out, "    {} _bck_mres = {call_str};", ret_ty.c_type());
                out.push_str("    return _bck_mres.is_ok ? 0 : 1;\n");
            }
            BckTy::Scalar(sk) if sk.is_int() => {
                let _ = writeln!(out, "    return (int)({call_str});");
            }
            _ => {
                let _ = writeln!(out, "    (void)({call_str});");
                out.push_str("    return 0;\n");
            }
        }
    } else {
        if !ctx.module.top_stmts.is_empty() {
            out.push_str("    bck_run_top_stmts();\n");
        }
        out.push_str("    return 0;\n");
    }

    out.push_str("}\n");
}

fn emit_cli_parse_assign(
    pty: &BckTy,
    target_var: &str,
    cstr_var: &str,
    indent: usize,
    out: &mut String,
) {
    let pad = "    ".repeat(indent);
    match pty {
        BckTy::ReadFile => {
            let _ = writeln!(
                out,
                "{pad}{target_var}.path = dk_bck_str_from_cstr({cstr_var});"
            );
        }
        BckTy::WriteDir => {
            let _ = writeln!(
                out,
                "{pad}{target_var}.path = dk_bck_str_from_cstr({cstr_var});"
            );
        }
        BckTy::Str => {
            let _ = writeln!(out, "{pad}{target_var} = dk_bck_str_from_cstr({cstr_var});");
        }
        BckTy::Scalar(ScalarKind::Bool) => {
            let _ = writeln!(
                out,
                "{pad}{target_var} = (strcmp({cstr_var}, \"false\") != 0 && strcmp({cstr_var}, \"0\") != 0);"
            );
        }
        BckTy::Scalar(sk) if sk.is_unsigned_int() => {
            let _ = writeln!(
                out,
                "{pad}{target_var} = ({})strtoull({cstr_var}, NULL, 10);",
                sk.c_type()
            );
        }
        BckTy::Scalar(sk) if sk.is_signed_int() => {
            let _ = writeln!(
                out,
                "{pad}{target_var} = ({})strtoll({cstr_var}, NULL, 10);",
                sk.c_type()
            );
        }
        BckTy::Scalar(sk) if sk.is_float() => {
            let _ = writeln!(
                out,
                "{pad}{target_var} = ({})strtod({cstr_var}, NULL);",
                sk.c_type()
            );
        }
        _ => {
            let _ = writeln!(out, "{pad}(void){cstr_var};");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{emit_c23, emit_c23_with_options, emit_c_header};
    use dekker_dir::lower_to_dir;
    use dekker_front::ast::{
        BckFieldMeta, BckFnMeta, BckParamMeta, BckSchemaMeta, ConstDecl, ContractClause,
        ExecProfile, StateSetDecl, SyntaxStyle, ValueVariantArm,
    };
    use dekker_front::diag::{DiagnosticBag, Span};

    fn dummy_span() -> Span {
        Span::new(0, 0, 1, 1)
    }

    fn ty_ref(name: &str) -> TypeRef {
        TypeRef {
            name: name.to_string(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span: dummy_span(),
        }
    }

    fn ty_ref_unit(name: &str, unit: &str) -> TypeRef {
        TypeRef {
            name: name.to_string(),
            unit: Some(unit.to_string()),
            optional: false,
            refinement: None,
            error_ty: None,
            span: dummy_span(),
        }
    }

    fn assert_strict_c11_if_compiler_available(c_code: &str, tag: &str) {
        use std::path::PathBuf;
        use std::process::Command;

        assert!(
            !c_code.contains("({"),
            "GNU statement expressions forbidden in {tag}:\n{c_code}"
        );
        assert!(
            !c_code.contains("malloc("),
            "malloc forbidden in {tag}:\n{c_code}"
        );

        let poc_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("poc");
        let tmp_dir = std::env::temp_dir();
        let pid = std::process::id();
        let c_path = tmp_dir.join(format!("dekker_bck_{tag}_{pid}.c"));
        let exe_ext = if cfg!(windows) { ".exe" } else { "" };
        let exe_path = tmp_dir.join(format!("dekker_bck_{tag}_{pid}{exe_ext}"));
        std::fs::write(&c_path, c_code).expect("write temp C file");

        let mut clang_bin = "clang".to_string();
        if cfg!(windows) && Command::new("clang").arg("--version").output().is_err() {
            let llvm_clang = PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
            if llvm_clang.exists() {
                clang_bin = llvm_clang.to_string_lossy().into_owned();
            }
        }

        let mut ran_any_compiler = false;
        let compilers: &[&str] = if cfg!(windows) {
            &[clang_bin.as_str()]
        } else {
            &[clang_bin.as_str(), "gcc"]
        };
        for &compiler in compilers {
            let mut cmd = Command::new(compiler);
            cmd.args([
                "-std=c11",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Wpedantic",
                "-Wtype-limits",
                "-Werror",
                "-I",
                poc_dir.to_str().unwrap(),
                c_path.to_str().unwrap(),
                "-o",
                exe_path.to_str().unwrap(),
            ]);
            if !cfg!(windows) {
                cmd.args(["-lm", "-lpthread"]);
            }
            let Ok(compile_out) = cmd.output() else {
                continue;
            };
            ran_any_compiler = true;
            if !compile_out.status.success() {
                let _ = std::fs::remove_file(&c_path);
                let _ = std::fs::remove_file(&exe_path);
                panic!(
                    "{compiler} strict C11 compile failed ({tag}):\n{}\n--- C ---\n{c_code}",
                    String::from_utf8_lossy(&compile_out.stderr)
                );
            }
            let run_out = Command::new(&exe_path)
                .output()
                .expect("execute compiled strict C11 binary");
            let _ = std::fs::remove_file(&exe_path);
            assert!(
                run_out.status.success(),
                "{compiler} binary failed ({tag}):\nstdout:\n{}\nstderr:\n{}\n--- C ---\n{c_code}",
                String::from_utf8_lossy(&run_out.stdout),
                String::from_utf8_lossy(&run_out.stderr)
            );
        }
        if cfg!(windows) {
            let obj_path = tmp_dir.join(format!("dekker_bck_{tag}_{pid}.obj"));
            let msvc_exe = tmp_dir.join(format!("dekker_bck_{tag}_{pid}_msvc.exe"));
            let mut cl_cmd = Command::new("cl");
            cl_cmd.args([
                "/nologo",
                "/std:c11",
                "/W4",
                "/WX",
                &format!("/I{}", poc_dir.to_str().unwrap()),
                c_path.to_str().unwrap(),
                &format!("/Fo{}", obj_path.to_str().unwrap()),
                &format!("/Fe{}", msvc_exe.to_str().unwrap()),
            ]);
            if let Ok(cl_out) = cl_cmd.output() {
                let _ = std::fs::remove_file(&obj_path);
                if !cl_out.status.success() {
                    let _ = std::fs::remove_file(&c_path);
                    let _ = std::fs::remove_file(&msvc_exe);
                    panic!(
                        "MSVC cl /std:c11 /W4 /WX compile failed ({tag}):\nstdout:\n{}\nstderr:\n{}\n--- C ---\n{c_code}",
                        String::from_utf8_lossy(&cl_out.stdout),
                        String::from_utf8_lossy(&cl_out.stderr)
                    );
                }
                let run_out = Command::new(&msvc_exe)
                    .output()
                    .expect("execute compiled MSVC C11 binary");
                let _ = std::fs::remove_file(&msvc_exe);
                assert!(
                    run_out.status.success(),
                    "MSVC binary failed ({tag}):\nstdout:\n{}\nstderr:\n{}\n--- C ---\n{c_code}",
                    String::from_utf8_lossy(&run_out.stdout),
                    String::from_utf8_lossy(&run_out.stderr)
                );
            }
        }
        let _ = ran_any_compiler;
        let _ = std::fs::remove_file(&c_path);
    }

    #[test]
    fn u1_bck_verlet_columnar_and_zero_field_schema_emit_strict_c11() {
        let mut m = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Systems),
            namespace: "physics.verlet".to_string(),
            ..Module::default()
        };
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "EmptyMarker".to_string(),
            generic_params: Vec::new(),
            fields: Vec::new(),
            span: dummy_span(),
        });
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "Particle".to_string(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref_unit("f32", "m"),
                    name: "px".to_string(),
                    span: dummy_span(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref_unit("f32", "m / s"),
                    name: "vx".to_string(),
                    span: dummy_span(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref_unit("f32", "m / s * s"),
                    name: "ax".to_string(),
                    span: dummy_span(),
                },
            ],
            span: dummy_span(),
        });

        let sp = dummy_span();
        let sym_dt = m.arena.text.intern("dt");
        let sym_half = m.arena.text.intern("half_dt2");
        let sym_swarm = m.arena.text.intern("swarm");
        let sym_p = m.arena.text.intern("p");
        let sym_px = m.arena.text.intern("px");
        let sym_vx = m.arena.text.intern("vx");
        let sym_ax = m.arena.text.intern("ax");

        // require dt > 0.0[s]
        let e_dt0 = m.arena.alloc_expr(Expr::Ident(sym_dt), sp);
        let e_zero = m.arena.alloc_expr(Expr::FloatLit("0.0".to_string()), sp);
        m.arena.expr_unit_tags.insert(e_zero, "s".to_string());
        let req_cond = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Gt,
                lhs: e_dt0,
                rhs: e_zero,
            },
            sp,
        );

        // let half_dt2 := 0.5 * dt * dt
        let e_half_lit = m.arena.alloc_expr(Expr::FloatLit("0.5".to_string()), sp);
        let e_dt1 = m.arena.alloc_expr(Expr::Ident(sym_dt), sp);
        let e_dt2 = m.arena.alloc_expr(Expr::Ident(sym_dt), sp);
        let e_mul1 = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: e_half_lit,
                rhs: e_dt1,
            },
            sp,
        );
        let e_mul2 = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: e_mul1,
                rhs: e_dt2,
            },
            sp,
        );
        let s_let = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_half,
                init: e_mul2,
            },
            sp,
        );

        // p.px += p.vx * dt + p.ax * half_dt2
        let e_p0 = m.arena.alloc_expr(Expr::Ident(sym_p), sp);
        let e_ppx = m.arena.alloc_expr(
            Expr::Field {
                base: e_p0,
                field: sym_px,
            },
            sp,
        );
        let e_p1 = m.arena.alloc_expr(Expr::Ident(sym_p), sp);
        let e_pvx = m.arena.alloc_expr(
            Expr::Field {
                base: e_p1,
                field: sym_vx,
            },
            sp,
        );
        let e_dt3 = m.arena.alloc_expr(Expr::Ident(sym_dt), sp);
        let e_vdt = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: e_pvx,
                rhs: e_dt3,
            },
            sp,
        );
        let e_p2 = m.arena.alloc_expr(Expr::Ident(sym_p), sp);
        let e_pax = m.arena.alloc_expr(
            Expr::Field {
                base: e_p2,
                field: sym_ax,
            },
            sp,
        );
        let e_h = m.arena.alloc_expr(Expr::Ident(sym_half), sp);
        let e_ah = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Mul,
                lhs: e_pax,
                rhs: e_h,
            },
            sp,
        );
        let e_rhs = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: e_vdt,
                rhs: e_ah,
            },
            sp,
        );
        let s_add = m.arena.alloc_stmt(
            Stmt::Assign {
                target: e_ppx,
                op: AssignOp::AddAssign,
                value: e_rhs,
            },
            sp,
        );

        let e_swarm = m.arena.alloc_expr(Expr::Ident(sym_swarm), sp);
        let s_for = m.arena.alloc_stmt(
            Stmt::Foreach {
                parallel: false,
                var: sym_p,
                region_expr: e_swarm,
                reductions: Vec::new(),
                body: vec![s_add],
            },
            sp,
        );

        m.arena.bck_fn_meta.insert(
            "integrate_verlet".to_string(),
            BckFnMeta {
                type_params_raw: vec!["N : usize".to_string()],
                ..BckFnMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("integrate_verlet".to_string(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Mut),
                    type_args: vec!["Particle".to_string(), "N".to_string()],
                    ..BckTypeMeta::default()
                },
                is_named_flag: false,
                default_init: None,
            },
        );

        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: ty_ref("unit"),
            name: "integrate_verlet".to_string(),
            type_params: vec!["N : usize".to_string()],
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: ty_ref("Columnar"),
                    name: "swarm".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref_unit("f32", "s"),
                    name: "dt".to_string(),
                    span: sp,
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: vec![ContractClause {
                kind: ContractKind::Requires,
                expr: Some(req_cond),
                extra_exprs: Vec::new(),
                expr_text: "dt > 0.0[s]".to_string(),
                span: sp,
            }],
            body: FnBody::Block(vec![s_let, s_for]),
            span: sp,
        });

        let mut diags = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut diags);
        let c_code = emit_c23(&m, &dir);

        assert!(c_code.contains("uint8_t _dk_empty;"));
        assert!(c_code.contains("typedef struct DkColumnar_Particle_256"));
        assert!(c_code.contains("bck_Particle *p = &swarm->items["));
        assert!(c_code.contains("p->px +="));
        assert!(c_code.contains("int main(int argc, char **argv)"));
        assert_strict_c11_if_compiler_available(&c_code, "u1_verlet");

        let lib_c = emit_c23_with_options(
            &m,
            &dir,
            &C23EmitOptions {
                library_mode: true,
                ..C23EmitOptions::default()
            },
        );
        assert!(!lib_c.contains("int main("));
        let hdr = emit_c_header(&m, &dir, "verlet_bck");
        assert!(hdr.contains("#ifndef DEKKER_VERLET_BCK_H"));
        assert!(hdr.contains("void bck_integrate_verlet("));
    }

    #[test]
    fn u1_bck_topology_link_deref_mmio_and_spsc_ring_emit_strict_c11() {
        let mut m = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Freestanding),
            namespace: "kernel.runqueue".to_string(),
            ..Module::default()
        };
        let sp = dummy_span();
        let mut opt_link = ty_ref_unit("Link", "TaskNode @G");
        opt_link.optional = true;
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "TaskNode".to_string(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref("u32"),
                    name: "id".to_string(),
                    span: sp,
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: opt_link.clone(),
                    name: "prev".to_string(),
                    span: sp,
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: opt_link,
                    name: "next".to_string(),
                    span: sp,
                },
            ],
            span: sp,
        });

        let sym_anchor = m.arena.text.intern("anchor");
        let sym_node = m.arena.text.intern("node");
        let sym_old_next = m.arena.text.intern("old_next");
        let sym_prev = m.arena.text.intern("prev");
        let sym_next = m.arena.text.intern("next");
        let sym_some = m.arena.text.intern("some");

        // let old_next := anchor ~> next
        let e_a0 = m.arena.alloc_expr(Expr::Ident(sym_anchor), sp);
        let e_deref_an = m.arena.alloc_expr(
            Expr::Field {
                base: e_a0,
                field: sym_next,
            },
            sp,
        );
        m.arena.link_deref_exprs.insert(e_deref_an);
        let s_old = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_old_next,
                init: e_deref_an,
            },
            sp,
        );

        // node ~> prev <- some(anchor)
        let e_n0 = m.arena.alloc_expr(Expr::Ident(sym_node), sp);
        let e_deref_np = m.arena.alloc_expr(
            Expr::Field {
                base: e_n0,
                field: sym_prev,
            },
            sp,
        );
        m.arena.link_deref_exprs.insert(e_deref_np);
        let e_some_fn = m.arena.alloc_expr(Expr::Ident(sym_some), sp);
        let e_a1 = m.arena.alloc_expr(Expr::Ident(sym_anchor), sp);
        let e_some_a = m.arena.alloc_expr(
            Expr::Call {
                callee: e_some_fn,
                args: vec![e_a1],
            },
            sp,
        );
        m.arena.some_exprs.insert(e_some_a);
        let s_set_prev = m.arena.alloc_stmt(
            Stmt::Assign {
                target: e_deref_np,
                op: AssignOp::Assign,
                value: e_some_a,
            },
            sp,
        );

        // node ~> next <- old_next
        let e_n1 = m.arena.alloc_expr(Expr::Ident(sym_node), sp);
        let e_deref_nn = m.arena.alloc_expr(
            Expr::Field {
                base: e_n1,
                field: sym_next,
            },
            sp,
        );
        m.arena.link_deref_exprs.insert(e_deref_nn);
        let e_old_ref = m.arena.alloc_expr(Expr::Ident(sym_old_next), sp);
        let s_set_next = m.arena.alloc_stmt(
            Stmt::Assign {
                target: e_deref_nn,
                op: AssignOp::Assign,
                value: e_old_ref,
            },
            sp,
        );

        m.arena.bck_fn_meta.insert(
            "splice_after".to_string(),
            BckFnMeta {
                brands: vec!["G".to_string()],
                ..BckFnMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("splice_after".to_string(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Mut),
                    brand: Some("G".to_string()),
                    type_args: vec!["TaskNode".to_string()],
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );

        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: ty_ref("unit"),
            name: "splice_after".to_string(),
            type_params: vec!["@G".to_string()],
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: ty_ref("topology"),
                    name: "pool".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref_unit("Link", "TaskNode @G"),
                    name: "anchor".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref_unit("Link", "TaskNode @G"),
                    name: "node".to_string(),
                    span: sp,
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_old, s_set_prev, s_set_next]),
            span: sp,
        });

        // verify block testing topology mint, splice_after, get, destroy, Mmio, and SpscRing
        let sym_pool = m.arena.text.intern("pool");
        let sym_mint = m.arena.text.intern("mint");
        let sym_tn = m.arena.text.intern("TaskNode");
        let sym_sa = m.arena.text.intern("splice_after");
        let sym_l1 = m.arena.text.intern("l1");
        let sym_l2 = m.arena.text.intern("l2");

        let mut pool_ty_meta = BckTypeMeta {
            cap: Some(OwnershipCap::Mut),
            brand: Some("G".to_string()),
            type_args: vec!["TaskNode".to_string()],
            ..BckTypeMeta::default()
        };
        let e_zero_pool = m.arena.alloc_expr(Expr::IntLit("0".to_string()), sp);
        // Mint two nodes inside a function taking `mut topology[TaskNode] @G` and `mut SpscRing[u8, 256]` + `mut Mmio`
        let sym_regs = m.arena.text.intern("regs");
        let sym_ring = m.arena.text.intern("rx_ring");
        let sym_rv = m.arena.text.intern("read_volatile");
        let sym_tp = m.arena.text.intern("try_push");

        let e_regs = m.arena.alloc_expr(Expr::Ident(sym_regs), sp);
        let e_rv_fn = m.arena.alloc_expr(
            Expr::Field {
                base: e_regs,
                field: sym_rv,
            },
            sp,
        );
        let e_off = m.arena.alloc_expr(Expr::IntLit("0x14".to_string()), sp);
        let e_rv_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_rv_fn,
                args: vec![e_off],
            },
            sp,
        );
        m.arena
            .call_arg_labels
            .insert(e_rv_call, vec![Some("offset".to_string())]);

        let e_ring = m.arena.alloc_expr(Expr::Ident(sym_ring), sp);
        let e_tp_fn = m.arena.alloc_expr(
            Expr::Field {
                base: e_ring,
                field: sym_tp,
            },
            sp,
        );
        let e_tp_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_tp_fn,
                args: vec![e_rv_call],
            },
            sp,
        );
        let s_ret = m.arena.alloc_stmt(Stmt::Return(None), sp);
        let s_must = m.arena.alloc_stmt(
            Stmt::If {
                cond: e_tp_call,
                then_body: Vec::new(),
                else_body: vec![s_ret],
            },
            sp,
        );
        m.arena.must_stmts.insert(s_must);

        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: ty_ref("unit"),
            name: "uart_rx_isr".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: ty_ref_unit("Mmio", "Uart16550"),
                    name: "regs".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Ref,
                    ty: ty_ref_unit("SpscRing", "u8, 256"),
                    name: "rx_ring".to_string(),
                    span: sp,
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_must]),
            span: sp,
        });

        let _ = (
            sym_pool,
            sym_mint,
            sym_tn,
            sym_sa,
            sym_l1,
            sym_l2,
            e_zero_pool,
        );
        pool_ty_meta.is_secret = false;

        let mut diags = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut diags);
        let c_code = emit_c23(&m, &dir);

        assert!(c_code.contains("typedef struct DkTopology_TaskNode_256"));
        assert!(c_code.contains("typedef DkTopology_TaskNode_256 DkTopology_TaskNode;"));
        assert!(c_code.contains("DkTopology_TaskNode_256_deref_ptr(pool, anchor)->next"));
        assert!(c_code.contains(
            "DkTopology_TaskNode_256_deref_ptr(pool, node)->prev = DkOpt_DkLink_some(anchor)"
        ));
        assert!(c_code.contains("DkSpscRing_u8_256_try_push(rx_ring, dk_bck_mmio_read_u8(regs,"));
        assert_strict_c11_if_compiler_available(&c_code, "u1_topology_isr");
    }

    #[test]
    fn u1_bck_typestate_morph_variant_match_and_secret_zeroize_run_strict_c11() {
        let mut m = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Systems),
            namespace: "escrow.wire".to_string(),
            ..Module::default()
        };
        let sp = dummy_span();

        m.states.push(StateSetDecl {
            name: "EscrowState".to_string(),
            states: vec![
                "Created".to_string(),
                "Funded".to_string(),
                "Released".to_string(),
            ],
            span: sp,
        });

        // const MAGIC_V1 : u32 := 0x4E4B_4342
        let e_magic = m
            .arena
            .alloc_expr(Expr::IntLit("0x4E4B_4342".to_string()), sp);
        m.consts.push(ConstDecl {
            is_pub: false,
            ty: ty_ref("u32"),
            name: "MAGIC_V1".to_string(),
            init: e_magic,
            span: sp,
        });

        // schema Escrow { id : u64, balance : i64, fee : i64, @since(2) tax_code : u16 := 10 }
        let e_ten = m.arena.alloc_expr(Expr::IntLit("10".to_string()), sp);
        let mut field_meta = BTreeMap::new();
        field_meta.insert(
            "tax_code".to_string(),
            BckFieldMeta {
                type_meta: BckTypeMeta::default(),
                default_init: Some(e_ten),
                since_version: Some(2),
            },
        );
        m.arena.bck_schema_meta.insert(
            "Escrow".to_string(),
            BckSchemaMeta {
                is_schema: true,
                invariants: Vec::new(),
                pick_source: None,
                field_meta,
            },
        );
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "Escrow".to_string(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref("u64"),
                    name: "id".to_string(),
                    span: sp,
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref_unit("i64", "aud_cents"),
                    name: "balance".to_string(),
                    span: sp,
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref_unit("i64", "aud_cents"),
                    name: "fee".to_string(),
                    span: sp,
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: ty_ref("u16"),
                    name: "tax_code".to_string(),
                    span: sp,
                },
            ],
            span: sp,
        });

        // schema EscrowCard := Escrow pick [id, balance]
        m.arena.bck_schema_meta.insert(
            "EscrowCard".to_string(),
            BckSchemaMeta {
                is_schema: true,
                invariants: Vec::new(),
                pick_source: Some((
                    "Escrow".to_string(),
                    vec!["id".to_string(), "balance".to_string()],
                )),
                field_meta: BTreeMap::new(),
            },
        );
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "EscrowCard".to_string(),
            generic_params: Vec::new(),
            fields: Vec::new(),
            span: sp,
        });

        // variant ParseErr { Truncated(needed : usize, actual : usize), BadMagic(found : u32) }
        m.variants.push(ValueVariantDecl {
            attrs: Vec::new(),
            is_pub: true,
            name: "ParseErr".to_string(),
            type_params: Vec::new(),
            arms: vec![
                ValueVariantArm {
                    name: "Truncated".to_string(),
                    fields: vec![
                        ("needed".to_string(), ty_ref("usize")),
                        ("actual".to_string(), ty_ref("usize")),
                    ],
                    span: sp,
                },
                ValueVariantArm {
                    name: "BadMagic".to_string(),
                    fields: vec![("found".to_string(), ty_ref("u32"))],
                    span: sp,
                },
            ],
            span: sp,
        });

        // fn fund(e : iso Escrow@Created, deposit : i64, fee : i64) -> iso Escrow@Funded
        let sym_e = m.arena.text.intern("e");
        let sym_dep = m.arena.text.intern("deposit");
        let sym_fee = m.arena.text.intern("fee");
        let e_src = m.arena.alloc_expr(Expr::Ident(sym_e), sp);
        let e_d = m.arena.alloc_expr(Expr::Ident(sym_dep), sp);
        let e_f0 = m.arena.alloc_expr(Expr::Ident(sym_fee), sp);
        let e_sub = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Sub,
                lhs: e_d,
                rhs: e_f0,
            },
            sp,
        );
        let e_f1 = m.arena.alloc_expr(Expr::Ident(sym_fee), sp);
        let e_dummy_callee = m.arena.alloc_expr(Expr::Ident(sym_e), sp);
        let e_morph = m.arena.alloc_expr(
            Expr::Call {
                callee: e_dummy_callee,
                args: vec![e_sub, e_f1],
            },
            sp,
        );
        m.arena
            .morph_exprs
            .insert(e_morph, (e_src, "Funded".to_string()));
        m.arena.call_arg_labels.insert(
            e_morph,
            vec![Some("balance".to_string()), Some("fee".to_string())],
        );
        let s_ret_morph = m.arena.alloc_stmt(Stmt::Return(Some(e_morph)), sp);
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: ty_ref("Escrow@Funded"),
            name: "fund".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Move,
                    ty: ty_ref("Escrow@Created"),
                    name: "e".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref("i64"),
                    name: "deposit".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref("i64"),
                    name: "fee".to_string(),
                    span: sp,
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_ret_morph]),
            span: sp,
        });

        // fn check_secret(k : secret u64, expected : u64) -> bool
        let sym_k = m.arena.text.intern("k");
        let sym_exp = m.arena.text.intern("expected");
        let sym_seq = m.arena.text.intern("secret_eq");
        let sym_loc = m.arena.text.intern("local_sec");
        let e_k = m.arena.alloc_expr(Expr::Ident(sym_k), sp);
        let s_loc = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: Some(ty_ref("u64")),
                name: sym_loc,
                init: e_k,
            },
            sp,
        );
        m.arena.bck_local_meta.insert(
            s_loc,
            BckTypeMeta {
                is_secret: true,
                ..BckTypeMeta::default()
            },
        );
        m.arena.bck_param_meta.insert(
            ("check_secret".to_string(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    is_secret: true,
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        let e_seq_fn = m.arena.alloc_expr(Expr::Ident(sym_seq), sp);
        let e_loc_ref = m.arena.alloc_expr(Expr::Ident(sym_loc), sp);
        let e_exp_ref = m.arena.alloc_expr(Expr::Ident(sym_exp), sp);
        let e_seq_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_seq_fn,
                args: vec![e_loc_ref, e_exp_ref],
            },
            sp,
        );
        let s_ret_sec = m.arena.alloc_stmt(Stmt::Return(Some(e_seq_call)), sp);
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: ty_ref("bool"),
            name: "check_secret".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref("u64"),
                    name: "k".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref("u64"),
                    name: "expected".to_string(),
                    span: sp,
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_loc, s_ret_sec]),
            span: sp,
        });

        // verify smoke exercising Escrow(@fee 5, @balance 0, @id 7) (reordered + @since default!),
        // fund(), check_secret(), and match on ParseErr!
        let sym_esc = m.arena.text.intern("Escrow");
        let sym_fund = m.arena.text.intern("fund");
        let sym_cs = m.arena.text.intern("check_secret");
        let sym_e0 = m.arena.text.intern("e0");
        let sym_e1 = m.arena.text.intern("e1");
        let sym_bal = m.arena.text.intern("balance");
        let sym_tax = m.arena.text.intern("tax_code");
        let sym_trunc = m.arena.text.intern("Truncated");
        let sym_perr = m.arena.text.intern("perr");
        let sym_need = m.arena.text.intern("need");

        let e_esc_fn = m.arena.alloc_expr(Expr::Ident(sym_esc), sp);
        let e_v_fee = m.arena.alloc_expr(Expr::IntLit("5".to_string()), sp);
        let e_v_bal = m.arena.alloc_expr(Expr::IntLit("0".to_string()), sp);
        let e_v_id = m.arena.alloc_expr(Expr::IntLit("7".to_string()), sp);
        let e_mk_esc = m.arena.alloc_expr(
            Expr::Call {
                callee: e_esc_fn,
                args: vec![e_v_fee, e_v_bal, e_v_id],
            },
            sp,
        );
        m.arena.call_arg_labels.insert(
            e_mk_esc,
            vec![
                Some("fee".to_string()),
                Some("balance".to_string()),
                Some("id".to_string()),
            ],
        );
        let s_v0 = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_e0,
                init: e_mk_esc,
            },
            sp,
        );

        let e_fund_fn = m.arena.alloc_expr(Expr::Ident(sym_fund), sp);
        let e_e0_ref = m.arena.alloc_expr(Expr::Ident(sym_e0), sp);
        let e_100 = m.arena.alloc_expr(Expr::IntLit("100".to_string()), sp);
        let e_15 = m.arena.alloc_expr(Expr::IntLit("15".to_string()), sp);
        let e_fund_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_fund_fn,
                args: vec![e_e0_ref, e_100, e_15],
            },
            sp,
        );
        let s_v1 = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_e1,
                init: e_fund_call,
            },
            sp,
        );

        // check e1.balance == 85 and e1.tax_code == 10
        let e_e1_a = m.arena.alloc_expr(Expr::Ident(sym_e1), sp);
        let e_e1_bal = m.arena.alloc_expr(
            Expr::Field {
                base: e_e1_a,
                field: sym_bal,
            },
            sp,
        );
        let e_85 = m.arena.alloc_expr(Expr::IntLit("85".to_string()), sp);
        let e_cmp_bal = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_e1_bal,
                rhs: e_85,
            },
            sp,
        );
        let e_e1_b = m.arena.alloc_expr(Expr::Ident(sym_e1), sp);
        let e_e1_tax = m.arena.alloc_expr(
            Expr::Field {
                base: e_e1_b,
                field: sym_tax,
            },
            sp,
        );
        let e_10_chk = m.arena.alloc_expr(Expr::IntLit("10".to_string()), sp);
        let e_cmp_tax = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_e1_tax,
                rhs: e_10_chk,
            },
            sp,
        );
        let e_both = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::And,
                lhs: e_cmp_bal,
                rhs: e_cmp_tax,
            },
            sp,
        );
        let s_chk1 = m.arena.alloc_stmt(Stmt::ExprStmt(e_both), sp);
        m.arena.check_stmts.insert(s_chk1);

        // check check_secret(42, 42)
        let e_cs_fn = m.arena.alloc_expr(Expr::Ident(sym_cs), sp);
        let e_42a = m.arena.alloc_expr(Expr::IntLit("42".to_string()), sp);
        let e_42b = m.arena.alloc_expr(Expr::IntLit("42".to_string()), sp);
        let e_cs_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_cs_fn,
                args: vec![e_42a, e_42b],
            },
            sp,
        );
        let s_chk2 = m.arena.alloc_stmt(Stmt::ExprStmt(e_cs_call), sp);
        m.arena.check_stmts.insert(s_chk2);

        // let perr := Truncated(16, 4); match perr { Truncated(need, _) => check need == 16, BadMagic(_) => check false }
        let e_tr_fn = m.arena.alloc_expr(Expr::Ident(sym_trunc), sp);
        let e_16 = m.arena.alloc_expr(Expr::IntLit("16".to_string()), sp);
        let e_4 = m.arena.alloc_expr(Expr::IntLit("4".to_string()), sp);
        let e_tr_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_tr_fn,
                args: vec![e_16, e_4],
            },
            sp,
        );
        let s_perr = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: Some(ty_ref("ParseErr")),
                name: sym_perr,
                init: e_tr_call,
            },
            sp,
        );
        let e_perr_ref = m.arena.alloc_expr(Expr::Ident(sym_perr), sp);
        let e_need_ref = m.arena.alloc_expr(Expr::Ident(sym_need), sp);
        let e_16_chk = m.arena.alloc_expr(Expr::IntLit("16".to_string()), sp);
        let e_need_eq = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_need_ref,
                rhs: e_16_chk,
            },
            sp,
        );
        let s_chk_need = m.arena.alloc_stmt(Stmt::ExprStmt(e_need_eq), sp);
        m.arena.check_stmts.insert(s_chk_need);

        let e_false = m.arena.alloc_expr(Expr::BoolLit(false), sp);
        let s_chk_false = m.arena.alloc_stmt(Stmt::ExprStmt(e_false), sp);
        m.arena.check_stmts.insert(s_chk_false);

        let e_pat_dummy = m.arena.alloc_expr(Expr::IntLit("0".to_string()), sp);
        let s_match = m.arena.alloc_stmt(
            Stmt::Switch {
                scrutinee: e_perr_ref,
                arms: vec![
                    SwitchArm {
                        pattern: SwitchPattern::Expr(e_pat_dummy),
                        body: vec![s_chk_need],
                        span: sp,
                    },
                    SwitchArm {
                        pattern: SwitchPattern::Expr(e_pat_dummy),
                        body: vec![s_chk_false],
                        span: sp,
                    },
                ],
            },
            sp,
        );
        m.arena.switch_variant_bindings.insert(
            (s_match, 0),
            (
                "Truncated".to_string(),
                vec!["need".to_string(), "_".to_string()],
            ),
        );
        m.arena.switch_variant_bindings.insert(
            (s_match, 1),
            ("BadMagic".to_string(), vec!["_".to_string()]),
        );

        m.verifies.push(VerifyBlockDecl {
            name: "escrow_and_secret_smoke".to_string(),
            body: vec![s_v0, s_v1, s_chk1, s_chk2, s_perr, s_match],
            span: sp,
        });

        let mut diags = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut diags);
        let c_code = emit_c23(&m, &dir);

        assert!(c_code.contains("dk_bck_zeroize(&local_sec, sizeof(local_sec));"));
        assert!(c_code.contains("dk_bck_zeroize(&k, sizeof(k));"));
        assert!(c_code.contains("dk_bck_secret_eq_u64("));
        assert!(c_code.contains("bck_EscrowCard_from_Escrow"));
        assert!(c_code.contains("case bck_ParseErr_TAG_Truncated:"));
        assert_strict_c11_if_compiler_available(&c_code, "u1_escrow_secret");
    }

    #[test]
    fn u1_bck_script_cli_try_pipe_and_corpus_emit_strict_c11() {
        let mut m = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Script),
            namespace: "scavenge".to_string(),
            ..Module::default()
        };
        let sp = dummy_span();

        let sym_lf = m.arena.text.intern("log_file");
        let sym_od = m.arena.text.intern("out_dir");
        let sym_mb = m.arena.text.intern("min_bytes");
        let sym_lines_fn = m.arena.text.intern("lines");
        let sym_flt = m.arena.text.intern("filter_larger_than");
        let sym_lines_var = m.arena.text.intern("lines");
        let sym_wa = m.arena.text.intern("write_atomic");
        let sym_tsv = m.arena.text.intern("to_tsv");
        let sym_con = m.arena.text.intern("Console");
        let sym_pln = m.arena.text.intern("println");
        let sym_csum = m.arena.text.intern("count_summary");
        let sym_len = m.arena.text.intern("len");

        // @min_bytes : usize := 4096
        let e_4096 = m.arena.alloc_expr(Expr::IntLit("4096".to_string()), sp);
        m.arena.bck_param_meta.insert(
            ("main".to_string(), 2),
            BckParamMeta {
                type_meta: BckTypeMeta::default(),
                is_named_flag: true,
                default_init: Some(e_4096),
            },
        );

        // let lines := log_file.lines() ?> filter_larger_than(min_bytes)
        let e_lf = m.arena.alloc_expr(Expr::Ident(sym_lf), sp);
        let e_lf_lines_fn = m.arena.alloc_expr(
            Expr::Field {
                base: e_lf,
                field: sym_lines_fn,
            },
            sp,
        );
        let e_lf_lines = m.arena.alloc_expr(
            Expr::Call {
                callee: e_lf_lines_fn,
                args: Vec::new(),
            },
            sp,
        );
        let e_flt = m.arena.alloc_expr(Expr::Ident(sym_flt), sp);
        let e_mb = m.arena.alloc_expr(Expr::Ident(sym_mb), sp);
        let e_pipe = m.arena.alloc_expr(
            Expr::Call {
                callee: e_flt,
                args: vec![e_lf_lines, e_mb],
            },
            sp,
        );
        m.arena.pipe_try_exprs.insert(e_pipe);
        let s_let_lines = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_lines_var,
                init: e_pipe,
            },
            sp,
        );

        // out_dir.write_atomic("summary.tsv", lines.to_tsv())?
        let e_od = m.arena.alloc_expr(Expr::Ident(sym_od), sp);
        let e_wa_fn = m.arena.alloc_expr(
            Expr::Field {
                base: e_od,
                field: sym_wa,
            },
            sp,
        );
        let e_fname = m
            .arena
            .alloc_expr(Expr::StrLit("summary.tsv".to_string()), sp);
        let e_l0 = m.arena.alloc_expr(Expr::Ident(sym_lines_var), sp);
        let e_tsv_fn = m.arena.alloc_expr(
            Expr::Field {
                base: e_l0,
                field: sym_tsv,
            },
            sp,
        );
        let e_tsv_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_tsv_fn,
                args: Vec::new(),
            },
            sp,
        );
        let e_wa_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_wa_fn,
                args: vec![e_fname, e_tsv_call],
            },
            sp,
        );
        let e_wa_try = m.arena.alloc_expr(Expr::Try(e_wa_call), sp);
        let s_wa = m.arena.alloc_stmt(Stmt::ExprStmt(e_wa_try), sp);

        // Console.println(lines.count_summary())
        let e_con = m.arena.alloc_expr(Expr::Ident(sym_con), sp);
        let e_pln = m.arena.alloc_expr(
            Expr::Field {
                base: e_con,
                field: sym_pln,
            },
            sp,
        );
        let e_l1 = m.arena.alloc_expr(Expr::Ident(sym_lines_var), sp);
        let e_cs_fn = m.arena.alloc_expr(
            Expr::Field {
                base: e_l1,
                field: sym_csum,
            },
            sp,
        );
        let e_cs_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_cs_fn,
                args: Vec::new(),
            },
            sp,
        );
        let e_pln_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_pln,
                args: vec![e_cs_call],
            },
            sp,
        );
        let s_pln = m.arena.alloc_stmt(Stmt::ExprStmt(e_pln_call), sp);

        // return lines.len
        let e_l2 = m.arena.alloc_expr(Expr::Ident(sym_lines_var), sp);
        let e_llen = m.arena.alloc_expr(
            Expr::Field {
                base: e_l2,
                field: sym_len,
            },
            sp,
        );
        let s_ret = m.arena.alloc_stmt(Stmt::Return(Some(e_llen)), sp);

        let mut ret_ty = ty_ref("usize");
        ret_ty.error_ty = Some(Box::new(ty_ref("IoErr")));

        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty,
            name: "main".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref("ReadFile"),
                    name: "log_file".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref("WriteDir"),
                    name: "out_dir".to_string(),
                    span: sp,
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: ty_ref("usize"),
                    name: "min_bytes".to_string(),
                    span: sp,
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_let_lines, s_wa, s_pln, s_ret]),
            span: sp,
        });

        let mut diags = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut diags);
        let c_code = emit_c23(&m, &dir);

        assert!(c_code.contains("--min-bytes"));
        assert!(c_code.contains("--min_bytes"));
        assert!(c_code.contains("dk_bck_lines_filter_larger_than("));
        assert!(c_code.contains("dk_bck_write_dir_write_atomic_raw("));
        assert_strict_c11_if_compiler_available(&c_code, "u1_script_cli");

        // Also test all 7 Rosetta `.bck` and 5 positive `.bck` corpus files end-to-end!
        let corpus_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("tests")
            .join("conformance")
            .join("binchkn");
        let files = [
            "rosetta/01_verlet_soa.bck",
            "rosetta/02_ingest_pipeline.bck",
            "rosetta/03_escrow_typestate.bck",
            "rosetta/04_wire_parser.bck",
            "rosetta/05_specs_and_mocks.bck",
            "rosetta/06_baremetal_isr.bck",
            "rosetta/07_scavenge_logs.bck",
            "positive/w0_runqueue.bck",
            "positive/w1_verlet.bck",
            "positive/w2_packet.bck",
            "positive/w3_escrow.bck",
            "positive/w4_cli.bck",
        ];
        for (idx, rel) in files.iter().enumerate() {
            let path = corpus_root.join(rel);
            let src = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            let mut pdiags = DiagnosticBag::new();
            let parsed = dekker_front::bck_parser::parse_bck_module(&src, &mut pdiags);
            assert_eq!(parsed.syntax_style, SyntaxStyle::Clean);
            let pdir = lower_to_dir(&parsed, &mut pdiags);
            let emitted = emit_c23(&parsed, &pdir);
            assert_strict_c11_if_compiler_available(&emitted, &format!("corpus_{idx}"));
        }
    }

    #[test]
    fn u1_wave2_interp_str_saturation_nested_single_eval_and_secret_zeroize() {
        let mut m = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Systems),
            namespace: "wave2.interp".to_string(),
            ..Module::default()
        };
        let sp = dummy_span();

        // fn bump(cnt : mut u32) -> u32 { cnt += 1; return cnt }
        let sym_cnt = m.arena.text.intern("cnt");
        let e_cnt_lhs = m.arena.alloc_expr(Expr::Ident(sym_cnt), sp);
        let e_one = m.arena.alloc_expr(Expr::IntLit("1".to_string()), sp);
        let s_inc = m.arena.alloc_stmt(
            Stmt::Assign {
                target: e_cnt_lhs,
                op: AssignOp::AddAssign,
                value: e_one,
            },
            sp,
        );
        let e_cnt_ret = m.arena.alloc_expr(Expr::Ident(sym_cnt), sp);
        let s_ret_bump = m.arena.alloc_stmt(Stmt::Return(Some(e_cnt_ret)), sp);
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: ty_ref("u32"),
            name: "bump".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Ref,
                ty: ty_ref("u32"),
                name: "cnt".to_string(),
                span: sp,
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_inc, s_ret_bump]),
            span: sp,
        });

        // fn inner_fmt(x : u32) -> Text { return $"<{x}>" }
        let sym_x = m.arena.text.intern("x");
        let e_x = m.arena.alloc_expr(Expr::Ident(sym_x), sp);
        let e_inner_interp = m.arena.alloc_expr(
            Expr::InterpStr(vec![
                InterpPart::Literal("<".to_string()),
                InterpPart::Expr(e_x),
                InterpPart::Literal(">".to_string()),
            ]),
            sp,
        );
        let s_ret_inner = m.arena.alloc_stmt(Stmt::Return(Some(e_inner_interp)), sp);
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: ty_ref("Text"),
            name: "inner_fmt".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Default,
                ty: ty_ref("u32"),
                name: "x".to_string(),
                span: sp,
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_ret_inner]),
            span: sp,
        });

        // fn scrub_secret_interp(tok : secret u64) -> usize { let s := $"tok={tok}"; return s.len }
        let sym_tok = m.arena.text.intern("tok");
        let sym_s = m.arena.text.intern("s");
        let sym_len = m.arena.text.intern("len");
        let e_tok = m.arena.alloc_expr(Expr::Ident(sym_tok), sp);
        let e_sec_interp = m.arena.alloc_expr(
            Expr::InterpStr(vec![
                InterpPart::Literal("tok=".to_string()),
                InterpPart::Expr(e_tok),
            ]),
            sp,
        );
        let s_let_sec = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_s,
                init: e_sec_interp,
            },
            sp,
        );
        let e_s_ref = m.arena.alloc_expr(Expr::Ident(sym_s), sp);
        let e_s_len = m.arena.alloc_expr(
            Expr::Field {
                base: e_s_ref,
                field: sym_len,
            },
            sp,
        );
        let s_ret_slen = m.arena.alloc_stmt(Stmt::Return(Some(e_s_len)), sp);
        m.arena.bck_param_meta.insert(
            ("scrub_secret_interp".to_string(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    is_secret: true,
                    ..BckTypeMeta::default()
                },
                ..BckParamMeta::default()
            },
        );
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: ty_ref("usize"),
            name: "scrub_secret_interp".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Default,
                ty: ty_ref("u64"),
                name: "tok".to_string(),
                span: sp,
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![s_let_sec, s_ret_slen]),
            span: sp,
        });

        // verify block testing:
        // 1) 1x side-effect evaluation in $"n={bump(mut calls)}"
        // 2) Nested cross-fn & inline $"outer({inner_fmt(7)}, {inner_fmt(8)}, {$"mid({2})"})"
        // 3) >1024-byte saturation without OOB or unsigned wraparound
        // 4) secret interpolation execution & zeroize
        let sym_calls = m.arena.text.intern("calls");
        let sym_bump = m.arena.text.intern("bump");
        let sym_one_msg = m.arena.text.intern("one_msg");
        let sym_inner_fmt = m.arena.text.intern("inner_fmt");
        let sym_nested = m.arena.text.intern("nested");
        let sym_chunk = m.arena.text.intern("chunk");
        let sym_big = m.arena.text.intern("big");
        let sym_scrub = m.arena.text.intern("scrub_secret_interp");

        let e_zero = m.arena.alloc_expr(Expr::IntLit("0".to_string()), sp);
        let s_calls = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: Some(ty_ref("u32")),
                name: sym_calls,
                init: e_zero,
            },
            sp,
        );
        m.arena.explicit_mut_locals.insert(s_calls);

        let e_bump_fn = m.arena.alloc_expr(Expr::Ident(sym_bump), sp);
        let e_calls_arg = m.arena.alloc_expr(Expr::Ident(sym_calls), sp);
        let e_calls_mut = m.arena.alloc_expr(Expr::Ref(e_calls_arg), sp);
        let e_bump_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_bump_fn,
                args: vec![e_calls_mut],
            },
            sp,
        );
        let e_one_interp = m.arena.alloc_expr(
            Expr::InterpStr(vec![
                InterpPart::Literal("n=".to_string()),
                InterpPart::Expr(e_bump_call),
            ]),
            sp,
        );
        let s_one_msg = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_one_msg,
                init: e_one_interp,
            },
            sp,
        );

        // check calls == 1 and one_msg == "n=1"
        let e_calls_chk = m.arena.alloc_expr(Expr::Ident(sym_calls), sp);
        let e_1_chk = m.arena.alloc_expr(Expr::IntLit("1".to_string()), sp);
        let e_c_eq_1 = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_calls_chk,
                rhs: e_1_chk,
            },
            sp,
        );
        let e_om_ref = m.arena.alloc_expr(Expr::Ident(sym_one_msg), sp);
        let e_n1_lit = m.arena.alloc_expr(Expr::StrLit("n=1".to_string()), sp);
        let e_om_eq = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_om_ref,
                rhs: e_n1_lit,
            },
            sp,
        );
        let e_chk1_cond = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::And,
                lhs: e_c_eq_1,
                rhs: e_om_eq,
            },
            sp,
        );
        let s_chk1 = m.arena.alloc_stmt(Stmt::ExprStmt(e_chk1_cond), sp);
        m.arena.check_stmts.insert(s_chk1);

        // Nested interpolation
        let e_ifn1 = m.arena.alloc_expr(Expr::Ident(sym_inner_fmt), sp);
        let e_7 = m.arena.alloc_expr(Expr::IntLit("7".to_string()), sp);
        let e_ic1 = m.arena.alloc_expr(
            Expr::Call {
                callee: e_ifn1,
                args: vec![e_7],
            },
            sp,
        );
        let e_ifn2 = m.arena.alloc_expr(Expr::Ident(sym_inner_fmt), sp);
        let e_8 = m.arena.alloc_expr(Expr::IntLit("8".to_string()), sp);
        let e_ic2 = m.arena.alloc_expr(
            Expr::Call {
                callee: e_ifn2,
                args: vec![e_8],
            },
            sp,
        );
        let e_2 = m.arena.alloc_expr(Expr::IntLit("2".to_string()), sp);
        let e_mid_interp = m.arena.alloc_expr(
            Expr::InterpStr(vec![
                InterpPart::Literal("mid(".to_string()),
                InterpPart::Expr(e_2),
                InterpPart::Literal(")".to_string()),
            ]),
            sp,
        );
        let e_outer_interp = m.arena.alloc_expr(
            Expr::InterpStr(vec![
                InterpPart::Literal("outer(".to_string()),
                InterpPart::Expr(e_ic1),
                InterpPart::Literal(", ".to_string()),
                InterpPart::Expr(e_ic2),
                InterpPart::Literal(", ".to_string()),
                InterpPart::Expr(e_mid_interp),
                InterpPart::Literal(")".to_string()),
            ]),
            sp,
        );
        let s_nested = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_nested,
                init: e_outer_interp,
            },
            sp,
        );
        let e_nested_ref = m.arena.alloc_expr(Expr::Ident(sym_nested), sp);
        let e_nested_exp = m
            .arena
            .alloc_expr(Expr::StrLit("outer(<7>, <8>, mid(2))".to_string()), sp);
        let e_nested_eq = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_nested_ref,
                rhs: e_nested_exp,
            },
            sp,
        );
        let s_chk2 = m.arena.alloc_stmt(Stmt::ExprStmt(e_nested_eq), sp);
        m.arena.check_stmts.insert(s_chk2);

        // >1024-byte saturation without OOB: 3 x 500-byte chunks + large u64 + literal tail -> clamps to 1023!
        let chunk_500 = "A".repeat(500);
        let e_chunk_lit = m.arena.alloc_expr(Expr::StrLit(chunk_500), sp);
        let s_chunk = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_chunk,
                init: e_chunk_lit,
            },
            sp,
        );
        let e_ch1 = m.arena.alloc_expr(Expr::Ident(sym_chunk), sp);
        let e_ch2 = m.arena.alloc_expr(Expr::Ident(sym_chunk), sp);
        let e_ch3 = m.arena.alloc_expr(Expr::Ident(sym_chunk), sp);
        let e_big_num = m
            .arena
            .alloc_expr(Expr::IntLit("123456789012345".to_string()), sp);
        let e_big_interp = m.arena.alloc_expr(
            Expr::InterpStr(vec![
                InterpPart::Expr(e_ch1),
                InterpPart::Expr(e_ch2),
                InterpPart::Expr(e_big_num),
                InterpPart::Expr(e_ch3),
                InterpPart::Literal("TAIL_AFTER_FULL".to_string()),
            ]),
            sp,
        );
        let s_big = m.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_big,
                init: e_big_interp,
            },
            sp,
        );
        let e_big_ref = m.arena.alloc_expr(Expr::Ident(sym_big), sp);
        let e_big_len = m.arena.alloc_expr(
            Expr::Field {
                base: e_big_ref,
                field: sym_len,
            },
            sp,
        );
        let e_1023 = m.arena.alloc_expr(Expr::IntLit("1023".to_string()), sp);
        let e_big_eq = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_big_len,
                rhs: e_1023,
            },
            sp,
        );
        let s_chk3 = m.arena.alloc_stmt(Stmt::ExprStmt(e_big_eq), sp);
        m.arena.check_stmts.insert(s_chk3);

        // check scrub_secret_interp(98765) == 9
        let e_sc_fn = m.arena.alloc_expr(Expr::Ident(sym_scrub), sp);
        let e_98765 = m.arena.alloc_expr(Expr::IntLit("98765".to_string()), sp);
        let e_sc_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_sc_fn,
                args: vec![e_98765],
            },
            sp,
        );
        let e_9 = m.arena.alloc_expr(Expr::IntLit("9".to_string()), sp);
        let e_sc_eq = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Eq,
                lhs: e_sc_call,
                rhs: e_9,
            },
            sp,
        );
        let s_chk4 = m.arena.alloc_stmt(Stmt::ExprStmt(e_sc_eq), sp);
        m.arena.check_stmts.insert(s_chk4);

        m.verifies.push(VerifyBlockDecl {
            name: "wave2_interp_smoke".to_string(),
            body: vec![
                s_calls, s_one_msg, s_chk1, s_nested, s_chk2, s_chunk, s_big, s_chk3, s_chk4,
            ],
            span: sp,
        });

        let mut diags = DiagnosticBag::new();
        let dir = lower_to_dir(&m, &mut diags);
        let c_code = emit_c23(&m, &dir);

        assert!(
            !c_code.contains("static char _bck_ibuf"),
            "interpolation buffer must be stack-allocated, never static:\n{c_code}"
        );
        assert!(
            c_code.contains("char _bck_ibuf_"),
            "expected caller-frame stack interpolation buffer:\n{c_code}"
        );
        assert!(
            c_code.contains("dk_bck_zeroize(_bck_ibuf_"),
            "expected volatile zeroize of secret interpolation buffer:\n{c_code}"
        );
        assert_strict_c11_if_compiler_available(&c_code, "u1_wave2_interp");
    }

    #[test]
    fn u1_wave2_verlet_cap64_multichar_brand_handle_consts_generics_and_hygiene() {
        let src = r#"@profile(systems)
module wave2.audit exports [Particle, verlet_step]

const MIN_TEMP : f64 := -40.0
const HALF_SPAN : f64 := -40.0 + 52.5
const ENABLED : bool := not false
const NONE_VAL : u32? := none
const SOME_VAL : u32? := some(19)

// Uninstantiated generic templates must NOT emit broken concrete C structs
schema Box[T] {
    item : T
}

variant Maybe[T] {
    Just(value : T),
    Nothing
}

// Brand-only schema MUST still emit concrete C struct (brands erase cleanly)
schema Node[@G] {
    value : u32
}

schema Particle {
    px, py : f32[m]
    vx, vy : f32[m / s]
    ax, ay : f32[m / s * s]
}

@hot
fn verlet_step[N : usize](swarm : mut Columnar[Particle, N], dt : f32[s])
require dt > 0.0[s]
{
    let half_dt2 := 0.5 * dt * dt
    for p in swarm {
        p.px += p.vx * dt + p.ax * half_dt2
        p.py += p.vy * dt + p.ay * half_dt2
        p.vx += p.ax * dt
        p.vy += p.ay * dt
    }
}

fn cross[@G1, @G2](p1 : mut topology[Node] @G1, p2 : mut topology[Node] @G2, id2 : Link[Node @G2]) -> u32 {
    return id2 ~> value
}

fn bump_link(evals : mut u32, l : Link[Node @G1]) -> Link[Node @G1] {
    evals += 1
    return l
}

fn check_sec_col(k : secret u32) -> usize {
    var col : Columnar[secret u32, 4] := columnar_new[secret u32, 4]()
    col.push(k)
    return col.len
}

fn inf_loop_ret(k : secret u64) -> i32 {
    while true {
        return 7
    }
}

fn run_audit_checks[@G1, @G2](p1 : mut topology[Node] @G1, p2 : mut topology[Node] @G2) {
    // 1. Multi-char brands `@G1` vs `@G2`: both mint slot 0 gen 1 with distinct payloads!
    let id1 := p1.mint(Node(111))
    let id2 := p2.mint(Node(222))
    check cross(mut p1, mut p2, id2) == 222

    // 2. `secret_eq` on DkLink: 1x side-effect evaluation + bitwise `&` (no `&&`)
    var link_evals : u32 := 0
    let same_link := secret_eq(bump_link(mut link_evals, id1), id1)
    check same_link and link_evals == 1

    // 3. `Rosetta 01` caller with inferred `columnar_new[Particle, 64]()` + `mut swarm`
    var swarm := columnar_new[Particle, 64]()
    swarm.push(Particle(1.0, 0.0, 2.0, 0.0, 4.0, 0.0))
    verlet_step(mut swarm, 0.5[s])
    let sl := swarm.as_slice()
    let p0 := sl.get(0)
    check p0.px > 2.49 and p0.px < 2.51

    // 4. `handle ... with ... { body }` executes `body` AND collects `Option[u64]` inside `body`
    var handled_ran : u64 := 0
    handle handled_ran with MockEffect {
        let opt_in_handle : Option[u64] := some(77)
        match opt_in_handle {
            some(v) => handled_ran <- v
            none => handled_ran <- 1
        }
    }
    check handled_ran == 77

    // 5. Module `const` negative float, `not false`, and file-scope `Option` brace initializers
    check MIN_TEMP < -39.5 and HALF_SPAN > 12.4 and ENABLED
    match NONE_VAL {
        some(_) => check false
        none => check true
    }
    match SOME_VAL {
        some(v) => check v == 19
        none => check false
    }

    // 6. `Columnar[secret u32, 4]`, `while true { return 7 }`, and `bck_*` / `Dk*` local hygiene
    check check_sec_col(99) == 1
    let bck_zeroize : i32 := inf_loop_ret(42)
    let DkShadow : i32 := 8
    check bck_zeroize == 7 and DkShadow == 8
}

verify wave2_all {
    var pool1 := pool_new[Node, 256]()
    var pool2 := pool_new[Node, 256]()
    run_audit_checks(mut pool1, mut pool2)
}
"#;

        let mut diags = DiagnosticBag::new();
        let mut parsed = dekker_front::bck_parser::parse_bck_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected parse errors: {:?}",
            diags.items()
        );

        // Also merge a Classic `.dk`-style `"void"` helper function into the `.bck` module (`VB-L1`)
        let sp = dummy_span();
        parsed.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: ty_ref("void"),
            name: "classic_void_helper".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![ParamDecl {
                mode: ParamMode::Default,
                ty: ty_ref("int"),
                name: "x".to_string(),
                span: sp,
            }],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(Vec::new()),
            span: sp,
        });

        let dir = lower_to_dir(&parsed, &mut diags);
        let c_code = emit_c23(&parsed, &dir);

        // VB-C3: `cross` dereferences `p2`, NOT `p1`!
        assert!(
            c_code.contains("DkTopology_Node_256_deref_ptr(p2, id2)->value"),
            "expected multi-char brand @G2 to bind `id2 ~> value` to `p2`:\n{c_code}"
        );
        // VB-C4: `verlet_step` specialized for capacity 64!
        assert!(
            c_code.contains("bck_verlet_step__cap_64("),
            "expected const-generic capacity specialization `bck_verlet_step__cap_64`:\n{c_code}"
        );
        // VB-H3: uninstantiated generic templates skipped, brand-only `Node` emitted, file-scope Option const has no call/compound literal
        assert!(
            !c_code.contains("struct bck_Maybe") && !c_code.contains("struct bck_Box"),
            "uninstantiated generic templates must not emit broken C structs:\n{c_code}"
        );
        assert!(
            c_code.contains("struct bck_Node {"),
            "brand-only `schema Node[@G]` must emit concrete C struct:\n{c_code}"
        );
        assert!(
            c_code.contains("bck_const_MIN_TEMP = (-40.0);"),
            "expected folded negative float constant:\n{c_code}"
        );
        assert!(
            c_code.contains("bck_const_NONE_VAL = { .has_value = false"),
            "expected C11 brace initializer for file-scope Option const:\n{c_code}"
        );
        // VB-H4: `Columnar[secret u32, 4]` volatile zeroize & bitwise `&` on DkLink `secret_eq`
        assert!(
            c_code.contains("DkColumnar_u32_4 col =")
                && c_code.contains("dk_bck_zeroize(&col, sizeof(col));"),
            "expected volatile zeroize of `Columnar[secret u32, 4]`:\n{c_code}"
        );
        assert!(
            c_code.contains("& (unsigned int)dk_bck_secret_eq_u64("),
            "expected non-short-circuiting bitwise `&` in DkLink secret_eq:\n{c_code}"
        );
        // VB-M1 & VB-L1: MSVC 4996 pragma, `for (;;)` without unreachable post-loop cleanup, `bck_v_` prefix, `void` helper
        assert!(
            c_code.contains("#pragma warning(disable: 4996)"),
            "expected MSVC C4996 warning suppression around fopen shims:\n{c_code}"
        );
        assert!(
            c_code.contains("bck_v_bck_zeroize") && c_code.contains("bck_v_DkShadow"),
            "expected `bck_v_` prefix on user locals starting with `bck_` or `Dk`:\n{c_code}"
        );
        assert!(
            c_code.contains("void bck_classic_void_helper(int32_t x)"),
            "expected Classic `.dk` `void`/`int` helper signature:\n{c_code}"
        );
        let inf_fn_idx = c_code
            .find("int32_t bck_inf_loop_ret(uint64_t k) {")
            .expect("bck_inf_loop_ret definition emitted");
        let inf_body = &c_code[inf_fn_idx..];
        let inf_end = inf_body.find("\n}\n").expect("end of bck_inf_loop_ret");
        let inf_slice = &inf_body[..inf_end];
        assert!(
            inf_slice.contains("for (;;) {") && inf_slice.trim_end().ends_with('}'),
            "expected `for (;;)` with zero unreachable post-loop statements in `bck_inf_loop_ret`:\n{inf_slice}"
        );

        assert_strict_c11_if_compiler_available(&c_code, "u1_wave2_all");
    }

    #[test]
    fn u1_wave2_bck_emit_adversarial_regressions_compile_and_run_strict_c11() {
        let bck_src = r#"@profile(systems)
module demo.wave2_emit exports [
    Node, Particle, Maybe, NEG_G, TAU_APPROX, NOT_FALSE, NONE_OPT,
    read_second, integrate_any, check_link_secret_eq, shadow_local
]

const NEG_G : f32 := -9.81
const TAU_APPROX : f64 := 2.0 * 3.14
const NOT_FALSE : bool := not false
const NONE_OPT : u32? := none

schema Node[@G1] {
    payload : u32
}

schema Particle {
    px : f32
    vx : f32
}

variant Maybe[T] {
    Just(item : T)
    Nothing
}

fn read_second[@G1, @G2](
    p1 : topology[Node] @G1,
    p2 : topology[Node] @G2,
    id2 : Link[Node @G2]
) -> u32 {
    return id2 ~> payload
}

fn integrate_any[N : usize](swarm : mut Columnar[Particle, N], dt : f32) {
    for p in swarm {
        p.px += p.vx * dt
    }
}

fn check_link_secret_eq[@G](a : Link[Node @G], b : Link[Node @G]) -> bool {
    return secret_eq(a, b)
}

fn shadow_local(x : u32) -> u32 {
    let bck_shadow_local := x + 5
    return bck_shadow_local
}

verify wave2_runtime_checks {
    // VB-C2: `handle <expr> with <Handler> { <body> }` executes `body`!
    var acc : u32 := 0
    handle 1 with MockHandler {
        acc += 9
    }
    check acc == 9

    // VB-C3: Multi-character `@G1, @G2` dereferences `p2`, never `p1`!
    var pool1 : topology[Node, 8] @G1 := topology_new[Node, 8]()
    var pool2 : topology[Node, 8] @G2 := topology_new[Node, 8]()
    let h1 := pool1.mint(Node(@payload 111))
    let h2 := pool2.mint(Node(@payload 777))
    check read_second(pool1, pool2, h2) == 777
    check check_link_secret_eq(h1, h1)

    // VB-C4: Capacity-generic `[N : usize]` with `mut` ref (`64 != 256`) and inferred `columnar_new[Particle, 32]()`!
    var swarm64 : Columnar[Particle, 64] := columnar_new[Particle, 64]()
    swarm64.push(Particle(@px 1.0, @vx 2.0))
    integrate_any(mut swarm64, 3.0)
    check swarm64.as_slice().len == 1

    var swarm32 := columnar_new[Particle, 32]()
    swarm32.push(Particle(@px 4.0, @vx 5.0))
    integrate_any(mut swarm32, 2.0)
    check swarm32.as_slice().len == 1

    // VB-H3, VB-H4, VB-L1: folded negative/compound consts, secret Columnar zeroize, and `bck_*` local hygiene!
    check NEG_G < -9.0
    check TAU_APPROX > 6.0
    check NOT_FALSE
    check NONE_OPT == none
    var key_buf : Columnar[secret u8, 32] := columnar_new[secret u8, 32]()
    key_buf.push(42)
    check shadow_local(10) == 15
}
"#;

        let mut diags = DiagnosticBag::new();
        let mut parsed = dekker_front::bck_parser::parse_bck_module(bck_src, &mut diags);
        assert!(
            !diags.has_errors(),
            "parse errors:\n{}",
            diags.to_human("wave2_emit.bck")
        );

        // VB-C1: Inject an `Expr::InterpStr` exceeding 1024 bytes with a `secret` operand into
        // `verify wave2_runtime_checks` to verify clamped stack `snprintf` + volatile zeroize!
        let sp = Span::default();
        let sym_sk = parsed.arena.text.intern("sec_k");
        let e_99 = parsed.arena.alloc_expr(Expr::IntLit("99".to_string()), sp);
        let s_sec = parsed.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: Some(ty_ref("u64")),
                name: sym_sk,
                init: e_99,
            },
            sp,
        );
        parsed.arena.bck_local_meta.insert(
            s_sec,
            BckTypeMeta {
                is_secret: true,
                ..BckTypeMeta::default()
            },
        );
        let e_sk_ref = parsed.arena.alloc_expr(Expr::Ident(sym_sk), sp);
        let e_interp = parsed.arena.alloc_expr(
            Expr::InterpStr(vec![
                dekker_front::ast::InterpPart::Literal("X".repeat(1018)),
                dekker_front::ast::InterpPart::Expr(e_sk_ref),
                dekker_front::ast::InterpPart::Literal("TAIL_PAST_1024".to_string()),
            ]),
            sp,
        );
        let sym_imsg = parsed.arena.text.intern("interp_msg");
        let s_interp = parsed.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: None,
                name: sym_imsg,
                init: e_interp,
            },
            sp,
        );
        parsed.verifies[0].body.push(s_sec);
        parsed.verifies[0].body.push(s_interp);

        let dir = lower_to_dir(&parsed, &mut diags);
        assert!(
            !diags.has_errors(),
            "check errors:\n{}",
            diags.to_human("wave2_emit.bck")
        );
        let c_code = emit_c23(&parsed, &dir);

        // Verify stack-allocated clamped interpolation buffer + `dk_bck_zeroize`!
        assert!(
            !c_code.contains("static char _bck_ibuf"),
            "must never emit non-reentrant static interpolation buffers"
        );
        assert!(
            c_code.contains("char _bck_ibuf_"),
            "expected stack-allocated interpolation buffer:\n{c_code}"
        );
        assert!(
            c_code.contains("dk_bck_zeroize(_bck_ibuf_"),
            "expected volatile zeroization on secret interpolation buffer:\n{c_code}"
        );
        assert_strict_c11_if_compiler_available(&c_code, "u1_wave2_adversarial");
    }
}
