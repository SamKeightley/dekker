#![forbid(unsafe_code)]

//! Generalized runnable `.dk` / `.bck` counterexample synthesis (`P3.6` — `R043`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_dir::refinement::unwrap_alias_type_ref;
use dekker_dir::DirModule;
use dekker_front::ast::{FnDecl, Module, ParamMode, SyntaxStyle};

use crate::solver::sexpr::{self, Sexp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarTy {
    Bool,
    Unsigned { bits: u32, name: &'static str },
    Signed { bits: u32, name: &'static str },
}

impl ScalarTy {
    fn type_name(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Unsigned { name, .. } | Self::Signed { name, .. } => name,
        }
    }

    fn default_literal(self) -> &'static str {
        match self {
            Self::Bool => "false",
            Self::Unsigned { .. } | Self::Signed { .. } => "0",
        }
    }
}

#[derive(Debug, Clone)]
struct BoundWitness {
    name: String,
    ty: ScalarTy,
    value_expr: String,
    mutable: bool,
}

/// Parses a Z3 `(get-model)` s-expression response (either `(model (define-fun ...))`
/// or Z3 4.8+ `((define-fun ...))`, optionally preceded by `sat`) into a deterministic
/// `BTreeMap<String, String>` of zero-arity constant bindings.
pub fn parse_z3_get_model(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(exprs) = sexpr::parse(raw) else {
        return out;
    };
    for expr in &exprs {
        let Some(items) = expr.list() else {
            continue;
        };
        if items.is_empty() {
            continue;
        }
        match items[0].atom() {
            Some("model") => {
                for item in &items[1..] {
                    extract_define_fun(item, &mut out);
                }
            }
            Some("define-fun") => {
                extract_define_fun(expr, &mut out);
            }
            None => {
                for item in items {
                    extract_define_fun(item, &mut out);
                }
            }
            _ => {}
        }
    }
    out
}

fn extract_define_fun(sexp: &Sexp, out: &mut BTreeMap<String, String>) {
    let Some(items) = sexp.list() else {
        return;
    };
    if items.len() != 5 || items[0].atom() != Some("define-fun") {
        return;
    }
    let Some(name) = items[1].atom() else {
        return;
    };
    let Some(params) = items[2].list() else {
        return;
    };
    if !params.is_empty() {
        return;
    }
    out.insert(name.to_string(), format_sexp(&items[4]));
}

fn format_sexp(sexp: &Sexp) -> String {
    match sexp {
        Sexp::Atom(a) => a.clone(),
        Sexp::List(items) => {
            let mut buf = String::from("(");
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    buf.push(' ');
                }
                buf.push_str(&format_sexp(item));
            }
            buf.push(')');
            buf
        }
    }
}

/// Formats a failing SMT witness with a dialect-matched runnable `.dk` or `.bck`
/// reproduction snippet while preserving legacy raw-script formatting when `func` is `None`.
#[allow(clippy::too_many_arguments)]
pub fn format_vc_counterexample(
    module: &Module,
    dir: &DirModule,
    func: Option<&FnDecl>,
    subject: &str,
    kind: &str,
    description: String,
    values: &BTreeMap<String, String>,
    smt2: &str,
) -> String {
    let Some(func) = func else {
        return crate::format_counterexample_with_smt2(description, values, smt2);
    };
    if values.is_empty() {
        return description;
    }
    let witness = values
        .iter()
        .map(|(name, value)| format!("{name} = {value}"))
        .collect::<Vec<_>>()
        .join(", ");
    if has_uninterpreted_values(values) {
        return format!("{description}; witness: {witness}");
    }
    match build_runnable_snippet(module, dir, func, subject, kind, &description, values, smt2) {
        Some(snippet) => {
            format!("{description}; witness: {witness}; runnable Dekker snippet:\n{snippet}")
        }
        None => format!("{description}; witness: {witness}"),
    }
}

fn has_uninterpreted_values(values: &BTreeMap<String, String>) -> bool {
    values.values().any(|v| is_uninterpreted_value(v))
}

fn is_uninterpreted_value(value: &str) -> bool {
    value.contains("@U!")
        || value.contains("as-array")
        || value.contains("!val!")
        || value.contains("(lambda ")
        || value.contains("(store ")
        || value.contains("(as ")
}

