#![forbid(unsafe_code)]

//! SMT-assisted concolic fuzzer (`dekker0 fuzz --guided`, `P3.5` — `F15`).
//!
//! Combines deterministic concrete execution with symbolic `QF_BV` path-constraint
//! collection and SAGE-style generational path negation powered by `dekker-smt`'s
//! built-in zero-dependency SMT-LIB2 solver (`interpret_smt2_limited`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as FmtWrite;

use dekker_dir::refinement::{effective_refinement_predicates, unwrap_alias_type_ref};
use dekker_dir::wire::{WireEndian, WireFieldKind, WireLayout};
use dekker_dir::DirModule;
use dekker_front::ast::{
    AssignOp, AstArena, BinaryOp, ContractKind, Expr, ExprId, FnBody, FnDecl, Module, ParamDecl,
    PatternKind, Stmt, StmtId, SwitchPattern, SyntaxStyle, TypeRef, UnaryOp,
};
use dekker_front::diag::{json_escape, DiagnosticBag};
use dekker_front::parser::parse_standalone_expr;

use crate::solver::bv_lia::SmtAnswer;

const MAX_SYM_BYTES: usize = 128;
const MAX_SYM_EXPR_LEN: usize = 4_096;
const MAX_CALL_DEPTH: usize = 16;
const DEFAULT_MAX_SLICE_LEN: usize = 256;
const HARD_MAX_SLICE_LEN: usize = 1_024;

#[derive(Debug, Clone)]
pub struct GuidedFuzzConfig {
    pub target_fn: Option<String>,
    pub max_seeds: usize,
    pub rng_seed: u64,
    pub max_steps: usize,
    pub max_solver_ms: Option<u32>,
}

impl Default for GuidedFuzzConfig {
    fn default() -> Self {
        Self {
            target_fn: None,
            max_seeds: 64,
            rng_seed: 0xDECC_E200_2027_F015,
            max_steps: 4_096,
            max_solver_ms: Some(1_000),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzFinding {
    pub function: String,
    pub kind: String,
    pub message: String,
    pub inputs: BTreeMap<String, String>,
    pub repro_snippet: String,
}

#[derive(Debug, Clone, Default)]
pub struct GuidedFuzzReport {
    pub targets_fuzzed: Vec<String>,
    pub seeds_executed: usize,
    pub branches_covered: usize,
    pub smt_flips_solved: usize,
    pub findings: Vec<FuzzFinding>,
}

impl GuidedFuzzReport {
    pub fn to_human(&self, target: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "=== Dekker Guided Concolic Fuzz Report (`{target}`) ==="
        );
        let _ = writeln!(
            out,
            "Targets: {} | Seeds: {} | Branches: {} | SMT Flips: {} | Findings: {}",
            self.targets_fuzzed.len(),
            self.seeds_executed,
            self.branches_covered,
            self.smt_flips_solved,
            self.findings.len()
        );
        if !self.targets_fuzzed.is_empty() {
            let _ = writeln!(out, "Fuzzed functions: {}", self.targets_fuzzed.join(", "));
        }
        for (idx, finding) in self.findings.iter().enumerate() {
            let _ = writeln!(
                out,
                "\n[FINDING-{:02}] [{}] {}: {}",
                idx + 1,
                finding.kind,
                finding.function,
                finding.message
            );
            if !finding.inputs.is_empty() {
                let args: Vec<String> = finding
                    .inputs
                    .iter()
                    .map(|(k, v)| format!("{k} = {v}"))
                    .collect();
                let _ = writeln!(out, "  witness: {}", args.join(", "));
            }
            if !finding.repro_snippet.is_empty() {
                let _ = writeln!(
                    out,
                    "  repro:\n    {}",
                    finding.repro_snippet.replace('\n', "\n    ")
                );
            }
        }
        out
    }

    pub fn to_json(&self, target: &str) -> String {
        let mut out = String::new();
        out.push_str("{\n");
        let _ = writeln!(out, "  \"target\": \"{}\",", json_escape(target));
        let _ = writeln!(out, "  \"targets\": {},", self.targets_fuzzed.len());
        out.push_str("  \"targets_fuzzed\": [");
        for (idx, name) in self.targets_fuzzed.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            let _ = write!(out, "\"{}\"", json_escape(name));
        }
        out.push_str("],\n");
        let _ = writeln!(out, "  \"seeds_executed\": {},", self.seeds_executed);
        let _ = writeln!(out, "  \"branches_covered\": {},", self.branches_covered);
        let _ = writeln!(out, "  \"smt_flips_solved\": {},", self.smt_flips_solved);
        out.push_str("  \"findings\": [");
        if !self.findings.is_empty() {
            out.push('\n');
        }
        for (idx, finding) in self.findings.iter().enumerate() {
            out.push_str("    {\n");
            let _ = writeln!(
                out,
                "      \"function\": \"{}\",",
                json_escape(&finding.function)
            );
            let _ = writeln!(out, "      \"kind\": \"{}\",", json_escape(&finding.kind));
            let _ = writeln!(
                out,
                "      \"message\": \"{}\",",
                json_escape(&finding.message)
            );
            out.push_str("      \"inputs\": {");
            for (i_idx, (k, v)) in finding.inputs.iter().enumerate() {
                if i_idx > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "\"{}\": \"{}\"", json_escape(k), json_escape(v));
            }
            out.push_str("},\n");
            let _ = writeln!(
                out,
                "      \"repro_snippet\": \"{}\"",
                json_escape(&finding.repro_snippet)
            );
            if idx + 1 < self.findings.len() {
                out.push_str("    },\n");
            } else {
                out.push_str("    }\n");
            }
        }
        if !self.findings.is_empty() {
            out.push_str("  ]\n");
        } else {
            out.push_str("]\n");
        }
        out.push_str("}\n");
        out
    }
}

/// Runs bounded SMT-guided concolic fuzzing over a module.
pub fn run_guided_fuzz(
    module: &Module,
    dir: &DirModule,
    cfg: &GuidedFuzzConfig,
) -> GuidedFuzzReport {
    let module = dir.mono_module.as_ref().unwrap_or(module);
    let targets = discover_targets(module, dir, cfg.target_fn.as_deref());
    let mut report = GuidedFuzzReport::default();
    let mut dedup_findings: BTreeSet<(String, String, String)> = BTreeSet::new();

    for (fn_idx, param_specs) in targets {
        let func = &module.functions[fn_idx];
        report.targets_fuzzed.push(func.name.clone());
        fuzz_single_function(
            func,
            &param_specs,
            module,
            dir,
            cfg,
            &mut report,
            &mut dedup_findings,
        );
    }

    report
}

// ---------------------------------------------------------------------------
// Parameter Type & Seed Modeling
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntSpec {
    Unsigned(u32),
    Signed(u32),
}

impl IntSpec {
    fn bits(self) -> u32 {
        match self {
            Self::Unsigned(b) | Self::Signed(b) => b,
        }
    }

    fn is_signed(self) -> bool {
        matches!(self, Self::Signed(_))
    }

    fn min_i128(self) -> i128 {
        match self {
            Self::Unsigned(_) => 0,
            Self::Signed(b) => -(1i128 << (b - 1)),
        }
    }

    fn max_i128(self) -> i128 {
        match self {
            Self::Unsigned(b) => (1i128 << b) - 1,
            Self::Signed(b) => (1i128 << (b - 1)) - 1,
        }
    }

    fn contains(self, val: i128) -> bool {
        val >= self.min_i128() && val <= self.max_i128()
    }

    fn wrap_i128(self, val: i128) -> i128 {
        let b = self.bits();
        let mask = (1u128 << b) - 1;
        let raw = (val as u128) & mask;
        if self.is_signed() {
            let sign = 1u128 << (b - 1);
            if raw & sign != 0 {
                (raw as i128) - (1i128 << b)
            } else {
                raw as i128
            }
        } else {
            raw as i128
        }
    }

    fn clamp_i128(self, val: i128) -> i128 {
        val.clamp(self.min_i128(), self.max_i128())
    }

    fn to_u64_bits(self, val: i128) -> u64 {
        let b = self.bits();
        let mask = if b >= 64 { u64::MAX } else { (1u64 << b) - 1 };
        (val as u64) & mask
    }

    fn decode_u64_bits(self, raw: u64) -> i128 {
        self.wrap_i128(i128::from(raw))
    }

    fn format_smt_const(self, val: i128) -> String {
        format_bv_const(self.bits(), u128::from(self.to_u64_bits(val)))
    }
}

fn format_bv_const(bits: u32, raw_bits: u128) -> String {
    let mask = if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    };
    let v = raw_bits & mask;
    if bits.is_multiple_of(4) && bits > 0 {
        let hex_digits = (bits / 4) as usize;
        format!("#x{v:0hex_digits$x}")
    } else {
        format!("(_ bv{v} {bits})")
    }
}

