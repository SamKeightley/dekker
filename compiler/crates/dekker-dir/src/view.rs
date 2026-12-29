#![forbid(unsafe_code)]

//! Bidirectional syntax projection (`dekker view --style=classic|clean`),
//! canonical `.bck` formatting, and mechanical `--heal` auto-healer (Phase U1).

use std::collections::BTreeSet;
use std::fmt::Write;

use dekker_front::ast::{
    AssignOp, AstArena, Attr, BckFieldMeta, BckFnMeta, BckParamMeta, BckTypeMeta, BinaryOp,
    ClaimDecl, ColumnDecl, ColumnsDecl, ConstDecl, ContractClause, ContractKind, EffectClause,
    EffectDecl, EffectKind, EnumDecl, ExecProfile, Expr, ExprId, FnBody, FnDecl, GenericParam,
    ImplementDecl, InterfaceDecl, InterfaceMethodSig, InterpPart, LambdaBody, LatticeColSpec,
    MigrateClause, MigrateDecl, Module, OwnershipCap, ParamDecl, ParamMode, PatternKind, PhaseDecl,
    PipelineDecl, ProtocolDecl, ReduceClause, RegionDecl, RegionMember, StateSetDecl, Stmt, StmtId,
    StructDecl, SwitchPattern, SyntaxStyle, TypeAliasDecl, TypeRef, UnaryOp, UnitDecl,
    ValueVariantDecl, VerifyBlockDecl,
};

/// Renders a parsed `Module` in either `SyntaxStyle::Classic` (`.dk`) or `SyntaxStyle::Clean` (`.bck`).
pub fn render_module_style(module: &Module, target_style: SyntaxStyle) -> String {
    match target_style {
        SyntaxStyle::Classic => {
            let draft = render_classic_module(module);
            if module.syntax_style == SyntaxStyle::Classic {
                crate::fmt::format_source(&draft).unwrap_or_else(|_| canonicalize_lines(&draft))
            } else {
                canonicalize_lines(&draft)
            }
        }
        SyntaxStyle::Clean => {
            let draft = render_clean_module(module);
            canonicalize_lines(&draft)
        }
    }
}

/// Projects a parsed `Module` into `target_style` (`SyntaxStyle::Classic` or `SyntaxStyle::Clean`).
pub fn project_module(module: &Module, target_style: SyntaxStyle) -> String {
    render_module_style(module, target_style)
}

fn is_internal_bck_attr(attr: &Attr) -> bool {
    attr.name.starts_with("__bck_")
}

/// Mechanically heals common C/Rust/TS muscle-memory mistakes in `.bck` source
/// (strips EOL `;`, rewrites `let x =` -> `:=`, `&&`/`||` -> `and`/`or`, `T<U>` -> `T[U]`).
///
/// String/character literals and `//` line comments are preserved verbatim, and ambiguous
/// bare `x = y` assignments are intentionally left untouched so they fail closed (`DK-E150`).
pub fn heal_bck_source(source: &str) -> String {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    if source.is_empty() {
        return String::new();
    }
    let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
    let had_trailing_nl = normalized.ends_with('\n');
    let raw_lines: Vec<&str> = normalized.split('\n').collect();
    let slice_len = if had_trailing_nl && raw_lines.last() == Some(&"") {
        raw_lines.len() - 1
    } else {
        raw_lines.len()
    };

    let mut out = String::with_capacity(normalized.len() + 16);
    for (idx, &raw_line) in raw_lines[..slice_len].iter().enumerate() {
        let healed = heal_single_bck_line(raw_line);
        out.push_str(&healed);
        if idx + 1 < slice_len || had_trailing_nl {
            out.push('\n');
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

// ============================================================================
// Shared Clean (`.bck` / `.bcki`) Helpers Used by `view.rs` and `outline.rs`
// ============================================================================

pub(crate) const fn exec_profile_str(profile: ExecProfile) -> &'static str {
    match profile {
        ExecProfile::Freestanding => "freestanding",
        ExecProfile::Systems => "systems",
        ExecProfile::App => "app",
        ExecProfile::Script => "script",
    }
}

pub(crate) fn infer_profile_from_policy(module: &Module) -> Option<ExecProfile> {
    if let Some(p) = module.profile {
        return Some(p);
    }
    for arg in &module.policy {
        if arg.key.as_deref() == Some("Environment") {
            return match arg.value.trim() {
                "Std.Env.Freestanding" => Some(ExecProfile::Freestanding),
                "Std.Env.Sys" => Some(ExecProfile::Systems),
                "Std.Env.App" => Some(ExecProfile::App),
                "Std.Env.Script" => Some(ExecProfile::Script),
                _ => None,
            };
        }
    }
    None
}

pub(crate) fn module_ceiling_caps(module: &Module) -> Vec<String> {
    let mut caps = Vec::new();
    if let Some(meta) = module.arena.bck_fn_meta.get("__module__") {
        for c in &meta.using_caps {
            if !c.is_empty() && !caps.contains(c) {
                caps.push(c.clone());
            }
        }
    }
    for arg in &module.policy {
        if matches!(
            arg.key.as_deref(),
            Some("Using" | "UsingCaps" | "ModuleUsing" | "CeilingCaps")
        ) {
            let trimmed = arg
                .value
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']');
            for item in trimmed.split(',') {
                let clean = item
                    .trim()
                    .strip_prefix("Capability.")
                    .unwrap_or(item.trim());
                if !clean.is_empty() && !caps.iter().any(|existing| existing == clean) {
                    caps.push(clean.to_string());
                }
            }
        }
    }
    caps
}

pub(crate) fn lookup_span_type_meta<'a>(
    module: &'a Module,
    ty: &TypeRef,
) -> Option<&'a BckTypeMeta> {
    if ty.span.start == 0 && ty.span.end == 0 {
        return None;
    }
    module
        .arena
        .bck_type_meta_by_span
        .get(&(ty.span.start, ty.span.end))
}

pub(crate) fn normalize_brand(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        String::new()
    } else if trimmed.starts_with('@') {
        trimmed.to_string()
    } else {
        format!("@{trimmed}")
    }
}

pub(crate) fn is_numeric_scalar_type(name: &str) -> bool {
    matches!(
        name,
        "u8" | "byte"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
    )
}

pub(crate) fn format_unit_spacing(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 4);
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_whitespace() {
            continue;
        }
        if ch == '/' || ch == '*' {
            if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
            out.push(ch);
            if chars.peek().is_some() {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

/// Converts angle-bracket generic/unit notation (`Slice<u8>`, `f32<m/s>`) into Clean `[...]`
/// notation (`Slice[u8]`, `f32[m / s]`).
pub(crate) fn convert_type_angles_to_brackets(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let (core, is_opt) = match trimmed.strip_suffix('?') {
        Some(inner) => (inner.trim(), true),
        None => (trimmed, false),
    };
    if let Some((without_brand, brand_tok)) = split_trailing_brand_token(core) {
        if let Some(lb) = without_brand.find('[') {
            if without_brand.ends_with(']') {
                let base = without_brand[..lb].trim();
                let inner = &without_brand[lb + 1..without_brand.len() - 1];
                if matches!(base, "Link" | "Link32" | "Coord32" | "SealedPool" | "Pool") {
                    let mut parts = split_top_level_csv(inner);
                    if let Some(first) = parts.first_mut() {
                        let converted_first = convert_type_angles_to_brackets(first);
                        if !converted_first.contains('@') {
                            *first = format!("{converted_first} {brand_tok}");
                        } else {
                            *first = converted_first;
                        }
                    }
                    for p in parts.iter_mut().skip(1) {
                        *p = convert_type_angles_to_brackets(p);
                    }
                    let rebuilt = format!("{base}[{}]", parts.join(", "));
                    return if is_opt {
                        format!("{rebuilt}?")
                    } else {
                        rebuilt
                    };
                } else if matches!(base, "topology" | "Topology") {
                    let parts: Vec<String> = split_top_level_csv(inner)
                        .iter()
                        .map(|p| convert_type_angles_to_brackets(p))
                        .collect();
                    let rebuilt = format!("topology[{}] {brand_tok}", parts.join(", "));
                    return if is_opt {
                        format!("{rebuilt}?")
                    } else {
                        rebuilt
                    };
                }
            }
        }
    }
    let mapped_core = if let Some(lt) = core.find('<') {
        if core.ends_with('>') {
            let base = map_classic_base_type_to_clean(core[..lt].trim());
            let inner = &core[lt + 1..core.len() - 1];
            if is_numeric_scalar_type(&base) {
                format!("{base}[{}]", format_unit_spacing(inner))
            } else if base == "OwnedId" {
                let parts = split_top_level_csv(inner);
                if parts.len() == 2 {
                    if let Some((_, st)) = parts[1].rsplit_once('.') {
                        format!(
                            "iso {}@{}",
                            convert_type_angles_to_brackets(&parts[0]),
                            st.trim()
                        )
                    } else {
                        format!("iso Link[{}]", convert_type_angles_to_brackets(&parts[0]))
                    }
                } else {
                    format!("iso Link[{}]", convert_type_angles_to_brackets(inner))
                }
            } else if base == "Id" || base == "ProvenId" {
                format!("Link[{}]", convert_type_angles_to_brackets(inner))
            } else if base == "OwnedRegion" {
                let parts = split_top_level_csv(inner);
                let converted: Vec<String> = parts
                    .iter()
                    .map(|p| convert_type_angles_to_brackets(p))
                    .collect();
                format!("iso Columnar[{}]", converted.join(", "))
            } else if base == "ReadOnlySpan" {
                format!("Slice[{}]", convert_type_angles_to_brackets(inner))
            } else if base == "Span" {
                format!("mut Slice[{}]", convert_type_angles_to_brackets(inner))
            } else {
                let parts = split_top_level_csv(inner);
                let converted: Vec<String> = parts
                    .iter()
                    .map(|p| convert_type_angles_to_brackets(p))
                    .collect();
                format!("{base}[{}]", converted.join(", "))
            }
        } else {
            core.replace('<', "[").replace('>', "]")
        }
    } else {
        map_classic_base_type_to_clean(core)
    };
    if is_opt {
        format!("{mapped_core}?")
    } else {
        mapped_core
    }
}

/// Converts Clean `[...]` type/unit arguments into Classic `<...>` notation.
pub(crate) fn convert_type_brackets_to_angles(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut rest = trimmed;
    let mut is_secret = false;
    loop {
        if let Some(after) = strip_word_prefix(rest, "iso")
            .or_else(|| strip_word_prefix(rest, "mut"))
            .or_else(|| strip_word_prefix(rest, "val"))
            .or_else(|| strip_word_prefix(rest, "in"))
            .or_else(|| strip_word_prefix(rest, "inout"))
        {
            rest = after.trim_start();
            continue;
        }
        if let Some(after) = strip_word_prefix(rest, "secret") {
            is_secret = true;
            rest = after.trim_start();
            continue;
        }
        break;
    }

    let (core, is_opt) = match rest.strip_suffix('?') {
        Some(inner) => (inner.trim(), true),
        None => (rest, false),
    };

    // Strip trailing ` @Brand` (such as `TaskNode @G` or `topology[TaskNode] @G`)
    let core_no_brand = strip_trailing_brand_token(core);

    let converted_core = if let Some(lb) = core_no_brand.find('[') {
        if core_no_brand.ends_with(']') {
            let base_raw = core_no_brand[..lb].trim();
            let inner = &core_no_brand[lb + 1..core_no_brand.len() - 1];
            let (base_clean, state_opt) = split_state_suffix(base_raw);
            let base = map_clean_base_type_to_classic(base_clean);
            if is_numeric_scalar_type(&base) {
                format!("{base}<{}>", format_unit_spacing(inner))
            } else {
                let parts = split_top_level_csv(inner);
                let mut mapped_args: Vec<String> = parts
                    .iter()
                    .filter(|p| !p.trim().starts_with('@'))
                    .map(|p| convert_type_brackets_to_angles(p))
                    .collect();
                if let Some(st) = state_opt {
                    mapped_args.push(st.to_string());
                }
                if mapped_args.is_empty() {
                    base
                } else {
                    format!("{base}<{}>", mapped_args.join(", "))
                }
            }
        } else {
            core_no_brand.replace('[', "<").replace(']', ">")
        }
    } else {
        let (base_clean, state_opt) = split_state_suffix(core_no_brand);
        let base = map_clean_base_type_to_classic(base_clean);
        match state_opt {
            Some(st) => format!("{base}<{st}>"),
            None => base,
        }
    };

    let with_opt = if is_opt {
        format!("{converted_core}?")
    } else {
        converted_core
    };
    if is_secret {
        format!("Secret<{with_opt}>")
    } else {
        with_opt
    }
}

fn map_classic_base_type_to_clean(name: &str) -> String {
    match name {
        "void" => "unit".to_string(),
        "str" => "Text".to_string(),
        "byte" => "u8".to_string(),
        other => other.to_string(),
    }
}

fn map_clean_base_type_to_classic(name: &str) -> String {
    match name {
        "unit" => "void".to_string(),
        "topology" => "Topology".to_string(),
        other => other.to_string(),
    }
}

fn strip_word_prefix<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let after = s.strip_prefix(kw)?;
    if after.starts_with(|c: char| c.is_ascii_whitespace()) {
        Some(after)
    } else {
        None
    }
}

fn strip_trailing_brand_token(s: &str) -> &str {
    split_trailing_brand_token(s).map_or(s, |(head, _)| head)
}

fn split_trailing_brand_token(s: &str) -> Option<(&str, &str)> {
    if let Some(idx) = s.rfind(" @") {
        let tail = &s[idx + 2..];
        if !tail.is_empty() && tail.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Some((s[..idx].trim_end(), &s[idx + 1..]));
        }
    }
    None
}

fn split_state_suffix(s: &str) -> (&str, Option<&str>) {
    if let Some((base, tag)) = s.split_once('@') {
        let base = base.trim();
        let tag = tag.trim();
        if !base.is_empty() && !tag.is_empty() {
            return (base, Some(tag));
        }
    }
    (s, None)
}

pub(crate) fn render_clean_type_with_meta(
    module: &Module,
    ty: &TypeRef,
    explicit_meta: Option<&BckTypeMeta>,
) -> String {
    render_clean_type_inner(module, ty, explicit_meta, None)
}

fn render_clean_type_for_param(
    module: &Module,
    param: &ParamDecl,
    param_meta: Option<&BckParamMeta>,
) -> String {
    let meta = param_meta
        .map(|pm| &pm.type_meta)
        .filter(|tm| !is_empty_type_meta(tm))
        .or_else(|| lookup_span_type_meta(module, &param.ty));

    // When projecting a Classic `.dk` region parameter (`Drones d` vs `in Drones d`),
    // render idiomatic `mut Columnar[Drones, Cap]` / `Columnar[Drones, Cap]`.
    if module.syntax_style == SyntaxStyle::Classic && param.ty.unit.is_none() {
        if let Some(reg) = module.regions.iter().find(|r| r.name == param.ty.name) {
            if !reg.is_variant {
                let cap_s = reg
                    .capacity_const
                    .clone()
                    .unwrap_or_else(|| reg.capacity.to_string());
                let mut_pfx = if param.mode == ParamMode::In {
                    ""
                } else {
                    "mut "
                };
                return format!("{mut_pfx}Columnar[{}, {cap_s}]", reg.name);
            }
        }
    }

    let inferred_cap = match param.mode {
        ParamMode::Ref | ParamMode::Out => Some(OwnershipCap::Mut),
        ParamMode::Move => Some(OwnershipCap::Iso),
        ParamMode::Default | ParamMode::In => None,
    };
    render_clean_type_inner(module, &param.ty, meta, inferred_cap)
}

fn is_empty_type_meta(meta: &BckTypeMeta) -> bool {
    meta.cap.is_none()
        && !meta.is_secret
        && meta.brand.is_none()
        && meta.state_tag.is_none()
        && meta.type_args.is_empty()
}

fn render_clean_type_inner(
    module: &Module,
    ty: &TypeRef,
    explicit_meta: Option<&BckTypeMeta>,
    fallback_cap: Option<OwnershipCap>,
) -> String {
    let meta = explicit_meta
        .filter(|tm| !is_empty_type_meta(tm))
        .or_else(|| lookup_span_type_meta(module, ty));

    let cap = meta.and_then(|m| m.cap).or(fallback_cap);
    let is_secret = meta.is_some_and(|m| m.is_secret);
    let brand = meta
        .and_then(|m| m.brand.as_deref())
        .map(normalize_brand)
        .filter(|b| !b.is_empty());
    let state_tag = meta
        .and_then(|m| m.state_tag.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut prefix = String::new();
    if let Some(c) = cap {
        match c {
            OwnershipCap::Iso => prefix.push_str("iso "),
            OwnershipCap::Mut => prefix.push_str("mut "),
            OwnershipCap::Val => prefix.push_str("val "),
        }
    }
    if is_secret {
        prefix.push_str("secret ");
    }

    // Handle Classic special container types when projecting `.dk` -> `.bck`.
    if meta.is_none() {
        if let Some((region, _proto, state)) = ty.split_owned_protocol() {
            let mut out = format!(
                "{}iso {}@{state}",
                if is_secret { "secret " } else { "" },
                convert_type_angles_to_brackets(region)
            );
            if ty.optional {
                out.push('?');
            }
            if let Some(err) = &ty.error_ty {
                let _ = write!(out, " ! {}", render_clean_type_with_meta(module, err, None));
            }
            return out;
        }
        if let Some((schema, cap_opt)) = ty.split_owned_region() {
            let args = match cap_opt {
                Some(c) => format!("{}, {c}", convert_type_angles_to_brackets(schema)),
                None => convert_type_angles_to_brackets(schema),
            };
            let mut out = format!(
                "{}iso Columnar[{args}]",
                if is_secret { "secret " } else { "" }
            );
            if ty.optional {
                out.push('?');
            }
            return out;
        }
        if let Some((readonly, elem)) = ty.split_span_elem() {
            let elem_clean = convert_type_angles_to_brackets(elem);
            let mut out = if readonly || prefix.contains("mut ") {
                format!("{prefix}Slice[{elem_clean}]")
            } else {
                format!("mut {prefix}Slice[{elem_clean}]")
            };
            if ty.optional {
                out.push('?');
            }
            return out;
        }
    }

    let base_name = if matches!(ty.name.as_str(), "Id" | "ProvenId") && meta.is_none() {
        "Link".to_string()
    } else if ty.name == "OwnedId" && meta.is_none() {
        if !prefix.contains("iso ") {
            prefix = format!("iso {prefix}");
        }
        "Link".to_string()
    } else {
        map_classic_base_type_to_clean(&ty.name)
    };

    let raw_args: Vec<String> = if let Some(m) = meta {
        if !m.type_args.is_empty() {
            m.type_args
                .iter()
                .map(|a| convert_type_angles_to_brackets(a))
                .collect()
        } else if let Some(u) = &ty.unit {
            if is_numeric_scalar_type(&base_name) {
                vec![format_unit_spacing(u)]
            } else {
                split_top_level_csv(u)
                    .into_iter()
                    .map(|a| convert_type_angles_to_brackets(&a))
                    .collect()
            }
        } else {
            Vec::new()
        }
    } else if let Some(u) = &ty.unit {
        if base_name == "fn" {
            vec![u.clone()]
        } else if is_numeric_scalar_type(&base_name) {
            vec![format_unit_spacing(u)]
        } else {
            split_top_level_csv(u)
                .into_iter()
                .map(|a| convert_type_angles_to_brackets(&a))
                .collect()
        }
    } else {
        Vec::new()
    };

    let mut core = if matches!(base_name.as_str(), "topology" | "Topology") {
        let inner = raw_args.join(", ");
        let mut s = format!("topology[{inner}]");
        if let Some(b) = &brand {
            let _ = write!(s, " {b}");
        }
        s
    } else if matches!(
        base_name.as_str(),
        "Link" | "Link32" | "Coord32" | "SealedPool" | "Pool"
    ) {
        let mut args = raw_args;
        if let Some(b) = &brand {
            if let Some(first) = args.first_mut() {
                if !first.contains('@') {
                    let _ = write!(first, " {b}");
                }
            } else {
                args.push(b.clone());
            }
        }
        if args.is_empty() {
            base_name
        } else {
            format!("{base_name}[{}]", args.join(", "))
        }
    } else if base_name == "fn" {
        let sig = raw_args.first().map(String::as_str).unwrap_or("()");
        format!("fn{sig}")
    } else {
        let mut s = base_name.clone();
        if let Some(st) = state_tag {
            if !s.contains('@') {
                let _ = write!(s, "@{st}");
            }
        }
        let mut args = raw_args;
        if let Some(b) = &brand {
            let suffix = format!(" {b}");
            let already_has_brand = args.iter().any(|a| a == b || a.ends_with(&suffix));
            if !already_has_brand && !s.contains('@') {
                args.insert(0, b.clone());
            }
        }
        if !args.is_empty() {
            if is_numeric_scalar_type(&base_name) && args.len() == 1 {
                let _ = write!(s, "[{}]", format_unit_spacing(&args[0]));
            } else {
                let _ = write!(s, "[{}]", args.join(", "));
            }
        }
        s
    };

    if ty.optional {
        core.push('?');
    }
    let mut full = format!("{prefix}{core}");
    if let Some(err) = &ty.error_ty {
        let _ = write!(
            full,
            " ! {}",
            render_clean_type_with_meta(module, err, None)
        );
    }
    full
}

pub(crate) fn render_clean_generic_params(
    generic_params: &[GenericParam],
    type_params: &[String],
    extra_brands: &[String],
) -> String {
    let mut items: Vec<String> = Vec::new();
    for b in extra_brands {
        let nb = normalize_brand(b);
        if !nb.is_empty() && !items.contains(&nb) {
            items.push(nb);
        }
    }
    if !generic_params.is_empty() {
        for gp in generic_params {
            let s = match gp {
                GenericParam::Type { name, .. } => name.clone(),
                GenericParam::Const { name, ty: None, .. } => format!("{name} : usize"),
                GenericParam::Const {
                    name, ty: Some(ty), ..
                } => format!(
                    "{name} : {}",
                    convert_type_angles_to_brackets(&ty.format_dekker())
                ),
            };
            if !items.contains(&s) {
                items.push(s);
            }
        }
    } else {
        for tp in type_params {
            if !items.contains(tp) {
                items.push(tp.clone());
            }
        }
    }
    if items.is_empty() {
        String::new()
    } else {
        format!("[{}]", items.join(", "))
    }
}

pub(crate) fn render_clean_fn_type_params(
    f: &FnDecl,
    meta: Option<&BckFnMeta>,
    extra_brands: &[String],
) -> String {
    let mut items: Vec<String> = Vec::new();
    let mut has_raw_params = false;
    if let Some(m) = meta {
        for b in &m.brands {
            let nb = normalize_brand(b);
            if !nb.is_empty() && !items.contains(&nb) {
                items.push(nb);
            }
        }
        for raw in &m.type_params_raw {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                has_raw_params = true;
                let norm = if trimmed.starts_with('@') {
                    normalize_brand(trimmed)
                } else {
                    trimmed.to_string()
                };
                if !items.contains(&norm) {
                    items.push(norm);
                }
            }
        }
    }
    for b in extra_brands {
        let nb = normalize_brand(b);
        if !nb.is_empty() && !items.contains(&nb) {
            items.push(nb);
        }
    }
    if !has_raw_params {
        if !f.generic_params.is_empty() {
            for gp in &f.generic_params {
                let s = match gp {
                    GenericParam::Type { name, .. } => name.clone(),
                    GenericParam::Const { name, ty: None, .. } => format!("{name} : usize"),
                    GenericParam::Const {
                        name, ty: Some(ty), ..
                    } => format!(
                        "{name} : {}",
                        convert_type_angles_to_brackets(&ty.format_dekker())
                    ),
                };
                if !items.contains(&s) {
                    items.push(s);
                }
            }
        } else {
            for tp in &f.type_params {
                if !items.contains(tp) {
                    items.push(tp.clone());
                }
            }
        }
    }
    if items.is_empty() {
        String::new()
    } else {
        format!("[{}]", items.join(", "))
    }
}