fn sanitize_smt_ident(name: &str) -> String {
    let mut clean = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            clean.push(ch);
        } else {
            clean.push('_');
        }
    }
    clean
}

fn is_valid_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_reserved_repro_name(name: &str, style: SyntaxStyle) -> bool {
    match style {
        SyntaxStyle::Classic => matches!(
            name,
            "Main"
                | "ReproCounterexample"
                | "void"
                | "return"
                | "if"
                | "else"
                | "while"
                | "for"
                | "switch"
                | "var"
                | "using"
                | "ok"
                | "err"
                | "true"
                | "false"
        ),
        SyntaxStyle::Clean => matches!(
            name,
            "main"
                | "repro_counterexample"
                | "fn"
                | "let"
                | "var"
                | "return"
                | "if"
                | "else"
                | "while"
                | "for"
                | "match"
                | "verify"
                | "check"
                | "true"
                | "false"
                | "and"
                | "or"
                | "not"
        ),
    }
}

fn classify_scalar_type(
    ty: &dekker_front::ast::TypeRef,
    dir: &DirModule,
    style: SyntaxStyle,
) -> Option<ScalarTy> {
    let base = unwrap_alias_type_ref(ty, &dir.type_aliases);
    if base.optional || base.error_ty.is_some() || base.unit.is_some() {
        return None;
    }
    match base.name.as_str() {
        "bool" => Some(ScalarTy::Bool),
        "u8" | "byte" => Some(ScalarTy::Unsigned {
            bits: 8,
            name: "u8",
        }),
        "u16" => Some(ScalarTy::Unsigned {
            bits: 16,
            name: "u16",
        }),
        "u32" => Some(ScalarTy::Unsigned {
            bits: 32,
            name: "u32",
        }),
        "u64" => Some(ScalarTy::Unsigned {
            bits: 64,
            name: "u64",
        }),
        "usize" => Some(ScalarTy::Unsigned {
            bits: 64,
            name: if style == SyntaxStyle::Clean {
                "usize"
            } else {
                "u64"
            },
        }),
        "i8" => Some(ScalarTy::Signed {
            bits: 8,
            name: "i8",
        }),
        "i16" => Some(ScalarTy::Signed {
            bits: 16,
            name: "i16",
        }),
        "i32" => Some(ScalarTy::Signed {
            bits: 32,
            name: "i32",
        }),
        "i64" => Some(ScalarTy::Signed {
            bits: 64,
            name: "i64",
        }),
        "isize" => Some(ScalarTy::Signed {
            bits: 64,
            name: if style == SyntaxStyle::Clean {
                "isize"
            } else {
                "i64"
            },
        }),
        _ => None,
    }
}

fn parse_bv_literal(raw: &str) -> Option<(u128, u32)> {
    let s = raw.trim();
    if let Some(bin) = s.strip_prefix("#b") {
        if !bin.is_empty() && bin.len() <= 128 && bin.chars().all(|c| c == '0' || c == '1') {
            let val = u128::from_str_radix(bin, 2).ok()?;
            return Some((val, bin.len() as u32));
        }
        return None;
    }
    if let Some(hex) = s.strip_prefix("#x") {
        if !hex.is_empty() && hex.len() <= 32 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            let val = u128::from_str_radix(hex, 16).ok()?;
            return Some((val, (hex.len() as u32).saturating_mul(4)));
        }
        return None;
    }
    if s.starts_with('(') {
        let exprs = sexpr::parse(s).ok()?;
        if exprs.len() == 1 {
            let items = exprs[0].list()?;
            if items.len() == 3 && items[0].atom() == Some("_") {
                let bv_tok = items[1].atom()?.strip_prefix("bv")?;
                let val = bv_tok.parse::<u128>().ok()?;
                let width = items[2].atom()?.parse::<u32>().ok()?;
                if width > 0 && width <= 128 {
                    return Some((val, width));
                }
            }
        }
    }
    None
}

fn parse_signed_decimal(raw: &str) -> Option<i128> {
    let s = raw.trim();
    if s.starts_with('(') {
        let exprs = sexpr::parse(s).ok()?;
        if exprs.len() == 1 {
            let items = exprs[0].list()?;
            if items.len() == 2 && items[0].atom() == Some("-") {
                let mag = items[1].atom()?.parse::<i128>().ok()?;
                return mag.checked_neg();
            }
        }
        return None;
    }
    s.parse::<i128>().ok()
}

