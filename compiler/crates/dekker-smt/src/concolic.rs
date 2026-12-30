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