pub(crate) fn render_clean_fn_attrs(f: &FnDecl, meta: Option<&BckFnMeta>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut saw_hot = false;
    let mut saw_tail = false;
    let mut saw_isr = false;
    let mut saw_scratch = false;

    if let Some(m) = meta {
        if m.is_tail {
            lines.push("@tail".to_string());
            saw_tail = true;
        }
        if m.isr_vector.is_some() || m.isr_max_stack.is_some() {
            let mut args = Vec::new();
            if let Some(v) = m.isr_vector {
                args.push(format!("@vector {v}"));
            }
            if let Some(s) = m.isr_max_stack {
                args.push(format!("@max_stack {s}"));
            }
            lines.push(format!("@isr({})", args.join(", ")));
            saw_isr = true;
        }
        if let Some(ms) = m.max_scratch {
            lines.push(format!("@max_scratch({ms})"));
            saw_scratch = true;
        }
    }

    for a in &f.attrs {
        if is_internal_bck_attr(a) {
            continue;
        }
        let lower = a.name.to_ascii_lowercase();
        match lower.as_str() {
            "capability" | "profile" => {}
            "hot" | "vectorize" => {
                if !saw_hot {
                    lines.push("@hot".to_string());
                    saw_hot = true;
                }
            }
            "tail" => {
                if !saw_tail {
                    lines.push("@tail".to_string());
                    saw_tail = true;
                }
            }
            "isr" => {
                if !saw_isr {
                    lines.push(render_clean_attr(a));
                    saw_isr = true;
                }
            }
            "max_scratch" | "maxscratch" => {
                if !saw_scratch {
                    if let Some(first) = a.args.first() {
                        lines.push(format!("@max_scratch({})", first.value.trim()));
                    } else {
                        lines.push("@max_scratch".to_string());
                    }
                    saw_scratch = true;
                }
            }
            _ => lines.push(render_clean_attr(a)),
        }
    }
    lines
}

fn render_clean_attr(a: &Attr) -> String {
    let name = a.name.to_ascii_lowercase();
    if a.args.is_empty() {
        format!("@{name}")
    } else {
        let args: Vec<String> = a
            .args
            .iter()
            .map(|arg| match &arg.key {
                Some(k) if k.starts_with('@') => {
                    if arg.value.is_empty() {
                        k.clone()
                    } else {
                        format!("{k} {}", arg.value.trim())
                    }
                }
                Some(k) => format!("@{} {}", k.to_ascii_lowercase(), arg.value.trim()),
                None => arg.value.trim().to_string(),
            })
            .collect();
        format!("@{name}({})", args.join(", "))
    }
}

pub(crate) fn render_clean_param(
    module: &Module,
    fn_name: &str,
    idx: usize,
    param: &ParamDecl,
) -> String {
    let pmeta = module.arena.bck_param_meta.get(&(fn_name.to_string(), idx));
    let flag_pfx = if pmeta.is_some_and(|m| m.is_named_flag) {
        "@"
    } else {
        ""
    };
    let ty_s = render_clean_type_for_param(module, param, pmeta);
    let mut out = format!("{flag_pfx}{} : {ty_s}", param.name);
    if let Some(def_id) = pmeta.and_then(|m| m.default_init) {
        let _ = write!(out, " := {}", render_clean_expr(module, def_id));
    }
    out
}

pub(crate) fn render_clean_return_spec(module: &Module, f: &FnDecl) -> String {
    let is_unit_ok = matches!(f.ret_ty.name.as_str(), "void" | "unit" | "")
        && f.ret_ty.unit.is_none()
        && !f.ret_ty.optional;
    if is_unit_ok && f.ret_ty.error_ty.is_none() {
        return String::new();
    }
    let ret_meta = module.arena.bck_ret_meta.get(&f.name);
    let mut ok_ty = f.ret_ty.clone();
    let err_ty = ok_ty.error_ty.take();
    let ok_s = if is_unit_ok {
        "unit".to_string()
    } else {
        render_clean_type_with_meta(module, &ok_ty, ret_meta)
    };
    match err_ty {
        Some(err) => format!(
            " -> {ok_s} ! {}",
            render_clean_type_with_meta(module, &err, None)
        ),
        None => format!(" -> {ok_s}"),
    }
}

pub(crate) fn collect_declared_fn_caps(module: &Module, f: &FnDecl) -> Vec<String> {
    let mut caps = Vec::new();
    if let Some(meta) = module.arena.bck_fn_meta.get(&f.name) {
        for c in &meta.using_caps {
            if !c.is_empty() && !caps.contains(c) {
                caps.push(c.clone());
            }
        }
    }
    for a in &f.attrs {
        if a.name == "Capability" {
            for arg in &a.args {
                let raw = arg.value.trim();
                let clean = raw.strip_prefix("Capability.").unwrap_or(raw).to_string();
                if !clean.is_empty() && !caps.contains(&clean) {
                    caps.push(clean);
                }
            }
        }
    }
    caps
}

pub(crate) fn render_clean_contract_expr(module: &Module, clause: &ContractClause) -> String {
    if let Some(first_id) = clause.expr {
        let mut parts = Vec::with_capacity(1 + clause.extra_exprs.len());
        parts.push(render_clean_expr(module, first_id));
        for &extra in &clause.extra_exprs {
            parts.push(render_clean_expr(module, extra));
        }
        parts.join(", ")
    } else {
        convert_classic_text_fragment_to_clean(&clause.expr_text)
    }
}

fn convert_classic_text_fragment_to_clean(raw: &str) -> String {
    heal_single_bck_line(raw)
}

// ============================================================================
// Clean C-Brace (`.bck`) Module & Statement/Expression Renderer
// ============================================================================

#[derive(Debug, Clone, Copy)]
enum UnifiedTopItem {
    Unit(usize),
    TypeAlias(usize),
    Const(usize),
    State(usize),
    Protocol(usize),
    Phase(usize),
    Enum(usize),
    Variant(usize),
    Columns(usize),
    Struct(usize),
    Region(usize),
    Effect(usize),
    Interface(usize),
    Implement(usize),
    Fn(usize),
    Lattice(usize),
    Pipeline(usize),
    Migrate(usize),
    Verify(usize),
    Claim(usize),
    TopStmt(usize),
}

fn collect_ordered_top_items(module: &Module) -> Vec<UnifiedTopItem> {
    let mut seq = 0usize;
    let mut items: Vec<(u32, usize, UnifiedTopItem)> = Vec::new();
    let mut push = |start: u32, item: UnifiedTopItem| {
        items.push((start, seq, item));
        seq += 1;
    };

    for (i, u) in module.units.iter().enumerate() {
        push(u.span.start, UnifiedTopItem::Unit(i));
    }
    for (i, ta) in module.type_aliases.iter().enumerate() {
        push(
            attr_or_span(&ta.attrs, ta.span.start),
            UnifiedTopItem::TypeAlias(i),
        );
    }
    for (i, c) in module.consts.iter().enumerate() {
        push(c.span.start, UnifiedTopItem::Const(i));
    }
    for (i, st) in module.states.iter().enumerate() {
        push(st.span.start, UnifiedTopItem::State(i));
    }
    for (i, p) in module.protocols.iter().enumerate() {
        push(
            attr_or_span(&p.attrs, p.span.start),
            UnifiedTopItem::Protocol(i),
        );
    }
    for (i, ph) in module.phases.iter().enumerate() {
        push(
            attr_or_span(&ph.attrs, ph.span.start),
            UnifiedTopItem::Phase(i),
        );
    }
    for (i, e) in module.enums.iter().enumerate() {
        push(
            attr_or_span(&e.attrs, e.span.start),
            UnifiedTopItem::Enum(i),
        );
    }
    for (i, v) in module.variants.iter().enumerate() {
        push(
            attr_or_span(&v.attrs, v.span.start),
            UnifiedTopItem::Variant(i),
        );
    }
    for (i, cols) in module.columns.iter().enumerate() {
        push(
            attr_or_span(&cols.attrs, cols.span.start),
            UnifiedTopItem::Columns(i),
        );
    }
    for (i, s) in module.structs.iter().enumerate() {
        push(
            attr_or_span(&s.attrs, s.span.start),
            UnifiedTopItem::Struct(i),
        );
    }
    for (i, r) in module.regions.iter().enumerate() {
        push(
            attr_or_span(&r.attrs, r.span.start),
            UnifiedTopItem::Region(i),
        );
    }
    for (i, eff) in module.effects.iter().enumerate() {
        push(
            attr_or_span(&eff.attrs, eff.span.start),
            UnifiedTopItem::Effect(i),
        );
    }
    for (i, iface) in module.interfaces.iter().enumerate() {
        push(
            attr_or_span(&iface.attrs, iface.span.start),
            UnifiedTopItem::Interface(i),
        );
    }
    for (i, imp) in module.implements.iter().enumerate() {
        push(
            attr_or_span(&imp.attrs, imp.span.start),
            UnifiedTopItem::Implement(i),
        );
    }
    for (i, f) in module.functions.iter().enumerate() {
        let f_start = if f.span.start > 0 {
            f.span.start
        } else {
            f.ret_ty.span.start
        };
        push(attr_or_span(&f.attrs, f_start), UnifiedTopItem::Fn(i));
    }
    for (i, f) in module.lattices.iter().enumerate() {
        push(
            attr_or_span(&f.attrs, f.span.start),
            UnifiedTopItem::Lattice(i),
        );
    }
    for (i, p) in module.pipelines.iter().enumerate() {
        push(
            attr_or_span(&p.attrs, p.span.start),
            UnifiedTopItem::Pipeline(i),
        );
    }
    for (i, m) in module.migrations.iter().enumerate() {
        push(
            attr_or_span(&m.attrs, m.span.start),
            UnifiedTopItem::Migrate(i),
        );
    }
    for (i, v) in module.verifies.iter().enumerate() {
        push(v.span.start, UnifiedTopItem::Verify(i));
    }
    for (i, cl) in module.claims.iter().enumerate() {
        push(cl.span.start, UnifiedTopItem::Claim(i));
    }
    for (i, &sid) in module.top_stmts.iter().enumerate() {
        push(
            module.arena.stmt_span(sid).start,
            UnifiedTopItem::TopStmt(i),
        );
    }

    items.sort_by_key(|&(start, idx, _)| (start, idx));
    items.into_iter().map(|(_, _, item)| item).collect()
}

fn attr_or_span(attrs: &[Attr], fallback: u32) -> u32 {
    attrs
        .first()
        .map(|a| a.span.start)
        .filter(|&s| s > 0)
        .map(|s| if fallback > 0 { s.min(fallback) } else { s })
        .unwrap_or(fallback)
}

pub(crate) fn collect_effective_exports(module: &Module) -> Vec<String> {
    if !module.exports.is_empty() {
        return module.exports.iter().map(|(n, _)| n.clone()).collect();
    }
    if module.syntax_style == SyntaxStyle::Clean {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut push_pub = |is_pub: bool, name: &str| {
        if is_pub && !out.iter().any(|x| x == name) {
            out.push(name.to_string());
        }
    };
    for ta in &module.type_aliases {
        push_pub(ta.is_pub, &ta.name);
    }
    for c in &module.consts {
        push_pub(c.is_pub, &c.name);
    }
    for e in &module.enums {
        push_pub(e.is_pub, &e.name);
    }
    for v in &module.variants {
        push_pub(v.is_pub, &v.name);
    }
    for cols in &module.columns {
        push_pub(cols.is_pub, &cols.name);
    }
    for s in &module.structs {
        push_pub(s.is_pub, &s.name);
    }
    for r in &module.regions {
        push_pub(r.is_pub, &r.name);
    }
    for eff in &module.effects {
        push_pub(eff.is_pub, &eff.name);
    }
    for iface in &module.interfaces {
        push_pub(iface.is_pub, &iface.name);
    }
    for proto in &module.protocols {
        push_pub(proto.is_pub, &proto.name);
    }
    for ph in &module.phases {
        push_pub(ph.is_pub, &ph.name);
    }
    for f in &module.functions {
        push_pub(f.is_pub, &f.name);
    }
    for f in &module.lattices {
        push_pub(f.is_pub, &f.name);
    }
    for p in &module.pipelines {
        push_pub(p.is_pub, &p.name);
    }
    out
}

fn render_clean_module(module: &Module) -> String {
    let mut out = String::new();

    if let Some(prof) = infer_profile_from_policy(module) {
        let _ = writeln!(out, "@profile({})", exec_profile_str(prof));
    }

    let exports = collect_effective_exports(module);
    let ceiling = module_ceiling_caps(module);
    if !module.namespace.is_empty() || module.namespace_span.is_some() || !exports.is_empty() {
        let ns = if module.namespace.is_empty() {
            "app"
        } else {
            module.namespace.as_str()
        };
        let _ = write!(out, "module {ns} exports [{}]", exports.join(", "));
        if !ceiling.is_empty() {
            let _ = write!(out, " using [{}]", ceiling.join(", "));
        }
        out.push('\n');
    }

    if !module.usings.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        for (path, _alias, _) in &module.usings {
            let _ = writeln!(out, "import {path}");
        }
    }

    let ordered = collect_ordered_top_items(module);
    let mut prev_compact = false;
    for item in ordered {
        let is_compact = matches!(
            item,
            UnifiedTopItem::Unit(_)
                | UnifiedTopItem::TypeAlias(_)
                | UnifiedTopItem::Const(_)
                | UnifiedTopItem::TopStmt(_)
        );
        if !out.is_empty() && !(is_compact && prev_compact) {
            out.push('\n');
        }
        match item {
            UnifiedTopItem::Unit(i) => render_clean_unit(&mut out, &module.units[i]),
            UnifiedTopItem::TypeAlias(i) => {
                render_clean_type_alias(&mut out, module, &module.type_aliases[i]);
            }
            UnifiedTopItem::Const(i) => render_clean_const(&mut out, module, &module.consts[i]),
            UnifiedTopItem::State(i) => render_clean_state(&mut out, &module.states[i]),
            UnifiedTopItem::Protocol(i) => {
                render_clean_protocol_as_state(&mut out, &module.protocols[i]);
            }
            UnifiedTopItem::Phase(i) => render_clean_phase_as_state(&mut out, &module.phases[i]),
            UnifiedTopItem::Enum(i) => render_clean_enum_as_variant(&mut out, &module.enums[i]),
            UnifiedTopItem::Variant(i) => {
                render_clean_variant(&mut out, module, &module.variants[i]);
            }
            UnifiedTopItem::Columns(i) => {
                render_clean_columns_as_schema(&mut out, module, &module.columns[i]);
            }
            UnifiedTopItem::Struct(i) => {
                render_clean_schema(&mut out, module, &module.structs[i]);
            }
            UnifiedTopItem::Region(i) => {
                render_clean_region_as_schema(&mut out, module, &module.regions[i]);
            }
            UnifiedTopItem::Effect(i) => render_clean_effect(&mut out, module, &module.effects[i]),
            UnifiedTopItem::Interface(i) => {
                render_clean_interface_as_effect(&mut out, module, &module.interfaces[i]);
            }
            UnifiedTopItem::Implement(i) => {
                render_clean_implement(&mut out, module, &module.implements[i]);
            }
            UnifiedTopItem::Fn(i) => render_clean_fn(&mut out, module, &module.functions[i]),
            UnifiedTopItem::Lattice(i) => render_clean_fn(&mut out, module, &module.lattices[i]),
            UnifiedTopItem::Pipeline(i) => {
                render_clean_pipeline_as_fn(&mut out, module, &module.pipelines[i]);
            }
            UnifiedTopItem::Migrate(i) => {
                render_clean_migrate_comment(&mut out, module, &module.migrations[i]);
            }
            UnifiedTopItem::Verify(i) => {
                render_clean_verify(&mut out, module, &module.verifies[i]);
            }
            UnifiedTopItem::Claim(i) => render_clean_claim_as_verify(&mut out, &module.claims[i]),
            UnifiedTopItem::TopStmt(i) => {
                let empty_mut = BTreeSet::new();
                render_clean_stmt(&mut out, module, module.top_stmts[i], "", &empty_mut);
            }
        }
        prev_compact = is_compact;
    }

    out
}

fn render_clean_unit(out: &mut String, u: &UnitDecl) {
    match &u.expr {
        Some(expr) => {
            let _ = writeln!(out, "// unit {} := {}", u.name, format_unit_spacing(expr));
        }
        None => {
            let _ = writeln!(out, "// unit {}", u.name);
        }
    }
}

pub(crate) fn render_clean_type_alias(out: &mut String, module: &Module, ta: &TypeAliasDecl) {
    let ty_s = render_clean_type_with_meta(module, &ta.base_ty, None);
    let _ = writeln!(out, "type {} := {ty_s}", ta.name);
}

pub(crate) fn render_clean_const(out: &mut String, module: &Module, c: &ConstDecl) {
    let ty_s = render_clean_type_with_meta(module, &c.ty, None);
    let init_s = render_clean_expr(module, c.init);
    let _ = writeln!(out, "const {} : {ty_s} := {init_s}", c.name);
}

pub(crate) fn render_clean_state(out: &mut String, st: &StateSetDecl) {
    let _ = writeln!(out, "state {} {{ {} }}", st.name, st.states.join(" | "));
}

fn render_clean_protocol_as_state(out: &mut String, proto: &ProtocolDecl) {
    let states: Vec<&str> = proto.states.iter().map(|s| s.name.as_str()).collect();
    let _ = writeln!(out, "state {} {{ {} }}", proto.name, states.join(" | "));
}

fn render_clean_phase_as_state(out: &mut String, ph: &PhaseDecl) {
    let _ = writeln!(out, "state {} {{ {} }}", ph.name, ph.stages.join(" | "));
}

fn render_clean_enum_as_variant(out: &mut String, en: &EnumDecl) {
    let _ = writeln!(out, "variant {} {{", en.name);
    for v in &en.variants {
        let _ = writeln!(out, "    {}", v.name);
    }
    out.push_str("}\n");
}

