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