fn decode_smt_value(raw: &str, ty: ScalarTy) -> Option<String> {
    let s = raw.trim();
    if is_uninterpreted_value(s) {
        return None;
    }
    match ty {
        ScalarTy::Bool => match s {
            "true" | "1" | "#b1" | "#x1" => Some("true".to_string()),
            "false" | "0" | "#b0" | "#x0" => Some("false".to_string()),
            _ => {
                if let Some((val, _)) = parse_bv_literal(s) {
                    match val {
                        0 => Some("false".to_string()),
                        1 => Some("true".to_string()),
                        _ => None,
                    }
                } else {
                    None
                }
            }
        },
        ScalarTy::Unsigned { bits, .. } => {
            let val = if let Some((v, _)) = parse_bv_literal(s) {
                v
            } else {
                s.parse::<u128>().ok()?
            };
            if bits < 128 && val >= (1u128 << bits) {
                return None;
            }
            Some(val.to_string())
        }
        ScalarTy::Signed { bits, .. } => {
            if bits == 0 || bits > 64 {
                return None;
            }
            let min_val = -(1i128 << (bits - 1));
            let max_val = (1i128 << (bits - 1)) - 1;
            let signed_val = if let Some((val, _bv_w)) = parse_bv_literal(s) {
                if val >= (1u128 << bits) {
                    return None;
                }
                let sign_bit = 1u128 << (bits - 1);
                if val >= sign_bit {
                    (val as i128) - ((1u128 << bits) as i128)
                } else {
                    val as i128
                }
            } else {
                let v = parse_signed_decimal(s)?;
                if v < min_val || v > max_val {
                    return None;
                }
                v
            };
            Some(format_signed_safe(signed_val, bits))
        }
    }
}

fn format_signed_safe(val: i128, bits: u32) -> String {
    let min_val = -(1i128 << (bits - 1));
    if val == min_val {
        format!("({} - 1)", min_val + 1)
    } else {
        val.to_string()
    }
}