fn parse_int_spec(name: &str) -> Option<IntSpec> {
    match name {
        "u8" | "byte" => Some(IntSpec::Unsigned(8)),
        "u16" => Some(IntSpec::Unsigned(16)),
        "u32" => Some(IntSpec::Unsigned(32)),
        "u64" | "usize" => Some(IntSpec::Unsigned(64)),
        "i8" => Some(IntSpec::Signed(8)),
        "i16" => Some(IntSpec::Signed(16)),
        "i32" => Some(IntSpec::Signed(32)),
        "i64" | "isize" => Some(IntSpec::Signed(64)),
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum ParamSpec {
    Int(IntSpec),
    Bool,
    ByteSlice,
    WireStruct {
        name: String,
        fields: Vec<(String, ParamFieldSpec)>,
    },
}

#[derive(Debug, Clone)]
enum ParamFieldSpec {
    Int(IntSpec),
    Bool,
}

#[derive(Debug, Clone)]
struct FuzzParam {
    index: usize,
    name: String,
    spec: ParamSpec,
    smt_sym: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SeedVal {
    Int(IntSpec, i128),
    Bool(bool),
    Bytes(Vec<u8>),
    WireStruct {
        name: String,
        fields: BTreeMap<String, SeedVal>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seed {
    values: BTreeMap<String, SeedVal>,
}

impl Seed {
    fn fingerprint(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.values {
            let _ = write!(out, "{k}=");
            write_seed_val_fp(&mut out, v);
            out.push(';');
        }
        out
    }

    fn format_inputs(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for (k, v) in &self.values {
            map.insert(k.clone(), format_seed_val_human(v));
        }
        map
    }
}

fn write_seed_val_fp(out: &mut String, v: &SeedVal) {
    match v {
        SeedVal::Int(spec, n) => {
            let _ = write!(out, "{:?}:{n}", spec);
        }
        SeedVal::Bool(b) => {
            let _ = write!(out, "{b}");
        }
        SeedVal::Bytes(bs) => {
            let _ = write!(out, "[");
            for (i, b) in bs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{b:02x}");
            }
            out.push(']');
        }
        SeedVal::WireStruct { name, fields } => {
            let _ = write!(out, "{name}{{");
            for (fk, fv) in fields {
                let _ = write!(out, "{fk}:");
                write_seed_val_fp(out, fv);
                out.push(',');
            }
            out.push('}');
        }
    }
}

fn format_seed_val_human(v: &SeedVal) -> String {
    match v {
        SeedVal::Int(spec, n) => {
            if !spec.is_signed() && *n >= 0x10000 {
                format!("0x{n:X}")
            } else {
                n.to_string()
            }
        }
        SeedVal::Bool(b) => b.to_string(),
        SeedVal::Bytes(bs) => {
            let elems: Vec<String> = bs.iter().take(32).map(|b| format!("0x{b:02X}")).collect();
            if bs.len() > 32 {
                format!("[{}, ...] (len={})", elems.join(", "), bs.len())
            } else {
                format!("[{}] (len={})", elems.join(", "), bs.len())
            }
        }
        SeedVal::WireStruct { name, fields } => {
            let parts: Vec<String> = fields
                .iter()
                .map(|(fk, fv)| format!("{fk} = {}", format_seed_val_human(fv)))
                .collect();
            format!("{name} {{ {} }}", parts.join(", "))
        }
    }
}

fn format_seed_val_repro(v: &SeedVal, style: SyntaxStyle) -> String {
    match v {
        SeedVal::Int(spec, n) => {
            if !spec.is_signed() && *n >= 0x10000 {
                format!("0x{n:X}")
            } else {
                n.to_string()
            }
        }
        SeedVal::Bool(b) => b.to_string(),
        SeedVal::Bytes(bs) => {
            let elems: Vec<String> = bs.iter().take(32).map(|b| format!("0x{b:02X}")).collect();
            match style {
                SyntaxStyle::Clean => format!("bytes([{}])", elems.join(", ")),
                SyntaxStyle::Classic => {
                    format!("/* Span<u8> len={} */ [{}]", bs.len(), elems.join(", "))
                }
            }
        }
        SeedVal::WireStruct { name, fields } => {
            let parts: Vec<String> = fields
                .iter()
                .map(|(fk, fv)| match style {
                    SyntaxStyle::Clean => format!("{fk}: {}", format_seed_val_repro(fv, style)),
                    SyntaxStyle::Classic => format!("{fk} = {}", format_seed_val_repro(fv, style)),
                })
                .collect();
            format!("{name} {{ {} }}", parts.join(", "))
        }
    }
}

fn build_repro_snippet(func: &FnDecl, seed: &Seed, style: SyntaxStyle) -> String {
    let args: Vec<String> = func
        .params
        .iter()
        .map(|p| {
            seed.values
                .get(&p.name)
                .map(|v| format_seed_val_repro(v, style))
                .unwrap_or_else(|| "0".to_string())
        })
        .collect();
    match style {
        SyntaxStyle::Clean => format!("{}({})", func.name, args.join(", ")),
        SyntaxStyle::Classic => format!("{}({});", func.name, args.join(", ")),
    }
}

// ---------------------------------------------------------------------------
// Target Discovery
// ---------------------------------------------------------------------------

fn discover_targets(
    module: &Module,
    dir: &DirModule,
    explicit_fn: Option<&str>,
) -> Vec<(usize, Vec<FuzzParam>)> {
    if let Some(target_name) = explicit_fn {
        for (idx, func) in module.functions.iter().enumerate() {
            if func.name == target_name && !matches!(func.body, FnBody::Todo) && !func.is_ghost {
                if let Some(params) = build_fuzz_params(func, module, dir) {
                    return vec![(idx, params)];
                }
            }
        }
        return Vec::new();
    }

    let mut priority = Vec::new();
    let mut pub_fallback = Vec::new();
    let mut any_fallback = Vec::new();

    for (idx, func) in module.functions.iter().enumerate() {
        if func.is_ghost
            || matches!(func.body, FnBody::Todo)
            || !func.type_params.is_empty()
            || func.name == "Main"
            || func.name == "main"
        {
            continue;
        }
        let Some(params) = build_fuzz_params(func, module, dir) else {
            continue;
        };
        if params.is_empty() {
            continue;
        }
        if is_priority_target(func, &params, module, dir) {
            priority.push((idx, params));
        } else if func.is_pub {
            pub_fallback.push((idx, params));
        } else {
            any_fallback.push((idx, params));
        }
    }

    if !priority.is_empty() {
        priority
    } else if !pub_fallback.is_empty() {
        pub_fallback
    } else {
        any_fallback
    }
}

fn is_priority_target(
    func: &FnDecl,
    params: &[FuzzParam],
    module: &Module,
    dir: &DirModule,
) -> bool {
    if func
        .contracts
        .iter()
        .any(|c| matches!(c.kind, ContractKind::Requires | ContractKind::Ensures))
    {
        return true;
    }
    for (p_idx, p) in func.params.iter().enumerate() {
        if p.ty.name.eq_ignore_ascii_case("untrusted") {
            return true;
        }
        if !effective_refinement_predicates(&p.ty, &dir.type_aliases).is_empty() {
            return true;
        }
        let unwrapped = unwrap_alias_type_ref(&p.ty, &dir.type_aliases);
        if dir.wire_layouts.contains_key(&unwrapped.name) {
            return true;
        }
        if is_byte_slice_type(&unwrapped, &func.name, p_idx, module) {
            return true;
        }
    }
    params
        .iter()
        .any(|p| matches!(p.spec, ParamSpec::ByteSlice | ParamSpec::WireStruct { .. }))
}

fn is_byte_slice_type(ty: &TypeRef, fn_name: &str, param_idx: usize, module: &Module) -> bool {
    if matches!(ty.name.as_str(), "Span" | "ReadOnlySpan") {
        return ty
            .unit
            .as_deref()
            .is_some_and(|u| matches!(u.trim(), "u8" | "byte"));
    }
    if ty.name == "Slice" {
        if let Some(u) = ty.unit.as_deref() {
            return matches!(u.trim(), "u8" | "byte");
        }
        if let Some(meta) = module
            .arena
            .bck_param_meta
            .get(&(fn_name.to_string(), param_idx))
        {
            if let Some(first) = meta.type_meta.type_args.first() {
                return matches!(first.trim(), "u8" | "byte");
            }
        }
        if let Some(meta) = module
            .arena
            .bck_type_meta_by_span
            .get(&(ty.span.start, ty.span.end))
        {
            if let Some(first) = meta.type_args.first() {
                return matches!(first.trim(), "u8" | "byte");
            }
        }
        return true;
    }
    false
}

fn build_fuzz_params(func: &FnDecl, module: &Module, dir: &DirModule) -> Option<Vec<FuzzParam>> {
    let mut out = Vec::with_capacity(func.params.len());
    for (idx, param) in func.params.iter().enumerate() {
        let spec = classify_param_spec(param, &func.name, idx, module, dir)?;
        let clean = sanitize_smt_ident(&param.name);
        out.push(FuzzParam {
            index: idx,
            name: param.name.clone(),
            spec,
            smt_sym: format!("p_{idx}_{clean}"),
        });
    }
    Some(out)
}

fn classify_param_spec(
    param: &ParamDecl,
    fn_name: &str,
    param_idx: usize,
    module: &Module,
    dir: &DirModule,
) -> Option<ParamSpec> {
    let unwrapped = unwrap_alias_type_ref(&param.ty, &dir.type_aliases);
    if unwrapped.name.eq_ignore_ascii_case("untrusted") {
        let inner = unwrapped
            .unit
            .as_deref()
            .map(|s| s.trim().to_string())
            .or_else(|| {
                module
                    .arena
                    .bck_param_meta
                    .get(&(fn_name.to_string(), param_idx))
                    .and_then(|m| m.type_meta.type_args.first().cloned())
            })
            .or_else(|| {
                module
                    .arena
                    .bck_type_meta_by_span
                    .get(&(unwrapped.span.start, unwrapped.span.end))
                    .and_then(|m| m.type_args.first().cloned())
            })?;
        return classify_type_name(&inner, dir);
    }
    if is_byte_slice_type(&unwrapped, fn_name, param_idx, module) {
        return Some(ParamSpec::ByteSlice);
    }
    classify_type_name(&unwrapped.name, dir)
}

fn classify_type_name(name: &str, dir: &DirModule) -> Option<ParamSpec> {
    let trimmed = name.trim();
    if let Some(int_spec) = parse_int_spec(trimmed) {
        return Some(ParamSpec::Int(int_spec));
    }
    if trimmed == "bool" {
        return Some(ParamSpec::Bool);
    }
    if trimmed.starts_with("Span<u8>")
        || trimmed.starts_with("ReadOnlySpan<u8>")
        || trimmed.starts_with("Slice[u8]")
        || trimmed.starts_with("Slice<u8>")
    {
        return Some(ParamSpec::ByteSlice);
    }
    if let Some(layout) = dir.wire_layouts.get(trimmed) {
        let mut fields = Vec::new();
        for f in &layout.fields {
            let fspec = match &f.kind {
                WireFieldKind::Bool => ParamFieldSpec::Bool,
                WireFieldKind::Int { signed, bits } => ParamFieldSpec::Int(if *signed {
                    IntSpec::Signed(u32::from(*bits))
                } else {
                    IntSpec::Unsigned(u32::from(*bits))
                }),
                WireFieldKind::Enum {
                    backing_bits,
                    signed,
                    ..
                } => ParamFieldSpec::Int(if *signed {
                    IntSpec::Signed(u32::from(*backing_bits))
                } else {
                    IntSpec::Unsigned(u32::from(*backing_bits))
                }),
                _ => return None,
            };
            fields.push((f.name.clone(), fspec));
        }
        return Some(ParamSpec::WireStruct {
            name: trimmed.to_string(),
            fields,
        });
    }
    None
}

fn sanitize_smt_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "x".to_string()
    } else {
        out
    }
}

// ---------------------------------------------------------------------------
// Deterministic SplitMix64 PRNG
// ---------------------------------------------------------------------------

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_range(&mut self, upper_exclusive: usize) -> usize {
        if upper_exclusive <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper_exclusive
    }
}

// ---------------------------------------------------------------------------
// Symbolic Expressions & Runtime Values
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SymBv {
    bits: u32,
    smt: String,
    is_const: bool,
}

impl SymBv {
    fn const_bv(bits: u32, raw_bits: u128) -> Self {
        Self {
            bits,
            smt: format_bv_const(bits, raw_bits),
            is_const: true,
        }
    }

    fn var(bits: u32, name: String) -> Self {
        Self {
            bits,
            smt: name,
            is_const: false,
        }
    }

    fn expr(bits: u32, smt: String, is_const: bool) -> Option<Self> {
        if smt.len() > MAX_SYM_EXPR_LEN {
            return None;
        }
        Some(Self {
            bits,
            smt,
            is_const,
        })
    }

    fn coerce_width(&self, target_bits: u32, signed: bool) -> Option<Self> {
        if self.bits == target_bits {
            return Some(self.clone());
        }
        if self.bits < target_bits {
            let extra = target_bits - self.bits;
            let op = if signed { "sign_extend" } else { "zero_extend" };
            Self::expr(
                target_bits,
                format!("((_ {op} {extra}) {})", self.smt),
                self.is_const,
            )
        } else {
            Self::expr(
                target_bits,
                format!("((_ extract {} 0) {})", target_bits - 1, self.smt),
                self.is_const,
            )
        }
    }
}

#[derive(Debug, Clone)]
struct SymBool {
    smt: String,
    is_const: bool,
}

impl SymBool {
    fn const_bool(b: bool) -> Self {
        Self {
            smt: if b {
                "true".to_string()
            } else {
                "false".to_string()
            },
            is_const: true,
        }
    }

    fn var(name: String) -> Self {
        Self {
            smt: name,
            is_const: false,
        }
    }

    fn expr(smt: String, is_const: bool) -> Option<Self> {
        if smt.len() > MAX_SYM_EXPR_LEN {
            return None;
        }
        Some(Self { smt, is_const })
    }

    fn negate(&self) -> Option<Self> {
        if self.smt == "true" {
            return Some(Self::const_bool(false));
        }
        if self.smt == "false" {
            return Some(Self::const_bool(true));
        }
        Self::expr(format!("(not {})", self.smt), self.is_const)
    }
}

#[derive(Debug, Clone)]
enum Val {
    Unit,
    Int {
        spec: IntSpec,
        val: i128,
        sym: Option<SymBv>,
        is_untyped_lit: bool,
    },
    Bool {
        val: bool,
        sym: Option<SymBool>,
    },
    ByteSlice {
        origin: Option<String>,
        base_offset: usize,
        bytes: Vec<u8>,
        sym_len: Option<SymBv>,
    },
    Struct {
        fields: BTreeMap<String, Val>,
    },
    Some(Box<Val>),
    None,
    Ok(Box<Val>),
    Err(Box<Val>),
    Tag(String),
}

impl Val {
    fn from_int_const(spec: IntSpec, val: i128, is_untyped_lit: bool) -> Self {
        let sym = Some(SymBv::const_bv(
            spec.bits(),
            u128::from(spec.to_u64_bits(val)),
        ));
        Self::Int {
            spec,
            val,
            sym,
            is_untyped_lit,
        }
    }

    fn coerce_int(&self, target: IntSpec) -> Option<Self> {
        let Val::Int {
            spec,
            val,
            sym,
            is_untyped_lit,
        } = self
        else {
            return None;
        };
        if *spec == target {
            return Some(self.clone());
        }
        if *is_untyped_lit {
            let wrapped = target.wrap_i128(*val);
            return Some(Self::from_int_const(target, wrapped, false));
        }
        let next_sym = sym
            .as_ref()
            .and_then(|s| s.coerce_width(target.bits(), spec.is_signed()));
        Some(Self::Int {
            spec: target,
            val: target.wrap_i128(*val),
            sym: next_sym,
            is_untyped_lit: false,
        })
    }
}

#[derive(Debug, Clone)]
struct PathCond {
    site_id: usize,
    sym_pred: String,
    taken: bool,
    is_safety_guard: bool,
}

#[derive(Debug, Clone)]
struct TrapEvent {
    kind: String,
    message: String,
}

enum Control {
    Next,
    Break,
    Continue,
    Return(Val),
    Trap(TrapEvent),
    StepLimit,
}

// ---------------------------------------------------------------------------
// Per-Function Concolic Driver (SAGE Generational Search)
// ---------------------------------------------------------------------------

fn fuzz_single_function(
    func: &FnDecl,
    params: &[FuzzParam],
    module: &Module,
    dir: &DirModule,
    cfg: &GuidedFuzzConfig,
    report: &mut GuidedFuzzReport,
    dedup_findings: &mut BTreeSet<(String, String, String)>,
) {
    let max_slice_len = infer_max_slice_len(func, module, dir);
    let req_sym = collect_symbolic_requires(func, params, module, dir);

    let mut rng = SplitMix64::new(cfg.rng_seed ^ fn_name_seed(&func.name));
    let mut seen_seeds: BTreeSet<String> = BTreeSet::new();
    let mut tried_queries: BTreeSet<String> = BTreeSet::new();
    let mut covered_branches: BTreeSet<(usize, bool)> = BTreeSet::new();
    let mut worklist: VecDeque<(Seed, usize)> = VecDeque::new();

    // 1. SMT-solved contract-valid initial seed
    if let Some(smt_seed) =
        solve_initial_contract_seed(params, &req_sym, max_slice_len, cfg.max_solver_ms)
    {
        if seed_satisfies_requires(&smt_seed, func, params, module, dir)
            && seen_seeds.insert(smt_seed.fingerprint())
        {
            worklist.push_back((smt_seed, 0));
        }
    }

    // 2. Deterministic boundary seeds (0, 1, MAX, MIN, wire total_bytes)
    let wire_sizes: Vec<usize> = dir
        .wire_layouts
        .values()
        .map(|w| (w.total_bytes as usize).min(max_slice_len))
        .collect();
    for bseed in build_boundary_seeds(params, &wire_sizes, max_slice_len) {
        if worklist.len() >= (cfg.max_seeds / 4).clamp(2, 10) {
            break;
        }
        if seed_satisfies_requires(&bseed, func, params, module, dir)
            && seen_seeds.insert(bseed.fingerprint())
        {
            worklist.push_back((bseed, 0));
        }
    }

    let mut fn_seeds_run = 0usize;
    let mut prng_attempts = 0usize;
    let max_prng_attempts = cfg.max_seeds.saturating_mul(8).max(32);

    while fn_seeds_run < cfg.max_seeds {
        let Some((seed, bound)) = worklist.pop_front() else {
            if prng_attempts >= max_prng_attempts {
                break;
            }
            prng_attempts += 1;
            let cand = gen_prng_seed(params, &mut rng, max_slice_len);
            if seed_satisfies_requires(&cand, func, params, module, dir)
                && seen_seeds.insert(cand.fingerprint())
            {
                worklist.push_back((cand, 0));
            }
            continue;
        };

        fn_seeds_run += 1;
        report.seeds_executed += 1;

        let exec_res = execute_concolic(func, params, &seed, module, dir, cfg.max_steps);
        for pc in &exec_res.trace {
            if !pc.is_safety_guard {
                covered_branches.insert((pc.site_id, pc.taken));
            }
        }

        if let Some(trap) = exec_res.trap {
            let key = (func.name.clone(), trap.kind.clone(), trap.message.clone());
            if dedup_findings.insert(key) {
                report.findings.push(FuzzFinding {
                    function: func.name.clone(),
                    kind: trap.kind,
                    message: trap.message,
                    inputs: seed.format_inputs(),
                    repro_snippet: build_repro_snippet(func, &seed, module.syntax_style),
                });
            }
        }

        // Generational SAGE path negation over `bound..trace.len()`
        // Prioritize implicit safety-guard flips so bug witnesses execute immediately.
        let mut indices: Vec<usize> = (bound..exec_res.trace.len()).collect();
        indices.sort_by_key(|&k| (!exec_res.trace[k].is_safety_guard, k));

        for k in indices {
            if worklist.len() + fn_seeds_run >= cfg.max_seeds.saturating_mul(2) {
                break;
            }
            let target_pc = &exec_res.trace[k];
            let script = build_path_flip_smt(
                params,
                &req_sym,
                &exec_res.trace[..k],
                target_pc,
                &exec_res.sym_byte_decls,
                max_slice_len,
            );
            if !tried_queries.insert(script.clone()) {
                continue;
            }
            let (answer, model_opt, _) = crate::interpret_smt2_limited(&script, cfg.max_solver_ms);
            if answer == SmtAnswer::Sat {
                if let Some(model) = model_opt {
                    if let Some(next_seed) =
                        decode_model_to_seed(params, &model, Some(&seed), max_slice_len)
                    {
                        if seed_satisfies_requires(&next_seed, func, params, module, dir)
                            && seen_seeds.insert(next_seed.fingerprint())
                        {
                            report.smt_flips_solved += 1;
                            if target_pc.is_safety_guard {
                                worklist.push_front((next_seed, k + 1));
                            } else {
                                worklist.push_back((next_seed, k + 1));
                            }
                        }
                    }
                }
            }
        }
    }

    report.branches_covered += covered_branches.len();
}

fn fn_name_seed(name: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in name.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn infer_max_slice_len(func: &FnDecl, module: &Module, dir: &DirModule) -> usize {
    let mut cap = DEFAULT_MAX_SLICE_LEN;
    for w in dir.wire_layouts.values() {
        cap = cap.max((w.total_bytes as usize).saturating_add(16));
    }
    if let FnBody::Block(stmts) = &func.body {
        let mut max_small = 0usize;
        scan_small_consts_stmts(stmts, &module.arena, &mut max_small);
        if max_small > 0 {
            cap = cap.max(max_small.saturating_add(16));
        }
    }
    cap.min(HARD_MAX_SLICE_LEN)
}

fn scan_small_consts_stmts(stmts: &[StmtId], arena: &AstArena, max_small: &mut usize) {
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::VarDecl { init, .. } => scan_small_consts_expr(*init, arena, max_small),
            Stmt::Assign { target, value, .. } => {
                scan_small_consts_expr(*target, arena, max_small);
                scan_small_consts_expr(*value, arena, max_small);
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                scan_small_consts_expr(*e, arena, max_small)
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                scan_small_consts_expr(*cond, arena, max_small);
                scan_small_consts_stmts(then_body, arena, max_small);
                scan_small_consts_stmts(else_body, arena, max_small);
            }
            Stmt::While { cond, body } => {
                scan_small_consts_expr(*cond, arena, max_small);
                scan_small_consts_stmts(body, arena, max_small);
            }
            Stmt::ForRange {
                start, end, body, ..
            } => {
                scan_small_consts_expr(*start, arena, max_small);
                scan_small_consts_expr(*end, arena, max_small);
                scan_small_consts_stmts(body, arena, max_small);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(s) = init {
                    scan_small_consts_stmts(&[*s], arena, max_small);
                }
                if let Some(c) = cond {
                    scan_small_consts_expr(*c, arena, max_small);
                }
                if let Some(s) = step {
                    scan_small_consts_stmts(&[*s], arena, max_small);
                }
                scan_small_consts_stmts(body, arena, max_small);
            }
            Stmt::Switch { scrutinee, arms } => {
                scan_small_consts_expr(*scrutinee, arena, max_small);
                for arm in arms {
                    scan_small_consts_stmts(&arm.body, arena, max_small);
                }
            }
            Stmt::With {
                init,
                body,
                else_body,
                ..
            } => {
                scan_small_consts_expr(*init, arena, max_small);
                scan_small_consts_stmts(body, arena, max_small);
                scan_small_consts_stmts(else_body, arena, max_small);
            }
            Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Foreach { body, .. }
            | Stmt::Snapshot { body, .. }
            | Stmt::GhostBlock(body) => {
                scan_small_consts_stmts(body, arena, max_small);
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

fn scan_small_consts_expr(eid: ExprId, arena: &AstArena, max_small: &mut usize) {
    match arena.expr(eid) {
        Expr::IntLit(s) => {
            if let Some((v, _)) = parse_int_literal(s) {
                if (0..=512).contains(&v) {
                    *max_small = (*max_small).max(v as usize);
                }
            }
        }
        Expr::Grouped(i)
        | Expr::Unary { rhs: i, .. }
        | Expr::Field { base: i, .. }
        | Expr::OptionalField { base: i, .. }
        | Expr::Try(i)
        | Expr::Ref(i)
        | Expr::Move(i)
        | Expr::OkVal(Some(i))
        | Expr::ErrVal(i)
        | Expr::NumericConversion { receiver: i, .. } => {
            scan_small_consts_expr(*i, arena, max_small);
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::BitIndex {
            base: lhs,
            bit: rhs,
        } => {
            scan_small_consts_expr(*lhs, arena, max_small);
            scan_small_consts_expr(*rhs, arena, max_small);
        }
        Expr::BitSlice { base, hi, lo } => {
            scan_small_consts_expr(*base, arena, max_small);
            scan_small_consts_expr(*hi, arena, max_small);
            scan_small_consts_expr(*lo, arena, max_small);
        }
        Expr::Call { callee, args } => {
            scan_small_consts_expr(*callee, arena, max_small);
            for &a in args {
                scan_small_consts_expr(a, arena, max_small);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Initial Seeds & SMT Model Decoding
// ---------------------------------------------------------------------------

fn build_boundary_seeds(
    params: &[FuzzParam],
    wire_sizes: &[usize],
    max_slice_len: usize,
) -> Vec<Seed> {
    let mut seeds = Vec::new();
    let modes = [0usize, 1, 2, 3, 4];
    for mode in modes {
        let mut values = BTreeMap::new();
        for p in params {
            let val = match &p.spec {
                ParamSpec::Int(spec) => {
                    let v = match mode {
                        0 => 0,
                        1 => 1,
                        2 => spec.max_i128(),
                        3 => spec.min_i128(),
                        _ => {
                            if spec.is_signed() {
                                -1
                            } else {
                                spec.max_i128() / 2
                            }
                        }
                    };
                    SeedVal::Int(*spec, v)
                }
                ParamSpec::Bool => SeedVal::Bool(mode % 2 == 1),
                ParamSpec::ByteSlice => {
                    let len = match mode {
                        0 => 0,
                        1 => 1,
                        2 => 4,
                        3 => 8,
                        _ => wire_sizes.first().copied().unwrap_or(16),
                    }
                    .min(max_slice_len);
                    SeedVal::Bytes(vec![0u8; len])
                }
                ParamSpec::WireStruct { name, fields } => {
                    let mut fmap = BTreeMap::new();
                    for (fnm, fspec) in fields {
                        let fv = match fspec {
                            ParamFieldSpec::Bool => SeedVal::Bool(mode % 2 == 1),
                            ParamFieldSpec::Int(spec) => {
                                let v = match mode {
                                    0 => 0,
                                    1 => 1,
                                    2 => spec.max_i128(),
                                    3 => spec.min_i128(),
                                    _ => 2,
                                };
                                SeedVal::Int(*spec, v)
                            }
                        };
                        fmap.insert(fnm.clone(), fv);
                    }
                    SeedVal::WireStruct {
                        name: name.clone(),
                        fields: fmap,
                    }
                }
            };
            values.insert(p.name.clone(), val);
        }
        seeds.push(Seed { values });
    }
    seeds
}

fn gen_prng_seed(params: &[FuzzParam], rng: &mut SplitMix64, max_slice_len: usize) -> Seed {
    let mut values = BTreeMap::new();
    for p in params {
        let val = match &p.spec {
            ParamSpec::Int(spec) => {
                let raw = rng.next_u64();
                let picked = match raw & 3 {
                    0 => spec.decode_u64_bits(raw >> 2),
                    1 => spec.clamp_i128(i128::from((raw >> 2) & 0xFF)),
                    2 => spec.clamp_i128(i128::from((raw >> 2) & 0xFFFF)),
                    _ => {
                        if spec.is_signed() {
                            spec.clamp_i128(-i128::from((raw >> 2) & 0xFF))
                        } else {
                            spec.max_i128() - i128::from((raw >> 2) & 0xFF).min(spec.max_i128())
                        }
                    }
                };
                SeedVal::Int(*spec, picked)
            }
            ParamSpec::Bool => SeedVal::Bool((rng.next_u64() & 1) == 1),
            ParamSpec::ByteSlice => {
                let len = rng.next_range(max_slice_len.min(32) + 1);
                let mut bs = Vec::with_capacity(len);
                for _ in 0..len {
                    bs.push((rng.next_u64() & 0xFF) as u8);
                }
                SeedVal::Bytes(bs)
            }
            ParamSpec::WireStruct { name, fields } => {
                let mut fmap = BTreeMap::new();
                for (fnm, fspec) in fields {
                    let fv = match fspec {
                        ParamFieldSpec::Bool => SeedVal::Bool((rng.next_u64() & 1) == 1),
                        ParamFieldSpec::Int(spec) => {
                            SeedVal::Int(*spec, spec.decode_u64_bits(rng.next_u64()))
                        }
                    };
                    fmap.insert(fnm.clone(), fv);
                }
                SeedVal::WireStruct {
                    name: name.clone(),
                    fields: fmap,
                }
            }
        };
        values.insert(p.name.clone(), val);
    }
    Seed { values }
}

fn solve_initial_contract_seed(
    params: &[FuzzParam],
    req_sym: &[String],
    max_slice_len: usize,
    max_solver_ms: Option<u32>,
) -> Option<Seed> {
    if req_sym.is_empty() {
        return None;
    }
    let mut script = String::new();
    script.push_str("(set-logic QF_BV)\n");
    write_param_decls(&mut script, params, &BTreeSet::new(), max_slice_len);
    for r in req_sym {
        let _ = writeln!(script, "(assert {r})");
    }
    script.push_str("(check-sat)\n");
    let (answer, model_opt, _) = crate::interpret_smt2_limited(&script, max_solver_ms);
    if answer == SmtAnswer::Sat {
        model_opt.and_then(|m| decode_model_to_seed(params, &m, None, max_slice_len))
    } else {
        None
    }
}

fn write_param_decls(
    script: &mut String,
    params: &[FuzzParam],
    byte_decls: &BTreeSet<String>,
    max_slice_len: usize,
) {
    for p in params {
        match &p.spec {
            ParamSpec::Int(spec) => {
                let _ = writeln!(
                    script,
                    "(declare-const {} (_ BitVec {}))",
                    p.smt_sym,
                    spec.bits()
                );
            }
            ParamSpec::Bool => {
                let _ = writeln!(script, "(declare-const {} Bool)", p.smt_sym);
            }
            ParamSpec::ByteSlice => {
                let len_sym = format!("len_{}", p.smt_sym);
                let _ = writeln!(script, "(declare-const {len_sym} (_ BitVec 64))");
                let _ = writeln!(
                    script,
                    "(assert (bvule {len_sym} {}))",
                    format_bv_const(64, max_slice_len as u128)
                );
            }
            ParamSpec::WireStruct { fields, .. } => {
                for (fnm, fspec) in fields {
                    let fsym = format!("wf_{}_{}", p.smt_sym, sanitize_smt_ident(fnm));
                    match fspec {
                        ParamFieldSpec::Bool => {
                            let _ = writeln!(script, "(declare-const {fsym} Bool)");
                        }
                        ParamFieldSpec::Int(spec) => {
                            let _ = writeln!(
                                script,
                                "(declare-const {fsym} (_ BitVec {}))",
                                spec.bits()
                            );
                        }
                    }
                }
            }
        }
    }
    for bsym in byte_decls {
        let _ = writeln!(script, "(declare-const {bsym} (_ BitVec 8))");
    }
}

fn build_path_flip_smt(
    params: &[FuzzParam],
    req_sym: &[String],
    prefix: &[PathCond],
    target: &PathCond,
    all_byte_decls: &BTreeSet<String>,
    max_slice_len: usize,
) -> String {
    let mut script = String::new();
    script.push_str("(set-logic QF_BV)\n");

    let mut needed_bytes = BTreeSet::new();
    for bsym in all_byte_decls {
        let referenced = req_sym.iter().any(|r| smt_contains_ident(r, bsym))
            || prefix.iter().any(|p| smt_contains_ident(&p.sym_pred, bsym))
            || smt_contains_ident(&target.sym_pred, bsym);
        if referenced {
            needed_bytes.insert(bsym.clone());
        }
    }

    write_param_decls(&mut script, params, &needed_bytes, max_slice_len);

    for r in req_sym {
        let _ = writeln!(script, "(assert {r})");
    }
    for pc in prefix {
        if pc.taken {
            let _ = writeln!(script, "(assert {})", pc.sym_pred);
        } else {
            let _ = writeln!(script, "(assert (not {}))", pc.sym_pred);
        }
    }
    if target.taken {
        let _ = writeln!(script, "(assert (not {}))", target.sym_pred);
    } else {
        let _ = writeln!(script, "(assert {})", target.sym_pred);
    }
    script.push_str("(check-sat)\n");
    script
}

fn decode_model_to_seed(
    params: &[FuzzParam],
    model: &BTreeMap<String, String>,
    parent: Option<&Seed>,
    max_slice_len: usize,
) -> Option<Seed> {
    let mut values = BTreeMap::new();
    for p in params {
        let val = match &p.spec {
            ParamSpec::Int(spec) => {
                if let Some(raw_str) = model.get(&p.smt_sym) {
                    let bits = parse_smt_model_u64(raw_str)?;
                    SeedVal::Int(*spec, spec.decode_u64_bits(bits))
                } else if let Some(prev) = parent.and_then(|s| s.values.get(&p.name)) {
                    prev.clone()
                } else {
                    SeedVal::Int(*spec, 0)
                }
            }
            ParamSpec::Bool => {
                if let Some(raw_str) = model.get(&p.smt_sym) {
                    SeedVal::Bool(raw_str.trim() == "true")
                } else if let Some(prev) = parent.and_then(|s| s.values.get(&p.name)) {
                    prev.clone()
                } else {
                    SeedVal::Bool(false)
                }
            }
            ParamSpec::ByteSlice => {
                let len_sym = format!("len_{}", p.smt_sym);
                let prev_bytes = parent.and_then(|s| match s.values.get(&p.name) {
                    Some(SeedVal::Bytes(b)) => Some(b.as_slice()),
                    _ => None,
                });
                let len = if let Some(raw_len) = model.get(&len_sym) {
                    (parse_smt_model_u64(raw_len)? as usize).min(max_slice_len)
                } else {
                    prev_bytes.map(|b| b.len()).unwrap_or(0).min(max_slice_len)
                };
                let mut bytes = vec![0u8; len];
                if let Some(pb) = prev_bytes {
                    let copy_n = pb.len().min(len);
                    bytes[..copy_n].copy_from_slice(&pb[..copy_n]);
                }
                let prefix = format!("byte_{}_", p.smt_sym);
                for (mkey, mval) in model {
                    if let Some(idx_str) = mkey.strip_prefix(&prefix) {
                        if let Ok(idx) = idx_str.parse::<usize>() {
                            if idx < len {
                                if let Some(b) = parse_smt_model_u64(mval) {
                                    bytes[idx] = (b & 0xFF) as u8;
                                }
                            }
                        }
                    }
                }
                SeedVal::Bytes(bytes)
            }
            ParamSpec::WireStruct { name, fields } => {
                let mut fmap = BTreeMap::new();
                let prev_fields = parent.and_then(|s| match s.values.get(&p.name) {
                    Some(SeedVal::WireStruct { fields, .. }) => Some(fields),
                    _ => None,
                });
                for (fnm, fspec) in fields {
                    let fsym = format!("wf_{}_{}", p.smt_sym, sanitize_smt_ident(fnm));
                    let fv = match fspec {
                        ParamFieldSpec::Bool => {
                            if let Some(raw_str) = model.get(&fsym) {
                                SeedVal::Bool(raw_str.trim() == "true")
                            } else if let Some(pv) = prev_fields.and_then(|m| m.get(fnm)) {
                                pv.clone()
                            } else {
                                SeedVal::Bool(false)
                            }
                        }
                        ParamFieldSpec::Int(spec) => {
                            if let Some(raw_str) = model.get(&fsym) {
                                let bits = parse_smt_model_u64(raw_str)?;
                                SeedVal::Int(*spec, spec.decode_u64_bits(bits))
                            } else if let Some(pv) = prev_fields.and_then(|m| m.get(fnm)) {
                                pv.clone()
                            } else {
                                SeedVal::Int(*spec, 0)
                            }
                        }
                    };
                    fmap.insert(fnm.clone(), fv);
                }
                SeedVal::WireStruct {
                    name: name.clone(),
                    fields: fmap,
                }
            }
        };
        values.insert(p.name.clone(), val);
    }
    Some(Seed { values })
}

fn parse_smt_model_u64(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if let Some(bin) = s.strip_prefix("#b").or_else(|| s.strip_prefix("#B")) {
        return u64::from_str_radix(bin, 2).ok();
    }
    if let Some(hex) = s.strip_prefix("#x").or_else(|| s.strip_prefix("#X")) {
        return u64::from_str_radix(hex, 16).ok();
    }
    if let Some(inner) = s.strip_prefix("(-").and_then(|x| x.strip_suffix(')')) {
        let mag = inner.trim().parse::<u64>().ok()?;
        return Some(mag.wrapping_neg());
    }
    s.parse::<u64>().ok()
}

// ---------------------------------------------------------------------------
// Symbolic & Concrete Contract (`requires` / refinements) Evaluation
// ---------------------------------------------------------------------------

fn build_initial_env(params: &[FuzzParam], seed: &Seed) -> BTreeMap<String, Val> {
    let mut env = BTreeMap::new();
    for p in params {
        let val = match (&p.spec, seed.values.get(&p.name)) {
            (ParamSpec::Int(spec), Some(SeedVal::Int(_, v))) => Val::Int {
                spec: *spec,
                val: *v,
                sym: Some(SymBv::var(spec.bits(), p.smt_sym.clone())),
                is_untyped_lit: false,
            },
            (ParamSpec::Bool, Some(SeedVal::Bool(b))) => Val::Bool {
                val: *b,
                sym: Some(SymBool::var(p.smt_sym.clone())),
            },
            (ParamSpec::ByteSlice, Some(SeedVal::Bytes(bs))) => Val::ByteSlice {
                origin: Some(p.smt_sym.clone()),
                base_offset: 0,
                bytes: bs.clone(),
                sym_len: Some(SymBv::var(64, format!("len_{}", p.smt_sym))),
            },
            (
                ParamSpec::WireStruct { fields, .. },
                Some(SeedVal::WireStruct {
                    fields: seed_fields,
                    ..
                }),
            ) => {
                let mut fvals = BTreeMap::new();
                for (fnm, fspec) in fields {
                    let fsym = format!("wf_{}_{}", p.smt_sym, sanitize_smt_ident(fnm));
                    let fval = match (fspec, seed_fields.get(fnm)) {
                        (ParamFieldSpec::Bool, Some(SeedVal::Bool(b))) => Val::Bool {
                            val: *b,
                            sym: Some(SymBool::var(fsym)),
                        },
                        (ParamFieldSpec::Int(spec), Some(SeedVal::Int(_, v))) => Val::Int {
                            spec: *spec,
                            val: *v,
                            sym: Some(SymBv::var(spec.bits(), fsym)),
                            is_untyped_lit: false,
                        },
                        (ParamFieldSpec::Bool, _) => Val::Bool {
                            val: false,
                            sym: Some(SymBool::var(fsym)),
                        },
                        (ParamFieldSpec::Int(spec), _) => Val::Int {
                            spec: *spec,
                            val: 0,
                            sym: Some(SymBv::var(spec.bits(), fsym)),
                            is_untyped_lit: false,
                        },
                    };
                    fvals.insert(fnm.clone(), fval);
                }
                Val::Struct { fields: fvals }
            }
            (ParamSpec::Int(spec), _) => Val::Int {
                spec: *spec,
                val: 0,
                sym: Some(SymBv::var(spec.bits(), p.smt_sym.clone())),
                is_untyped_lit: false,
            },
            (ParamSpec::Bool, _) => Val::Bool {
                val: false,
                sym: Some(SymBool::var(p.smt_sym.clone())),
            },
            (ParamSpec::ByteSlice, _) => Val::ByteSlice {
                origin: Some(p.smt_sym.clone()),
                base_offset: 0,
                bytes: Vec::new(),
                sym_len: Some(SymBv::var(64, format!("len_{}", p.smt_sym))),
            },
            (ParamSpec::WireStruct { .. }, _) => Val::Struct {
                fields: BTreeMap::new(),
            },
        };
        env.insert(p.name.clone(), val);
    }
    env
}

fn build_zero_seed(params: &[FuzzParam]) -> Seed {
    let mut values = BTreeMap::new();
    for p in params {
        let v = match &p.spec {
            ParamSpec::Int(spec) => SeedVal::Int(*spec, 0),
            ParamSpec::Bool => SeedVal::Bool(false),
            ParamSpec::ByteSlice => SeedVal::Bytes(Vec::new()),
            ParamSpec::WireStruct { name, fields } => {
                let mut fmap = BTreeMap::new();
                for (fnm, fspec) in fields {
                    let fv = match fspec {
                        ParamFieldSpec::Bool => SeedVal::Bool(false),
                        ParamFieldSpec::Int(spec) => SeedVal::Int(*spec, 0),
                    };
                    fmap.insert(fnm.clone(), fv);
                }
                SeedVal::WireStruct {
                    name: name.clone(),
                    fields: fmap,
                }
            }
        };
        values.insert(p.name.clone(), v);
    }
    Seed { values }
}

fn collect_symbolic_requires(
    func: &FnDecl,
    params: &[FuzzParam],
    module: &Module,
    dir: &DirModule,
) -> Vec<String> {
    let mut out = Vec::new();
    let zero_seed = build_zero_seed(params);
    let init_env = build_initial_env(params, &zero_seed);

    for clause in &func.contracts {
        if clause.kind != ContractKind::Requires {
            continue;
        }
        let Some(eid) = clause.expr else {
            continue;
        };
        if let Some(sb) = eval_symbolic_bool_only(eid, &module.arena, &init_env, module, dir) {
            if !sb.is_const {
                out.push(sb.smt);
            }
        }
    }

    for p in params {
        let pdecl = &func.params[p.index];
        for pred in effective_refinement_predicates(&pdecl.ty, &dir.type_aliases) {
            let mut diags = DiagnosticBag::new();
            if let Some((mini_arena, eid)) = parse_standalone_expr(&pred, &mut diags) {
                if !diags.has_errors() {
                    let mut ref_env = init_env.clone();
                    if let Some(pv) = init_env.get(&p.name) {
                        ref_env.insert("self".to_string(), pv.clone());
                        ref_env.insert("value".to_string(), pv.clone());
                    }
                    if let Some(sb) =
                        eval_symbolic_bool_only(eid, &mini_arena, &ref_env, module, dir)
                    {
                        if !sb.is_const {
                            out.push(sb.smt);
                        }
                    }
                }
            }
        }
    }

    out
}

fn eval_symbolic_bool_only(
    eid: ExprId,
    arena: &AstArena,
    env: &BTreeMap<String, Val>,
    module: &Module,
    dir: &DirModule,
) -> Option<SymBool> {
    let mut interp = ConcolicInterp::new(module, dir, env.clone(), env.clone(), 512, true);
    match interp.eval_expr_in(eid, arena, None) {
        Ok(Val::Bool { sym, .. }) => sym,
        _ => None,
    }
}

fn seed_satisfies_requires(
    seed: &Seed,
    func: &FnDecl,
    params: &[FuzzParam],
    module: &Module,
    dir: &DirModule,
) -> bool {
    let init_env = build_initial_env(params, seed);

    for clause in &func.contracts {
        if clause.kind != ContractKind::Requires {
            continue;
        }
        let Some(eid) = clause.expr else {
            continue;
        };
        let mut interp =
            ConcolicInterp::new(module, dir, init_env.clone(), init_env.clone(), 512, false);
        match interp.eval_expr_in(eid, &module.arena, None) {
            Ok(Val::Bool { val: true, .. }) => {}
            _ => return false,
        }
    }

    for p in params {
        let pdecl = &func.params[p.index];
        for pred in effective_refinement_predicates(&pdecl.ty, &dir.type_aliases) {
            let mut diags = DiagnosticBag::new();
            let Some((mini_arena, eid)) = parse_standalone_expr(&pred, &mut diags) else {
                continue;
            };
            if diags.has_errors() {
                continue;
            }
            let mut ref_env = init_env.clone();
            if let Some(pv) = init_env.get(&p.name) {
                ref_env.insert("self".to_string(), pv.clone());
                ref_env.insert("value".to_string(), pv.clone());
            }
            let mut interp = ConcolicInterp::new(module, dir, ref_env.clone(), ref_env, 512, false);
            match interp.eval_expr_in(eid, &mini_arena, None) {
                Ok(Val::Bool { val: true, .. }) => {}
                _ => return false,
            }
        }
    }

    true
}

// ---------------------------------------------------------------------------
// Bounded Concolic AST Interpreter
// ---------------------------------------------------------------------------

struct ExecResult {
    trace: Vec<PathCond>,
    sym_byte_decls: BTreeSet<String>,
    trap: Option<TrapEvent>,
}

fn execute_concolic(
    func: &FnDecl,
    params: &[FuzzParam],
    seed: &Seed,
    module: &Module,
    dir: &DirModule,
    max_steps: usize,
) -> ExecResult {
    let init_env = build_initial_env(params, seed);
    let mut interp = ConcolicInterp::new(module, dir, init_env.clone(), init_env, max_steps, false);

    let FnBody::Block(stmts) = &func.body else {
        return ExecResult {
            trace: Vec::new(),
            sym_byte_decls: BTreeSet::new(),
            trap: None,
        };
    };

    let ctrl = interp.exec_block(stmts);
    let trap = match ctrl {
        Control::Trap(t) => Some(t),
        Control::Return(ret_val) => interp.check_ensures(func, ret_val),
        Control::Next => interp.check_ensures(func, Val::Unit),
        Control::Break | Control::Continue | Control::StepLimit => None,
    };

    ExecResult {
        trace: interp.trace,
        sym_byte_decls: interp.sym_byte_decls,
        trap,
    }
}

struct ConcolicInterp<'a> {
    module: &'a Module,
    dir: &'a DirModule,
    env: BTreeMap<String, Val>,
    old_env: BTreeMap<String, Val>,
    trace: Vec<PathCond>,
    sym_byte_decls: BTreeSet<String>,
    steps: usize,
    max_steps: usize,
    call_depth: usize,
    /// When `true`, evaluates `requires` symbolically without failing on concrete traps or short-circuiting `&&`/`||`.
    symbolic_contract_mode: bool,
}

impl<'a> ConcolicInterp<'a> {
    fn new(
        module: &'a Module,
        dir: &'a DirModule,
        env: BTreeMap<String, Val>,
        old_env: BTreeMap<String, Val>,
        max_steps: usize,
        symbolic_contract_mode: bool,
    ) -> Self {
        Self {
            module,
            dir,
            env,
            old_env,
            trace: Vec::new(),
            sym_byte_decls: BTreeSet::new(),
            steps: 0,
            max_steps,
            call_depth: 0,
            symbolic_contract_mode,
        }
    }

    fn tick(&mut self) -> Result<(), Control> {
        self.steps += 1;
        if self.steps > self.max_steps {
            Err(Control::StepLimit)
        } else {
            Ok(())
        }
    }

    fn record_branch(&mut self, site_id: usize, sym: Option<&SymBool>, taken: bool) {
        if self.symbolic_contract_mode {
            return;
        }
        let Some(sb) = sym else {
            return;
        };
        if sb.is_const {
            return;
        }
        if self
            .trace
            .last()
            .is_some_and(|p| !p.is_safety_guard && p.sym_pred == sb.smt && p.taken == taken)
        {
            return;
        }
        self.trace.push(PathCond {
            site_id,
            sym_pred: sb.smt.clone(),
            taken,
            is_safety_guard: false,
        });
    }

    fn record_safety_guard(&mut self, site_id: usize, sym_pred: String) {
        if self.symbolic_contract_mode || sym_pred.len() > MAX_SYM_EXPR_LEN {
            return;
        }
        if sym_pred == "true" || sym_pred == "false" {
            return;
        }
        self.trace.push(PathCond {
            site_id,
            sym_pred,
            taken: true,
            is_safety_guard: true,
        });
    }

    fn check_ensures(&mut self, func: &FnDecl, ret_val: Val) -> Option<TrapEvent> {
        let (is_ok, payload) = match ret_val {
            Val::Err(e) => (false, *e),
            Val::Ok(v) => (true, *v),
            other => (true, other),
        };
        let saved_env = self.env.clone();
        self.env.insert("result".to_string(), payload);
        self.env.insert(
            "ok".to_string(),
            Val::Bool {
                val: is_ok,
                sym: Some(SymBool::const_bool(is_ok)),
            },
        );
        let mut found_trap = None;
        for (idx, clause) in func.contracts.iter().enumerate() {
            if clause.kind != ContractKind::Ensures {
                continue;
            }
            let Some(eid) = clause.expr else {
                continue;
            };
            match self.eval_expr_in(eid, &self.module.arena, None) {
                Ok(Val::Bool { val: false, .. }) => {
                    found_trap = Some(TrapEvent {
                        kind: "ensures_violated".to_string(),
                        message: format!("postcondition `{}` violated", clause.expr_text),
                    });
                    break;
                }
                Ok(Val::Bool {
                    val: true,
                    sym: Some(sb),
                }) => {
                    if !sb.is_const {
                        self.record_safety_guard(0xE000_0000usize + idx, sb.smt);
                    }
                }
                Err(Control::Trap(t)) => {
                    found_trap = Some(t);
                    break;
                }
                _ => {}
            }
        }
        self.env = saved_env;
        found_trap
    }

    fn exec_block(&mut self, stmts: &[StmtId]) -> Control {
        let mut defers: Vec<Vec<StmtId>> = Vec::new();
        let mut outcome = Control::Next;
        for &sid in stmts {
            if let Err(c) = self.tick() {
                outcome = c;
                break;
            }
            if let Stmt::Defer { body } = self.module.arena.stmt(sid) {
                defers.push(body.clone());
                continue;
            }
            let c = self.exec_stmt(sid);
            if !matches!(c, Control::Next) {
                outcome = c;
                break;
            }
        }
        if !matches!(outcome, Control::Trap(_) | Control::StepLimit) {
            for dbody in defers.into_iter().rev() {
                let dc = self.exec_block(&dbody);
                if matches!(dc, Control::Trap(_) | Control::StepLimit) {
                    return dc;
                }
            }
        }
        outcome
    }

    fn exec_stmt(&mut self, sid: StmtId) -> Control {
        if self.module.arena.ghost_stmts.contains(&sid) {
            return Control::Next;
        }
        let stmt = self.module.arena.stmt(sid).clone();
        match stmt {
            Stmt::GhostBlock(_) | Stmt::Defer { .. } => Control::Next,
            Stmt::Break => Control::Break,
            Stmt::Continue => Control::Continue,
            Stmt::Return(opt_eid) => {
                let is_fail = self.module.arena.fail_stmts.contains(&sid);
                let val = match opt_eid {
                    Some(eid) => {
                        let exp = self.expected_int_spec_for_expr(eid);
                        match self.eval_expr_in(eid, &self.module.arena, exp) {
                            Ok(v) => v,
                            Err(c) => return c,
                        }
                    }
                    None => Val::Unit,
                };
                if is_fail {
                    Control::Return(Val::Err(Box::new(val)))
                } else {
                    Control::Return(val)
                }
            }
            Stmt::VarDecl { ty, name, init, .. } => {
                let expected = ty
                    .as_ref()
                    .and_then(|t| self.resolve_int_spec_of_typeref(t))
                    .or_else(|| self.expected_int_spec_for_expr(init));
                let val = match self.eval_expr_in(init, &self.module.arena, expected) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                let final_val = if let Some(spec) = expected {
                    val.coerce_int(spec).unwrap_or(val)
                } else {
                    val
                };
                let vname = self.module.arena.text.resolve(name).to_string();
                self.env.insert(vname, final_val);
                Control::Next
            }
            Stmt::Assign { target, op, value } => self.exec_assign(sid, target, op, value),
            Stmt::ExprStmt(eid) => match self.eval_expr_in(eid, &self.module.arena, None) {
                Ok(_) => Control::Next,
                Err(c) => c,
            },
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let cond_val = match self.eval_expr_in(cond, &self.module.arena, None) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                let (taken, sym) = match cond_val {
                    Val::Bool { val, sym } => (val, sym),
                    _ => return Control::Next,
                };
                self.record_branch(sid.0 as usize, sym.as_ref(), taken);
                if taken {
                    self.exec_block(&then_body)
                } else {
                    self.exec_block(&else_body)
                }
            }
            Stmt::While { cond, body } => {
                loop {
                    if let Err(c) = self.tick() {
                        return c;
                    }
                    let cond_val = match self.eval_expr_in(cond, &self.module.arena, None) {
                        Ok(v) => v,
                        Err(c) => return c,
                    };
                    let (taken, sym) = match cond_val {
                        Val::Bool { val, sym } => (val, sym),
                        _ => break,
                    };
                    self.record_branch(sid.0 as usize, sym.as_ref(), taken);
                    if !taken {
                        break;
                    }
                    match self.exec_block(&body) {
                        Control::Next | Control::Continue => {}
                        Control::Break => break,
                        other => return other,
                    }
                }
                Control::Next
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i_sid) = init {
                    let c = self.exec_stmt(i_sid);
                    if !matches!(c, Control::Next) {
                        return c;
                    }
                }
                loop {
                    if let Err(c) = self.tick() {
                        return c;
                    }
                    if let Some(c_eid) = cond {
                        let cond_val = match self.eval_expr_in(c_eid, &self.module.arena, None) {
                            Ok(v) => v,
                            Err(c) => return c,
                        };
                        let (taken, sym) = match cond_val {
                            Val::Bool { val, sym } => (val, sym),
                            _ => break,
                        };
                        self.record_branch(sid.0 as usize, sym.as_ref(), taken);
                        if !taken {
                            break;
                        }
                    }
                    match self.exec_block(&body) {
                        Control::Next | Control::Continue => {}
                        Control::Break => break,
                        other => return other,
                    }
                    if let Some(s_sid) = step {
                        let c = self.exec_stmt(s_sid);
                        if !matches!(c, Control::Next) {
                            return c;
                        }
                    }
                }
                Control::Next
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let s_val = match self.eval_expr_in(start, &self.module.arena, None) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                let e_val = match self.eval_expr_in(end, &self.module.arena, None) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                let (
                    Val::Int {
                        spec, val: mut cur, ..
                    },
                    Val::Int { val: limit, .. },
                ) = (s_val, e_val)
                else {
                    return Control::Next;
                };
                let vname = self.module.arena.text.resolve(var).to_string();
                while cur < limit {
                    if let Err(c) = self.tick() {
                        return c;
                    }
                    self.env
                        .insert(vname.clone(), Val::from_int_const(spec, cur, false));
                    match self.exec_block(&body) {
                        Control::Next | Control::Continue => {}
                        Control::Break => break,
                        other => return other,
                    }
                    cur = cur.saturating_add(1);
                }
                Control::Next
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let init_val = match self.eval_expr_in(init, &self.module.arena, None) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                match init_val {
                    Val::Some(inner) => {
                        let vname = self.module.arena.text.resolve(var).to_string();
                        self.env.insert(vname, *inner);
                        self.exec_block(&body)
                    }
                    Val::None => self.exec_block(&else_body),
                    other => {
                        let vname = self.module.arena.text.resolve(var).to_string();
                        self.env.insert(vname, other);
                        self.exec_block(&body)
                    }
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                let scr = match self.eval_expr_in(scrutinee, &self.module.arena, None) {
                    Ok(v) => v,
                    Err(c) => return c,
                };
                for (arm_idx, arm) in arms.iter().enumerate() {
                    let arm_site = ((sid.0 as usize) << 8) | (arm_idx & 0xFF);
                    if self.match_switch_pattern(&arm.pattern, &scr, arm_site) {
                        return self.exec_block(&arm.body);
                    }
                }
                Control::Next
            }
            Stmt::Parallel(body) | Stmt::Snapshot { body, .. } => self.exec_block(&body),
            Stmt::Foreach { .. } => Control::Next,
        }
    }

    fn match_switch_pattern(&mut self, pat: &SwitchPattern, scr: &Val, site_id: usize) -> bool {
        match pat {
            SwitchPattern::Default => true,
            SwitchPattern::Expr(peid) => {
                let exp = match scr {
                    Val::Int { spec, .. } => Some(*spec),
                    _ => None,
                };
                let Ok(pval) = self.eval_expr_in(*peid, &self.module.arena, exp) else {
                    return false;
                };
                match self.eval_eq_vals(scr, &pval, false) {
                    Ok(Val::Bool { val, sym }) => {
                        self.record_branch(site_id, sym.as_ref(), val);
                        val
                    }
                    _ => false,
                }
            }
            SwitchPattern::Some(bind) => match scr {
                Val::Some(inner) => {
                    if let Some(sym) = bind {
                        let name = self.module.arena.text.resolve(*sym).to_string();
                        self.env.insert(name, (**inner).clone());
                    }
                    true
                }
                _ => false,
            },
            SwitchPattern::None => matches!(scr, Val::None),
            SwitchPattern::Ok(bind) => match scr {
                Val::Ok(inner) => {
                    if let Some(sym) = bind {
                        let name = self.module.arena.text.resolve(*sym).to_string();
                        self.env.insert(name, (**inner).clone());
                    }
                    true
                }
                Val::Err(_) => false,
                other => {
                    if let Some(sym) = bind {
                        let name = self.module.arena.text.resolve(*sym).to_string();
                        self.env.insert(name, other.clone());
                    }
                    true
                }
            },
            SwitchPattern::Err(bind) => match scr {
                Val::Err(inner) => {
                    if let Some(sym) = bind {
                        let name = self.module.arena.text.resolve(*sym).to_string();
                        self.env.insert(name, (**inner).clone());
                    }
                    true
                }
                _ => false,
            },
        }
    }

    fn exec_assign(&mut self, sid: StmtId, target: ExprId, op: AssignOp, value: ExprId) -> Control {
        let Some(tname) = (match self.module.arena.expr(target) {
            Expr::Ident(sym) => Some(self.module.arena.text.resolve(*sym).to_string()),
            _ => None,
        }) else {
            return Control::Next;
        };
        let prev = self.env.get(&tname).cloned();
        let expected = match &prev {
            Some(Val::Int { spec, .. }) => Some(*spec),
            _ => self.expected_int_spec_for_expr(value),
        };
        let rhs = match self.eval_expr_in(value, &self.module.arena, expected) {
            Ok(v) => v,
            Err(c) => return c,
        };
        let next = match op {
            AssignOp::Assign => {
                if let Some(spec) = expected {
                    rhs.coerce_int(spec).unwrap_or(rhs)
                } else {
                    rhs
                }
            }
            AssignOp::AddAssign
            | AssignOp::SubAssign
            | AssignOp::MulAssign
            | AssignOp::DivAssign => {
                let Some(lhs) = prev else {
                    return Control::Next;
                };
                let bin_op = match op {
                    AssignOp::AddAssign => BinaryOp::Add,
                    AssignOp::SubAssign => BinaryOp::Sub,
                    AssignOp::MulAssign => BinaryOp::Mul,
                    AssignOp::DivAssign => BinaryOp::Div,
                    AssignOp::Assign => unreachable!(),
                };
                match self.eval_binary_vals(sid.0 as usize, bin_op, lhs, rhs) {
                    Ok(v) => v,
                    Err(c) => return c,
                }
            }
        };
        self.env.insert(tname, next);
        Control::Next
    }

    fn resolve_int_spec_of_typeref(&self, ty: &TypeRef) -> Option<IntSpec> {
        let unwrapped = unwrap_alias_type_ref(ty, &self.dir.type_aliases);
        parse_int_spec(&unwrapped.name)
    }

    fn expected_int_spec_for_expr(&self, eid: ExprId) -> Option<IntSpec> {
        self.dir
            .expr_types
            .get(&eid)
            .and_then(|t| self.resolve_int_spec_of_typeref(t))
    }

    fn eval_expr_in(
        &mut self,
        eid: ExprId,
        arena: &AstArena,
        expected: Option<IntSpec>,
    ) -> Result<Val, Control> {
        self.tick()?;
        if std::ptr::eq(arena, &self.module.arena) && self.module.arena.some_exprs.contains(&eid) {
            if let Expr::Call { args, .. } = arena.expr(eid) {
                if let Some(&arg0) = args.first() {
                    let inner = self.eval_expr_in(arg0, arena, expected)?;
                    return Ok(Val::Some(Box::new(inner)));
                }
            }
        }
        let expr = arena.expr(eid).clone();
        match expr {
            Expr::IntLit(raw) => {
                let Some((val, suffix_spec)) = parse_int_literal(&raw) else {
                    return Ok(Val::from_int_const(IntSpec::Signed(64), 0, true));
                };
                if let Some(spec) = suffix_spec {
                    return Ok(Val::from_int_const(spec, spec.wrap_i128(val), false));
                }
                if let Some(spec) = expected {
                    if spec.contains(val) {
                        return Ok(Val::from_int_const(spec, val, true));
                    }
                }
                if std::ptr::eq(arena, &self.module.arena) {
                    if let Some(spec) = self.expected_int_spec_for_expr(eid) {
                        if spec.contains(val) {
                            return Ok(Val::from_int_const(spec, val, true));
                        }
                    }
                }
                let default_spec = if val >= 0 && val <= i128::from(u64::MAX) {
                    if val > i128::from(i64::MAX) {
                        IntSpec::Unsigned(64)
                    } else {
                        IntSpec::Signed(64)
                    }
                } else {
                    IntSpec::Signed(64)
                };
                Ok(Val::from_int_const(default_spec, val, true))
            }
            Expr::BoolLit(b) => Ok(Val::Bool {
                val: b,
                sym: Some(SymBool::const_bool(b)),
            }),
            Expr::CharLit(byte, _) => Ok(Val::from_int_const(
                IntSpec::Unsigned(8),
                i128::from(byte),
                false,
            )),
            Expr::NoneLit => Ok(Val::None),
            Expr::OkVal(opt) => {
                let inner = match opt {
                    Some(inner_eid) => self.eval_expr_in(inner_eid, arena, expected)?,
                    None => Val::Unit,
                };
                Ok(Val::Ok(Box::new(inner)))
            }
            Expr::ErrVal(inner_eid) => {
                let inner = self.eval_expr_in(inner_eid, arena, None)?;
                Ok(Val::Err(Box::new(inner)))
            }
            Expr::Try(inner_eid) => {
                let v = self.eval_expr_in(inner_eid, arena, expected)?;
                match v {
                    Val::Ok(ok_v) => Ok(*ok_v),
                    Val::Err(err_v) => Err(Control::Return(Val::Err(err_v))),
                    other => Ok(other),
                }
            }
            Expr::Grouped(inner) | Expr::Ref(inner) | Expr::Move(inner) => {
                self.eval_expr_in(inner, arena, expected)
            }
            Expr::Ident(sym) => {
                let name = arena.text.resolve(sym);
                if let Some(v) = self.env.get(name) {
                    return Ok(v.clone());
                }
                if let Some(cv) = self.dir.const_values.get(name) {
                    return Ok(match cv {
                        dekker_dir::comptime::ConstValue::Int(i) => {
                            let spec = expected.unwrap_or(if *i < 0 {
                                IntSpec::Signed(64)
                            } else {
                                IntSpec::Unsigned(64)
                            });
                            Val::from_int_const(spec, *i, true)
                        }
                        dekker_dir::comptime::ConstValue::Bool(b) => Val::Bool {
                            val: *b,
                            sym: Some(SymBool::const_bool(*b)),
                        },
                    });
                }
                Ok(Val::Tag(name.to_string()))
            }
            Expr::Unary { op, rhs } => self.eval_unary(eid, op, rhs, arena, expected),
            Expr::Binary { op, lhs, rhs } => self.eval_binary(eid, op, lhs, rhs, arena, expected),
            Expr::Field { base, field } => self.eval_field(eid, base, field, arena),
            Expr::BitIndex { base, bit } => self.eval_bit_or_slice_index(eid, base, bit, arena),
            Expr::BitSlice { base, hi, lo } => self.eval_bit_slice(eid, base, hi, lo, arena),
            Expr::NumericConversion {
                receiver,
                method,
                target,
            } => self.eval_numeric_conversion(eid, receiver, method, target, arena),
            Expr::Call { callee, args } => self.eval_call(eid, callee, &args, arena),
            Expr::IsPattern {
                scrutinee,
                kind,
                binding,
            } => {
                let scr = self.eval_expr_in(scrutinee, arena, None)?;
                let matched = match (&scr, kind) {
                    (Val::Some(inner), PatternKind::Some)
                    | (Val::Ok(inner), PatternKind::Ok)
                    | (Val::Err(inner), PatternKind::Err) => {
                        if let Some(bsym) = binding {
                            let bname = arena.text.resolve(bsym).to_string();
                            self.env.insert(bname, (**inner).clone());
                        }
                        true
                    }
                    _ => false,
                };
                Ok(Val::Bool {
                    val: matched,
                    sym: None,
                })
            }
            Expr::StructLit { fields, .. } => {
                let mut fvals = BTreeMap::new();
                for (fsym, feid) in fields {
                    let fname = arena.text.resolve(fsym).to_string();
                    let fv = self.eval_expr_in(feid, arena, None)?;
                    fvals.insert(fname, fv);
                }
                Ok(Val::Struct { fields: fvals })
            }
            Expr::Switch { scrutinee, arms } => {
                let scr = self.eval_expr_in(scrutinee, arena, None)?;
                for (arm_idx, arm) in arms.iter().enumerate() {
                    let arm_site = ((eid.0 as usize) << 8) | (arm_idx & 0xFF);
                    if self.match_switch_pattern(&arm.pattern, &scr, arm_site) {
                        return self.eval_expr_in(arm.value, arena, expected);
                    }
                }
                Ok(Val::Unit)
            }
            _ => Ok(Val::Unit),
        }
    }

    fn eval_unary(
        &mut self,
        eid: ExprId,
        op: UnaryOp,
        rhs: ExprId,
        arena: &AstArena,
        expected: Option<IntSpec>,
    ) -> Result<Val, Control> {
        if op == UnaryOp::Neg {
            if let Expr::IntLit(s) = arena.expr(rhs) {
                if let Some((v, suffix)) = parse_int_literal(s) {
                    if let Some(neg) = v.checked_neg() {
                        if let Some(spec) = suffix {
                            return Ok(Val::from_int_const(spec, spec.wrap_i128(neg), false));
                        }
                        let spec = expected
                            .filter(|s| s.is_signed() && s.contains(neg))
                            .unwrap_or(IntSpec::Signed(64));
                        return Ok(Val::from_int_const(spec, neg, true));
                    }
                }
            }
        }
        let rv = self.eval_expr_in(rhs, arena, expected)?;
        match (op, rv) {
            (UnaryOp::Not, Val::Bool { val, sym }) => Ok(Val::Bool {
                val: !val,
                sym: sym.and_then(|s| s.negate()),
            }),
            (
                UnaryOp::Neg,
                Val::Int {
                    spec,
                    val,
                    sym,
                    is_untyped_lit,
                },
            ) => {
                if is_untyped_lit {
                    let neg = val.wrapping_neg();
                    let next_spec = if spec.is_signed() {
                        spec
                    } else {
                        IntSpec::Signed(spec.bits())
                    };
                    return Ok(Val::from_int_const(next_spec, neg, true));
                }
                if !spec.is_signed() {
                    if !self.symbolic_contract_mode {
                        return Err(Control::Trap(TrapEvent {
                            kind: "arith_underflow".to_string(),
                            message: format!("negation of unsigned value `{val}`"),
                        }));
                    }
                } else if val == spec.min_i128() {
                    if !self.symbolic_contract_mode {
                        return Err(Control::Trap(TrapEvent {
                            kind: "arith_overflow".to_string(),
                            message: format!("signed negation overflow on `{val}`"),
                        }));
                    }
                } else if let Some(ref s) = sym {
                    if !s.is_const {
                        let min_hex = spec.format_smt_const(spec.min_i128());
                        self.record_safety_guard(
                            eid.0 as usize,
                            format!("(not (= {} {min_hex}))", s.smt),
                        );
                    }
                }
                let next_sym = sym.and_then(|s| {
                    SymBv::expr(spec.bits(), format!("(bvneg {})", s.smt), s.is_const)
                });
                Ok(Val::Int {
                    spec,
                    val: val.wrapping_neg(),
                    sym: next_sym,
                    is_untyped_lit: false,
                })
            }
            (_, other) => Ok(other),
        }
    }

    fn eval_binary(
        &mut self,
        eid: ExprId,
        op: BinaryOp,
        lhs_id: ExprId,
        rhs_id: ExprId,
        arena: &AstArena,
        expected: Option<IntSpec>,
    ) -> Result<Val, Control> {
        match op {
            BinaryOp::And => {
                let lv = self.eval_expr_in(lhs_id, arena, None)?;
                let Val::Bool { val: lc, sym: ls } = lv else {
                    return Ok(Val::Bool {
                        val: false,
                        sym: None,
                    });
                };
                if self.symbolic_contract_mode {
                    let rv = self.eval_expr_in(rhs_id, arena, None)?;
                    let rs = match rv {
                        Val::Bool { sym, .. } => sym,
                        _ => None,
                    };
                    let sym = match (ls, rs) {
                        (Some(a), Some(b)) => SymBool::expr(
                            format!("(and {} {})", a.smt, b.smt),
                            a.is_const && b.is_const,
                        ),
                        (Some(a), None) => Some(a),
                        (None, Some(b)) => Some(b),
                        (None, None) => None,
                    };
                    return Ok(Val::Bool { val: lc, sym });
                }
                self.record_branch(lhs_id.0 as usize, ls.as_ref(), lc);
                if !lc {
                    return Ok(Val::Bool {
                        val: false,
                        sym: ls,
                    });
                }
                let rv = self.eval_expr_in(rhs_id, arena, None)?;
                let Val::Bool { val: rc, sym: rs } = rv else {
                    return Ok(Val::Bool {
                        val: false,
                        sym: None,
                    });
                };
                let combined = match (ls, rs) {
                    (Some(a), Some(b)) => {
                        if a.is_const {
                            Some(b)
                        } else if b.is_const {
                            Some(a)
                        } else {
                            SymBool::expr(format!("(and {} {})", a.smt, b.smt), false)
                        }
                    }
                    (_, Some(b)) => Some(b),
                    (Some(a), _) => Some(a),
                    _ => None,
                };
                Ok(Val::Bool {
                    val: rc,
                    sym: combined,
                })
            }
            BinaryOp::Or => {
                let lv = self.eval_expr_in(lhs_id, arena, None)?;
                let Val::Bool { val: lc, sym: ls } = lv else {
                    return Ok(Val::Bool {
                        val: false,
                        sym: None,
                    });
                };
                if self.symbolic_contract_mode {
                    let rv = self.eval_expr_in(rhs_id, arena, None)?;
                    let rs = match rv {
                        Val::Bool { sym, .. } => sym,
                        _ => None,
                    };
                    let sym = match (ls, rs) {
                        (Some(a), Some(b)) => SymBool::expr(
                            format!("(or {} {})", a.smt, b.smt),
                            a.is_const && b.is_const,
                        ),
                        _ => None,
                    };
                    return Ok(Val::Bool { val: lc, sym });
                }
                self.record_branch(lhs_id.0 as usize, ls.as_ref(), lc);
                if lc {
                    return Ok(Val::Bool { val: true, sym: ls });
                }
                let rv = self.eval_expr_in(rhs_id, arena, None)?;
                let Val::Bool { val: rc, sym: rs } = rv else {
                    return Ok(Val::Bool {
                        val: false,
                        sym: None,
                    });
                };
                let combined = match (ls, rs) {
                    (Some(a), Some(b)) => {
                        if a.is_const {
                            Some(b)
                        } else if b.is_const {
                            Some(a)
                        } else {
                            SymBool::expr(format!("(or {} {})", a.smt, b.smt), false)
                        }
                    }
                    (_, Some(b)) => Some(b),
                    (Some(a), _) => Some(a),
                    _ => None,
                };
                Ok(Val::Bool {
                    val: rc,
                    sym: combined,
                })
            }
            BinaryOp::Implies => {
                let lv = self.eval_expr_in(lhs_id, arena, None)?;
                let Val::Bool { val: lc, sym: ls } = lv else {
                    return Ok(Val::Bool {
                        val: true,
                        sym: None,
                    });
                };
                if !self.symbolic_contract_mode && !lc {
                    return Ok(Val::Bool {
                        val: true,
                        sym: ls.and_then(|a| a.negate()),
                    });
                }
                let rv = self.eval_expr_in(rhs_id, arena, None)?;
                let Val::Bool { val: rc, sym: rs } = rv else {
                    return Ok(Val::Bool {
                        val: true,
                        sym: None,
                    });
                };
                let combined = match (ls, rs) {
                    (Some(a), Some(b)) => SymBool::expr(
                        format!("(=> {} {})", a.smt, b.smt),
                        a.is_const && b.is_const,
                    ),
                    _ => None,
                };
                Ok(Val::Bool {
                    val: !lc || rc,
                    sym: combined,
                })
            }
            BinaryOp::Coalesce => {
                let lv = self.eval_expr_in(lhs_id, arena, expected)?;
                match lv {
                    Val::Some(inner) => Ok(*inner),
                    Val::None => self.eval_expr_in(rhs_id, arena, expected),
                    other => Ok(other),
                }
            }
            _ => {
                let lhs_exp = if matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                ) {
                    None
                } else {
                    expected
                };
                let lv = self.eval_expr_in(lhs_id, arena, lhs_exp)?;
                let rhs_exp = match &lv {
                    Val::Int {
                        spec,
                        is_untyped_lit: false,
                        ..
                    } => Some(*spec),
                    _ => lhs_exp,
                };
                let rv = self.eval_expr_in(rhs_id, arena, rhs_exp)?;
                self.eval_binary_vals(eid.0 as usize, op, lv, rv)
            }
        }
    }

    fn eval_eq_vals(&self, lhs: &Val, rhs: &Val, negate: bool) -> Result<Val, Control> {
        match (lhs, rhs) {
            (Val::Bool { val: a, sym: sa }, Val::Bool { val: b, sym: sb }) => {
                let res = if negate { a != b } else { a == b };
                let sym = match (sa, sb) {
                    (Some(x), Some(y)) => {
                        let base = format!("(= {} {})", x.smt, y.smt);
                        let expr = if negate {
                            format!("(not {base})")
                        } else {
                            base
                        };
                        SymBool::expr(expr, x.is_const && y.is_const)
                    }
                    _ => None,
                };
                Ok(Val::Bool { val: res, sym })
            }
            (Val::Tag(a), Val::Tag(b)) => Ok(Val::Bool {
                val: if negate { a != b } else { a == b },
                sym: Some(SymBool::const_bool(if negate { a != b } else { a == b })),
            }),
            (Val::Int { .. }, Val::Int { .. }) => {
                let (spec, a, sa, b, sb) = unify_int_pair(lhs, rhs)?;
                let _ = spec;
                let res = if negate { a != b } else { a == b };
                let sym = match (sa, sb) {
                    (Some(x), Some(y)) => {
                        let base = format!("(= {} {})", x.smt, y.smt);
                        let expr = if negate {
                            format!("(not {base})")
                        } else {
                            base
                        };
                        SymBool::expr(expr, x.is_const && y.is_const)
                    }
                    _ => None,
                };
                Ok(Val::Bool { val: res, sym })
            }
            _ => Ok(Val::Bool {
                val: negate,
                sym: None,
            }),
        }
    }

    fn eval_binary_vals(
        &mut self,
        site_id: usize,
        op: BinaryOp,
        lhs: Val,
        rhs: Val,
    ) -> Result<Val, Control> {
        if matches!(op, BinaryOp::Eq | BinaryOp::Ne) {
            return self.eval_eq_vals(&lhs, &rhs, op == BinaryOp::Ne);
        }
        let (spec, a, sa, b, sb) = unify_int_pair(&lhs, &rhs)?;
        let bits = spec.bits();
        let signed = spec.is_signed();

        match op {
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let res = match op {
                    BinaryOp::Lt => a < b,
                    BinaryOp::Le => a <= b,
                    BinaryOp::Gt => a > b,
                    BinaryOp::Ge => a >= b,
                    _ => unreachable!(),
                };
                let smt_op = match (signed, op) {
                    (false, BinaryOp::Lt) => "bvult",
                    (false, BinaryOp::Le) => "bvule",
                    (false, BinaryOp::Gt) => "bvugt",
                    (false, BinaryOp::Ge) => "bvuge",
                    (true, BinaryOp::Lt) => "bvslt",
                    (true, BinaryOp::Le) => "bvsle",
                    (true, BinaryOp::Gt) => "bvsgt",
                    (true, BinaryOp::Ge) => "bvsge",
                    _ => unreachable!(),
                };
                let sym = match (sa, sb) {
                    (Some(x), Some(y)) => SymBool::expr(
                        format!("({smt_op} {} {})", x.smt, y.smt),
                        x.is_const && y.is_const,
                    ),
                    _ => None,
                };
                Ok(Val::Bool { val: res, sym })
            }
            BinaryOp::Add => {
                let sum = a.saturating_add(b);
                if !spec.contains(sum) && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "arith_overflow".to_string(),
                        message: format!(
                            "{} addition overflow: `{a} + {b}` outside [{}..={}]",
                            if signed { "signed" } else { "unsigned" },
                            spec.min_i128(),
                            spec.max_i128()
                        ),
                    }));
                }
                if let (Some(x), Some(y)) = (&sa, &sb) {
                    if !x.is_const || !y.is_const {
                        let guard = if !signed {
                            format!("(bvuge (bvadd {} {}) {})", x.smt, y.smt, x.smt)
                        } else {
                            let msb = bits - 1;
                            let ma = format!("((_ extract {msb} {msb}) {})", x.smt);
                            let mb = format!("((_ extract {msb} {msb}) {})", y.smt);
                            let mr =
                                format!("((_ extract {msb} {msb}) (bvadd {} {}))", x.smt, y.smt);
                            format!("(or (not (= {ma} {mb})) (= {mr} {ma}))")
                        };
                        self.record_safety_guard(site_id, guard);
                    }
                }
                let sym = combine_bv2("bvadd", bits, sa, sb);
                Ok(Val::Int {
                    spec,
                    val: spec.wrap_i128(sum),
                    sym,
                    is_untyped_lit: false,
                })
            }
            BinaryOp::Sub => {
                let diff = a.saturating_sub(b);
                if !spec.contains(diff) && !self.symbolic_contract_mode {
                    let kind = if !signed {
                        "arith_underflow"
                    } else {
                        "arith_overflow"
                    };
                    return Err(Control::Trap(TrapEvent {
                        kind: kind.to_string(),
                        message: format!(
                            "{} subtraction {}: `{a} - {b}` outside [{}..={}]",
                            if signed { "signed" } else { "unsigned" },
                            if !signed { "underflow" } else { "overflow" },
                            spec.min_i128(),
                            spec.max_i128()
                        ),
                    }));
                }
                if let (Some(x), Some(y)) = (&sa, &sb) {
                    if !x.is_const || !y.is_const {
                        let guard = if !signed {
                            format!("(bvuge {} {})", x.smt, y.smt)
                        } else {
                            let msb = bits - 1;
                            let ma = format!("((_ extract {msb} {msb}) {})", x.smt);
                            let mb = format!("((_ extract {msb} {msb}) {})", y.smt);
                            let mr =
                                format!("((_ extract {msb} {msb}) (bvsub {} {}))", x.smt, y.smt);
                            format!("(or (= {ma} {mb}) (= {mr} {ma}))")
                        };
                        self.record_safety_guard(site_id, guard);
                    }
                }
                let sym = combine_bv2("bvsub", bits, sa, sb);
                Ok(Val::Int {
                    spec,
                    val: spec.wrap_i128(diff),
                    sym,
                    is_untyped_lit: false,
                })
            }
            BinaryOp::Mul => {
                let prod = a.checked_mul(b);
                let overflowed = prod.is_none_or(|p| !spec.contains(p));
                if overflowed && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "arith_overflow".to_string(),
                        message: format!(
                            "{} multiplication overflow: `{a} * {b}`",
                            if signed { "signed" } else { "unsigned" }
                        ),
                    }));
                }
                if let (Some(x), Some(y)) = (&sa, &sb) {
                    if (!x.is_const || !y.is_const)
                        && (bits <= 32 || x.is_const || y.is_const)
                        && !signed
                    {
                        let ext = bits;
                        let zero_hi = format_bv_const(bits, 0);
                        let guard = format!(
                            "(= ((_ extract {} {bits}) (bvmul ((_ zero_extend {ext}) {}) ((_ zero_extend {ext}) {}))) {zero_hi})",
                            bits * 2 - 1,
                            x.smt,
                            y.smt
                        );
                        self.record_safety_guard(site_id, guard);
                    }
                }
                let sym = combine_bv2("bvmul", bits, sa, sb);
                Ok(Val::Int {
                    spec,
                    val: spec.wrap_i128(prod.unwrap_or(0)),
                    sym,
                    is_untyped_lit: false,
                })
            }
            BinaryOp::Div | BinaryOp::Rem => {
                if b == 0 && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "div_by_zero".to_string(),
                        message: format!(
                            "{} by zero (`{a} {} 0`)",
                            if op == BinaryOp::Div {
                                "division"
                            } else {
                                "remainder"
                            },
                            if op == BinaryOp::Div { "/" } else { "%" }
                        ),
                    }));
                }
                if signed && a == spec.min_i128() && b == -1 && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "arith_overflow".to_string(),
                        message: format!("signed INT_MIN / -1 overflow (`{a} / -1`)"),
                    }));
                }
                if let Some(y) = &sb {
                    if !y.is_const {
                        let zero = format_bv_const(bits, 0);
                        self.record_safety_guard(site_id, format!("(not (= {} {zero}))", y.smt));
                    }
                }
                if signed {
                    if let (Some(x), Some(y)) = (&sa, &sb) {
                        if !x.is_const || !y.is_const {
                            let min_c = spec.format_smt_const(spec.min_i128());
                            let neg1 = spec.format_smt_const(-1);
                            self.record_safety_guard(
                                site_id,
                                format!("(not (and (= {} {min_c}) (= {} {neg1})))", x.smt, y.smt),
                            );
                        }
                    }
                }
                let out_v = if b == 0 {
                    0
                } else if op == BinaryOp::Div {
                    a.wrapping_div(b)
                } else {
                    a.wrapping_rem(b)
                };
                let smt_op = match (signed, op) {
                    (false, BinaryOp::Div) => "bvudiv",
                    (false, BinaryOp::Rem) => "bvurem",
                    (true, BinaryOp::Div) => "bvsdiv",
                    (true, BinaryOp::Rem) => "bvsrem",
                    _ => unreachable!(),
                };
                let sym = combine_bv2(smt_op, bits, sa, sb);
                Ok(Val::Int {
                    spec,
                    val: spec.wrap_i128(out_v),
                    sym,
                    is_untyped_lit: false,
                })
            }
            BinaryOp::AddWrap => Ok(Val::Int {
                spec,
                val: spec.wrap_i128(a.wrapping_add(b)),
                sym: combine_bv2("bvadd", bits, sa, sb),
                is_untyped_lit: false,
            }),
            BinaryOp::SubWrap => Ok(Val::Int {
                spec,
                val: spec.wrap_i128(a.wrapping_sub(b)),
                sym: combine_bv2("bvsub", bits, sa, sb),
                is_untyped_lit: false,
            }),
            BinaryOp::MulWrap => Ok(Val::Int {
                spec,
                val: spec.wrap_i128(a.wrapping_mul(b)),
                sym: combine_bv2("bvmul", bits, sa, sb),
                is_untyped_lit: false,
            }),
            BinaryOp::AddSat => Ok(Val::Int {
                spec,
                val: spec.clamp_i128(a.saturating_add(b)),
                sym: None,
                is_untyped_lit: false,
            }),
            BinaryOp::SubSat => Ok(Val::Int {
                spec,
                val: spec.clamp_i128(a.saturating_sub(b)),
                sym: None,
                is_untyped_lit: false,
            }),
            BinaryOp::MulSat => Ok(Val::Int {
                spec,
                val: spec.clamp_i128(a.saturating_mul(b)),
                sym: None,
                is_untyped_lit: false,
            }),
            BinaryOp::BitAnd => Ok(Val::Int {
                spec,
                val: spec.decode_u64_bits(spec.to_u64_bits(a) & spec.to_u64_bits(b)),
                sym: combine_bv2("bvand", bits, sa, sb),
                is_untyped_lit: false,
            }),
            BinaryOp::BitOr => Ok(Val::Int {
                spec,
                val: spec.decode_u64_bits(spec.to_u64_bits(a) | spec.to_u64_bits(b)),
                sym: combine_bv2("bvor", bits, sa, sb),
                is_untyped_lit: false,
            }),
            BinaryOp::BitXor => Ok(Val::Int {
                spec,
                val: spec.decode_u64_bits(spec.to_u64_bits(a) ^ spec.to_u64_bits(b)),
                sym: combine_bv2("bvxor", bits, sa, sb),
                is_untyped_lit: false,
            }),
            BinaryOp::Shl | BinaryOp::Shr => {
                if (b < 0 || b >= i128::from(bits)) && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "shift_overflow".to_string(),
                        message: format!("shift count `{b}` out of range 0..{bits}"),
                    }));
                }
                if let Some(y) = &sb {
                    if !y.is_const {
                        let w_const = format_bv_const(bits, u128::from(bits));
                        let guard = if signed {
                            let zero = format_bv_const(bits, 0);
                            format!("(and (bvsge {} {zero}) (bvslt {} {w_const}))", y.smt, y.smt)
                        } else {
                            format!("(bvult {} {w_const})", y.smt)
                        };
                        self.record_safety_guard(site_id, guard);
                    }
                }
                let sh = (b.clamp(0, i128::from(bits - 1))) as u32;
                let out_v = if op == BinaryOp::Shl {
                    spec.decode_u64_bits(spec.to_u64_bits(a).wrapping_shl(sh))
                } else if signed {
                    a >> sh
                } else {
                    spec.decode_u64_bits(spec.to_u64_bits(a).wrapping_shr(sh))
                };
                let smt_op = match (op, signed) {
                    (BinaryOp::Shl, _) => "bvshl",
                    (BinaryOp::Shr, false) => "bvlshr",
                    (BinaryOp::Shr, true) => "bvashr",
                    _ => unreachable!(),
                };
                Ok(Val::Int {
                    spec,
                    val: out_v,
                    sym: combine_bv2(smt_op, bits, sa, sb),
                    is_untyped_lit: false,
                })
            }
            _ => Ok(Val::Unit),
        }
    }

    fn eval_field(
        &mut self,
        eid: ExprId,
        base: ExprId,
        field: dekker_front::ast::SymId,
        arena: &AstArena,
    ) -> Result<Val, Control> {
        let fname = arena.text.resolve(field);
        if let Expr::Ident(bsym) = arena.expr(base) {
            let bname = arena.text.resolve(*bsym);
            if let Some(spec) = parse_int_spec(bname) {
                if fname == "MaxValue" {
                    return Ok(Val::from_int_const(spec, spec.max_i128(), false));
                }
                if fname == "MinValue" {
                    return Ok(Val::from_int_const(spec, spec.min_i128(), false));
                }
            }
            if let Some(&e_idx) = self.dir.enum_index.get(bname) {
                let en = &self.module.enums[e_idx];
                let mut next_val = 0i64;
                for v in &en.variants {
                    let cur = v.value.unwrap_or(next_val);
                    if v.name == fname {
                        return Ok(Val::from_int_const(
                            IntSpec::Signed(32),
                            i128::from(cur),
                            false,
                        ));
                    }
                    next_val = cur.saturating_add(1);
                }
            }
        }
        let bval = self.eval_expr_in(base, arena, None)?;
        match bval {
            Val::ByteSlice { bytes, sym_len, .. } if fname == "Len" || fname == "len" => {
                let len_spec = if std::ptr::eq(arena, &self.module.arena) {
                    self.expected_int_spec_for_expr(eid)
                        .unwrap_or(if fname == "Len" {
                            IntSpec::Unsigned(32)
                        } else {
                            IntSpec::Unsigned(64)
                        })
                } else if fname == "Len" {
                    IntSpec::Unsigned(32)
                } else {
                    IntSpec::Unsigned(64)
                };
                let sym = sym_len.and_then(|s| s.coerce_width(len_spec.bits(), false));
                Ok(Val::Int {
                    spec: len_spec,
                    val: bytes.len() as i128,
                    sym,
                    is_untyped_lit: false,
                })
            }
            Val::Struct { fields, .. } => Ok(fields.get(fname).cloned().unwrap_or(Val::Unit)),
            _ => Ok(Val::Unit),
        }
    }

    fn eval_bit_or_slice_index(
        &mut self,
        eid: ExprId,
        base: ExprId,
        idx_eid: ExprId,
        arena: &AstArena,
    ) -> Result<Val, Control> {
        let bval = self.eval_expr_in(base, arena, None)?;
        let ival = self.eval_expr_in(idx_eid, arena, None)?;
        match (bval, ival) {
            (
                Val::ByteSlice {
                    origin,
                    base_offset,
                    bytes,
                    sym_len,
                },
                Val::Int {
                    spec: idx_spec,
                    val: idx_v,
                    sym: idx_sym,
                    ..
                },
            ) => self.read_slice_int(
                eid.0 as usize,
                "slice_oob",
                origin.as_deref(),
                base_offset,
                &bytes,
                sym_len.as_ref(),
                idx_spec,
                idx_v,
                idx_sym.as_ref(),
                1,
                false,
                false,
            ),
            (
                Val::Int {
                    spec,
                    val: base_v,
                    sym: base_sym,
                    ..
                },
                Val::Int {
                    spec: idx_spec,
                    val: bit_v,
                    sym: bit_sym,
                    ..
                },
            ) => {
                let bits = spec.bits();
                if (bit_v < 0 || bit_v >= i128::from(bits)) && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "bit_oob".to_string(),
                        message: format!(
                            "bit index `{bit_v}` out of bounds for {bits}-bit integer"
                        ),
                    }));
                }
                if let Some(bs) = &bit_sym {
                    if !bs.is_const {
                        let w_c = format_bv_const(idx_spec.bits(), u128::from(bits));
                        let guard = if idx_spec.is_signed() {
                            let z = format_bv_const(idx_spec.bits(), 0);
                            format!("(and (bvsge {} {z}) (bvslt {} {w_c}))", bs.smt, bs.smt)
                        } else {
                            format!("(bvult {} {w_c})", bs.smt)
                        };
                        self.record_safety_guard(eid.0 as usize, guard);
                    }
                }
                let b_idx = bit_v.clamp(0, i128::from(bits - 1)) as u32;
                let res = ((spec.to_u64_bits(base_v) >> b_idx) & 1) != 0;
                let sym = base_sym.and_then(|s| {
                    if bit_sym.as_ref().is_none_or(|b| b.is_const) {
                        SymBool::expr(
                            format!("(= ((_ extract {b_idx} {b_idx}) {}) #b1)", s.smt),
                            s.is_const,
                        )
                    } else {
                        None
                    }
                });
                Ok(Val::Bool { val: res, sym })
            }
            _ => Ok(Val::Unit),
        }
    }

    fn eval_bit_slice(
        &mut self,
        eid: ExprId,
        base: ExprId,
        hi: ExprId,
        lo: ExprId,
        arena: &AstArena,
    ) -> Result<Val, Control> {
        let bval = self.eval_expr_in(base, arena, None)?;
        let hi_v = self.eval_expr_in(hi, arena, None)?;
        let lo_v = self.eval_expr_in(lo, arena, None)?;
        let (
            Val::Int {
                spec,
                val: base_v,
                sym: base_sym,
                ..
            },
            Val::Int { val: hi_n, .. },
            Val::Int { val: lo_n, .. },
        ) = (bval, hi_v, lo_v)
        else {
            return Ok(Val::Unit);
        };
        let bits = spec.bits();
        if (lo_n < 0 || hi_n < lo_n || hi_n >= i128::from(bits)) && !self.symbolic_contract_mode {
            return Err(Control::Trap(TrapEvent {
                kind: "bit_oob".to_string(),
                message: format!("bit slice `{hi_n}..{lo_n}` out of bounds for {bits}-bit integer"),
            }));
        }
        let lo_u = lo_n.clamp(0, i128::from(bits - 1)) as u32;
        let hi_u = hi_n.clamp(i128::from(lo_u), i128::from(bits - 1)) as u32;
        let width = hi_u - lo_u + 1;
        let mask = if width >= 64 {
            u64::MAX
        } else {
            (1u64 << width) - 1
        };
        let sliced = (spec.to_u64_bits(base_v) >> lo_u) & mask;
        let sym = base_sym.and_then(|s| {
            let ext = bits - width;
            let smt = if ext > 0 {
                format!(
                    "((_ zero_extend {ext}) ((_ extract {hi_u} {lo_u}) {}))",
                    s.smt
                )
            } else {
                format!("((_ extract {hi_u} {lo_u}) {})", s.smt)
            };
            SymBv::expr(bits, smt, s.is_const)
        });
        let _ = eid;
        Ok(Val::Int {
            spec,
            val: spec.decode_u64_bits(sliced),
            sym,
            is_untyped_lit: false,
        })
    }

    fn eval_numeric_conversion(
        &mut self,
        eid: ExprId,
        receiver: ExprId,
        method: dekker_front::ast::SymId,
        target: dekker_front::ast::SymId,
        arena: &AstArena,
    ) -> Result<Val, Control> {
        let rv = self.eval_expr_in(receiver, arena, None)?;
        let mname = arena.text.resolve(method);
        let tname = arena.text.resolve(target);
        let Some(target_spec) = parse_int_spec(tname) else {
            return Ok(rv);
        };
        let Val::Int {
            spec: src_spec,
            val,
            sym,
            ..
        } = rv
        else {
            return Ok(rv);
        };
        match mname {
            "ProvenTo" => {
                if !target_spec.contains(val) && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "proven_to_oob".to_string(),
                        message: format!(
                            "ProvenTo<{tname}>() range violation: value `{val}` outside [{}..={}]",
                            target_spec.min_i128(),
                            target_spec.max_i128()
                        ),
                    }));
                }
                if let Some(s) = &sym {
                    if !s.is_const {
                        let w = src_spec.bits().max(target_spec.bits()) + 1;
                        if let Some(ext) = s.coerce_width(w, src_spec.is_signed()) {
                            let lo_c = format_bv_const(w, target_spec.min_i128() as u128);
                            let hi_c = format_bv_const(w, target_spec.max_i128() as u128);
                            let guard = format!(
                                "(and (bvsge {} {lo_c}) (bvsle {} {hi_c}))",
                                ext.smt, ext.smt
                            );
                            self.record_safety_guard(eid.0 as usize, guard);
                        }
                    }
                }
                let next_sym =
                    sym.and_then(|s| s.coerce_width(target_spec.bits(), src_spec.is_signed()));
                Ok(Val::Int {
                    spec: target_spec,
                    val: target_spec.wrap_i128(val),
                    sym: next_sym,
                    is_untyped_lit: false,
                })
            }
            "ClampTo" => Ok(Val::Int {
                spec: target_spec,
                val: target_spec.clamp_i128(val),
                sym: None,
                is_untyped_lit: false,
            }),
            "TryTo" => {
                if target_spec.contains(val) {
                    let next_sym =
                        sym.and_then(|s| s.coerce_width(target_spec.bits(), src_spec.is_signed()));
                    Ok(Val::Some(Box::new(Val::Int {
                        spec: target_spec,
                        val,
                        sym: next_sym,
                        is_untyped_lit: false,
                    })))
                } else {
                    Ok(Val::None)
                }
            }
            _ => Ok(Val::Int {
                spec: target_spec,
                val: target_spec.wrap_i128(val),
                sym: sym.and_then(|s| s.coerce_width(target_spec.bits(), src_spec.is_signed())),
                is_untyped_lit: false,
            }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn read_slice_int(
        &mut self,
        site_id: usize,
        trap_kind: &str,
        origin: Option<&str>,
        base_offset: usize,
        bytes: &[u8],
        sym_len: Option<&SymBv>,
        idx_spec: IntSpec,
        idx_v: i128,
        idx_sym: Option<&SymBv>,
        width_bytes: usize,
        big_endian: bool,
        signed: bool,
    ) -> Result<Val, Control> {
        let oob = idx_v < 0
            || (idx_v as u128).saturating_add(width_bytes as u128) > (bytes.len() as u128);
        if oob && !self.symbolic_contract_mode {
            return Err(Control::Trap(TrapEvent {
                kind: trap_kind.to_string(),
                message: format!(
                    "out-of-bounds read of {width_bytes} byte(s) at offset `{idx_v}` (slice len = {})",
                    bytes.len()
                ),
            }));
        }

        if let (Some(ls), Some(os)) = (sym_len, idx_sym) {
            if !ls.is_const || !os.is_const {
                if idx_spec.is_signed() && !os.is_const {
                    let z = format_bv_const(idx_spec.bits(), 0);
                    self.record_safety_guard(site_id, format!("(bvsge {} {z})", os.smt));
                }
                if let (Some(off64), Some(len64)) = (
                    os.coerce_width(64, idx_spec.is_signed()),
                    ls.coerce_width(64, false),
                ) {
                    let w64 = format_bv_const(64, width_bytes as u128);
                    let guard = format!(
                        "(and (bvule {} {}) (bvule (bvadd {} {w64}) {}))",
                        off64.smt, len64.smt, off64.smt, len64.smt
                    );
                    self.record_safety_guard(site_id, guard);
                }
            }
        }

        let ret_spec = if signed {
            IntSpec::Signed((width_bytes * 8) as u32)
        } else {
            IntSpec::Unsigned((width_bytes * 8) as u32)
        };
        if oob {
            return Ok(Val::from_int_const(ret_spec, 0, false));
        }

        let idx = idx_v as usize;
        let slice_part = &bytes[idx..idx + width_bytes];
        let mut raw_u64 = 0u64;
        if big_endian {
            for &b in slice_part {
                raw_u64 = (raw_u64 << 8) | u64::from(b);
            }
        } else {
            for &b in slice_part.iter().rev() {
                raw_u64 = (raw_u64 << 8) | u64::from(b);
            }
        }

        // If the offset was symbolic, pin its value for sound byte-symbol association.
        if let Some(os) = idx_sym {
            if !os.is_const {
                let pinned = format_bv_const(idx_spec.bits(), idx as u128);
                self.record_branch(
                    site_id ^ 0x5A5A_0001,
                    SymBool::expr(format!("(= {} {pinned})", os.smt), false).as_ref(),
                    true,
                );
            }
        }

        let abs_start = base_offset.saturating_add(idx);
        let sym = if let Some(orig) = origin {
            if abs_start.saturating_add(width_bytes) <= MAX_SYM_BYTES {
                let mut byte_names = Vec::with_capacity(width_bytes);
                for i in 0..width_bytes {
                    let bname = format!("byte_{orig}_{}", abs_start + i);
                    self.sym_byte_decls.insert(bname.clone());
                    byte_names.push(bname);
                }
                let smt = if width_bytes == 1 {
                    byte_names[0].clone()
                } else {
                    // SMT-LIB2 `(concat hi ... lo)`: MSB first.
                    if !big_endian {
                        byte_names.reverse();
                    }
                    format!("(concat {})", byte_names.join(" "))
                };
                SymBv::expr((width_bytes * 8) as u32, smt, false)
            } else {
                None
            }
        } else {
            None
        };

        Ok(Val::Int {
            spec: ret_spec,
            val: ret_spec.decode_u64_bits(raw_u64),
            sym,
            is_untyped_lit: false,
        })
    }

    fn eval_call(
        &mut self,
        eid: ExprId,
        callee: ExprId,
        args: &[ExprId],
        arena: &AstArena,
    ) -> Result<Val, Control> {
        match arena.expr(callee).clone() {
            Expr::Ident(sym) => {
                let fname = arena.text.resolve(sym);
                match fname {
                    "old" if args.len() == 1 => {
                        let saved = std::mem::replace(&mut self.env, self.old_env.clone());
                        let res = self.eval_expr_in(args[0], arena, None);
                        self.env = saved;
                        res
                    }
                    "Assert" if args.len() == 1 => {
                        let cv = self.eval_expr_in(args[0], arena, None)?;
                        if let Val::Bool { val, sym } = cv {
                            if !val && !self.symbolic_contract_mode {
                                return Err(Control::Trap(TrapEvent {
                                    kind: "assert_failed".to_string(),
                                    message: format!(
                                        "assertion `{}` failed",
                                        dekker_front::ast::format_expr_canonical(arena, args[0])
                                    ),
                                }));
                            }
                            if val {
                                if let Some(sb) = sym {
                                    if !sb.is_const {
                                        self.record_safety_guard(eid.0 as usize, sb.smt);
                                    }
                                }
                            }
                        }
                        Ok(Val::Unit)
                    }
                    "Print" | "PrintStr" | "PrintU64" | "PrintI64" | "PrintF32" => {
                        for &a in args {
                            let _ = self.eval_expr_in(a, arena, None)?;
                        }
                        Ok(Val::Unit)
                    }
                    "secret_eq" if args.len() == 2 => {
                        let a = self.eval_expr_in(args[0], arena, None)?;
                        let b = self.eval_expr_in(args[1], arena, None)?;
                        self.eval_eq_vals(&a, &b, false)
                    }
                    "Some" | "some" if args.len() == 1 => {
                        let inner = self.eval_expr_in(args[0], arena, None)?;
                        Ok(Val::Some(Box::new(inner)))
                    }
                    _ => self.eval_user_fn_call(fname, args, arena),
                }
            }
            Expr::Field { base, field } => {
                let method = arena.text.resolve(field);
                // Check static wire-struct decode calls: `WireName.Decode(buf)` / `WireName.TryDecode(buf)`
                if let Expr::Ident(bsym) = arena.expr(base) {
                    let bname = arena.text.resolve(*bsym);
                    if let Some(layout) = self.dir.wire_layouts.get(bname).cloned() {
                        if matches!(method, "Decode" | "TryDecode") && args.len() == 1 {
                            let buf_val = self.eval_expr_in(args[0], arena, None)?;
                            return self.decode_wire_from_slice(
                                eid.0 as usize,
                                bname,
                                &layout,
                                buf_val,
                                0,
                                method == "TryDecode",
                            );
                        }
                    }
                }

                let recv = self.eval_expr_in(base, arena, None)?;
                let mut eval_args = Vec::with_capacity(args.len());
                for &a in args {
                    eval_args.push(self.eval_expr_in(a, arena, None)?);
                }
                self.eval_method_call(eid.0 as usize, recv, method, eval_args)
            }
            _ => {
                for &a in args {
                    let _ = self.eval_expr_in(a, arena, None)?;
                }
                Ok(Val::Unit)
            }
        }
    }

    fn eval_method_call(
        &mut self,
        site_id: usize,
        recv: Val,
        method: &str,
        args: Vec<Val>,
    ) -> Result<Val, Control> {
        let Val::ByteSlice {
            origin,
            base_offset,
            bytes,
            sym_len,
        } = recv
        else {
            return Ok(Val::Unit);
        };

        let wire_spec = match method {
            "u8" => Some((1usize, false, false)),
            "i8" => Some((1, false, true)),
            "u16_le" => Some((2, false, false)),
            "u16_be" => Some((2, true, false)),
            "i16_le" => Some((2, false, true)),
            "i16_be" => Some((2, true, true)),
            "u32_le" => Some((4, false, false)),
            "u32_be" => Some((4, true, false)),
            "i32_le" => Some((4, false, true)),
            "i32_be" => Some((4, true, true)),
            "u64_le" => Some((8, false, false)),
            "u64_be" => Some((8, true, false)),
            "i64_le" => Some((8, false, true)),
            "i64_be" => Some((8, true, true)),
            _ => None,
        };
        if let Some((width, be, signed)) = wire_spec {
            let Some(Val::Int {
                spec: idx_spec,
                val: idx_v,
                sym: idx_sym,
                ..
            }) = args.first()
            else {
                return Ok(Val::Unit);
            };
            return self.read_slice_int(
                site_id,
                "wire_oob",
                origin.as_deref(),
                base_offset,
                &bytes,
                sym_len.as_ref(),
                *idx_spec,
                *idx_v,
                idx_sym.as_ref(),
                width,
                be,
                signed,
            );
        }

        match method {
            "get" if args.len() == 1 => {
                let Val::Int {
                    spec: idx_spec,
                    val: idx_v,
                    sym: idx_sym,
                    ..
                } = &args[0]
                else {
                    return Ok(Val::Unit);
                };
                self.read_slice_int(
                    site_id,
                    "slice_oob",
                    origin.as_deref(),
                    base_offset,
                    &bytes,
                    sym_len.as_ref(),
                    *idx_spec,
                    *idx_v,
                    idx_sym.as_ref(),
                    1,
                    false,
                    false,
                )
            }
            "SubSpan" | "slice" if args.len() == 2 => {
                let (
                    Val::Int {
                        spec: off_spec,
                        val: off_v,
                        sym: off_sym,
                        ..
                    },
                    Val::Int {
                        spec: len_spec,
                        val: len_v,
                        sym: len_sym,
                        ..
                    },
                ) = (&args[0], &args[1])
                else {
                    return Ok(Val::Unit);
                };
                let oob = *off_v < 0
                    || *len_v < 0
                    || (*off_v as u128).saturating_add(*len_v as u128) > (bytes.len() as u128);
                if oob && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "slice_oob".to_string(),
                        message: format!(
                            "out-of-bounds subslice `{method}({off_v}, {len_v})` on slice of len {}",
                            bytes.len()
                        ),
                    }));
                }
                if let (Some(ls), Some(os), Some(ns)) = (&sym_len, off_sym, len_sym) {
                    if !ls.is_const || !os.is_const || !ns.is_const {
                        if let (Some(o64), Some(n64), Some(l64)) = (
                            os.coerce_width(64, off_spec.is_signed()),
                            ns.coerce_width(64, len_spec.is_signed()),
                            ls.coerce_width(64, false),
                        ) {
                            let guard = format!(
                                "(and (bvule {} {}) (bvule {} (bvsub {} {})))",
                                o64.smt, l64.smt, n64.smt, l64.smt, o64.smt
                            );
                            self.record_safety_guard(site_id, guard);
                        }
                    }
                }
                if oob {
                    return Ok(Val::ByteSlice {
                        origin,
                        base_offset,
                        bytes: Vec::new(),
                        sym_len: Some(SymBv::const_bv(64, 0)),
                    });
                }
                let off_u = *off_v as usize;
                let len_u = *len_v as usize;
                let next_sym_len = len_sym
                    .as_ref()
                    .and_then(|s| s.coerce_width(64, len_spec.is_signed()));
                Ok(Val::ByteSlice {
                    origin,
                    base_offset: base_offset.saturating_add(off_u),
                    bytes: bytes[off_u..off_u + len_u].to_vec(),
                    sym_len: next_sym_len,
                })
            }
            "subslice" if args.len() == 2 => {
                let (
                    Val::Int {
                        spec: start_spec,
                        val: start_v,
                        sym: start_sym,
                        ..
                    },
                    Val::Int {
                        spec: end_spec,
                        val: end_v,
                        sym: end_sym,
                        ..
                    },
                ) = (&args[0], &args[1])
                else {
                    return Ok(Val::Unit);
                };
                let oob = *start_v < 0
                    || *end_v < 0
                    || *start_v > *end_v
                    || (*end_v as u128) > (bytes.len() as u128);
                if oob && !self.symbolic_contract_mode {
                    return Err(Control::Trap(TrapEvent {
                        kind: "slice_oob".to_string(),
                        message: format!(
                            "out-of-bounds subslice `subslice({start_v}, {end_v})` on slice of len {}",
                            bytes.len()
                        ),
                    }));
                }
                if let (Some(ls), Some(ss), Some(es)) = (&sym_len, start_sym, end_sym) {
                    if !ls.is_const || !ss.is_const || !es.is_const {
                        if start_spec.is_signed() && !ss.is_const {
                            let z = format_bv_const(start_spec.bits(), 0);
                            self.record_safety_guard(site_id, format!("(bvsge {} {z})", ss.smt));
                        }
                        if end_spec.is_signed() && !es.is_const {
                            let z = format_bv_const(end_spec.bits(), 0);
                            self.record_safety_guard(site_id, format!("(bvsge {} {z})", es.smt));
                        }
                        if let (Some(s64), Some(e64), Some(l64)) = (
                            ss.coerce_width(64, start_spec.is_signed()),
                            es.coerce_width(64, end_spec.is_signed()),
                            ls.coerce_width(64, false),
                        ) {
                            let guard = format!(
                                "(and (bvule {} {}) (bvule {} {}))",
                                s64.smt, e64.smt, e64.smt, l64.smt
                            );
                            self.record_safety_guard(site_id, guard);
                        }
                    }
                }
                if oob {
                    return Ok(Val::ByteSlice {
                        origin,
                        base_offset,
                        bytes: Vec::new(),
                        sym_len: Some(SymBv::const_bv(64, 0)),
                    });
                }
                let start_u = *start_v as usize;
                let end_u = *end_v as usize;
                let next_sym_len = match (start_sym.as_ref(), end_sym.as_ref()) {
                    (Some(ss), Some(es)) => match (
                        ss.coerce_width(64, start_spec.is_signed()),
                        es.coerce_width(64, end_spec.is_signed()),
                    ) {
                        (Some(s64), Some(e64)) => {
                            if s64.is_const && e64.is_const {
                                Some(SymBv::const_bv(64, (end_u - start_u) as u128))
                            } else {
                                SymBv::expr(64, format!("(bvsub {} {})", e64.smt, s64.smt), false)
                            }
                        }
                        _ => None,
                    },
                    _ => None,
                };
                Ok(Val::ByteSlice {
                    origin,
                    base_offset: base_offset.saturating_add(start_u),
                    bytes: bytes[start_u..end_u].to_vec(),
                    sym_len: next_sym_len,
                })
            }
            "len" | "Len" if args.is_empty() => Ok(Val::Int {
                spec: if method == "Len" {
                    IntSpec::Unsigned(32)
                } else {
                    IntSpec::Unsigned(64)
                },
                val: bytes.len() as i128,
                sym: sym_len
                    .and_then(|s| s.coerce_width(if method == "Len" { 32 } else { 64 }, false)),
                is_untyped_lit: false,
            }),
            _ => Ok(Val::Unit),
        }
    }

    fn decode_wire_from_slice(
        &mut self,
        site_id: usize,
        wire_name: &str,
        layout: &WireLayout,
        buf_val: Val,
        offset: usize,
        is_try: bool,
    ) -> Result<Val, Control> {
        let Val::ByteSlice {
            origin,
            base_offset,
            bytes,
            sym_len,
        } = buf_val
        else {
            return Ok(Val::Unit);
        };
        let need = offset.saturating_add(layout.total_bytes as usize);
        let enough = bytes.len() >= need;
        if let Some(ls) = &sym_len {
            if !ls.is_const {
                let need_c = format_bv_const(64, need as u128);
                let pred = format!("(bvuge {} {need_c})", ls.smt);
                if is_try {
                    self.record_branch(site_id, SymBool::expr(pred, false).as_ref(), enough);
                } else if enough {
                    self.record_safety_guard(site_id, pred);
                }
            }
        }
        if !enough {
            if is_try {
                return Ok(Val::None);
            }
            if !self.symbolic_contract_mode {
                return Err(Control::Trap(TrapEvent {
                    kind: "wire_oob".to_string(),
                    message: format!(
                        "`{wire_name}.Decode` requires {need} bytes, got slice len {}",
                        bytes.len()
                    ),
                }));
            }
            return Ok(Val::Unit);
        }
        let be = layout.endian == WireEndian::Big;
        let mut fields = BTreeMap::new();
        for f in &layout.fields {
            let f_off = offset + f.offset as usize;
            let f_val = match &f.kind {
                WireFieldKind::Int { signed, bits } => self.read_slice_int(
                    site_id,
                    "wire_oob",
                    origin.as_deref(),
                    base_offset,
                    &bytes,
                    sym_len.as_ref(),
                    IntSpec::Unsigned(64),
                    f_off as i128,
                    Some(&SymBv::const_bv(64, f_off as u128)),
                    (*bits as usize) / 8,
                    be,
                    *signed,
                )?,
                WireFieldKind::Bool => {
                    let b = self.read_slice_int(
                        site_id,
                        "wire_oob",
                        origin.as_deref(),
                        base_offset,
                        &bytes,
                        sym_len.as_ref(),
                        IntSpec::Unsigned(64),
                        f_off as i128,
                        Some(&SymBv::const_bv(64, f_off as u128)),
                        1,
                        false,
                        false,
                    )?;
                    match b {
                        Val::Int { val, sym, .. } => Val::Bool {
                            val: val != 0,
                            sym: sym.and_then(|s| {
                                SymBool::expr(format!("(not (= {} #x00))", s.smt), s.is_const)
                            }),
                        },
                        _ => Val::Bool {
                            val: false,
                            sym: None,
                        },
                    }
                }
                _ => Val::Unit,
            };
            fields.insert(f.name.clone(), f_val);
        }
        let st = Val::Struct { fields };
        if is_try {
            Ok(Val::Some(Box::new(st)))
        } else {
            Ok(st)
        }
    }

    fn eval_user_fn_call(
        &mut self,
        fname: &str,
        args: &[ExprId],
        arena: &AstArena,
    ) -> Result<Val, Control> {
        let Some(&fn_idx) = self.dir.fn_index.get(fname) else {
            for &a in args {
                let _ = self.eval_expr_in(a, arena, None)?;
            }
            return Ok(Val::Unit);
        };
        if self.call_depth >= MAX_CALL_DEPTH {
            return Ok(Val::Unit);
        }
        let callee_fn = &self.module.functions[self.dir.functions[fn_idx].ast_index];
        let FnBody::Block(body) = &callee_fn.body else {
            return Ok(Val::Unit);
        };
        if callee_fn.params.len() != args.len() {
            return Ok(Val::Unit);
        }
        let mut child_env = BTreeMap::new();
        for (p, &a) in callee_fn.params.iter().zip(args.iter()) {
            let exp = self.resolve_int_spec_of_typeref(&p.ty);
            let av = self.eval_expr_in(a, arena, exp)?;
            let coerced = exp.and_then(|s| av.coerce_int(s)).unwrap_or(av);
            child_env.insert(p.name.clone(), coerced);
        }
        let saved_env = std::mem::replace(&mut self.env, child_env.clone());
        let saved_old = std::mem::replace(&mut self.old_env, child_env);
        self.call_depth += 1;
        let ctrl = self.exec_block(body);
        self.call_depth -= 1;
        self.env = saved_env;
        self.old_env = saved_old;

        match ctrl {
            Control::Return(v) => Ok(v),
            Control::Next => Ok(Val::Unit),
            Control::Trap(t) => Err(Control::Trap(t)),
            Control::StepLimit => Err(Control::StepLimit),
            Control::Break | Control::Continue => Ok(Val::Unit),
        }
    }
}