pub(crate) fn render_clean_variant(out: &mut String, module: &Module, v: &ValueVariantDecl) {
    let tp = if v.type_params.is_empty() {
        String::new()
    } else {
        format!("[{}]", v.type_params.join(", "))
    };
    let _ = writeln!(out, "variant {}{} {{", v.name, tp);
    for arm in &v.arms {
        if arm.fields.is_empty() {
            let _ = writeln!(out, "    {}", arm.name);
        } else {
            let fields: Vec<String> = arm
                .fields
                .iter()
                .map(|(fname, fty)| {
                    format!(
                        "{fname} : {}",
                        render_clean_type_with_meta(module, fty, None)
                    )
                })
                .collect();
            let _ = writeln!(out, "    {}({})", arm.name, fields.join(", "));
        }
    }
    out.push_str("}\n");
}

pub(crate) fn render_clean_schema(out: &mut String, module: &Module, st: &StructDecl) {
    let schema_meta = module.arena.bck_schema_meta.get(&st.name);
    let tp = render_clean_generic_params(&st.generic_params, &[], &[]);

    if let Some((base_schema, picked)) = schema_meta.and_then(|m| m.pick_source.as_ref()) {
        let _ = writeln!(
            out,
            "schema {}{} := {base_schema} pick [{}]",
            st.name,
            tp,
            picked.join(", ")
        );
        return;
    }

    let _ = writeln!(out, "schema {}{} {{", st.name, tp);
    for f in &st.fields {
        let fmeta: Option<&BckFieldMeta> = schema_meta.and_then(|m| m.field_meta.get(&f.name));
        let mut emitted_since = false;
        if let Some(ver) = fmeta.and_then(|fm| fm.since_version) {
            let _ = writeln!(out, "    @since({ver})");
            emitted_since = true;
        }
        for attr in &f.attrs {
            if is_internal_bck_attr(attr) {
                continue;
            }
            if attr.name.eq_ignore_ascii_case("since") && emitted_since {
                continue;
            }
            let _ = writeln!(out, "    {}", render_clean_attr(attr));
        }
        let ty_s = render_clean_type_with_meta(module, &f.ty, fmeta.map(|fm| &fm.type_meta));
        if let Some(def_id) = fmeta.and_then(|fm| fm.default_init) {
            let _ = writeln!(
                out,
                "    {} : {ty_s} := {}",
                f.name,
                render_clean_expr(module, def_id)
            );
        } else {
            let _ = writeln!(out, "    {} : {ty_s}", f.name);
        }
    }
    if let Some(meta) = schema_meta {
        for inv in &meta.invariants {
            let _ = writeln!(
                out,
                "    invariant {}",
                render_clean_contract_expr(module, inv)
            );
        }
    }
    out.push_str("}\n");
}

pub(crate) fn render_clean_columns_as_schema(
    out: &mut String,
    module: &Module,
    cols: &ColumnsDecl,
) {
    let _ = writeln!(out, "schema {} {{", cols.name);
    for col in &cols.columns {
        if col.is_ghost {
            continue;
        }
        let ty_s = render_clean_type_with_meta(module, &col.ty, None);
        if let Some(derived) = col.derived_expr {
            let _ = writeln!(
                out,
                "    {} : {ty_s} := {}",
                col.name,
                render_clean_expr(module, derived)
            );
        } else {
            let _ = writeln!(out, "    {} : {ty_s}", col.name);
        }
    }
    out.push_str("}\n");
}

pub(crate) fn render_clean_region_as_schema(out: &mut String, module: &Module, r: &RegionDecl) {
    let cap_s = r
        .capacity_const
        .clone()
        .unwrap_or_else(|| r.capacity.to_string());
    let tp = render_clean_generic_params(&r.generic_params, &[], &[]);
    if r.is_variant {
        let _ = writeln!(out, "// variant region {}[{cap_s}]", r.name);
        let common_cols = collect_region_columns(module, &r.members);
        let _ = writeln!(out, "variant {}{} {{", r.name, tp);
        for case_decl in &r.cases {
            let mut fields = Vec::new();
            for col in &common_cols {
                fields.push(format!(
                    "{} : {}",
                    col.name,
                    render_clean_type_with_meta(module, &col.ty, None)
                ));
            }
            for col in collect_region_columns(module, &case_decl.members) {
                fields.push(format!(
                    "{} : {}",
                    col.name,
                    render_clean_type_with_meta(module, &col.ty, None)
                ));
            }
            if fields.is_empty() {
                let _ = writeln!(out, "    {}", case_decl.name);
            } else {
                let _ = writeln!(out, "    {}({})", case_decl.name, fields.join(", "));
            }
        }
        out.push_str("}\n");
        return;
    }

    let _ = writeln!(out, "// region {}[{cap_s}]", r.name);
    let _ = writeln!(out, "schema {}{} {{", r.name, tp);
    for col in collect_region_columns(module, &r.members) {
        if col.is_ghost {
            continue;
        }
        let ty_s = render_clean_type_with_meta(module, &col.ty, None);
        if let Some(derived) = col.derived_expr {
            let _ = writeln!(
                out,
                "    {} : {ty_s} := {}",
                col.name,
                render_clean_expr(module, derived)
            );
        } else {
            let _ = writeln!(out, "    {} : {ty_s}", col.name);
        }
    }
    out.push_str("}\n");
}

fn collect_region_columns<'a>(
    module: &'a Module,
    members: &'a [RegionMember],
) -> Vec<&'a ColumnDecl> {
    let mut cols = Vec::new();
    for m in members {
        match m {
            RegionMember::Include { schema, .. } => {
                if let Some(found) = module.columns.iter().find(|c| &c.name == schema) {
                    for col in &found.columns {
                        cols.push(col);
                    }
                }
            }
            RegionMember::Column(col) => cols.push(col),
        }
    }
    cols
}

pub(crate) fn render_clean_effect(out: &mut String, module: &Module, eff: &EffectDecl) {
    let tp = if eff.type_params.is_empty() {
        String::new()
    } else {
        format!("[{}]", eff.type_params.join(", "))
    };
    let _ = writeln!(out, "effect {}{} {{", eff.name, tp);
    for m in &eff.methods {
        render_clean_effect_method(out, module, m);
    }
    out.push_str("}\n");
}

pub(crate) fn render_clean_interface_as_effect(
    out: &mut String,
    module: &Module,
    iface: &InterfaceDecl,
) {
    let _ = writeln!(out, "effect {} {{", iface.name);
    for m in &iface.methods {
        render_clean_effect_method(out, module, m);
    }
    out.push_str("}\n");
}

fn render_clean_effect_method(out: &mut String, module: &Module, m: &InterfaceMethodSig) {
    let attrs: Vec<String> = m
        .attrs
        .iter()
        .filter(|a| !is_internal_bck_attr(a))
        .map(render_clean_attr)
        .collect();
    let attr_pfx = if attrs.is_empty() {
        String::new()
    } else {
        format!("{} ", attrs.join(" "))
    };
    let params: Vec<String> = m
        .params
        .iter()
        .map(|p| {
            let ty_s = render_clean_type_for_param(module, p, None);
            format!("{} : {ty_s}", p.name)
        })
        .collect();
    let is_unit_ok = matches!(m.ret_ty.name.as_str(), "void" | "unit" | "")
        && m.ret_ty.unit.is_none()
        && !m.ret_ty.optional;
    let ret_s = if is_unit_ok && m.ret_ty.error_ty.is_none() {
        String::new()
    } else {
        let mut ok_ty = m.ret_ty.clone();
        let err_ty = ok_ty.error_ty.take();
        let ok_str = if is_unit_ok {
            "unit".to_string()
        } else {
            render_clean_type_with_meta(module, &ok_ty, None)
        };
        match err_ty {
            Some(e) => format!(
                " -> {ok_str} ! {}",
                render_clean_type_with_meta(module, &e, None)
            ),
            None => format!(" -> {ok_str}"),
        }
    };
    let _ = writeln!(
        out,
        "    {attr_pfx}fn {}({}){ret_s}",
        m.name,
        params.join(", ")
    );
}

fn render_clean_implement(out: &mut String, module: &Module, imp: &ImplementDecl) {
    let _ = writeln!(
        out,
        "// implement {} for {}",
        imp.interface_name, imp.target_ty
    );
    for (idx, m) in imp.methods.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let mut renamed = m.clone();
        renamed.name = format!("{}_{}", imp.target_ty, m.name);
        render_clean_fn(out, module, &renamed);
    }
}

fn render_clean_fn(out: &mut String, module: &Module, f: &FnDecl) {
    let fn_meta = module.arena.bck_fn_meta.get(&f.name);
    for attr_line in render_clean_fn_attrs(f, fn_meta) {
        let _ = writeln!(out, "{attr_line}");
    }
    let tp = render_clean_fn_type_params(f, fn_meta, &[]);
    let params: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .map(|(idx, p)| render_clean_param(module, &f.name, idx, p))
        .collect();
    let ret_spec = render_clean_return_spec(module, f);
    let caps = collect_declared_fn_caps(module, f);
    let using_s = if caps.is_empty() {
        String::new()
    } else {
        format!(" using [{}]", caps.join(", "))
    };

    let _ = write!(
        out,
        "fn {}{}({}){ret_spec}{using_s}",
        f.name,
        tp,
        params.join(", ")
    );

    if !f.contracts.is_empty() {
        out.push('\n');
        for (idx, c) in f.contracts.iter().enumerate() {
            let kw = match c.kind {
                ContractKind::Requires => "require",
                ContractKind::Ensures => "ensure",
                ContractKind::Invariant => "invariant",
                ContractKind::Decreases => "ensure",
            };
            let _ = write!(out, "{kw} {}", render_clean_contract_expr(module, c));
            if idx + 1 < f.contracts.len() {
                out.push('\n');
            }
        }
        out.push_str("\n{\n");
    } else {
        out.push_str(" {\n");
    }

    match &f.body {
        FnBody::Todo => {
            out.push_str("    ??\n");
        }
        FnBody::Block(stmts) => {
            let mutated = if module.syntax_style == SyntaxStyle::Classic {
                collect_mutated_locals(module, stmts)
            } else {
                BTreeSet::new()
            };
            render_clean_stmt_list(out, module, stmts, "    ", &mutated);
        }
    }
    out.push_str("}\n");
}

fn render_clean_pipeline_as_fn(out: &mut String, module: &Module, pipe: &PipelineDecl) {
    let params: Vec<String> = pipe
        .params
        .iter()
        .map(|p| {
            let ty_s = render_clean_type_for_param(module, p, None);
            format!("{} : {ty_s}", p.name)
        })
        .collect();
    let _ = writeln!(out, "fn {}({}) {{", pipe.name, params.join(", "));
    let mutated = collect_mutated_locals(module, &pipe.steps);
    render_clean_stmt_list(out, module, &pipe.steps, "    ", &mutated);
    out.push_str("}\n");
}

fn render_clean_migrate_comment(out: &mut String, module: &Module, mig: &MigrateDecl) {
    let _ = writeln!(
        out,
        "// migrate {} -> {} ({} clauses)",
        mig.from_region,
        mig.to_region,
        mig.clauses.len()
    );
    for cl in &mig.clauses {
        match cl {
            MigrateClause::Keep { col, .. } => {
                let _ = writeln!(out, "//   keep {col}");
            }
            MigrateClause::Rename { from, to, .. } => {
                let _ = writeln!(out, "//   rename {from} -> {to}");
            }
            MigrateClause::Drop { col, .. } => {
                let _ = writeln!(out, "//   drop {col}");
            }
            MigrateClause::Add { col, expr, .. } => {
                let _ = writeln!(
                    out,
                    "//   add {col} := {}",
                    render_clean_expr(module, *expr)
                );
            }
            MigrateClause::Transform { from, to, expr, .. } => {
                let _ = writeln!(
                    out,
                    "//   transform {from} -> {to} := {}",
                    render_clean_expr(module, *expr)
                );
            }
        }
    }
}

fn render_clean_verify(out: &mut String, module: &Module, v: &VerifyBlockDecl) {
    let label = if is_simple_ident(&v.name) {
        v.name.clone()
    } else {
        format!("\"{}\"", escape_string_lit(&v.name))
    };
    let _ = writeln!(out, "verify {label} {{");
    let empty_mut = BTreeSet::new();
    render_clean_stmt_list(out, module, &v.body, "    ", &empty_mut);
    out.push_str("}\n");
}

fn render_clean_claim_as_verify(out: &mut String, cl: &ClaimDecl) {
    let _ = writeln!(out, "verify \"{}\" {{", escape_string_lit(&cl.description));
    for v in &cl.verifies {
        if v.kind == "equivalence" {
            let parts: Vec<&str> = v
                .args
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() == 2 {
                let _ = writeln!(out, "    check equivalence({}, {})", parts[0], parts[1]);
                continue;
            }
        }
        let _ = writeln!(out, "    // verify {}({})", v.kind, v.args.trim());
        out.push_str("    check true\n");
    }
    out.push_str("}\n");
}

fn extract_verify_equivalence_pairs(
    arena: &AstArena,
    body: &[StmtId],
) -> Option<Vec<(String, String)>> {
    if body.is_empty() {
        return None;
    }
    let mut pairs = Vec::with_capacity(body.len());
    for &sid in body {
        if !arena.check_stmts.contains(&sid) {
            return None;
        }
        let cond_id = extract_check_expr(arena, sid)?;
        let Expr::Call { callee, args } = arena.expr(cond_id) else {
            return None;
        };
        let Expr::Ident(callee_sym) = arena.expr(*callee) else {
            return None;
        };
        if arena.text.resolve(*callee_sym) != "equivalence" || args.len() != 2 {
            return None;
        }
        let (Expr::Ident(a_sym), Expr::Ident(b_sym)) = (arena.expr(args[0]), arena.expr(args[1]))
        else {
            return None;
        };
        pairs.push((
            arena.text.resolve(*a_sym).to_string(),
            arena.text.resolve(*b_sym).to_string(),
        ));
    }
    Some(pairs)
}

fn collect_mutated_locals(module: &Module, stmts: &[StmtId]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    collect_mutated_in_slice(module, stmts, &mut out);
    out
}