fn infer_smt_decl_sorts(smt2: &str, kind: &str) -> BTreeMap<String, ScalarTy> {
    let mut out = BTreeMap::new();
    let Ok(cmds) = sexpr::parse(smt2) else {
        return out;
    };
    let signed_hint = smt2.contains("bvslt")
        || smt2.contains("bvsle")
        || smt2.contains("bvsgt")
        || smt2.contains("bvsge")
        || smt2.contains("bvsdiv")
        || smt2.contains("bvsrem")
        || smt2.contains("signed");
    let unsigned_int_hint = matches!(kind, "slice_bounds" | "wire_bounds" | "bit_bounds");

    for cmd in &cmds {
        let Some(items) = cmd.list() else {
            continue;
        };
        let (name, sort_sexp) = match items.first().and_then(Sexp::atom) {
            Some("declare-const") if items.len() == 3 => (items[1].atom(), &items[2]),
            Some("declare-fun") if items.len() == 4 && items[2].list() == Some(&[]) => {
                (items[1].atom(), &items[3])
            }
            _ => continue,
        };
        let Some(name) = name else {
            continue;
        };
        let ty = match sort_sexp {
            Sexp::Atom(a) if a == "Bool" => Some(ScalarTy::Bool),
            Sexp::Atom(a) if a == "Int" => {
                if unsigned_int_hint || name.starts_with("len_") {
                    Some(ScalarTy::Unsigned {
                        bits: 64,
                        name: "u64",
                    })
                } else {
                    Some(ScalarTy::Signed {
                        bits: 64,
                        name: "i64",
                    })
                }
            }
            Sexp::List(parts)
                if parts.len() == 3
                    && parts[0].atom() == Some("_")
                    && parts[1].atom() == Some("BitVec") =>
            {
                let width = parts[2].atom().and_then(|w| w.parse::<u32>().ok());
                match (width, signed_hint) {
                    (Some(8), false) => Some(ScalarTy::Unsigned {
                        bits: 8,
                        name: "u8",
                    }),
                    (Some(16), false) => Some(ScalarTy::Unsigned {
                        bits: 16,
                        name: "u16",
                    }),
                    (Some(32), false) => Some(ScalarTy::Unsigned {
                        bits: 32,
                        name: "u32",
                    }),
                    (Some(64), false) => Some(ScalarTy::Unsigned {
                        bits: 64,
                        name: "u64",
                    }),
                    (Some(8), true) => Some(ScalarTy::Signed {
                        bits: 8,
                        name: "i8",
                    }),
                    (Some(16), true) => Some(ScalarTy::Signed {
                        bits: 16,
                        name: "i16",
                    }),
                    (Some(32), true) => Some(ScalarTy::Signed {
                        bits: 32,
                        name: "i32",
                    }),
                    (Some(64), true) => Some(ScalarTy::Signed {
                        bits: 64,
                        name: "i64",
                    }),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(ty) = ty {
            out.insert(name.to_string(), ty);
        }
    }
    out
}

fn is_internal_smt_symbol(name: &str) -> bool {
    name.starts_with("__")
        || name.starts_with("reach_")
        || name.starts_with("prev_")
        || name.starts_with("ok_")
        || name.starts_with("old_")
        || name.starts_with("sum_")
        || name.starts_with("used_")
        || name.starts_with("cap_")
}

#[allow(clippy::too_many_arguments)]
fn build_runnable_snippet(
    module: &Module,
    dir: &DirModule,
    func: &FnDecl,
    subject: &str,
    kind: &str,
    description: &str,
    values: &BTreeMap<String, String>,
    smt2: &str,
) -> Option<String> {
    let style = module.syntax_style;
    let mut param_bindings: Vec<BoundWitness> = Vec::new();
    let mut extra_bindings: Vec<BoundWitness> = Vec::new();
    let mut used_names: BTreeSet<String> = BTreeSet::new();
    let mut matched_any_witness = false;
    let mut all_params_scalar = !func.params.is_empty();

    for param in &func.params {
        let san = sanitize_smt_ident(&param.name);
        let ssa_key = format!("v_{san}_0");
        let len_key = format!("len_v_{san}_0");
        let raw_opt = values.get(&ssa_key).or_else(|| values.get(&param.name));

        if !matches!(param.mode, ParamMode::Default | ParamMode::In) || !is_valid_ident(&param.name)
        {
            all_params_scalar = false;
        }
        if let Some(scalar_ty) = classify_scalar_type(&param.ty, dir, style) {
            let value_expr = if let Some(raw) = raw_opt {
                if let Some(decoded) = decode_smt_value(raw, scalar_ty) {
                    matched_any_witness = true;
                    decoded
                } else {
                    all_params_scalar = false;
                    continue;
                }
            } else {
                scalar_ty.default_literal().to_string()
            };
            used_names.insert(param.name.clone());
            param_bindings.push(BoundWitness {
                name: param.name.clone(),
                ty: scalar_ty,
                value_expr,
                mutable: false,
            });
        } else {
            all_params_scalar = false;
            if let Some(raw_len) = values.get(&len_key) {
                let len_ty = ScalarTy::Unsigned {
                    bits: 32,
                    name: "u32",
                };
                if let Some(decoded) = decode_smt_value(raw_len, len_ty) {
                    let len_name = format!("{san}_len");
                    if is_valid_ident(&len_name) && used_names.insert(len_name.clone()) {
                        matched_any_witness = true;
                        extra_bindings.push(BoundWitness {
                            name: len_name,
                            ty: len_ty,
                            value_expr: decoded,
                            mutable: false,
                        });
                    }
                }
            }
        }
    }

    let can_call_subject = all_params_scalar
        && matched_any_witness
        && is_valid_ident(subject)
        && !is_reserved_repro_name(subject, style)
        && !param_bindings.iter().any(|b| b.name == subject);

    if can_call_subject {
        return Some(match style {
            SyntaxStyle::Classic => {
                render_classic_call_snippet(subject, kind, description, &param_bindings)
            }
            SyntaxStyle::Clean => {
                render_clean_call_snippet(subject, kind, description, &param_bindings)
            }
        });
    }

    // Fallback: collect concrete scalar param bindings (only those backed by the witness),
    // plus `len_v_*_0`, plus `lhs`/`rhs` fallback when SSA vars weren't mapped.
    let mut fallback_bindings: Vec<BoundWitness> = Vec::new();
    let mut fb_names: BTreeSet<String> = BTreeSet::new();

    for param in &func.params {
        let san = sanitize_smt_ident(&param.name);
        let ssa_key = format!("v_{san}_0");
        if let (Some(scalar_ty), Some(raw)) = (
            classify_scalar_type(&param.ty, dir, style),
            values.get(&ssa_key).or_else(|| values.get(&param.name)),
        ) {
            if is_valid_ident(&param.name)
                && !is_reserved_repro_name(&param.name, style)
                && fb_names.insert(param.name.clone())
            {
                if let Some(decoded) = decode_smt_value(raw, scalar_ty) {
                    fallback_bindings.push(BoundWitness {
                        name: param.name.clone(),
                        ty: scalar_ty,
                        value_expr: decoded,
                        mutable: false,
                    });
                }
            }
        }
    }
    for extra in extra_bindings {
        if fb_names.insert(extra.name.clone()) {
            fallback_bindings.push(extra);
        }
    }

    let decl_sorts = infer_smt_decl_sorts(smt2, kind);
    let mut has_lhs_rhs_pair = false;
    let mut pair_ty: Option<ScalarTy> = None;
    if let (Some(raw_lhs), Some(raw_rhs)) = (values.get("lhs"), values.get("rhs")) {
        let lhs_ty = decl_sorts
            .get("lhs")
            .copied()
            .unwrap_or(ScalarTy::Unsigned {
                bits: 64,
                name: "u64",
            });
        let rhs_ty = decl_sorts.get("rhs").copied().unwrap_or(lhs_ty);
        if let (Some(v_lhs), Some(v_rhs)) = (
            decode_smt_value(raw_lhs, lhs_ty),
            decode_smt_value(raw_rhs, rhs_ty),
        ) {
            if fb_names.insert("lhs".to_string()) {
                fallback_bindings.push(BoundWitness {
                    name: "lhs".to_string(),
                    ty: lhs_ty,
                    value_expr: v_lhs,
                    mutable: lhs_ty == rhs_ty
                        && matches!(kind, "underflow_guard" | "overflow_guard"),
                });
            }
            if fb_names.insert("rhs".to_string()) {
                fallback_bindings.push(BoundWitness {
                    name: "rhs".to_string(),
                    ty: rhs_ty,
                    value_expr: v_rhs,
                    mutable: false,
                });
            }
            if lhs_ty == rhs_ty {
                has_lhs_rhs_pair = true;
                pair_ty = Some(lhs_ty);
            }
        }
    }

    if fallback_bindings.is_empty() {
        for (sym, raw) in values {
            if is_internal_smt_symbol(sym) {
                continue;
            }
            let local_name = sym
                .strip_prefix("v_")
                .and_then(|rest| rest.strip_suffix("_0"))
                .unwrap_or(sym.as_str());
            if !is_valid_ident(local_name)
                || is_reserved_repro_name(local_name, style)
                || !fb_names.insert(local_name.to_string())
            {
                continue;
            }
            let ty = decl_sorts.get(sym).copied().unwrap_or(ScalarTy::Signed {
                bits: 64,
                name: "i64",
            });
            if let Some(decoded) = decode_smt_value(raw, ty) {
                fallback_bindings.push(BoundWitness {
                    name: local_name.to_string(),
                    ty,
                    value_expr: decoded,
                    mutable: false,
                });
            }
        }
    }

    if fallback_bindings.is_empty() {
        return None;
    }

    let failing_op = if has_lhs_rhs_pair && !matches!(pair_ty, Some(ScalarTy::Bool)) {
        match kind {
            "underflow_guard" => Some("-="),
            "overflow_guard" if smt2.contains("addition") || smt2.contains("bvadd") => Some("+="),
            _ => None,
        }
    } else {
        None
    };

    Some(match style {
        SyntaxStyle::Classic => {
            render_classic_op_snippet(subject, kind, description, &fallback_bindings, failing_op)
        }
        SyntaxStyle::Clean => {
            render_clean_op_snippet(subject, kind, description, &fallback_bindings, failing_op)
        }
    })
}

fn single_line_context(description: &str, kind: &str) -> String {
    let first = description
        .lines()
        .next()
        .unwrap_or(description)
        .replace('\r', "");
    format!("{first} ({kind})")
}

fn render_classic_call_snippet(
    subject: &str,
    kind: &str,
    description: &str,
    params: &[BoundWitness],
) -> String {
    let mut out = String::from("```dekker\nnamespace Counterexample;\n\n");
    let sig_params = params
        .iter()
        .map(|p| format!("{} {}", p.ty.type_name(), p.name))
        .collect::<Vec<_>>()
        .join(", ");
    let call_args = params
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(out, "void {subject}({sig_params}) {{");
    out.push_str("    // Target signature stub for standalone replay\n}\n\n");
    out.push_str("void ReproCounterexample() {\n");
    for p in params {
        let _ = writeln!(
            out,
            "    {} {} = {};",
            p.ty.type_name(),
            p.name,
            p.value_expr
        );
    }
    let _ = writeln!(
        out,
        "    // Witness context: {}",
        single_line_context(description, kind)
    );
    let _ = writeln!(out, "    {subject}({call_args});");
    out.push_str("}\n\ni32 Main() {\n    ReproCounterexample();\n    return 0;\n}\n```");
    out
}

fn render_classic_op_snippet(
    subject: &str,
    kind: &str,
    description: &str,
    bindings: &[BoundWitness],
    failing_op: Option<&str>,
) -> String {
    let mut out =
        String::from("```dekker\nnamespace Counterexample;\n\nvoid ReproCounterexample() {\n");
    for b in bindings {
        let _ = writeln!(
            out,
            "    {} {} = {};",
            b.ty.type_name(),
            b.name,
            b.value_expr
        );
    }
    let _ = writeln!(
        out,
        "    // Witness context: {}",
        single_line_context(description, kind)
    );
    if let Some(op) = failing_op {
        let _ = writeln!(out, "    lhs {op} rhs;");
    } else {
        let _ = writeln!(
            out,
            "    // Target `{subject}` witness values bound above for reproduction"
        );
    }
    out.push_str("}\n\ni32 Main() {\n    ReproCounterexample();\n    return 0;\n}\n```");
    out
}

fn render_clean_call_snippet(
    subject: &str,
    kind: &str,
    description: &str,
    params: &[BoundWitness],
) -> String {
    let mut out = String::from(
        "```bck\n@profile(systems)\nmodule counterexample exports [repro_counterexample]\n\n",
    );
    let sig_params = params
        .iter()
        .map(|p| format!("{} : {}", p.name, p.ty.type_name()))
        .collect::<Vec<_>>()
        .join(", ");
    let call_args = params
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(out, "fn {subject}({sig_params}) {{");
    out.push_str("    return\n}\n\nfn repro_counterexample() {\n");
    for p in params {
        let _ = writeln!(
            out,
            "    let {}: {} := {}",
            p.name,
            p.ty.type_name(),
            p.value_expr
        );
    }
    let _ = writeln!(
        out,
        "    // Witness context: {}",
        single_line_context(description, kind)
    );
    let _ = writeln!(out, "    {subject}({call_args})");
    out.push_str("}\n\nverify \"repro_counterexample\" {\n    repro_counterexample()\n    check true\n}\n```");
    out
}

fn render_clean_op_snippet(
    subject: &str,
    kind: &str,
    description: &str,
    bindings: &[BoundWitness],
    failing_op: Option<&str>,
) -> String {
    let mut out = String::from(
        "```bck\n@profile(systems)\nmodule counterexample exports [repro_counterexample]\n\nfn repro_counterexample() {\n",
    );
    for b in bindings {
        let kw = if b.mutable { "var" } else { "let" };
        let _ = writeln!(
            out,
            "    {kw} {}: {} := {}",
            b.name,
            b.ty.type_name(),
            b.value_expr
        );
    }
    let _ = writeln!(
        out,
        "    // Witness context: {}",
        single_line_context(description, kind)
    );
    if let Some(op) = failing_op {
        let _ = writeln!(out, "    lhs {op} rhs");
    } else {
        let _ = writeln!(
            out,
            "    // Target `{subject}` witness values bound above for reproduction"
        );
    }
    out.push_str("}\n\nverify \"repro_counterexample\" {\n    repro_counterexample()\n    check true\n}\n```");
    out
}
