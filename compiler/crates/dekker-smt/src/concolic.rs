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