// ---------------------------------------------------------------------------
// Numeric Literal & Bit-Vector Coercion Helpers
// ---------------------------------------------------------------------------

type UnifiedIntPair = (IntSpec, i128, Option<SymBv>, i128, Option<SymBv>);

fn unify_int_pair(lhs: &Val, rhs: &Val) -> Result<UnifiedIntPair, Control> {
    let (
        Val::Int {
            spec: s1,
            val: v1,
            sym: sym1,
            is_untyped_lit: u1,
        },
        Val::Int {
            spec: s2,
            val: v2,
            sym: sym2,
            is_untyped_lit: u2,
        },
    ) = (lhs, rhs)
    else {
        return Ok((IntSpec::Signed(64), 0, None, 0, None));
    };

    let target = match (*u1, *u2) {
        (false, true) => *s1,
        (true, false) => *s2,
        _ => {
            let max_bits = s1.bits().max(s2.bits());
            if s1.is_signed() && s2.is_signed() {
                IntSpec::Signed(max_bits)
            } else if !s1.is_signed() {
                IntSpec::Unsigned(max_bits)
            } else {
                IntSpec::Signed(max_bits)
            }
        }
    };

    let (lv, lsym) = if *u1 {
        let wv = target.wrap_i128(*v1);
        (
            wv,
            Some(SymBv::const_bv(
                target.bits(),
                u128::from(target.to_u64_bits(wv)),
            )),
        )
    } else {
        (
            *v1,
            sym1.as_ref()
                .and_then(|s| s.coerce_width(target.bits(), s1.is_signed())),
        )
    };
    let (rv, rsym) = if *u2 {
        let wv = target.wrap_i128(*v2);
        (
            wv,
            Some(SymBv::const_bv(
                target.bits(),
                u128::from(target.to_u64_bits(wv)),
            )),
        )
    } else {
        (
            *v2,
            sym2.as_ref()
                .and_then(|s| s.coerce_width(target.bits(), s2.is_signed())),
        )
    };

    Ok((target, lv, lsym, rv, rsym))
}