fn collect_mutated_in_slice(module: &Module, stmts: &[StmtId], out: &mut BTreeSet<String>) {
    let arena = &module.arena;
    for &sid in stmts {
        match arena.stmt(sid) {
            Stmt::Assign { target, .. } => {
                if let Some(root) = extract_place_root_ident(arena, *target) {
                    out.insert(root);
                }
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_mutated_in_slice(module, then_body, out);
                collect_mutated_in_slice(module, else_body, out);
            }
            Stmt::With {
                body, else_body, ..
            } => {
                collect_mutated_in_slice(module, body, out);
                collect_mutated_in_slice(module, else_body, out);
            }
            Stmt::Switch { arms, .. } => {
                for arm in arms {
                    collect_mutated_in_slice(module, &arm.body, out);
                }
            }
            Stmt::While { body, .. }
            | Stmt::ForRange { body, .. }
            | Stmt::Foreach { body, .. }
            | Stmt::Defer { body }
            | Stmt::Parallel(body)
            | Stmt::Snapshot { body, .. }
            | Stmt::GhostBlock(body) => {
                collect_mutated_in_slice(module, body, out);
            }
            Stmt::For {
                init, step, body, ..
            } => {
                if let Some(i) = init {
                    collect_mutated_in_slice(module, &[*i], out);
                }
                if let Some(s) = step {
                    collect_mutated_in_slice(module, &[*s], out);
                }
                collect_mutated_in_slice(module, body, out);
            }
            Stmt::VarDecl { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Return(_)
            | Stmt::Break
            | Stmt::Continue => {}
        }
    }
}

fn extract_place_root_ident(arena: &AstArena, expr_id: ExprId) -> Option<String> {
    match arena.expr(expr_id) {
        Expr::Ident(sym) => Some(arena.text.resolve(*sym).to_string()),
        Expr::Field { base, .. }
        | Expr::OptionalField { base, .. }
        | Expr::BitIndex { base, .. }
        | Expr::Grouped(base) => extract_place_root_ident(arena, *base),
        _ => None,
    }
}

fn render_clean_stmt_list(
    out: &mut String,
    module: &Module,
    stmts: &[StmtId],
    indent: &str,
    mutated_locals: &BTreeSet<String>,
) {
    for &sid in stmts {
        render_clean_stmt(out, module, sid, indent, mutated_locals);
    }
}

fn render_clean_stmt(
    out: &mut String,
    module: &Module,
    stmt_id: StmtId,
    indent: &str,
    mutated_locals: &BTreeSet<String>,
) {
    let arena = &module.arena;
    if arena.ghost_stmts.contains(&stmt_id) {
        return;
    }

    if let Some((handled_expr, handler_name)) = arena.handle_stmts.get(&stmt_id) {
        let expr_s = render_clean_expr(module, *handled_expr);
        let body = extract_stmt_block_body(arena.stmt(stmt_id));
        let _ = writeln!(out, "{indent}handle {expr_s} with {handler_name} {{");
        let inner = format!("{indent}    ");
        render_clean_stmt_list(out, module, body, &inner, mutated_locals);
        let _ = writeln!(out, "{indent}}}");
        return;
    }

    if arena.check_stmts.contains(&stmt_id) {
        if let Some(cond_id) = extract_check_expr(arena, stmt_id) {
            let _ = writeln!(out, "{indent}check {}", render_clean_expr(module, cond_id));
            return;
        }
    }

    if arena.fail_stmts.contains(&stmt_id) {
        if let Some(err_id) = extract_fail_expr(arena, stmt_id) {
            let _ = writeln!(out, "{indent}fail {}", render_clean_expr(module, err_id));
            return;
        }
    }

    if arena.must_stmts.contains(&stmt_id) {
        if let Stmt::If {
            cond,
            then_body,
            else_body,
        } = arena.stmt(stmt_id)
        {
            let (pos_cond_s, div_body) = unwrap_must_if(module, *cond, then_body, else_body);
            render_clean_must(out, module, indent, &pos_cond_s, div_body, mutated_locals);
            return;
        }
    }

    if arena.when_stmts.contains(&stmt_id) {
        if let Stmt::If {
            cond, then_body, ..
        } = arena.stmt(stmt_id)
        {
            let cond_s = render_clean_expr(module, *cond);
            let _ = writeln!(out, "{indent}when {cond_s} => {{");
            let inner = format!("{indent}    ");
            render_clean_stmt_list(out, module, then_body, &inner, mutated_locals);
            let _ = writeln!(out, "{indent}}}");
            return;
        }
    }

    match arena.stmt(stmt_id) {
        Stmt::VarDecl { ty, name, init, .. } => {
            let vname = arena.text.resolve(*name);
            let init_s = render_clean_expr(module, *init);
            let local_meta = arena.bck_local_meta.get(&stmt_id);
            let is_const_stmt = arena.const_stmts.contains(&stmt_id);
            let needs_mut = !is_const_stmt
                && (arena.explicit_mut_locals.contains(&stmt_id) || mutated_locals.contains(vname));
            match ty {
                Some(t) => {
                    let has_explicit_mut_cap =
                        local_meta.is_some_and(|m| m.cap == Some(OwnershipCap::Mut));
                    let ty_s = render_clean_type_with_meta(module, t, local_meta);
                    let kw = if needs_mut && !has_explicit_mut_cap {
                        "var"
                    } else {
                        "let"
                    };
                    let _ = writeln!(out, "{indent}{kw} {vname} : {ty_s} := {init_s}");
                }
                None if needs_mut => {
                    let _ = writeln!(out, "{indent}var {vname} := {init_s}");
                }
                None => {
                    let _ = writeln!(out, "{indent}let {vname} := {init_s}");
                }
            }
        }
        Stmt::Assign { target, op, value } => {
            let lhs = render_clean_expr(module, *target);
            let rhs = render_clean_expr(module, *value);
            match op {
                AssignOp::Assign => {
                    let _ = writeln!(out, "{indent}{lhs} <- {rhs}");
                }
                AssignOp::AddAssign => {
                    let _ = writeln!(out, "{indent}{lhs} += {rhs}");
                }
                AssignOp::SubAssign => {
                    let _ = writeln!(out, "{indent}{lhs} -= {rhs}");
                }
                AssignOp::MulAssign => {
                    let _ = writeln!(out, "{indent}{lhs} *= {rhs}");
                }
                AssignOp::DivAssign => {
                    let _ = writeln!(out, "{indent}{lhs} <- {lhs} / ({rhs})");
                }
            }
        }
        Stmt::ExprStmt(e) => {
            let _ = writeln!(out, "{indent}{}", render_clean_expr(module, *e));
        }
        Stmt::Return(None) => {
            let _ = writeln!(out, "{indent}return");
        }
        Stmt::Return(Some(e)) => match arena.expr(*e) {
            Expr::ErrVal(err_inner) => {
                let _ = writeln!(
                    out,
                    "{indent}fail {}",
                    render_clean_expr(module, *err_inner)
                );
            }
            Expr::OkVal(None) => {
                let _ = writeln!(out, "{indent}return");
            }
            Expr::OkVal(Some(ok_inner)) => {
                let _ = writeln!(
                    out,
                    "{indent}return {}",
                    render_clean_expr(module, *ok_inner)
                );
            }
            _ => {
                let _ = writeln!(out, "{indent}return {}", render_clean_expr(module, *e));
            }
        },
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            let cond_s = render_clean_expr(module, *cond);
            let inner = format!("{indent}    ");
            if else_body.is_empty() {
                if module.syntax_style == SyntaxStyle::Clean {
                    let _ = writeln!(out, "{indent}if {cond_s} {{");
                } else {
                    let _ = writeln!(out, "{indent}when {cond_s} => {{");
                }
                render_clean_stmt_list(out, module, then_body, &inner, mutated_locals);
                let _ = writeln!(out, "{indent}}}");
            } else {
                let _ = writeln!(out, "{indent}if {cond_s} {{");
                render_clean_stmt_list(out, module, then_body, &inner, mutated_locals);
                let _ = writeln!(out, "{indent}}} else {{");
                render_clean_stmt_list(out, module, else_body, &inner, mutated_locals);
                let _ = writeln!(out, "{indent}}}");
            }
        }
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            let vname = arena.text.resolve(*var);
            let init_s = render_clean_expr(module, *init);
            let _ = writeln!(out, "{indent}match {init_s} {{");
            let arm_inner = format!("{indent}        ");
            let _ = writeln!(out, "{indent}    some({vname}) => {{");
            render_clean_stmt_list(out, module, body, &arm_inner, mutated_locals);
            let _ = writeln!(out, "{indent}    }}");
            let _ = writeln!(out, "{indent}    none => {{");
            render_clean_stmt_list(out, module, else_body, &arm_inner, mutated_locals);
            let _ = writeln!(out, "{indent}    }}");
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Switch { scrutinee, arms } => {
            let scr_s = render_clean_expr(module, *scrutinee);
            let _ = writeln!(out, "{indent}match {scr_s} {{");
            let arm_indent = format!("{indent}    ");
            let body_indent = format!("{indent}        ");
            for (arm_idx, arm) in arms.iter().enumerate() {
                let pat_s = render_clean_match_pattern(module, stmt_id, arm_idx, &arm.pattern);
                if arm.body.len() == 1 && is_inline_clean_action(arena, arm.body[0]) {
                    let inline = render_inline_clean_action(module, arm.body[0]);
                    let _ = writeln!(out, "{arm_indent}{pat_s} => {inline}");
                } else {
                    let _ = writeln!(out, "{arm_indent}{pat_s} => {{");
                    render_clean_stmt_list(out, module, &arm.body, &body_indent, mutated_locals);
                    let _ = writeln!(out, "{arm_indent}}}");
                }
            }
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::While { cond, body } => {
            let cond_s = render_clean_expr(module, *cond);
            let _ = writeln!(out, "{indent}while {cond_s} {{");
            let inner = format!("{indent}    ");
            render_clean_stmt_list(out, module, body, &inner, mutated_locals);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => {
            let vname = arena.text.resolve(*var);
            let start_s = render_clean_expr(module, *start);
            let end_s = render_clean_expr(module, *end);
            let _ = writeln!(out, "{indent}for {vname} in {start_s}..{end_s} {{");
            let inner = format!("{indent}    ");
            render_clean_stmt_list(out, module, body, &inner, mutated_locals);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Foreach {
            var,
            region_expr,
            body,
            ..
        } => {
            let vname = arena.text.resolve(*var);
            let reg_s = render_clean_expr(module, *region_expr);
            let _ = writeln!(out, "{indent}for {vname} in {reg_s} {{");
            let inner = format!("{indent}    ");
            render_clean_stmt_list(out, module, body, &inner, mutated_locals);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            if let Some(init_id) = init {
                render_clean_stmt(out, module, *init_id, indent, mutated_locals);
            }
            let cond_s = cond
                .map(|c| render_clean_expr(module, c))
                .unwrap_or_else(|| "true".to_string());
            let _ = writeln!(out, "{indent}while {cond_s} {{");
            let inner = format!("{indent}    ");
            render_clean_stmt_list(out, module, body, &inner, mutated_locals);
            if let Some(step_id) = step {
                render_clean_stmt(out, module, *step_id, &inner, mutated_locals);
            }
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::Snapshot { body, .. } => {
            render_clean_stmt_list(out, module, body, indent, mutated_locals);
        }
        Stmt::GhostBlock(_) => {}
        Stmt::Break => {
            let _ = writeln!(out, "{indent}break");
        }
        Stmt::Continue => {
            let _ = writeln!(out, "{indent}continue");
        }
    }
}

fn extract_stmt_block_body(stmt: &Stmt) -> &[StmtId] {
    match stmt {
        Stmt::Defer { body }
        | Stmt::Parallel(body)
        | Stmt::GhostBlock(body)
        | Stmt::Snapshot { body, .. }
        | Stmt::While { body, .. } => body,
        Stmt::If { then_body, .. } => then_body,
        Stmt::With { body, .. } => body,
        _ => &[],
    }
}

fn extract_check_expr(arena: &AstArena, stmt_id: StmtId) -> Option<ExprId> {
    match arena.stmt(stmt_id) {
        Stmt::ExprStmt(eid) => match arena.expr(*eid) {
            Expr::Call { callee, args } if args.len() == 1 => match arena.expr(*callee) {
                Expr::Ident(sym)
                    if matches!(arena.text.resolve(*sym), "Assert" | "check" | "__bck_check") =>
                {
                    Some(args[0])
                }
                _ => Some(*eid),
            },
            _ => Some(*eid),
        },
        _ => None,
    }
}

fn extract_fail_expr(arena: &AstArena, stmt_id: StmtId) -> Option<ExprId> {
    match arena.stmt(stmt_id) {
        Stmt::Return(Some(eid)) | Stmt::ExprStmt(eid) => match arena.expr(*eid) {
            Expr::ErrVal(inner) => Some(*inner),
            _ => Some(*eid),
        },
        _ => None,
    }
}

fn unwrap_outer_grouped(arena: &AstArena, mut id: ExprId) -> ExprId {
    while let Expr::Grouped(inner) = arena.expr(id) {
        id = *inner;
    }
    id
}

fn unwrap_must_if<'a>(
    module: &Module,
    cond: ExprId,
    then_body: &'a [StmtId],
    else_body: &'a [StmtId],
) -> (String, &'a [StmtId]) {
    let arena = &module.arena;
    if then_body.is_empty() && !else_body.is_empty() {
        let c = unwrap_outer_grouped(arena, cond);
        return (render_clean_expr(module, c), else_body);
    }
    let ungrouped = unwrap_outer_grouped(arena, cond);
    if let Expr::Unary {
        op: UnaryOp::Not,
        rhs,
    } = arena.expr(ungrouped)
    {
        let inner = unwrap_outer_grouped(arena, *rhs);
        (render_clean_expr(module, inner), then_body)
    } else {
        (
            format!("not ({})", render_clean_expr(module, ungrouped)),
            then_body,
        )
    }
}

fn render_clean_must(
    out: &mut String,
    module: &Module,
    indent: &str,
    pos_cond_s: &str,
    div_body: &[StmtId],
    mutated_locals: &BTreeSet<String>,
) {
    let arena = &module.arena;
    if div_body.len() == 1 {
        let s0 = div_body[0];
        if arena.fail_stmts.contains(&s0) {
            if let Some(err_id) = extract_fail_expr(arena, s0) {
                let _ = writeln!(
                    out,
                    "{indent}must {pos_cond_s} else fail {}",
                    render_clean_expr(module, err_id)
                );
                return;
            }
        }
        match arena.stmt(s0) {
            Stmt::Return(None) => {
                let _ = writeln!(out, "{indent}must {pos_cond_s} else return");
                return;
            }
            Stmt::Return(Some(eid)) => {
                if let Expr::ErrVal(err_inner) = arena.expr(*eid) {
                    let _ = writeln!(
                        out,
                        "{indent}must {pos_cond_s} else fail {}",
                        render_clean_expr(module, *err_inner)
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "{indent}must {pos_cond_s} else return {}",
                        render_clean_expr(module, *eid)
                    );
                }
                return;
            }
            _ => {}
        }
    }

    let _ = writeln!(out, "{indent}must {pos_cond_s} else {{");
    let inner = format!("{indent}    ");
    render_clean_stmt_list(out, module, div_body, &inner, mutated_locals);
    let _ = writeln!(out, "{indent}}}");
}

fn is_inline_clean_action(arena: &AstArena, stmt_id: StmtId) -> bool {
    arena.fail_stmts.contains(&stmt_id) || matches!(arena.stmt(stmt_id), Stmt::Return(_))
}

fn render_inline_clean_action(module: &Module, stmt_id: StmtId) -> String {
    let arena = &module.arena;
    if arena.fail_stmts.contains(&stmt_id) {
        if let Some(err_id) = extract_fail_expr(arena, stmt_id) {
            return format!("fail {}", render_clean_expr(module, err_id));
        }
    }
    match arena.stmt(stmt_id) {
        Stmt::Return(None) => "return".to_string(),
        Stmt::Return(Some(e)) => match arena.expr(*e) {
            Expr::ErrVal(inner) => format!("fail {}", render_clean_expr(module, *inner)),
            _ => format!("return {}", render_clean_expr(module, *e)),
        },
        _ => String::new(),
    }
}

fn render_clean_match_pattern(
    module: &Module,
    switch_id: StmtId,
    arm_idx: usize,
    pat: &SwitchPattern,
) -> String {
    let arena = &module.arena;
    if let Some((variant_name, bindings)) = arena.switch_variant_bindings.get(&(switch_id, arm_idx))
    {
        if bindings.is_empty() {
            return variant_name.clone();
        }
        return format!("{variant_name}({})", bindings.join(", "));
    }
    match pat {
        SwitchPattern::Some(Some(sym)) => format!("some({})", arena.text.resolve(*sym)),
        SwitchPattern::Some(None) => "some(_)".to_string(),
        SwitchPattern::None => "none".to_string(),
        SwitchPattern::Default => "_".to_string(),
        SwitchPattern::Ok(Some(sym)) => format!("Ok({})", arena.text.resolve(*sym)),
        SwitchPattern::Ok(None) => "Ok(_)".to_string(),
        SwitchPattern::Err(Some(sym)) => format!("Err({})", arena.text.resolve(*sym)),
        SwitchPattern::Err(None) => "Err(_)".to_string(),
        SwitchPattern::Expr(eid) => match arena.expr(*eid) {
            Expr::Field { field, .. } => arena.text.resolve(*field).to_string(),
            _ => render_clean_expr(module, *eid),
        },
    }
}

pub(crate) fn render_clean_expr(module: &Module, expr_id: ExprId) -> String {
    render_clean_expr_inner(module, expr_id, false)
}

fn render_clean_expr_inner(module: &Module, expr_id: ExprId, skip_some_wrapper: bool) -> String {
    let arena = &module.arena;

    if arena.hole_exprs.contains(&expr_id) {
        return "??".to_string();
    }

    if let Some((src_expr, state_name)) = arena.morph_exprs.get(&expr_id) {
        let src_s = render_clean_expr(module, *src_expr);
        let base = match arena.expr(expr_id) {
            Expr::Call { args, .. } => {
                let args_s = render_clean_call_args(module, expr_id, args);
                format!("{src_s}@{state_name}({args_s})")
            }
            Expr::StructLit { fields, .. } => {
                let fields_s: Vec<String> = fields
                    .iter()
                    .map(|&(fsym, val)| {
                        let fname = arena.text.resolve(fsym);
                        render_labeled_clean_arg(module, fname, val)
                    })
                    .collect();
                format!("{src_s}@{state_name}({})", fields_s.join(", "))
            }
            _ => format!("{src_s}@{state_name}"),
        };
        return append_expr_unit_tag(arena, expr_id, base);
    }

    if !skip_some_wrapper && arena.some_exprs.contains(&expr_id) {
        let wrapped = match arena.expr(expr_id) {
            Expr::Call { args, .. } if args.len() == 1 => {
                format!("some({})", render_clean_expr(module, args[0]))
            }
            Expr::OkVal(Some(inner)) => {
                format!("some({})", render_clean_expr(module, *inner))
            }
            _ => format!("some({})", render_clean_expr_inner(module, expr_id, true)),
        };
        return append_expr_unit_tag(arena, expr_id, wrapped);
    }

    if arena.pipe_try_exprs.contains(&expr_id) {
        if let Some(rendered) = try_render_clean_pipe(module, expr_id, "?>") {
            return append_expr_unit_tag(arena, expr_id, rendered);
        }
    }

    if arena.pipe_exprs.contains(&expr_id) {
        if let Some(rendered) = try_render_clean_pipe(module, expr_id, "|>") {
            return append_expr_unit_tag(arena, expr_id, rendered);
        }
    }

    let core = match arena.expr(expr_id) {
        Expr::IntLit(raw) => strip_and_convert_numeric_lit_clean(
            raw,
            arena.expr_unit_tags.get(&expr_id).map(String::as_str),
        ),
        Expr::FloatLit(raw) => strip_and_convert_numeric_lit_clean(
            raw,
            arena.expr_unit_tags.get(&expr_id).map(String::as_str),
        ),
        Expr::StrLit(s) => format!("\"{}\"", escape_string_lit(s)),
        Expr::InterpStr(parts) => {
            let mut joined = String::from("\"");
            for p in parts {
                match p {
                    InterpPart::Literal(lit) => joined.push_str(&escape_string_lit(lit)),
                    InterpPart::Expr(e) => {
                        joined.push('{');
                        joined.push_str(&render_clean_expr(module, *e));
                        joined.push('}');
                    }
                }
            }
            joined.push('"');
            joined
        }
        Expr::CharLit(byte, _) => byte.to_string(),
        Expr::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
        Expr::NoneLit => "none".to_string(),
        Expr::Ident(sym) => arena.text.resolve(*sym).to_string(),
        Expr::GenericInst { name, type_args } => {
            let converted: Vec<String> = type_args
                .iter()
                .map(|a| convert_type_angles_to_brackets(a))
                .collect();
            format!("{}[{}]", arena.text.resolve(*name), converted.join(", "))
        }
        Expr::Field { base, field } => {
            let base_s = render_clean_expr(module, *base);
            let fname = arena.text.resolve(*field);
            if arena.link_deref_exprs.contains(&expr_id) {
                format!("{base_s} ~> {fname}")
            } else {
                format!("{base_s}.{fname}")
            }
        }
        Expr::OptionalField { base, field } => {
            format!(
                "{}.{}",
                render_clean_expr(module, *base),
                arena.text.resolve(*field)
            )
        }
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => {
            format!(
                "{}.{}[{}]()",
                render_clean_expr(module, *receiver),
                arena.text.resolve(*method),
                convert_type_angles_to_brackets(arena.text.resolve(*target))
            )
        }
        Expr::BitIndex { base, bit } => {
            format!(
                "{}.at({})",
                render_clean_expr(module, *base),
                render_clean_expr(module, *bit)
            )
        }
        Expr::BitSlice { base, hi, lo } => {
            format!(
                "{}.slice({}, {})",
                render_clean_expr(module, *base),
                render_clean_expr(module, *lo),
                render_clean_expr(module, *hi)
            )
        }
        Expr::Grouped(inner) => format!("({})", render_clean_expr(module, *inner)),
        Expr::Unary { op, rhs } => match op {
            UnaryOp::Neg => {
                let rhs_s = render_clean_unary_operand(module, *rhs);
                format!("-{rhs_s}")
            }
            UnaryOp::Not => {
                let rhs_s = render_clean_not_operand(module, *rhs);
                format!("not {rhs_s}")
            }
        },
        Expr::Binary { op, lhs, rhs } => render_clean_binary(module, *op, *lhs, *rhs),
        Expr::Call { callee, args } => {
            let callee_s = render_clean_expr(module, *callee);
            let args_s = render_clean_call_args(module, expr_id, args);
            format!("{callee_s}({args_s})")
        }
        Expr::StructLit {
            ty_name,
            type_args,
            fields,
            ..
        } => {
            let mut head = ty_name
                .map(|s| arena.text.resolve(s).to_string())
                .unwrap_or_else(|| "Record".to_string());
            if !type_args.is_empty() {
                let converted: Vec<String> = type_args
                    .iter()
                    .map(|a| convert_type_angles_to_brackets(a))
                    .collect();
                let _ = write!(head, "[{}]", converted.join(", "));
            }
            let fields_s: Vec<String> = fields
                .iter()
                .map(|&(fsym, val)| {
                    let fname = arena.text.resolve(fsym);
                    format!("@{fname} {}", render_clean_expr(module, val))
                })
                .collect();
            format!("{head}({})", fields_s.join(", "))
        }
        Expr::Switch { scrutinee, arms } => {
            let scr = render_clean_expr(module, *scrutinee);
            if let Some(first) = arms.first() {
                let _ = scr;
                render_clean_expr(module, first.value)
            } else {
                "??".to_string()
            }
        }
        Expr::Try(inner) => {
            if arena.pipe_try_exprs.contains(inner) {
                if let Some(rendered) = try_render_clean_pipe(module, *inner, "?>") {
                    return append_expr_unit_tag(arena, expr_id, rendered);
                }
            }
            format!("{}?", render_clean_expr(module, *inner))
        }
        Expr::OutVar(sym) => arena.text.resolve(*sym).to_string(),
        Expr::Ref(inner) => format!("mut {}", render_clean_expr(module, *inner)),
        Expr::Move(inner) => format!("iso {}", render_clean_expr(module, *inner)),
        Expr::IsPattern {
            scrutinee, kind, ..
        } => {
            let s = render_clean_expr(module, *scrutinee);
            match kind {
                PatternKind::Some => format!("{s} != none"),
                PatternKind::Ok => format!("is_ok({s})"),
                PatternKind::Err => format!("is_err({s})"),
            }
        }
        Expr::Query { source, stages } => {
            let mut s = render_clean_expr(module, *source);
            for st in stages {
                let _ = write!(s, " |> {}()", st.op);
            }
            s
        }
        Expr::Lambda { body, .. } => match body {
            LambdaBody::Expr(e) => render_clean_expr(module, *e),
            LambdaBody::Block(_) => "??".to_string(),
        },
        Expr::OkVal(None) => "true".to_string(),
        Expr::OkVal(Some(e)) => render_clean_expr(module, *e),
        Expr::ErrVal(e) => render_clean_expr(module, *e),
    };

    if matches!(arena.expr(expr_id), Expr::IntLit(_) | Expr::FloatLit(_)) {
        core
    } else {
        append_expr_unit_tag(arena, expr_id, core)
    }
}

fn append_expr_unit_tag(arena: &AstArena, expr_id: ExprId, rendered: String) -> String {
    if let Some(u) = arena.expr_unit_tags.get(&expr_id) {
        format!("{rendered}[{}]", format_unit_spacing(u))
    } else {
        rendered
    }
}

fn strip_and_convert_numeric_lit_clean(raw: &str, tag: Option<&str>) -> String {
    let mut num = raw.trim();
    let mut embedded_unit: Option<&str> = None;
    if let Some(lt) = num.find('<') {
        if num.ends_with('>') {
            embedded_unit = Some(&num[lt + 1..num.len() - 1]);
            num = &num[..lt];
        }
    }
    if !num.starts_with("0x") && !num.starts_with("0X") {
        if let Some(stripped) = num.strip_suffix(['f', 'F', 'm']) {
            if !stripped.is_empty() {
                num = stripped;
            }
        }
    }
    if let Some(u) = tag.or(embedded_unit) {
        format!("{num}[{}]", format_unit_spacing(u))
    } else {
        num.to_string()
    }
}

fn try_render_clean_pipe(module: &Module, expr_id: ExprId, pipe_op: &str) -> Option<String> {
    let arena = &module.arena;
    let call_id = match arena.expr(expr_id) {
        Expr::Try(inner) => *inner,
        _ => expr_id,
    };
    let Expr::Call { callee, args } = arena.expr(call_id) else {
        return None;
    };
    if args.is_empty() {
        return None;
    }
    let first_arg = match (pipe_op == "?>", arena.expr(args[0])) {
        (true, Expr::Try(sub)) => *sub,
        _ => args[0],
    };
    let lhs_s = render_clean_expr(module, first_arg);
    let callee_s = render_clean_expr(module, *callee);
    let labels = arena.call_arg_labels.get(&call_id);
    let mut rest_rendered = Vec::with_capacity(args.len().saturating_sub(1));
    for (idx, &arg_id) in args.iter().enumerate().skip(1) {
        if let Some(Some(lbl)) = labels.and_then(|ls| ls.get(idx)) {
            rest_rendered.push(render_labeled_clean_arg(module, lbl, arg_id));
        } else {
            rest_rendered.push(render_clean_expr(module, arg_id));
        }
    }
    Some(format!(
        "{lhs_s} {pipe_op} {callee_s}({})",
        rest_rendered.join(", ")
    ))
}

fn render_clean_call_args(module: &Module, call_id: ExprId, args: &[ExprId]) -> String {
    let labels = module.arena.call_arg_labels.get(&call_id);
    let rendered: Vec<String> = args
        .iter()
        .enumerate()
        .map(|(idx, &arg_id)| {
            if let Some(Some(lbl)) = labels.and_then(|ls| ls.get(idx)) {
                render_labeled_clean_arg(module, lbl, arg_id)
            } else {
                render_clean_expr(module, arg_id)
            }
        })
        .collect();
    rendered.join(", ")
}

fn render_labeled_clean_arg(module: &Module, label: &str, arg_id: ExprId) -> String {
    let arena = &module.arena;
    if let Expr::Ident(sym) = arena.expr(arg_id) {
        if arena.text.resolve(*sym) == label {
            let span = arena.expr_span(arg_id);
            // Punned `@fee` spans at most `@` + `fee`, whereas `@payout payout` has a separate RHS token.
            if (span.start > 0 || span.end > 0)
                && span.end.saturating_sub(span.start) <= (label.len() as u32 + 1)
            {
                return format!("@{label}");
            }
        }
    }
    format!("@{label} {}", render_clean_expr(module, arg_id))
}

fn render_clean_unary_operand(module: &Module, rhs: ExprId) -> String {
    let s = render_clean_expr(module, rhs);
    if matches!(
        module.arena.expr(rhs),
        Expr::Binary { .. }
            | Expr::Unary {
                op: UnaryOp::Not,
                ..
            }
    ) {
        format!("({s})")
    } else {
        s
    }
}

fn render_clean_not_operand(module: &Module, rhs: ExprId) -> String {
    let s = render_clean_expr(module, rhs);
    if matches!(
        module.arena.expr(rhs),
        Expr::Binary {
            op: BinaryOp::And | BinaryOp::Or | BinaryOp::Implies,
            ..
        }
    ) {
        format!("({s})")
    } else {
        s
    }
}

fn render_clean_binary(module: &Module, op: BinaryOp, lhs: ExprId, rhs: ExprId) -> String {
    if op == BinaryOp::Implies {
        let l = render_clean_expr(module, lhs);
        let r = render_clean_expr(module, rhs);
        return format!("(not ({l})) or ({r})");
    }
    if op == BinaryOp::Coalesce {
        let l = render_clean_expr(module, lhs);
        let r = render_clean_expr(module, rhs);
        return format!("unwrap_or({l}, {r})");
    }

    let op_str = match op {
        BinaryOp::Add | BinaryOp::AddWrap | BinaryOp::AddSat => "+",
        BinaryOp::Sub | BinaryOp::SubWrap | BinaryOp::SubSat => "-",
        BinaryOp::Mul | BinaryOp::MulWrap | BinaryOp::MulSat => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "and",
        BinaryOp::Or => "or",
        BinaryOp::BitAnd => "&",
        BinaryOp::BitOr => "|",
        BinaryOp::BitXor => "^",
        BinaryOp::Shl => "<<",
        BinaryOp::Shr => ">>",
        BinaryOp::Coalesce | BinaryOp::Implies => unreachable!(),
    };

    let mut lhs_s = render_clean_expr(module, lhs);
    let mut rhs_s = render_clean_expr(module, rhs);

    // Enforce `.bck` `E_MIXED_BOOL`: mixing `and` with `or` requires explicit parentheses.
    if op == BinaryOp::Or && expr_has_unparenthesized_bool(module, lhs, BinaryOp::And) {
        lhs_s = format!("({lhs_s})");
    }
    if op == BinaryOp::Or && expr_has_unparenthesized_bool(module, rhs, BinaryOp::And) {
        rhs_s = format!("({rhs_s})");
    }
    if op == BinaryOp::And && expr_has_unparenthesized_bool(module, lhs, BinaryOp::Or) {
        lhs_s = format!("({lhs_s})");
    }
    if op == BinaryOp::And && expr_has_unparenthesized_bool(module, rhs, BinaryOp::Or) {
        rhs_s = format!("({rhs_s})");
    }

    // Wrap lower-precedence binary children in arithmetic/comparison contexts.
    let my_prec = clean_bin_prec(op);
    if child_needs_parens(module, lhs, my_prec, false) {
        lhs_s = format!("({lhs_s})");
    }
    if child_needs_parens(module, rhs, my_prec, true) {
        rhs_s = format!("({rhs_s})");
    }

    format!("{lhs_s} {op_str} {rhs_s}")
}

fn expr_has_unparenthesized_bool(module: &Module, id: ExprId, target: BinaryOp) -> bool {
    matches!(
        module.arena.expr(id),
        Expr::Binary { op, .. } if *op == target
    )
}

const fn clean_bin_prec(op: BinaryOp) -> u8 {
    match op {
        BinaryOp::Or | BinaryOp::Implies => 1,
        BinaryOp::And => 2,
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            3
        }
        BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::BitAnd | BinaryOp::Shl | BinaryOp::Shr => 4,
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::AddWrap
        | BinaryOp::SubWrap
        | BinaryOp::AddSat
        | BinaryOp::SubSat => 5,
        BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem | BinaryOp::MulWrap | BinaryOp::MulSat => 6,
        BinaryOp::Coalesce => 7,
    }
}

fn child_needs_parens(module: &Module, child: ExprId, parent_prec: u8, is_rhs: bool) -> bool {
    match module.arena.expr(child) {
        Expr::Binary { op, .. } => {
            let c_prec = clean_bin_prec(*op);
            c_prec < parent_prec || (is_rhs && c_prec == parent_prec && parent_prec >= 3)
        }
        Expr::Unary {
            op: UnaryOp::Not, ..
        } => parent_prec >= 3,
        _ => false,
    }
}

// ============================================================================
// Classic C-Family (`.dk`) Module & Projection Renderer
// ============================================================================

fn render_classic_module(module: &Module) -> String {
    let mut out = String::new();
    let exported_names: BTreeSet<String> = module.exports.iter().map(|(n, _)| n.clone()).collect();
    let is_exported =
        |explicit_pub: bool, name: &str| -> bool { explicit_pub || exported_names.contains(name) };

    // 1. `[ModulePolicy(...)]`
    let policy_args: Vec<_> = module
        .policy
        .iter()
        .filter(|a| {
            !matches!(
                a.key.as_deref(),
                Some("Using" | "UsingCaps" | "ModuleUsing" | "CeilingCaps")
            )
        })
        .collect();
    if !policy_args.is_empty() {
        out.push_str("[ModulePolicy(");
        for (i, arg) in policy_args.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            if let Some(k) = &arg.key {
                let _ = write!(out, "{k} = {}", arg.value);
            } else {
                out.push_str(&arg.value);
            }
        }
        out.push_str(")]\n");
    } else if let Some(prof) = module.profile {
        let pol = match prof {
            ExecProfile::Freestanding => {
                "Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true"
            }
            ExecProfile::Systems => "Environment = Std.Env.Sys",
            ExecProfile::App | ExecProfile::Script => "Environment = Std.Env.App",
        };
        let _ = writeln!(out, "[ModulePolicy({pol})]");
    }

    // 2. `namespace ...;`
    if !module.namespace.is_empty() {
        let _ = writeln!(out, "namespace {};", module.namespace);
    }

    // 3. `using ...;`
    if !module.usings.is_empty() {
        out.push('\n');
        for (path, alias, _) in &module.usings {
            if let Some(al) = alias {
                let _ = writeln!(out, "using {path} as {al};");
            } else {
                let _ = writeln!(out, "using {path};");
            }
        }
    }

    // 4. Top-level items
    let ordered = collect_ordered_top_items(module);
    for item in ordered {
        if !out.is_empty() {
            out.push('\n');
        }
        match item {
            UnifiedTopItem::Unit(i) => {
                let u = &module.units[i];
                let vis = if is_exported(u.is_pub, &u.name) {
                    "pub "
                } else {
                    ""
                };
                match &u.expr {
                    Some(e) => {
                        let _ = writeln!(out, "{vis}unit {} = {};", u.name, e.trim());
                    }
                    None => {
                        let _ = writeln!(out, "{vis}unit {};", u.name);
                    }
                }
            }
            UnifiedTopItem::TypeAlias(i) => {
                let ta = &module.type_aliases[i];
                render_classic_attrs(&mut out, &ta.attrs, "");
                let vis = if is_exported(ta.is_pub, &ta.name) {
                    "pub "
                } else {
                    ""
                };
                let ty_s = render_classic_type(module, &ta.base_ty, None);
                let _ = writeln!(out, "{vis}type {} = {ty_s};", ta.name);
            }
            UnifiedTopItem::Const(i) => {
                let c = &module.consts[i];
                let vis = if is_exported(c.is_pub, &c.name) {
                    "pub "
                } else {
                    ""
                };
                let ty_s = render_classic_type(module, &c.ty, None);
                let init_s = render_classic_expr(module, c.init);
                let _ = writeln!(out, "{vis}const {ty_s} {} = {init_s};", c.name);
            }
            UnifiedTopItem::State(i) => {
                let st = &module.states[i];
                let vis = if is_exported(false, &st.name) {
                    "pub "
                } else {
                    ""
                };
                let _ = writeln!(out, "{vis}enum {} {{", st.name);
                for s in &st.states {
                    let _ = writeln!(out, "    {s},");
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Protocol(i) => {
                let proto = &module.protocols[i];
                render_classic_attrs(&mut out, &proto.attrs, "");
                let vis = if is_exported(proto.is_pub, &proto.name) {
                    "pub "
                } else {
                    ""
                };
                let _ = writeln!(out, "{vis}protocol {} {{", proto.name);
                for st in &proto.states {
                    render_classic_attrs(&mut out, &st.attrs, "    ");
                    if st.transitions.is_empty() {
                        let _ = writeln!(out, "    state {};", st.name);
                    } else {
                        let _ = writeln!(out, "    state {} {{", st.name);
                        for tr in &st.transitions {
                            let _ = writeln!(out, "        on {} -> {};", tr.event, tr.target);
                        }
                        out.push_str("    }\n");
                    }
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Phase(i) => {
                let ph = &module.phases[i];
                render_classic_attrs(&mut out, &ph.attrs, "");
                let vis = if is_exported(ph.is_pub, &ph.name) {
                    "pub "
                } else {
                    ""
                };
                let _ = writeln!(
                    out,
                    "{vis}phase {} {{ {}; }}",
                    ph.name,
                    ph.stages.join(" -> ")
                );
            }
            UnifiedTopItem::Enum(i) => {
                let en = &module.enums[i];
                render_classic_attrs(&mut out, &en.attrs, "");
                let vis = if is_exported(en.is_pub, &en.name) {
                    "pub "
                } else {
                    ""
                };
                let backing = en
                    .backing_ty
                    .as_ref()
                    .map(|b| format!(" : {b}"))
                    .unwrap_or_default();
                let _ = writeln!(out, "{vis}enum {}{backing} {{", en.name);
                for v in &en.variants {
                    match v.value {
                        Some(val) => {
                            let _ = writeln!(out, "    {} = {val},", v.name);
                        }
                        None => {
                            let _ = writeln!(out, "    {},", v.name);
                        }
                    }
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Variant(i) => {
                let v = &module.variants[i];
                render_classic_attrs(&mut out, &v.attrs, "");
                let vis = if is_exported(v.is_pub, &v.name) {
                    "pub "
                } else {
                    ""
                };
                let gp = if v.type_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", v.type_params.join(", "))
                };
                let _ = writeln!(out, "{vis}enum {}{gp} {{", v.name);
                for arm in &v.arms {
                    if arm.fields.is_empty() {
                        let _ = writeln!(out, "    {},", arm.name);
                    } else {
                        let fields: Vec<String> = arm
                            .fields
                            .iter()
                            .map(|(fname, fty)| {
                                format!("{} {fname}", render_classic_type(module, fty, None))
                            })
                            .collect();
                        let _ = writeln!(out, "    {}({}),", arm.name, fields.join(", "));
                    }
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Columns(i) => {
                let cols = &module.columns[i];
                render_classic_attrs(&mut out, &cols.attrs, "");
                let vis = if is_exported(cols.is_pub, &cols.name) {
                    "pub "
                } else {
                    ""
                };
                let _ = writeln!(out, "{vis}columns {} {{", cols.name);
                for c in &cols.columns {
                    render_classic_column_decl(&mut out, module, c, "    ");
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Struct(i) => {
                render_classic_struct(&mut out, module, &module.structs[i], &exported_names);
            }
            UnifiedTopItem::Region(i) => {
                render_classic_region(&mut out, module, &module.regions[i], &exported_names);
            }
            UnifiedTopItem::Effect(i) => {
                let eff = &module.effects[i];
                render_classic_attrs(&mut out, &eff.attrs, "");
                let vis = if is_exported(eff.is_pub, &eff.name) {
                    "pub "
                } else {
                    ""
                };
                let _ = writeln!(out, "{vis}interface {} {{", eff.name);
                for m in &eff.methods {
                    render_classic_interface_method(&mut out, module, m);
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Interface(i) => {
                let iface = &module.interfaces[i];
                render_classic_attrs(&mut out, &iface.attrs, "");
                let vis = if is_exported(iface.is_pub, &iface.name) {
                    "pub "
                } else {
                    ""
                };
                let _ = writeln!(out, "{vis}interface {} {{", iface.name);
                for m in &iface.methods {
                    render_classic_interface_method(&mut out, module, m);
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Implement(i) => {
                let imp = &module.implements[i];
                render_classic_attrs(&mut out, &imp.attrs, "");
                let _ = writeln!(
                    out,
                    "implement {} for {} {{",
                    imp.interface_name, imp.target_ty
                );
                for (idx, m) in imp.methods.iter().enumerate() {
                    if idx > 0 {
                        out.push('\n');
                    }
                    render_classic_fn(&mut out, module, m, "    ", "", &BTreeSet::new());
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::Fn(i) => {
                render_classic_fn(
                    &mut out,
                    module,
                    &module.functions[i],
                    "",
                    "",
                    &exported_names,
                );
            }
            UnifiedTopItem::Lattice(i) => {
                render_classic_fn(
                    &mut out,
                    module,
                    &module.lattices[i],
                    "",
                    "lattice ",
                    &exported_names,
                );
            }
            UnifiedTopItem::Pipeline(i) => {
                let pipe = &module.pipelines[i];
                render_classic_attrs(&mut out, &pipe.attrs, "");
                let vis = if is_exported(pipe.is_pub, &pipe.name) {
                    "pub "
                } else {
                    ""
                };
                let params: Vec<String> = pipe
                    .params
                    .iter()
                    .map(|p| {
                        format!(
                            "{}{} {}",
                            p.mode.as_prefix(),
                            render_classic_type(module, &p.ty, None),
                            p.name
                        )
                    })
                    .collect();
                let _ = writeln!(out, "{vis}pipeline {}({}) {{", pipe.name, params.join(", "));
                render_classic_stmt_list(&mut out, module, &pipe.steps, "    ");
                out.push_str("}\n");
            }
            UnifiedTopItem::Migrate(i) => {
                render_classic_migrate(&mut out, module, &module.migrations[i], &exported_names);
            }
            UnifiedTopItem::Verify(i) => {
                let v = &module.verifies[i];
                if let Some(pairs) = extract_verify_equivalence_pairs(&module.arena, &v.body) {
                    let _ = writeln!(out, "claim \"{}\" {{", escape_string_lit(&v.name));
                    for (ref_fn, opt_fn) in pairs {
                        let _ = writeln!(out, "    verify equivalence({ref_fn}, {opt_fn});");
                    }
                    out.push_str("}\n");
                } else {
                    let fn_name = sanitize_classic_ident(&v.name);
                    let _ = writeln!(out, "// verify {}", v.name);
                    let _ = writeln!(out, "void Verify_{fn_name}() {{");
                    render_classic_stmt_list(&mut out, module, &v.body, "    ");
                    out.push_str("}\n");
                }
            }
            UnifiedTopItem::Claim(i) => {
                let cl = &module.claims[i];
                let _ = writeln!(out, "claim \"{}\" {{", escape_string_lit(&cl.description));
                for v in &cl.verifies {
                    let _ = writeln!(out, "    verify {}({});", v.kind, v.args.trim());
                }
                out.push_str("}\n");
            }
            UnifiedTopItem::TopStmt(i) => {
                render_classic_stmt(&mut out, module, module.top_stmts[i], "");
            }
        }
    }

    out
}

fn sanitize_classic_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "Block".to_string()
    } else {
        out
    }
}

fn render_classic_attrs(out: &mut String, attrs: &[Attr], indent: &str) {
    let joined = join_classic_attrs(attrs);
    if joined.is_empty() {
        return;
    }
    let _ = writeln!(out, "{indent}[{joined}]");
}

fn join_classic_attrs(attrs: &[Attr]) -> String {
    attrs
        .iter()
        .filter(|a| !is_internal_bck_attr(a))
        .map(|a| {
            if a.args.is_empty() {
                a.name.clone()
            } else {
                let args: Vec<String> = a
                    .args
                    .iter()
                    .map(|arg| match &arg.key {
                        Some(k) => format!("{} = {}", k.trim_start_matches('@'), arg.value.trim()),
                        None => arg.value.trim().to_string(),
                    })
                    .collect();
                format!("{}({})", a.name, args.join(", "))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_classic_generic_params(params: &[GenericParam]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let rendered: Vec<String> = params
        .iter()
        .map(|gp| match gp {
            GenericParam::Type { name, .. } => name.trim_start_matches('@').to_string(),
            GenericParam::Const { name, ty: None, .. } => format!("const {name}"),
            GenericParam::Const {
                name, ty: Some(ty), ..
            } => format!("const {} {name}", ty.format_dekker()),
        })
        .collect();
    format!("<{}>", rendered.join(", "))
}

fn render_classic_type(
    module: &Module,
    ty: &TypeRef,
    explicit_meta: Option<&BckTypeMeta>,
) -> String {
    if module.syntax_style == SyntaxStyle::Classic && explicit_meta.is_none() {
        return ty.format_dekker();
    }
    let clean = render_clean_type_with_meta(module, ty, explicit_meta);
    if let Some((ok_part, err_part)) = clean.split_once(" ! ") {
        format!(
            "{} ! {}",
            convert_type_brackets_to_angles(ok_part),
            convert_type_brackets_to_angles(err_part)
        )
    } else {
        convert_type_brackets_to_angles(&clean)
    }
}

fn render_classic_struct(
    out: &mut String,
    module: &Module,
    st: &StructDecl,
    exported_names: &BTreeSet<String>,
) {
    render_classic_attrs(out, &st.attrs, "");
    let vis = if st.is_pub || exported_names.contains(&st.name) {
        "pub "
    } else {
        ""
    };
    let wire = if st.is_wire { "wire " } else { "" };
    let gp = render_classic_generic_params(&st.generic_params);
    let schema_meta = module.arena.bck_schema_meta.get(&st.name);

    if let Some((base_name, picked)) = schema_meta.and_then(|m| m.pick_source.as_ref()) {
        let _ = writeln!(
            out,
            "// schema {} := {base_name} pick [{}]",
            st.name,
            picked.join(", ")
        );
        let _ = writeln!(out, "{vis}{wire}struct {}{gp} {{", st.name);
        if !st.fields.is_empty() {
            for f in &st.fields {
                let _ = writeln!(
                    out,
                    "    {} {};",
                    render_classic_type(module, &f.ty, None),
                    f.name
                );
            }
        } else if let Some(base_st) = module.structs.iter().find(|s| &s.name == base_name) {
            let base_meta = module.arena.bck_schema_meta.get(base_name);
            for pf in picked {
                if let Some(bf) = base_st.fields.iter().find(|f| &f.name == pf) {
                    let fmeta = base_meta.and_then(|m| m.field_meta.get(pf));
                    let _ = writeln!(
                        out,
                        "    {} {};",
                        render_classic_type(module, &bf.ty, fmeta.map(|fm| &fm.type_meta)),
                        bf.name
                    );
                }
            }
        }
        out.push_str("}\n");
        return;
    }

    let _ = writeln!(out, "{vis}{wire}struct {}{gp} {{", st.name);
    for f in &st.fields {
        let fmeta = schema_meta.and_then(|m| m.field_meta.get(&f.name));
        if let Some(ver) = fmeta.and_then(|fm| fm.since_version) {
            let _ = writeln!(out, "    // @since({ver})");
        }
        let joined_fattrs = join_classic_attrs(&f.attrs);
        let attr_pfx = if joined_fattrs.is_empty() {
            String::new()
        } else {
            format!("[{joined_fattrs}] ")
        };
        let ty_s = render_classic_type(module, &f.ty, fmeta.map(|fm| &fm.type_meta));
        if let Some(def_id) = fmeta.and_then(|fm| fm.default_init) {
            let _ = writeln!(
                out,
                "    {attr_pfx}{ty_s} {}; // default = {}",
                f.name,
                render_classic_expr(module, def_id)
            );
        } else {
            let _ = writeln!(out, "    {attr_pfx}{ty_s} {};", f.name);
        }
    }
    if let Some(meta) = schema_meta {
        for inv in &meta.invariants {
            let expr_s = inv
                .expr
                .map(|e| render_classic_expr(module, e))
                .unwrap_or_else(|| inv.expr_text.clone());
            let _ = writeln!(out, "    // invariant: {expr_s}");
        }
    }
    out.push_str("}\n");
}

fn render_classic_column_decl(out: &mut String, module: &Module, c: &ColumnDecl, indent: &str) {
    let joined_cattrs = join_classic_attrs(&c.attrs);
    let attr_pfx = if joined_cattrs.is_empty() {
        String::new()
    } else {
        format!("[{joined_cattrs}] ")
    };
    let lat_pfx = c
        .lattice_spec
        .as_ref()
        .map_or_else(String::new, render_classic_lattice_spec);
    let ghost_pfx = if c.is_ghost { "ghost " } else { "" };
    let ty_s = render_classic_type(module, &c.ty, None);
    if let Some(eid) = c.derived_expr {
        let _ = writeln!(
            out,
            "{indent}{attr_pfx}{lat_pfx}{ghost_pfx}derived {ty_s} {} = {};",
            c.name,
            render_classic_expr(module, eid)
        );
    } else {
        let _ = writeln!(
            out,
            "{indent}{attr_pfx}{lat_pfx}{ghost_pfx}{ty_s} {};",
            c.name
        );
    }
}

fn render_classic_lattice_spec(spec: &LatticeColSpec) -> String {
    if spec.args.is_empty() {
        format!("lattice({}) ", spec.kind)
    } else {
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| match &a.key {
                Some(k) => format!("{k} = {}", a.value),
                None => a.value.clone(),
            })
            .collect();
        format!("lattice({}, {}) ", spec.kind, args.join(", "))
    }
}

fn render_classic_region(
    out: &mut String,
    module: &Module,
    r: &RegionDecl,
    exported_names: &BTreeSet<String>,
) {
    render_classic_attrs(out, &r.attrs, "");
    let vis = if r.is_pub || exported_names.contains(&r.name) {
        "pub "
    } else {
        ""
    };
    let v_pfx = if r.is_variant { "variant " } else { "" };
    let gp = render_classic_generic_params(&r.generic_params);
    let cap_s = r
        .capacity_const
        .clone()
        .unwrap_or_else(|| r.capacity.to_string());
    let phase_s = r
        .phase
        .as_ref()
        .map(|(ph, st)| format!(" in {ph}.{st}"))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "{vis}{v_pfx}region {}{gp}[{cap_s}]{phase_s} {{",
        r.name
    );
    for m in &r.members {
        match m {
            RegionMember::Include { schema, .. } => {
                let _ = writeln!(out, "    include {schema};");
            }
            RegionMember::Column(col) => render_classic_column_decl(out, module, col, "    "),
        }
    }
    for case_decl in &r.cases {
        let _ = writeln!(out, "    case {} {{", case_decl.name);
        for m in &case_decl.members {
            match m {
                RegionMember::Include { schema, .. } => {
                    let _ = writeln!(out, "        include {schema};");
                }
                RegionMember::Column(col) => {
                    render_classic_column_decl(out, module, col, "        ");
                }
            }
        }
        out.push_str("    }\n");
    }
    out.push_str("}\n");
}

fn render_classic_interface_method(out: &mut String, module: &Module, m: &InterfaceMethodSig) {
    let joined_mattrs = join_classic_attrs(&m.attrs);
    let attr_pfx = if joined_mattrs.is_empty() {
        String::new()
    } else {
        format!("[{joined_mattrs}] ")
    };
    let params: Vec<String> = m
        .params
        .iter()
        .map(|p| {
            format!(
                "{}{} {}",
                p.mode.as_prefix(),
                render_classic_type(module, &p.ty, None),
                p.name
            )
        })
        .collect();
    let mut line = format!(
        "    {attr_pfx}{} {}({})",
        render_classic_type(module, &m.ret_ty, None),
        m.name,
        params.join(", ")
    );
    for eff in &m.effects {
        let _ = write!(line, " {}", render_classic_effect_clause(eff));
    }
    for c in &m.contracts {
        let _ = write!(line, " {}", render_classic_contract(module, c));
    }
    line.push(';');
    let _ = writeln!(out, "{line}");
}

fn render_classic_migrate(
    out: &mut String,
    module: &Module,
    mig: &MigrateDecl,
    exported_names: &BTreeSet<String>,
) {
    render_classic_attrs(out, &mig.attrs, "");
    let vis = if mig.is_pub || exported_names.contains(&mig.from_region) {
        "pub "
    } else {
        ""
    };
    let _ = write!(
        out,
        "{vis}migrate region {} -> {}",
        mig.from_region, mig.to_region
    );
    for c in &mig.contracts {
        let _ = write!(out, "\n    {}", render_classic_contract(module, c));
    }
    out.push_str(" {\n");
    for clause in &mig.clauses {
        match clause {
            MigrateClause::Keep { col, .. } => {
                let _ = writeln!(out, "    keep {col};");
            }
            MigrateClause::Rename { from, to, .. } => {
                let _ = writeln!(out, "    rename {from} -> {to};");
            }
            MigrateClause::Drop { col, .. } => {
                let _ = writeln!(out, "    drop {col};");
            }
            MigrateClause::Add { col, expr, .. } => {
                let _ = writeln!(
                    out,
                    "    add {col} = {};",
                    render_classic_expr(module, *expr)
                );
            }
            MigrateClause::Transform { from, to, expr, .. } => {
                let _ = writeln!(
                    out,
                    "    transform {from} -> {to} = {};",
                    render_classic_expr(module, *expr)
                );
            }
        }
    }
    out.push_str("}\n");
}

fn render_classic_fn(
    out: &mut String,
    module: &Module,
    f: &FnDecl,
    indent: &str,
    kw_prefix: &str,
    exported_names: &BTreeSet<String>,
) {
    let fn_meta = module.arena.bck_fn_meta.get(&f.name);
    let mut attr_items: Vec<String> = Vec::new();
    for a in &f.attrs {
        if is_internal_bck_attr(a) {
            continue;
        }
        attr_items.push(join_classic_attrs(std::slice::from_ref(a)));
    }
    if let Some(m) = fn_meta {
        if (m.isr_vector.is_some() || m.isr_max_stack.is_some())
            && !f.attrs.iter().any(|a| a.name.eq_ignore_ascii_case("isr"))
        {
            let mut parts = Vec::new();
            if let Some(v) = m.isr_vector {
                parts.push(format!("Vector = {v}"));
            }
            if let Some(s) = m.isr_max_stack {
                parts.push(format!("MaxStackBytes = {s}"));
            }
            attr_items.push(format!("Isr({})", parts.join(", ")));
        }
        if let Some(ms) = m.max_scratch {
            if !f.attrs.iter().any(|a| {
                a.name.eq_ignore_ascii_case("maxscratch")
                    || a.name.eq_ignore_ascii_case("max_scratch")
            }) {
                attr_items.push(format!("MaxScratch({ms})"));
            }
        }
        if !m.using_caps.is_empty() && !f.attrs.iter().any(|a| a.name == "Capability") {
            attr_items.push(format!("Capability({})", m.using_caps.join(", ")));
        }
    }
    if !attr_items.is_empty() {
        let _ = writeln!(out, "{indent}[{}]", attr_items.join(", "));
    }

    let vis = if f.is_pub || exported_names.contains(&f.name) {
        "pub "
    } else {
        ""
    };
    let ghost = if f.is_ghost { "ghost " } else { "" };
    let ret_meta = module.arena.bck_ret_meta.get(&f.name);
    let ret_s = render_classic_type(module, &f.ret_ty, ret_meta);

    let gp = if !f.generic_params.is_empty() {
        render_classic_generic_params(&f.generic_params)
    } else if !f.type_params.is_empty() {
        let tps: Vec<String> = f
            .type_params
            .iter()
            .map(|t| t.trim_start_matches('@').to_string())
            .collect();
        format!("<{}>", tps.join(", "))
    } else if let Some(m) = fn_meta {
        let mut tps: Vec<String> = Vec::new();
        for b in &m.brands {
            let clean = b.trim_start_matches('@').trim().to_string();
            if !clean.is_empty() && !tps.contains(&clean) {
                tps.push(clean);
            }
        }
        for raw in &m.type_params_raw {
            if let Some((pname, pty)) = raw.split_once(':') {
                tps.push(format!(
                    "const {} {}",
                    convert_type_brackets_to_angles(pty.trim()),
                    pname.trim()
                ));
            } else {
                let clean = raw.trim().trim_start_matches('@').to_string();
                if !clean.is_empty() && !tps.contains(&clean) {
                    tps.push(clean);
                }
            }
        }
        if tps.is_empty() {
            String::new()
        } else {
            format!("<{}>", tps.join(", "))
        }
    } else {
        String::new()
    };

    let params: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let pmeta = module.arena.bck_param_meta.get(&(f.name.clone(), idx));
            let mode_pfx = if p.mode != ParamMode::Default {
                p.mode.as_prefix()
            } else {
                match pmeta.and_then(|pm| pm.type_meta.cap) {
                    Some(OwnershipCap::Iso) => "move ",
                    Some(OwnershipCap::Mut) => "ref ",
                    Some(OwnershipCap::Val) => "in ",
                    None => "",
                }
            };
            let ty_s = render_classic_type(module, &p.ty, pmeta.map(|pm| &pm.type_meta));
            format!("{mode_pfx}{ty_s} {}", p.name)
        })
        .collect();

    let where_s = if f.where_preds.is_empty() {
        String::new()
    } else {
        let preds: Vec<String> = f
            .where_preds
            .iter()
            .map(|wp| {
                if wp.is_has {
                    format!("{} : has {}", wp.param, wp.target)
                } else {
                    format!("{} : {}", wp.param, wp.target)
                }
            })
            .collect();
        format!(" where {}", preds.join(", "))
    };

    let _ = write!(
        out,
        "{indent}{vis}{kw_prefix}{ghost}{ret_s} {}{gp}({}){where_s}",
        f.name,
        params.join(", ")
    );

    for eff in &f.effects {
        let _ = write!(out, "\n{indent}    {}", render_classic_effect_clause(eff));
    }
    for c in &f.contracts {
        let _ = write!(out, "\n{indent}    {}", render_classic_contract(module, c));
    }

    match &f.body {
        FnBody::Todo => {
            out.push_str(" todo;\n");
        }
        FnBody::Block(stmts) => {
            out.push_str(" {\n");
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, stmts, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
    }
}

fn render_classic_effect_clause(eff: &EffectClause) -> String {
    let kw = match eff.kind {
        EffectKind::Reads => "reads",
        EffectKind::Writes => "writes",
        EffectKind::MutatesLayout => "mutates_layout",
    };
    format!("{kw}({})", eff.targets.join(", "))
}

fn render_classic_contract(module: &Module, c: &ContractClause) -> String {
    let body = if let Some(first) = c.expr {
        let mut parts = Vec::with_capacity(1 + c.extra_exprs.len());
        parts.push(render_classic_expr(module, first));
        for &extra in &c.extra_exprs {
            parts.push(render_classic_expr(module, extra));
        }
        parts.join(", ")
    } else {
        c.expr_text.clone()
    };
    format!("{}({body})", c.kind.as_str())
}

fn render_classic_stmt_list(out: &mut String, module: &Module, stmts: &[StmtId], indent: &str) {
    for &sid in stmts {
        render_classic_stmt(out, module, sid, indent);
    }
}

fn render_classic_stmt(out: &mut String, module: &Module, stmt_id: StmtId, indent: &str) {
    let arena = &module.arena;
    let ghost_pfx = if arena.ghost_stmts.contains(&stmt_id) {
        "ghost "
    } else {
        ""
    };

    if let Some((handled_expr, handler_name)) = arena.handle_stmts.get(&stmt_id) {
        let _ = writeln!(
            out,
            "{indent}// handle {} with {handler_name}",
            render_classic_expr(module, *handled_expr)
        );
        let body = extract_stmt_block_body(arena.stmt(stmt_id));
        render_classic_stmt_list(out, module, body, indent);
        return;
    }

    if arena.check_stmts.contains(&stmt_id) {
        if let Some(cond_id) = extract_check_expr(arena, stmt_id) {
            let _ = writeln!(
                out,
                "{indent}Assert({});",
                render_classic_expr(module, cond_id)
            );
            return;
        }
    }

    if arena.fail_stmts.contains(&stmt_id) {
        if let Some(err_id) = extract_fail_expr(arena, stmt_id) {
            let _ = writeln!(
                out,
                "{indent}return err {};",
                render_classic_expr(module, err_id)
            );
            return;
        }
    }

    if arena.must_stmts.contains(&stmt_id) {
        if let Stmt::If {
            cond,
            then_body,
            else_body,
        } = arena.stmt(stmt_id)
        {
            let (pos_cond_id, div_body) = unwrap_must_if_id(arena, *cond, then_body, else_body);
            let cond_s = render_classic_expr(module, pos_cond_id);
            let _ = writeln!(out, "{indent}if (!({cond_s})) {{");
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, div_body, &inner);
            let _ = writeln!(out, "{indent}}}");
            return;
        }
    }

    match arena.stmt(stmt_id) {
        Stmt::VarDecl {
            is_using,
            ty,
            name,
            init,
        } => {
            let using_p = if *is_using { "using " } else { "" };
            let vname = arena.text.resolve(*name);
            let init_s = render_classic_expr(module, *init);
            let local_meta = arena.bck_local_meta.get(&stmt_id);
            match ty {
                Some(t) if arena.const_stmts.contains(&stmt_id) => {
                    let ty_s = render_classic_type(module, t, local_meta);
                    let _ = writeln!(out, "{indent}{ghost_pfx}const {ty_s} {vname} = {init_s};");
                }
                Some(t) => {
                    let ty_s = render_classic_type(module, t, local_meta);
                    let _ = writeln!(
                        out,
                        "{indent}{ghost_pfx}{using_p}{ty_s} {vname} = {init_s};"
                    );
                }
                None => {
                    let _ = writeln!(out, "{indent}{ghost_pfx}{using_p}var {vname} = {init_s};");
                }
            }
        }
        Stmt::Assign { target, op, value } => {
            let op_s = match op {
                AssignOp::Assign => "=",
                AssignOp::AddAssign => "+=",
                AssignOp::SubAssign => "-=",
                AssignOp::MulAssign => "*=",
                AssignOp::DivAssign => "/=",
            };
            let _ = writeln!(
                out,
                "{indent}{ghost_pfx}{} {op_s} {};",
                render_classic_expr(module, *target),
                render_classic_expr(module, *value)
            );
        }
        Stmt::ExprStmt(e) => {
            let _ = writeln!(
                out,
                "{indent}{ghost_pfx}{};",
                render_classic_expr(module, *e)
            );
        }
        Stmt::Return(None) => {
            let _ = writeln!(out, "{indent}return;");
        }
        Stmt::Return(Some(e)) => {
            let _ = writeln!(out, "{indent}return {};", render_classic_expr(module, *e));
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            let kw = if arena.comptime_if_stmts.contains(&stmt_id) {
                "comptime if"
            } else {
                "if"
            };
            let _ = writeln!(
                out,
                "{indent}{kw} ({}) {{",
                render_classic_expr(module, *cond)
            );
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, then_body, &inner);
            if else_body.is_empty() {
                let _ = writeln!(out, "{indent}}}");
            } else {
                let _ = writeln!(out, "{indent}}} else {{");
                render_classic_stmt_list(out, module, else_body, &inner);
                let _ = writeln!(out, "{indent}}}");
            }
        }
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            let _ = writeln!(
                out,
                "{indent}with (var {} = {}) {{",
                arena.text.resolve(*var),
                render_classic_expr(module, *init)
            );
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            if else_body.is_empty() {
                let _ = writeln!(out, "{indent}}}");
            } else {
                let _ = writeln!(out, "{indent}}} else {{");
                render_classic_stmt_list(out, module, else_body, &inner);
                let _ = writeln!(out, "{indent}}}");
            }
        }
        Stmt::Switch { scrutinee, arms } => {
            let _ = writeln!(
                out,
                "{indent}switch ({}) {{",
                render_classic_expr(module, *scrutinee)
            );
            let arm_indent = format!("{indent}    ");
            let body_indent = format!("{indent}        ");
            for (arm_idx, arm) in arms.iter().enumerate() {
                let pat_s =
                    render_classic_switch_pattern(module, Some((stmt_id, arm_idx)), &arm.pattern);
                let _ = writeln!(out, "{arm_indent}{pat_s}: {{");
                render_classic_stmt_list(out, module, &arm.body, &body_indent);
                let _ = writeln!(out, "{arm_indent}}}");
            }
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::While { cond, body } => {
            let _ = write!(
                out,
                "{indent}while ({})",
                render_classic_expr(module, *cond)
            );
            render_classic_loop_contracts_and_brace(out, module, stmt_id, indent);
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            let init_s = init
                .map(|s| render_classic_for_clause(module, s))
                .unwrap_or_default();
            let cond_s = cond
                .map(|c| render_classic_expr(module, c))
                .unwrap_or_default();
            let step_s = step
                .map(|s| render_classic_for_clause(module, s))
                .unwrap_or_default();
            let _ = write!(out, "{indent}for ({init_s}; {cond_s}; {step_s})");
            render_classic_loop_contracts_and_brace(out, module, stmt_id, indent);
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => {
            let _ = write!(
                out,
                "{indent}for (var {} in {}..{})",
                arena.text.resolve(*var),
                render_classic_expr(module, *start),
                render_classic_expr(module, *end)
            );
            render_classic_loop_contracts_and_brace(out, module, stmt_id, indent);
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Foreach {
            parallel,
            var,
            region_expr,
            reductions,
            body,
        } => {
            let par = if *parallel { "parallel " } else { "" };
            let red = render_classic_reductions(arena, reductions);
            let _ = write!(
                out,
                "{indent}{par}foreach (var {} in {}){red}",
                arena.text.resolve(*var),
                render_classic_expr(module, *region_expr)
            );
            render_classic_loop_contracts_and_brace(out, module, stmt_id, indent);
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Defer { body } => {
            let _ = writeln!(out, "{indent}defer {{");
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Parallel(body) => {
            let _ = writeln!(out, "{indent}parallel {{");
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Snapshot { region_expr, body } => {
            let _ = writeln!(
                out,
                "{indent}snapshot ({}) {{",
                render_classic_expr(module, *region_expr)
            );
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::GhostBlock(body) => {
            let _ = writeln!(out, "{indent}ghost {{");
            let inner = format!("{indent}    ");
            render_classic_stmt_list(out, module, body, &inner);
            let _ = writeln!(out, "{indent}}}");
        }
        Stmt::Break => {
            let _ = writeln!(out, "{indent}break;");
        }
        Stmt::Continue => {
            let _ = writeln!(out, "{indent}continue;");
        }
    }
}

fn unwrap_must_if_id<'a>(
    arena: &'a AstArena,
    cond: ExprId,
    then_body: &'a [StmtId],
    else_body: &'a [StmtId],
) -> (ExprId, &'a [StmtId]) {
    if then_body.is_empty() && !else_body.is_empty() {
        return (unwrap_outer_grouped(arena, cond), else_body);
    }
    let ungrouped = unwrap_outer_grouped(arena, cond);
    if let Expr::Unary {
        op: UnaryOp::Not,
        rhs,
    } = arena.expr(ungrouped)
    {
        (unwrap_outer_grouped(arena, *rhs), then_body)
    } else {
        (ungrouped, then_body)
    }
}

fn render_classic_loop_contracts_and_brace(
    out: &mut String,
    module: &Module,
    stmt_id: StmtId,
    indent: &str,
) {
    if let Some(cs) = module.arena.loop_contracts.get(&stmt_id) {
        for c in cs {
            let _ = write!(out, "\n{indent}    {}", render_classic_contract(module, c));
        }
    }
    out.push_str(" {\n");
}

fn render_classic_reductions(arena: &AstArena, reductions: &[ReduceClause]) -> String {
    if reductions.is_empty() {
        return String::new();
    }
    let items: Vec<String> = reductions
        .iter()
        .map(|r| format!("{} : {}", arena.text.resolve(r.acc), r.op.as_str()))
        .collect();
    format!(" reduce({})", items.join(", "))
}

fn render_classic_for_clause(module: &Module, stmt_id: StmtId) -> String {
    let arena = &module.arena;
    let ghost = if arena.ghost_stmts.contains(&stmt_id) {
        "ghost "
    } else {
        ""
    };
    match arena.stmt(stmt_id) {
        Stmt::VarDecl { ty, name, init, .. } => {
            let vname = arena.text.resolve(*name);
            let init_s = render_classic_expr(module, *init);
            match ty {
                Some(t) => format!(
                    "{ghost}{} {vname} = {init_s}",
                    render_classic_type(module, t, None)
                ),
                None => format!("{ghost}var {vname} = {init_s}"),
            }
        }
        Stmt::Assign { target, op, value } => {
            let op_s = match op {
                AssignOp::Assign => "=",
                AssignOp::AddAssign => "+=",
                AssignOp::SubAssign => "-=",
                AssignOp::MulAssign => "*=",
                AssignOp::DivAssign => "/=",
            };
            format!(
                "{ghost}{} {op_s} {}",
                render_classic_expr(module, *target),
                render_classic_expr(module, *value)
            )
        }
        Stmt::ExprStmt(e) => format!("{ghost}{}", render_classic_expr(module, *e)),
        _ => String::new(),
    }
}

fn render_classic_switch_pattern(
    module: &Module,
    arm_key: Option<(StmtId, usize)>,
    pat: &SwitchPattern,
) -> String {
    let arena = &module.arena;
    if let Some(key) = arm_key {
        if let Some((variant_name, bindings)) = arena.switch_variant_bindings.get(&key) {
            if bindings.is_empty() {
                return format!("case {variant_name}");
            }
            return format!("case {variant_name}({})", bindings.join(", "));
        }
    }
    match pat {
        SwitchPattern::Expr(e) => format!("case {}", render_classic_expr(module, *e)),
        SwitchPattern::Ok(Some(s)) => format!("case ok var {}", arena.text.resolve(*s)),
        SwitchPattern::Ok(None) => "case ok".to_string(),
        SwitchPattern::Err(Some(s)) => format!("case err var {}", arena.text.resolve(*s)),
        SwitchPattern::Err(None) => "case err".to_string(),
        SwitchPattern::Some(Some(s)) => format!("case some var {}", arena.text.resolve(*s)),
        SwitchPattern::Some(None) => "case some".to_string(),
        SwitchPattern::None => "case none".to_string(),
        SwitchPattern::Default => "default".to_string(),
    }
}

fn render_classic_expr(module: &Module, expr_id: ExprId) -> String {
    let arena = &module.arena;

    if arena.hole_exprs.contains(&expr_id) {
        return "Hole()".to_string();
    }

    if let Some((src_expr, state_name)) = arena.morph_exprs.get(&expr_id) {
        let src_s = render_classic_expr(module, *src_expr);
        return match arena.expr(expr_id) {
            Expr::Call { args, .. } => {
                let args_s: Vec<String> = args
                    .iter()
                    .map(|&a| render_classic_expr(module, a))
                    .collect();
                format!("{src_s}.Transition<{state_name}>({})", args_s.join(", "))
            }
            Expr::StructLit { fields, .. } => {
                let args_s: Vec<String> = fields
                    .iter()
                    .map(|&(_, v)| render_classic_expr(module, v))
                    .collect();
                format!("{src_s}.Transition<{state_name}>({})", args_s.join(", "))
            }
            _ => format!("{src_s}.Transition<{state_name}>()"),
        };
    }

    if arena.some_exprs.contains(&expr_id) {
        match arena.expr(expr_id) {
            Expr::Call { args, .. } if args.len() == 1 => {
                return render_classic_expr(module, args[0]);
            }
            Expr::OkVal(Some(inner)) => {
                return render_classic_expr(module, *inner);
            }
            _ => {}
        }
    }

    match arena.expr(expr_id) {
        Expr::IntLit(raw) | Expr::FloatLit(raw) => {
            if let Some(u) = arena.expr_unit_tags.get(&expr_id) {
                if !raw.contains('<') {
                    return format!("{raw}<{}>", format_unit_spacing(u));
                }
            }
            raw.clone()
        }
        Expr::StrLit(s) => format!("\"{}\"", escape_string_lit(s)),
        Expr::InterpStr(parts) => {
            let mut out = String::from("$\"");
            for p in parts {
                match p {
                    InterpPart::Literal(lit) => {
                        for ch in lit.chars() {
                            match ch {
                                '{' => out.push_str("{{"),
                                '}' => out.push_str("}}"),
                                '"' => out.push_str("\\\""),
                                '\\' => out.push_str("\\\\"),
                                '\n' => out.push_str("\\n"),
                                '\r' => out.push_str("\\r"),
                                '\t' => out.push_str("\\t"),
                                other => out.push(other),
                            }
                        }
                    }
                    InterpPart::Expr(e) => {
                        out.push('{');
                        out.push_str(&render_classic_expr(module, *e));
                        out.push('}');
                    }
                }
            }
            out.push('"');
            out
        }
        Expr::CharLit(_, raw) => raw.clone(),
        Expr::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
        Expr::NoneLit => "none".to_string(),
        Expr::Ident(sym) => arena.text.resolve(*sym).to_string(),
        Expr::GenericInst { name, type_args } => {
            let args: Vec<String> = type_args
                .iter()
                .map(|a| convert_type_brackets_to_angles(a))
                .collect();
            format!("{}<{}>", arena.text.resolve(*name), args.join(", "))
        }
        Expr::Field { base, field } => {
            format!(
                "{}.{}",
                render_classic_expr(module, *base),
                arena.text.resolve(*field)
            )
        }
        Expr::OptionalField { base, field } => {
            format!(
                "{}?.{}",
                render_classic_expr(module, *base),
                arena.text.resolve(*field)
            )
        }
        Expr::NumericConversion {
            receiver,
            method,
            target,
        } => {
            format!(
                "{}.{}<{}>()",
                render_classic_expr(module, *receiver),
                arena.text.resolve(*method),
                convert_type_brackets_to_angles(arena.text.resolve(*target))
            )
        }
        Expr::BitIndex { base, bit } => {
            format!(
                "{}[{}]",
                render_classic_expr(module, *base),
                render_classic_expr(module, *bit)
            )
        }
        Expr::BitSlice { base, hi, lo } => {
            format!(
                "{}[{}..{}]",
                render_classic_expr(module, *base),
                render_classic_expr(module, *hi),
                render_classic_expr(module, *lo)
            )
        }
        Expr::Grouped(inner) => format!("({})", render_classic_expr(module, *inner)),
        Expr::Unary { op, rhs } => {
            let op_s = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
            };
            let rhs_s = render_classic_expr(module, *rhs);
            if matches!(arena.expr(*rhs), Expr::Binary { .. }) {
                format!("{op_s}({rhs_s})")
            } else {
                format!("{op_s}{rhs_s}")
            }
        }
        Expr::Binary { op, lhs, rhs } => {
            let op_s = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Rem => "%",
                BinaryOp::AddWrap => "+%",
                BinaryOp::SubWrap => "-%",
                BinaryOp::MulWrap => "*%",
                BinaryOp::AddSat => "+|",
                BinaryOp::SubSat => "-|",
                BinaryOp::MulSat => "*|",
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Le => "<=",
                BinaryOp::Gt => ">",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                BinaryOp::BitAnd => "&",
                BinaryOp::BitOr => "|",
                BinaryOp::BitXor => "^",
                BinaryOp::Shl => "<<",
                BinaryOp::Shr => ">>",
                BinaryOp::Coalesce => "??",
                BinaryOp::Implies => "=>",
            };
            format!(
                "{} {op_s} {}",
                render_classic_expr(module, *lhs),
                render_classic_expr(module, *rhs)
            )
        }
        Expr::Call { callee, args } => {
            // Project `.bck` `SchemaName(@field1 v1, @field2 v2)` constructor calls to Classic struct literals!
            if module.syntax_style == SyntaxStyle::Clean {
                if let Expr::Ident(csym) = arena.expr(*callee) {
                    let cname = arena.text.resolve(*csym);
                    if let Some(labels) = arena.call_arg_labels.get(&expr_id) {
                        if !args.is_empty()
                            && labels.len() == args.len()
                            && labels.iter().all(Option::is_some)
                            && module.structs.iter().any(|s| s.name == cname)
                        {
                            let fields: Vec<String> = args
                                .iter()
                                .enumerate()
                                .map(|(idx, &aid)| {
                                    let lbl = labels[idx].as_deref().unwrap_or("field");
                                    format!("{lbl} = {}", render_classic_expr(module, aid))
                                })
                                .collect();
                            return format!("{cname} {{ {} }}", fields.join(", "));
                        }
                    }
                }
            }
            let callee_s = render_classic_expr(module, *callee);
            let is_try_pipe = arena.pipe_try_exprs.contains(&expr_id);
            let rendered_args: Vec<String> = args
                .iter()
                .enumerate()
                .map(|(idx, &a)| {
                    if idx == 0 && is_try_pipe && !matches!(arena.expr(a), Expr::Try(_)) {
                        format!("{}?", render_classic_expr(module, a))
                    } else {
                        render_classic_expr(module, a)
                    }
                })
                .collect();
            format!("{callee_s}({})", rendered_args.join(", "))
        }
        Expr::StructLit {
            ty_name,
            type_args,
            fields,
            has_default_rest,
        } => {
            let prefix = match ty_name {
                Some(s) if !type_args.is_empty() => {
                    let args: Vec<String> = type_args
                        .iter()
                        .map(|a| convert_type_brackets_to_angles(a))
                        .collect();
                    format!("{}<{}> ", arena.text.resolve(*s), args.join(", "))
                }
                Some(s) => format!("{} ", arena.text.resolve(*s)),
                None => String::new(),
            };
            if fields.is_empty() {
                if *has_default_rest {
                    format!("{prefix}{{ .. }}")
                } else {
                    format!("{prefix}{{}}")
                }
            } else {
                let mut rendered: Vec<String> = fields
                    .iter()
                    .map(|&(fsym, val)| {
                        format!(
                            "{} = {}",
                            arena.text.resolve(fsym),
                            render_classic_expr(module, val)
                        )
                    })
                    .collect();
                if *has_default_rest {
                    rendered.push("..".to_string());
                }
                format!("{prefix}{{ {} }}", rendered.join(", "))
            }
        }
        Expr::Switch { scrutinee, arms } => {
            let scr_s = render_classic_expr(module, *scrutinee);
            let rendered: Vec<String> = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{}: {};",
                        render_classic_switch_pattern(module, None, &arm.pattern),
                        render_classic_expr(module, arm.value)
                    )
                })
                .collect();
            format!("switch ({scr_s}) {{ {} }}", rendered.join(" "))
        }
        Expr::Try(inner) => format!("{}?", render_classic_expr(module, *inner)),
        Expr::OutVar(sym) => format!("out var {}", arena.text.resolve(*sym)),
        Expr::Ref(inner) => format!("ref {}", render_classic_expr(module, *inner)),
        Expr::Move(inner) => format!("move {}", render_classic_expr(module, *inner)),
        Expr::IsPattern {
            scrutinee,
            kind,
            binding,
        } => {
            let kw = match kind {
                PatternKind::Ok => "ok",
                PatternKind::Err => "err",
                PatternKind::Some => "some",
            };
            match binding {
                Some(b) => format!(
                    "{} is {kw} var {}",
                    render_classic_expr(module, *scrutinee),
                    arena.text.resolve(*b)
                ),
                None => format!("{} is {kw}", render_classic_expr(module, *scrutinee)),
            }
        }
        Expr::Query { source, stages } => {
            let mut out = format!("query({})", render_classic_expr(module, *source));
            for st in stages {
                if st.is_zero_arg(arena) {
                    let _ = write!(out, " |> {}()", st.op);
                } else {
                    let p1 = arena.text.resolve(st.lambda_param);
                    let body = render_classic_expr(module, st.lambda_body);
                    let lam = match st.second_param {
                        Some(p2) => format!("({p1}, {}) => {body}", arena.text.resolve(p2)),
                        None => format!("{p1} => {body}"),
                    };
                    if let Some(rhs) = st.rhs_region {
                        let _ = write!(
                            out,
                            " |> {}({}, {lam})",
                            st.op,
                            render_classic_expr(module, rhs)
                        );
                    } else {
                        let _ = write!(out, " |> {}({lam})", st.op);
                    }
                }
            }
            out
        }
        Expr::Lambda { params, body } => {
            let ps: Vec<String> = params
                .iter()
                .map(|p| {
                    let pname = arena.text.resolve(p.name);
                    match &p.ty {
                        Some(t) => format!("{} {pname}", render_classic_type(module, t, None)),
                        None => pname.to_string(),
                    }
                })
                .collect();
            let head = format!("({})", ps.join(", "));
            match body {
                LambdaBody::Expr(e) => format!("{head} => {}", render_classic_expr(module, *e)),
                LambdaBody::Block(stmts) => {
                    let mut blk = String::new();
                    render_classic_stmt_list(&mut blk, module, stmts, "        ");
                    format!("{head} => {{\n{blk}    }}")
                }
            }
        }
        Expr::OkVal(None) => "ok".to_string(),
        Expr::OkVal(Some(e)) => format!("ok {}", render_classic_expr(module, *e)),
        Expr::ErrVal(e) => format!("err {}", render_classic_expr(module, *e)),
    }
}

// ============================================================================
// Mechanical Auto-Healer (`dekker fmt --heal`) Implementation
// ============================================================================

#[derive(Debug, Clone)]
enum LineSegment {
    Code(String),
    Literal(String),
}

fn heal_single_bck_line(raw_line: &str) -> String {
    let (mut segments, comment_opt) = split_line_code_literals_and_comment(raw_line);

    // 1. Strip trailing statement semicolons `;` before EOL / `//` comment.
    let trailing_ws_before_comment = strip_trailing_semicolons(&mut segments);

    // 4. Rewrite obvious generic brackets `<...>` -> `[...]` on known container/scalar/PascalCase types
    //    (done before `let` `=` -> `:=` so `let x : Option<u32> = 5;` heals both `<...>` and `=`).
    for seg in &mut segments {
        if let LineSegment::Code(code) = seg {
            *code = heal_angle_generics_in_code(code);
        }
    }

    // 3. Rewrite `&&` -> `and` and `||` -> `or` outside literals and comments.
    for seg in &mut segments {
        if let LineSegment::Code(code) = seg {
            *code = heal_boolean_ops_in_code(code);
        }
    }

    // 2. Rewrite `let <ident> = ` -> `:=`, `let <ident> : <ty> = ` -> `:=`,
    //    and `const <ident> : <ty> = ` -> `:=` (leaving bare `x = y` untouched!).
    heal_let_or_const_binding_eq(&mut segments);

    let mut rebuilt = String::with_capacity(raw_line.len() + 8);
    for seg in segments {
        match seg {
            LineSegment::Code(s) | LineSegment::Literal(s) => rebuilt.push_str(&s),
        }
    }

    match comment_opt {
        Some(comment) => {
            if !rebuilt.is_empty() && !rebuilt.ends_with(' ') && !rebuilt.ends_with('\t') {
                if trailing_ws_before_comment.is_empty() {
                    rebuilt.push(' ');
                } else {
                    rebuilt.push_str(&trailing_ws_before_comment);
                }
            }
            rebuilt.push_str(comment);
            rebuilt
        }
        None => rebuilt.trim_end().to_string(),
    }
}

fn split_line_code_literals_and_comment(line: &str) -> (Vec<LineSegment>, Option<&str>) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut segments = Vec::new();
    let mut code_start = 0usize;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            if i > code_start {
                segments.push(LineSegment::Code(line[code_start..i].to_string()));
            }
            return (segments, Some(&line[i..]));
        }
        if b == b'"' || b == b'\'' {
            if i > code_start {
                segments.push(LineSegment::Code(line[code_start..i].to_string()));
            }
            let quote = b;
            let lit_start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            segments.push(LineSegment::Literal(line[lit_start..i].to_string()));
            code_start = i;
            continue;
        }
        i += 1;
    }

    if code_start < len {
        segments.push(LineSegment::Code(line[code_start..].to_string()));
    }
    (segments, None)
}

fn strip_trailing_semicolons(segments: &mut [LineSegment]) -> String {
    let Some(last_idx) = segments.iter().rposition(|s| match s {
        LineSegment::Code(c) => !c.trim().is_empty(),
        LineSegment::Literal(_) => true,
    }) else {
        return String::new();
    };

    // Preserve any trailing whitespace after the last non-empty token.
    let mut trailing_ws = String::new();
    for seg in segments.iter_mut().skip(last_idx + 1) {
        if let LineSegment::Code(c) = seg {
            trailing_ws.push_str(c);
            c.clear();
        }
    }

    if let LineSegment::Code(code) = &mut segments[last_idx] {
        let trimmed_len = code.trim_end_matches([' ', '\t']).len();
        let ws_tail = code[trimmed_len..].to_string();
        code.truncate(trimmed_len);
        let mut stripped_any = false;
        while code.ends_with(';') {
            code.pop();
            stripped_any = true;
            let next_trim = code.trim_end_matches([' ', '\t']).len();
            code.truncate(next_trim);
        }
        if stripped_any {
            return format!("{ws_tail}{trailing_ws}");
        }
        code.push_str(&ws_tail);
    }
    trailing_ws
}

fn is_known_generic_or_unit_type(ident: &str) -> bool {
    if is_numeric_scalar_type(ident) {
        return true;
    }
    if matches!(
        ident,
        "Option"
            | "Result"
            | "Slice"
            | "Span"
            | "ReadOnlySpan"
            | "Columnar"
            | "Link"
            | "Link32"
            | "Coord32"
            | "SealedPool"
            | "Pool"
            | "Vec"
            | "SwissMap"
            | "Map"
            | "SpscRing"
            | "Channel"
            | "Mmio"
            | "CPtr"
            | "Conserved"
            | "Point"
            | "Vec3"
            | "Rotor"
            | "Affine"
            | "Id"
            | "OwnedId"
            | "ProvenId"
            | "OwnedRegion"
            | "ChunkPool"
            | "ChunkRange"
            | "SliceBuilder"
            | "topology"
    ) {
        return true;
    }
    // Also recognize PascalCase nominal types (must start with uppercase AND contain at least one
    // lowercase letter so `MAX_CONST<10` comparisons are never misclassified as generics).
    let mut chars = ident.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_uppercase() && chars.any(|c| c.is_ascii_lowercase())
}

fn heal_angle_generics_in_code(code: &str) -> String {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let ident_start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &code[ident_start..i];
            out.push_str(ident);

            // Tight `<...>` immediately following a recognized type/unit constructor
            if i < len
                && bytes[i] == b'<'
                && (i + 1 < len
                    && bytes[i + 1] != b'='
                    && bytes[i + 1] != b'<'
                    && bytes[i + 1] != b'-')
                && is_known_generic_or_unit_type(ident)
            {
                if let Some(close_idx) = find_matching_type_angle(code, i) {
                    let inner = &code[i + 1..close_idx];
                    let healed_inner = heal_angle_generics_in_code(inner);
                    out.push('[');
                    out.push_str(&healed_inner);
                    out.push(']');
                    i = close_idx + 1;
                    continue;
                }
            }
            continue;
        }
        let ch = code[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_matching_type_angle(code: &str, open_idx: usize) -> Option<usize> {
    let bytes = code.as_bytes();
    let mut depth = 0i32;
    let mut bracket_depth = 0i32;
    let mut saw_atom = false;
    let mut j = open_idx;

    while j < bytes.len() {
        let b = bytes[j];
        match b {
            b'<' => {
                if j + 1 < bytes.len() && (bytes[j + 1] == b'=' || bytes[j + 1] == b'-') {
                    return None;
                }
                depth += 1;
            }
            b'>' => {
                if j > open_idx && matches!(bytes[j - 1], b'-' | b'=' | b'|' | b'?' | b'~') {
                    return None;
                }
                depth -= 1;
                if depth == 0 {
                    if bracket_depth != 0 || !saw_atom {
                        return None;
                    }
                    return Some(j);
                }
            }
            b'[' => bracket_depth += 1,
            b']' => {
                bracket_depth -= 1;
                if bracket_depth < 0 {
                    return None;
                }
            }
            b if b.is_ascii_alphanumeric() || b == b'_' => {
                saw_atom = true;
            }
            b',' | b' ' | b'\t' | b'@' | b'?' | b'.' | b'/' | b'*' | b':' => {}
            _ => return None,
        }
        j += 1;
    }
    None
}

fn heal_boolean_ops_in_code(code: &str) -> String {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 8);
    let mut i = 0usize;

    while i < len {
        if i + 1 < len && bytes[i] == b'&' && bytes[i + 1] == b'&' {
            if !out.is_empty() && !out.ends_with([' ', '\t', '(']) {
                out.push(' ');
            }
            out.push_str("and");
            if i + 2 < len && !matches!(bytes[i + 2], b' ' | b'\t' | b')') {
                out.push(' ');
            }
            i += 2;
            continue;
        }
        if i + 1 < len && bytes[i] == b'|' && bytes[i + 1] == b'|' {
            if !out.is_empty() && !out.ends_with([' ', '\t', '(']) {
                out.push(' ');
            }
            out.push_str("or");
            if i + 2 < len && !matches!(bytes[i + 2], b' ' | b'\t' | b')') {
                out.push(' ');
            }
            i += 2;
            continue;
        }
        let ch = code[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn heal_let_or_const_binding_eq(segments: &mut [LineSegment]) {
    let Some(LineSegment::Code(first_code)) = segments.first_mut() else {
        return;
    };
    let leading_ws_len = first_code.len() - first_code.trim_start_matches([' ', '\t']).len();
    let rest = &first_code[leading_ws_len..];

    let kw_len = if strip_word_prefix(rest, "let").is_some() {
        3usize
    } else if strip_word_prefix(rest, "const").is_some() {
        5usize
    } else {
        return;
    };

    let bytes = first_code.as_bytes();
    let mut pos = leading_ws_len + kw_len;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }

    // Parse binding `<ident>`
    if pos >= bytes.len() || !(bytes[pos].is_ascii_alphabetic() || bytes[pos] == b'_') {
        return;
    }
    pos += 1;
    while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
        pos += 1;
    }
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }

    // Already uses `:=` right after `<ident>` -> nothing to heal
    if pos + 1 < bytes.len() && bytes[pos] == b':' && bytes[pos + 1] == b'=' {
        return;
    }

    // Optional `: <ty>` annotation before `=`
    if pos < bytes.len() && bytes[pos] == b':' {
        if kw_len == 5 && pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
            return;
        }
        pos += 1;
        let mut bracket_depth = 0i32;
        let mut angle_depth = 0i32;
        let mut saw_ty_tok = false;
        while pos < bytes.len() {
            let b = bytes[pos];
            if bracket_depth == 0 && angle_depth == 0 {
                // Already healed `:=`
                if b == b':' && pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    return;
                }
                if b == b'=' {
                    break;
                }
            }
            match b {
                b'[' => bracket_depth += 1,
                b']' => {
                    bracket_depth -= 1;
                    if bracket_depth < 0 {
                        return;
                    }
                }
                b'<' => angle_depth += 1,
                b'>' => {
                    angle_depth -= 1;
                    if angle_depth < 0 {
                        return;
                    }
                }
                c if c.is_ascii_alphanumeric() || c == b'_' => {
                    saw_ty_tok = true;
                }
                b' ' | b'\t' | b'@' | b'?' | b'!' | b',' | b'.' | b'/' | b'*' => {}
                _ => return,
            }
            pos += 1;
        }
        if !saw_ty_tok || bracket_depth != 0 || angle_depth != 0 {
            return;
        }
    } else if kw_len == 5 {
        // `const` requires `: <ty>` per prompt (`const <ident> : <ty> = ` -> `:=`)
        return;
    }

    // Verify `bytes[pos]` is a standalone `=` (not `==`, `=>`, `!=`, `<=`, `>=`, `:=`, etc.)
    if pos >= bytes.len() || bytes[pos] != b'=' {
        return;
    }
    if pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'=' | b'>') {
        return;
    }
    if pos > 0
        && matches!(
            bytes[pos - 1],
            b':' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/'
        )
    {
        return;
    }

    let before = first_code[..pos].trim_end_matches([' ', '\t']);
    let after = first_code[pos + 1..].trim_start_matches([' ', '\t']);
    *first_code = if after.is_empty() {
        format!("{before} := ")
    } else {
        format!("{before} := {after}")
    };
}

// ============================================================================
// Shared String & CSV Utilities
// ============================================================================

fn split_top_level_csv(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in s.chars() {
        match ch {
            '<' | '[' | '(' => {
                depth += 1;
                cur.push(ch);
            }
            '>' | ']' | ')' => {
                depth = (depth - 1).max(0);
                cur.push(ch);
            }
            ',' if depth == 0 => {
                let t = cur.trim();
                if !t.is_empty() {
                    parts.push(t.to_string());
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    let tail = cur.trim();
    if !tail.is_empty() {
        parts.push(tail.to_string());
    }
    parts
}

fn is_simple_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn escape_string_lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn canonicalize_lines(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut pending_blank = false;
    for line in source.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            pending_blank = !out.is_empty();
            continue;
        }
        if pending_blank {
            out.push('\n');
            pending_blank = false;
        }
        for ch in trimmed.chars() {
            if ch == '\t' {
                out.push_str("    ");
            } else if ch != '\r' {
                out.push(ch);
            }
        }
        out.push('\n');
    }
    if out.is_empty() {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dekker_front::ast::{BckSchemaMeta, FieldDecl, StateSetDecl, ValueVariantArm};
    use dekker_front::diag::{DiagnosticBag, Span};
    use dekker_front::parser::parse_module;

    #[test]
    fn classic_to_classic_and_classic_to_clean_projections_are_clean_and_lf_only() {
        let dk_src = r#"
[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true)]
namespace Physics.Sim;

using Std.Math;

pub region Particles[1024] {
    f32<m> Px;
    f32<m / s> Vx;
}

[Hot]
pub void Step(Particles swarm, f32<s> dt)
    requires(dt > 0.0f<s>)
{
    var scale = 1.0f;
    foreach (var p in swarm) {
        p.Px += p.Vx * dt * scale;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(dk_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("sim.dk"));

        // Classic -> Classic delegates through canonical Dekker formatting
        let classic_view = render_module_style(&module, SyntaxStyle::Classic);
        assert!(!classic_view.contains('\r'));
        assert_eq!(classic_view, crate::fmt::format_source(dk_src).unwrap());

        // Classic -> Clean projects into canonical Clean C-Brace `.bck`
        let clean_view = render_module_style(&module, SyntaxStyle::Clean);
        assert!(!clean_view.contains('\r'));
        assert!(
            !clean_view.contains(';'),
            "Clean view must omit `;`:\n{clean_view}"
        );
        assert!(clean_view.contains("@profile(systems)"), "{clean_view}");
        assert!(
            clean_view.contains("module Physics.Sim exports [Particles, Step]"),
            "{clean_view}"
        );
        assert!(clean_view.contains("import Std.Math"), "{clean_view}");
        assert!(
            clean_view.contains("schema Particles {\n    Px : f32[m]\n    Vx : f32[m / s]\n}"),
            "{clean_view}"
        );
        assert!(
            clean_view
                .contains("@hot\nfn Step(swarm : mut Columnar[Particles, 1024], dt : f32[s])"),
            "{clean_view}"
        );
        assert!(clean_view.contains("require dt > 0.0[s]"), "{clean_view}");
        assert!(clean_view.contains("let scale := 1.0"), "{clean_view}");
        assert!(clean_view.contains("for p in swarm {"), "{clean_view}");
        assert!(
            clean_view.contains("p.Px += p.Vx * dt * scale"),
            "{clean_view}"
        );
    }

    #[test]
    fn clean_ast_renders_canonical_bck_and_projects_to_classic_dk() {
        let mut m = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::App),
            namespace: "escrow.ledger".to_string(),
            exports: vec![
                ("EscrowState".to_string(), Span::default()),
                ("Escrow".to_string(), Span::default()),
                ("EscrowCard".to_string(), Span::default()),
                ("ParseErr".to_string(), Span::default()),
                ("fund".to_string(), Span::default()),
            ],
            ..Module::default()
        };

        m.states.push(StateSetDecl {
            name: "EscrowState".to_string(),
            states: vec![
                "Created".to_string(),
                "Funded".to_string(),
                "Released".to_string(),
            ],
            span: Span::default(),
        });

        let cents_ty = TypeRef {
            name: "i64".to_string(),
            unit: Some("aud_cents".to_string()),
            optional: false,
            refinement: None,
            error_ty: None,
            span: Span::default(),
        };
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "Escrow".to_string(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: TypeRef {
                        name: "u64".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "id".to_string(),
                    span: Span::default(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: cents_ty.clone(),
                    name: "balance".to_string(),
                    span: Span::default(),
                },
            ],
            span: Span::default(),
        });
        let zero_cents = m
            .arena
            .alloc_expr(Expr::IntLit("0".to_string()), Span::default());
        m.arena
            .expr_unit_tags
            .insert(zero_cents, "aud_cents".to_string());
        let bal_sym = m.arena.text.intern("balance");
        let bal_expr = m.arena.alloc_expr(Expr::Ident(bal_sym), Span::default());
        let inv_expr = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Ge,
                lhs: bal_expr,
                rhs: zero_cents,
            },
            Span::default(),
        );
        m.arena.bck_schema_meta.insert(
            "Escrow".to_string(),
            BckSchemaMeta {
                is_schema: true,
                invariants: vec![ContractClause {
                    kind: ContractKind::Invariant,
                    expr: Some(inv_expr),
                    extra_exprs: Vec::new(),
                    expr_text: "balance >= 0".to_string(),
                    span: Span::default(),
                }],
                pick_source: None,
                field_meta: Default::default(),
            },
        );

        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_wire: false,
            name: "EscrowCard".to_string(),
            generic_params: Vec::new(),
            fields: Vec::new(),
            span: Span::default(),
        });
        m.arena.bck_schema_meta.insert(
            "EscrowCard".to_string(),
            BckSchemaMeta {
                is_schema: true,
                invariants: Vec::new(),
                pick_source: Some((
                    "Escrow".to_string(),
                    vec!["id".to_string(), "balance".to_string()],
                )),
                field_meta: Default::default(),
            },
        );

        m.variants.push(ValueVariantDecl {
            attrs: Vec::new(),
            is_pub: true,
            name: "ParseErr".to_string(),
            type_params: Vec::new(),
            arms: vec![ValueVariantArm {
                name: "BadAmount".to_string(),
                fields: vec![("got".to_string(), cents_ty.clone())],
                span: Span::default(),
            }],
            span: Span::default(),
        });

        // Build `fn fund(e : iso Escrow@Created, dep : i64[aud_cents]) -> iso Escrow@Funded ! ParseErr`
        // with `must dep > 0[aud_cents] else fail BadAmount(dep)` and `return e@Funded(@balance dep)`
        let dep_sym = m.arena.text.intern("dep");
        let dep_expr = m.arena.alloc_expr(Expr::Ident(dep_sym), Span::default());
        let pos_cond = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Gt,
                lhs: dep_expr,
                rhs: zero_cents,
            },
            Span::default(),
        );
        let neg_cond = m.arena.alloc_expr(
            Expr::Unary {
                op: UnaryOp::Not,
                rhs: pos_cond,
            },
            Span::default(),
        );
        let bad_sym = m.arena.text.intern("BadAmount");
        let bad_callee = m.arena.alloc_expr(Expr::Ident(bad_sym), Span::default());
        let bad_call = m.arena.alloc_expr(
            Expr::Call {
                callee: bad_callee,
                args: vec![dep_expr],
            },
            Span::default(),
        );
        let fail_ret_val = m.arena.alloc_expr(Expr::ErrVal(bad_call), Span::default());
        let fail_stmt = m
            .arena
            .alloc_stmt(Stmt::Return(Some(fail_ret_val)), Span::default());
        m.arena.fail_stmts.insert(fail_stmt);
        let must_stmt = m.arena.alloc_stmt(
            Stmt::If {
                cond: neg_cond,
                then_body: vec![fail_stmt],
                else_body: Vec::new(),
            },
            Span::default(),
        );
        m.arena.must_stmts.insert(must_stmt);

        let e_sym = m.arena.text.intern("e");
        let e_expr = m.arena.alloc_expr(Expr::Ident(e_sym), Span::default());
        let morph_call = m.arena.alloc_expr(
            Expr::Call {
                callee: e_expr,
                args: vec![dep_expr],
            },
            Span::default(),
        );
        m.arena
            .morph_exprs
            .insert(morph_call, (e_expr, "Funded".to_string()));
        m.arena
            .call_arg_labels
            .insert(morph_call, vec![Some("balance".to_string())]);
        let ret_stmt = m
            .arena
            .alloc_stmt(Stmt::Return(Some(morph_call)), Span::default());

        m.arena.bck_param_meta.insert(
            ("fund".to_string(), 0),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: Some(OwnershipCap::Iso),
                    is_secret: false,
                    brand: None,
                    state_tag: Some("Created".to_string()),
                    type_args: Vec::new(),
                },
                is_named_flag: false,
                default_init: None,
            },
        );
        m.arena.bck_ret_meta.insert(
            "fund".to_string(),
            BckTypeMeta {
                cap: Some(OwnershipCap::Iso),
                is_secret: false,
                brand: None,
                state_tag: Some("Funded".to_string()),
                type_args: Vec::new(),
            },
        );
        m.arena.bck_fn_meta.insert(
            "fund".to_string(),
            BckFnMeta {
                using_caps: vec!["Telemetry".to_string()],
                ..BckFnMeta::default()
            },
        );

        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: true,
            is_ghost: false,
            ret_ty: TypeRef {
                name: "Escrow".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: Some(Box::new(TypeRef {
                    name: "ParseErr".to_string(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: Span::default(),
                })),
                span: Span::default(),
            },
            name: "fund".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: TypeRef {
                        name: "Escrow".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "e".to_string(),
                    span: Span::default(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: cents_ty,
                    name: "dep".to_string(),
                    span: Span::default(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![must_stmt, ret_stmt]),
            span: Span::default(),
        });

        let clean = render_module_style(&m, SyntaxStyle::Clean);
        assert!(clean.contains("@profile(app)"), "{clean}");
        assert!(
            clean.contains(
                "module escrow.ledger exports [EscrowState, Escrow, EscrowCard, ParseErr, fund]"
            ),
            "{clean}"
        );
        assert!(
            clean.contains("state EscrowState { Created | Funded | Released }"),
            "{clean}"
        );
        assert!(
            clean.contains("invariant balance >= 0[aud_cents]"),
            "{clean}"
        );
        assert!(
            clean.contains("schema EscrowCard := Escrow pick [id, balance]"),
            "{clean}"
        );
        assert!(
            clean.contains("variant ParseErr {\n    BadAmount(got : i64[aud_cents])\n}"),
            "{clean}"
        );
        assert!(
            clean.contains("fn fund(e : iso Escrow@Created, dep : i64[aud_cents]) -> iso Escrow@Funded ! ParseErr using [Telemetry] {"),
            "{clean}"
        );
        assert!(
            clean.contains("must dep > 0[aud_cents] else fail BadAmount(dep)"),
            "{clean}"
        );
        assert!(clean.contains("return e@Funded(@balance dep)"), "{clean}");

        let classic = render_module_style(&m, SyntaxStyle::Classic);
        assert!(classic.contains("namespace escrow.ledger;"), "{classic}");
        assert!(classic.contains("pub struct Escrow {"), "{classic}");
        assert!(classic.contains("i64<aud_cents> balance;"), "{classic}");
        assert!(classic.contains("pub struct EscrowCard {"), "{classic}");
        assert!(classic.contains("[Capability(Telemetry)]"), "{classic}");
        assert!(
            classic.contains(
                "pub Escrow<Funded> ! ParseErr fund(move Escrow<Created> e, i64<aud_cents> dep)"
            ),
            "{classic}"
        );
        assert!(
            classic.contains("if (!(dep > 0<aud_cents>)) {"),
            "{classic}"
        );
        assert!(classic.contains("return err BadAmount(dep);"), "{classic}");
    }

    #[test]
    fn heal_bck_source_fixes_semicolons_bindings_bools_and_generics_preserving_strings_comments_and_bare_eq(
    ) {
        let dirty = concat!(
            "const LIMIT : usize = 64;\r\n",
            "fn check(xs : Slice<u8>, opt : Option<Link<TaskNode @G>>) -> bool {\r\n",
            "    let a = 1; // keep let y = 2; && Option<u8> in comment;\r\n",
            "    let b : f32<m / s> = 2.0;\r\n",
            "    let msg = \"keep; && || Option<u8> let z = 3; // url\";\r\n",
            "    x = 99;\r\n",
            "    return a < LIMIT && (b > 0.0 || opt != none);\r\n",
            "}\r\n",
        );

        let healed = heal_bck_source(dirty);
        assert!(!healed.contains('\r'), "must output strict LF:\n{healed}");
        assert!(healed.contains("const LIMIT : usize := 64\n"), "{healed}");
        assert!(
            healed
                .contains("fn check(xs : Slice[u8], opt : Option[Link[TaskNode @G]]) -> bool {\n"),
            "{healed}"
        );
        assert!(
            healed.contains("    let a := 1 // keep let y = 2; && Option<u8> in comment;\n"),
            "{healed}"
        );
        assert!(
            healed.contains("    let b : f32[m / s] := 2.0\n"),
            "{healed}"
        );
        assert!(
            healed.contains("    let msg := \"keep; && || Option<u8> let z = 3; // url\"\n"),
            "{healed}"
        );
        // Bare `x = 99` MUST remain bare `=` so it still fails closed with DK-E150 (`E_BARE_EQ`)!
        assert!(
            healed.contains("    x = 99\n"),
            "bare `x = 99` must remain bare `=`:\n{healed}"
        );
        // Comparison `a < LIMIT` must NOT turn into `[...]`, while `&&`/`||` become `and`/`or`!
        assert!(
            healed.contains("    return a < LIMIT and (b > 0.0 or opt != none)\n"),
            "{healed}"
        );
    }

    #[test]
    fn clean_projection_round_trips_for_range_break_continue_and_var_and_passes_bck_check_idempotently(
    ) {
        let bck_src = r#"@profile(systems)
module demo.loops exports [sum_until]

fn sum_until(n : i64) -> i64 {
    var acc := 0
    for i in 0..n {
        when i == 2 => {
            continue
        }
        if i >= 8 {
            break
        } else {
            acc += i
        }
    }
    return acc
}
"#;
        let mut parse_diags = DiagnosticBag::new();
        let parsed = dekker_front::bck_parser::parse_bck_module(bck_src, &mut parse_diags);
        assert!(
            !parse_diags.has_errors(),
            "{}",
            parse_diags.to_human("loops.bck")
        );

        let projected_once = project_module(&parsed, SyntaxStyle::Clean);
        assert!(
            projected_once.contains("var acc := 0\n"),
            "{projected_once}"
        );
        assert!(
            projected_once.contains("for i in 0..n {\n"),
            "{projected_once}"
        );
        assert!(projected_once.contains("continue\n"), "{projected_once}");
        assert!(projected_once.contains("break\n"), "{projected_once}");
        assert!(
            !projected_once.contains("range("),
            "must emit `0..n`, never `range(...)`:\n{projected_once}"
        );

        let mut reparse_diags = DiagnosticBag::new();
        let reparsed =
            dekker_front::bck_parser::parse_bck_module(&projected_once, &mut reparse_diags);
        assert!(
            !reparse_diags.has_errors(),
            "projected `.bck` must parse cleanly:\n{}\n--- source ---\n{projected_once}",
            reparse_diags.to_human("projected.bck")
        );
        let _ = crate::bck_check::check_bck_module(&reparsed, &mut reparse_diags);
        assert!(
            !reparse_diags.has_errors(),
            "projected `.bck` must pass `bck_check`:\n{}\n--- source ---\n{projected_once}",
            reparse_diags.to_human("projected.bck")
        );

        let projected_twice = project_module(&reparsed, SyntaxStyle::Clean);
        assert_eq!(
            projected_once, projected_twice,
            "Clean projection must be strictly idempotent on a second projection"
        );

        // Also test Classic `.dk` -> Clean `.bck` projection with `var acc = 0;`, `0..10` range loop,
        // `break;`, and `continue;` -> parse -> `bck_check` -> idempotent second projection!
        let dk_src = r#"
[ModulePolicy(Environment = Std.Env.Sys)]
namespace Demo.ClassicLoops;

pub i64 CountFiltered() {
    var acc = 0;
    for (var i in 0..10) {
        if (i == 1) {
            continue;
        }
        if (i == 7) {
            break;
        }
        acc += i;
    }
    return acc;
}
"#;
        let mut dk_diags = DiagnosticBag::new();
        let dk_mod = parse_module(dk_src, &mut dk_diags);
        assert!(!dk_diags.has_errors(), "{}", dk_diags.to_human("loops.dk"));

        let dk_to_clean = project_module(&dk_mod, SyntaxStyle::Clean);
        assert!(dk_to_clean.contains("var acc := 0\n"), "{dk_to_clean}");
        assert!(dk_to_clean.contains("for i in 0..10 {\n"), "{dk_to_clean}");
        assert!(dk_to_clean.contains("continue\n"), "{dk_to_clean}");
        assert!(dk_to_clean.contains("break\n"), "{dk_to_clean}");

        let mut dk_clean_diags = DiagnosticBag::new();
        let dk_clean_parsed =
            dekker_front::bck_parser::parse_bck_module(&dk_to_clean, &mut dk_clean_diags);
        assert!(
            !dk_clean_diags.has_errors(),
            "Classic -> Clean projection failed to parse:\n{}\n--- source ---\n{dk_to_clean}",
            dk_clean_diags.to_human("dk_to_clean.bck")
        );
        let _ = crate::bck_check::check_bck_module(&dk_clean_parsed, &mut dk_clean_diags);
        assert!(
            !dk_clean_diags.has_errors(),
            "Classic -> Clean projection failed `bck_check`:\n{}\n--- source ---\n{dk_to_clean}",
            dk_clean_diags.to_human("dk_to_clean.bck")
        );
        assert_eq!(
            dk_to_clean,
            project_module(&dk_clean_parsed, SyntaxStyle::Clean),
            "Classic -> Clean projection must be idempotent on second projection"
        );
    }

    #[test]
    fn multi_char_brands_render_and_round_trip_in_clean_view() {
        let bck_src = r#"@profile(systems)
module graph.bridge exports [Node, bridge]

schema Node[@G1] {
    payload : u64
    next : Link[Node @G1]?
}

fn bridge[@G1, @G2, @PoolA](
    src : topology[Node] @G1,
    dst : mut topology[Node] @G2,
    head : Link[Node @G1],
    pool : SealedPool[Node @PoolA, 64]
) -> Link[Node @G2]? {
    return none
}
"#;
        let mut diags = DiagnosticBag::new();
        let parsed = dekker_front::bck_parser::parse_bck_module(bck_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("bridge.bck"));

        let rendered = project_module(&parsed, SyntaxStyle::Clean);
        assert!(rendered.contains("schema Node[@G1] {"), "{rendered}");
        assert!(rendered.contains("next : Link[Node @G1]?"), "{rendered}");
        assert!(
            rendered.contains("fn bridge[@G1, @G2, @PoolA]("),
            "{rendered}"
        );
        assert!(rendered.contains("src : topology[Node] @G1"), "{rendered}");
        assert!(
            rendered.contains("dst : mut topology[Node] @G2"),
            "{rendered}"
        );
        assert!(rendered.contains("head : Link[Node @G1]"), "{rendered}");
        assert!(
            rendered.contains("pool : SealedPool[Node @PoolA, 64]"),
            "{rendered}"
        );
        assert!(rendered.contains(") -> Link[Node @G2]? {"), "{rendered}");

        let mut re_diags = DiagnosticBag::new();
        let reparsed = dekker_front::bck_parser::parse_bck_module(&rendered, &mut re_diags);
        assert!(!re_diags.has_errors(), "{}", re_diags.to_human("re.bck"));
        assert_eq!(rendered, project_module(&reparsed, SyntaxStyle::Clean));
    }
}