fn combine_bv2(op: &str, bits: u32, a: Option<SymBv>, b: Option<SymBv>) -> Option<SymBv> {
    let (x, y) = (a?, b?);
    SymBv::expr(
        bits,
        format!("({op} {} {})", x.smt, y.smt),
        x.is_const && y.is_const,
    )
}

fn parse_int_literal(raw: &str) -> Option<(i128, Option<IntSpec>)> {
    let clean = raw.replace('_', "");
    let suffixes: &[(&str, IntSpec)] = &[
        ("usize", IntSpec::Unsigned(64)),
        ("isize", IntSpec::Signed(64)),
        ("u64", IntSpec::Unsigned(64)),
        ("u32", IntSpec::Unsigned(32)),
        ("u16", IntSpec::Unsigned(16)),
        ("u8", IntSpec::Unsigned(8)),
        ("i64", IntSpec::Signed(64)),
        ("i32", IntSpec::Signed(32)),
        ("i16", IntSpec::Signed(16)),
        ("i8", IntSpec::Signed(8)),
    ];
    let mut body = clean.as_str();
    let mut suffix_spec = None;
    for &(suf, spec) in suffixes {
        if let Some(stripped) = body.strip_suffix(suf) {
            if !stripped.is_empty() {
                body = stripped;
                suffix_spec = Some(spec);
                break;
            }
        }
    }
    let val = if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        u128::from_str_radix(hex, 16).ok()? as i128
    } else if let Some(bin) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
        u128::from_str_radix(bin, 2).ok()? as i128
    } else if let Some(oct) = body.strip_prefix("0o").or_else(|| body.strip_prefix("0O")) {
        u128::from_str_radix(oct, 8).ok()? as i128
    } else {
        body.parse::<i128>().ok()?
    };
    Some((val, suffix_spec))
}

fn smt_contains_ident(haystack: &str, ident: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(ident) {
        let pos = start + rel;
        let end = pos + ident.len();
        let prev_ok =
            pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_');
        let next_ok =
            end == bytes.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
        if prev_ok && next_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}
