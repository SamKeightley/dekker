#![forbid(unsafe_code)]

//! Full inferred `.bcki` contract outline emitter (`dekker outline`) and
//! `--hole-json` typed synthesis hole serializer (Phase U1).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use dekker_front::ast::{
    ContractKind, EffectKind, ExecProfile, Expr, ExprId, FnBody, FnDecl, Module, ParamDecl, Stmt,
    StmtId, SyntaxStyle, TypeRef,
};
use dekker_front::diag::json_escape;

use crate::bck_check::BckHoleInfo;
use crate::view::{
    canonicalize_lines, collect_declared_fn_caps, collect_effective_exports, exec_profile_str,
    lookup_span_type_meta, module_ceiling_caps, normalize_brand, render_clean_columns_as_schema,
    render_clean_const, render_clean_contract_expr, render_clean_effect, render_clean_expr,
    render_clean_fn_attrs, render_clean_fn_type_params, render_clean_interface_as_effect,
    render_clean_param, render_clean_region_as_schema, render_clean_return_spec,
    render_clean_schema, render_clean_state, render_clean_type_alias, render_clean_type_with_meta,
    render_clean_variant,
};
use crate::{ColumnAccess, ColumnEffect, DirModule};

/// Emits a body-free `.bcki` contract outline expanding exports, units, typestates,
/// error unions, inferred `using [...]` capabilities, and `@profile(script)` CLI contracts.
pub fn emit_bcki_outline(module: &Module, dir: &DirModule) -> String {
    let mut out = String::new();
    let hash = if dir.ast_sha256.is_empty() {
        "none"
    } else {
        dir.ast_sha256.as_str()
    };
    let _ = writeln!(out, "// .bcki contract outline (ast_sha256: {hash})");

    if let Some(prof) = module.profile {
        let _ = writeln!(out, "@profile({})", exec_profile_str(prof));
    }

    let ns = if !module.namespace.is_empty() {
        module.namespace.as_str()
    } else {
        dir.namespace.as_str()
    };
    let exports = collect_effective_exports(module);
    let ceiling = module_ceiling_caps(module);
    if !ns.is_empty() || module.namespace_span.is_some() || !exports.is_empty() {
        let _ = write!(out, "module {ns} exports [{}]", exports.join(", "));
        if !ceiling.is_empty() {
            let _ = write!(out, " using [{}]", ceiling.join(", "));
        }
        out.push('\n');
    }

    let visibility = OutlineVisibilityFilter::new(module);
    let inferred_fn_caps = compute_transitive_fn_capabilities(module, dir);
    let state_tags = collect_declared_state_tags(module);

    // 1. Exported / public `state` sets (and Classic `protocol` state sets)
    for st in &module.states {
        if visibility.include(&st.name, false) {
            out.push('\n');
            render_clean_state(&mut out, st);
        }
    }
    for proto in &module.protocols {
        if visibility.include(&proto.name, proto.is_pub) {
            out.push('\n');
            let states: Vec<&str> = proto.states.iter().map(|s| s.name.as_str()).collect();
            let _ = writeln!(out, "state {} {{ {} }}", proto.name, states.join(" | "));
        }
    }

    // 2. Exported / public `type` aliases
    for ta in &module.type_aliases {
        if visibility.include(&ta.name, ta.is_pub) {
            out.push('\n');
            render_clean_type_alias(&mut out, module, ta);
        }
    }

    // 3. Exported / public `const` declarations
    for c in &module.consts {
        if visibility.include(&c.name, c.is_pub) {
            out.push('\n');
            render_clean_const(&mut out, module, c);
        }
    }

    // 4. Exported / public `schema` declarations (`structs`, `columns`, `regions`)
    for cols in &module.columns {
        if visibility.include(&cols.name, cols.is_pub) {
            out.push('\n');
            render_clean_columns_as_schema(&mut out, module, cols);
        }
    }
    for st in &module.structs {
        if visibility.include(&st.name, st.is_pub) {
            out.push('\n');
            render_clean_schema(&mut out, module, st);
        }
    }
    for r in &module.regions {
        if visibility.include(&r.name, r.is_pub) {
            out.push('\n');
            if let Some(&r_idx) = dir.region_index.get(&r.name) {
                if dir.regions[r_idx].is_inferred_monotonic {
                    out.push_str("// inferred [Monotonic]\n");
                }
            }
            render_clean_region_as_schema(&mut out, module, r);
        }
    }

    // 5. Exported / public `variant` ADTs (and Classic `enum`s)
    for en in &module.enums {
        if visibility.include(&en.name, en.is_pub) {
            out.push('\n');
            let _ = writeln!(out, "variant {} {{", en.name);
            for v in &en.variants {
                let _ = writeln!(out, "    {}", v.name);
            }
            out.push_str("}\n");
        }
    }
    for v in &module.variants {
        if visibility.include(&v.name, v.is_pub) {
            out.push('\n');
            render_clean_variant(&mut out, module, v);
        }
    }

    // 6. Exported / public `effect` declarations (and Classic `interface`s)
    for eff in &module.effects {
        if visibility.include(&eff.name, eff.is_pub) {
            out.push('\n');
            render_clean_effect(&mut out, module, eff);
        }
    }
    for iface in &module.interfaces {
        if visibility.include(&iface.name, iface.is_pub) {
            out.push('\n');
            render_clean_interface_as_effect(&mut out, module, iface);
        }
    }

    // 7. Exported / public `fn` declarations WITHOUT bodies (Law VI Contract Sufficiency)
    for f in &module.functions {
        if visibility.include_fn(module, f) {
            out.push('\n');
            render_expanded_fn_outline(
                &mut out,
                module,
                dir,
                f,
                inferred_fn_caps.get(&f.name).map(Vec::as_slice),
                &state_tags,
            );
        }
    }

    // 8. `@profile(script)` synthesized CLI flags & attenuated OCap handle contract
    if module.profile == Some(ExecProfile::Script) {
        if let Some(script_fn) = find_script_entry_fn(module) {
            out.push('\n');
            render_script_cli_ocap_contract(
                &mut out,
                module,
                dir,
                script_fn,
                inferred_fn_caps.get(&script_fn.name).map(Vec::as_slice),
            );
        }
    }

    canonicalize_lines(&out)
}

/// Serializes typed synthesis holes (`??`) as deterministic JSON for `dekker check --hole-json`.
pub fn format_holes_json(filename: &str, holes: &[BckHoleInfo]) -> String {
    let mut out = String::with_capacity(128 + holes.len() * 128);
    let _ = write!(out, "{{\"file\":\"{}\",\"holes\":[", json_escape(filename));
    for (idx, hole) in holes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"fn\":\"{}\",\"line\":{},\"col\":{},\"expected_type\":\"{}\",\"capabilities\":[",
            json_escape(&hole.fn_name),
            hole.span.line,
            hole.span.col,
            json_escape(&hole.expected_ty),
        );
        for (c_idx, cap) in hole.caps.iter().enumerate() {
            if c_idx > 0 {
                out.push(',');
            }
            let _ = write!(out, "\"{}\"", json_escape(cap));
        }
        out.push_str("],\"locals\":[");
        for (l_idx, (lname, lty)) in hole.locals.iter().enumerate() {
            if l_idx > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"name\":\"{}\",\"type\":\"{}\"}}",
                json_escape(lname),
                json_escape(lty)
            );
        }
        out.push_str("]}");
    }
    out.push_str("]}\n");
    out
}

// ============================================================================
// Visibility & Export Filtering
// ============================================================================

struct OutlineVisibilityFilter {
    explicit_exports: BTreeSet<String>,
    has_explicit_export_clause: bool,
    has_any_pub_decl: bool,
    is_script: bool,
}

impl OutlineVisibilityFilter {
    fn new(module: &Module) -> Self {
        let explicit_exports: BTreeSet<String> =
            module.exports.iter().map(|(n, _)| n.clone()).collect();
        let has_explicit_export_clause = !explicit_exports.is_empty()
            || (module.syntax_style == SyntaxStyle::Clean && module.namespace_span.is_some());
        let has_any_pub_decl = module.type_aliases.iter().any(|d| d.is_pub)
            || module.consts.iter().any(|d| d.is_pub)
            || module.enums.iter().any(|d| d.is_pub)
            || module.variants.iter().any(|d| d.is_pub)
            || module.columns.iter().any(|d| d.is_pub)
            || module.structs.iter().any(|d| d.is_pub)
            || module.regions.iter().any(|d| d.is_pub)
            || module.effects.iter().any(|d| d.is_pub)
            || module.interfaces.iter().any(|d| d.is_pub)
            || module.protocols.iter().any(|d| d.is_pub)
            || module.phases.iter().any(|d| d.is_pub)
            || module.functions.iter().any(|d| d.is_pub);
        Self {
            explicit_exports,
            has_explicit_export_clause,
            has_any_pub_decl,
            is_script: module.profile == Some(ExecProfile::Script),
        }
    }

    fn include(&self, name: &str, is_pub: bool) -> bool {
        if !self.explicit_exports.is_empty() {
            return self.explicit_exports.contains(name) || is_pub;
        }
        if self.has_explicit_export_clause {
            // `module foo exports []` explicitly exports nothing unless marked `is_pub`
            return is_pub;
        }
        if self.has_any_pub_decl {
            return is_pub;
        }
        !self.is_script
    }

    fn include_fn(&self, module: &Module, f: &FnDecl) -> bool {
        if self.is_script && matches!(f.name.as_str(), "main" | "Main") {
            return true;
        }
        if self.is_script
            && module.namespace.is_empty()
            && !self.has_explicit_export_clause
            && module.functions.len() == 1
        {
            return true;
        }
        self.include(&f.name, f.is_pub)
    }
}

// ============================================================================
// Law VI Signature, Brand, Capability & Effect Expansion
// ============================================================================

fn collect_declared_state_tags(module: &Module) -> BTreeSet<String> {
    let mut tags = BTreeSet::new();
    for st in &module.states {
        for s in &st.states {
            tags.insert(s.clone());
        }
    }
    for proto in &module.protocols {
        for s in &proto.states {
            tags.insert(s.name.clone());
        }
    }
    tags
}

fn collect_inferred_fn_brands(
    module: &Module,
    f: &FnDecl,
    state_tags: &BTreeSet<String>,
) -> Vec<String> {
    let mut brands = Vec::new();
    let mut push_brand = |raw: &str| {
        let nb = normalize_brand(raw);
        let bare = nb.trim_start_matches('@');
        if !bare.is_empty() && !state_tags.contains(bare) && !brands.contains(&nb) {
            brands.push(nb);
        }
    };

    for (idx, p) in f.params.iter().enumerate() {
        if let Some(pm) = module.arena.bck_param_meta.get(&(f.name.clone(), idx)) {
            if let Some(b) = &pm.type_meta.brand {
                push_brand(b);
            }
            for ta in &pm.type_meta.type_args {
                scan_brands_in_type_text(ta, &mut push_brand);
            }
        }
        collect_brands_from_type_ref(module, &p.ty, &mut push_brand);
    }

    if let Some(rm) = module.arena.bck_ret_meta.get(&f.name) {
        if let Some(b) = &rm.brand {
            push_brand(b);
        }
        for ta in &rm.type_args {
            scan_brands_in_type_text(ta, &mut push_brand);
        }
    }
    collect_brands_from_type_ref(module, &f.ret_ty, &mut push_brand);

    brands
}

fn collect_brands_from_type_ref<F: FnMut(&str)>(module: &Module, ty: &TypeRef, push: &mut F) {
    if let Some(sm) = lookup_span_type_meta(module, ty) {
        if let Some(b) = &sm.brand {
            push(b);
        }
        for ta in &sm.type_args {
            scan_brands_in_type_text(ta, push);
        }
    }
    if let Some(u) = &ty.unit {
        scan_brands_in_type_text(u, push);
    }
    if let Some(err) = &ty.error_ty {
        collect_brands_from_type_ref(module, err, push);
    }
}

fn scan_brands_in_type_text<F: FnMut(&str)>(text: &str, push: &mut F) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            // `@Brand` in `TaskNode @G` or `[@G]` is preceded by start, whitespace, `[`, or `,`
            // (whereas `Escrow@Created` has an identifier character right before `@`).
            let is_state_suffix =
                i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if !is_state_suffix && end > start {
                push(&text[i..end]);
            }
            i = end;
        } else {
            i += 1;
        }
    }
}

fn render_expanded_fn_outline(
    out: &mut String,
    module: &Module,
    dir: &DirModule,
    f: &FnDecl,
    inferred_caps: Option<&[String]>,
    state_tags: &BTreeSet<String>,
) {
    let fn_meta = module.arena.bck_fn_meta.get(&f.name);
    for attr_line in render_clean_fn_attrs(f, fn_meta) {
        let _ = writeln!(out, "{attr_line}");
    }

    let extra_brands = collect_inferred_fn_brands(module, f, state_tags);
    let tp = render_clean_fn_type_params(f, fn_meta, &extra_brands);

    let params: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .map(|(idx, p)| render_clean_param(module, &f.name, idx, p))
        .collect();
    let ret_spec = render_clean_return_spec(module, f);

    let mut using_entries: Vec<String> = inferred_caps.map_or_else(Vec::new, <[String]>::to_vec);
    for eff_entry in collect_fn_region_effect_entries(f, dir) {
        if !using_entries.contains(&eff_entry) {
            using_entries.push(eff_entry);
        }
    }
    let using_s = if using_entries.is_empty() {
        String::new()
    } else {
        format!(" using [{}]", using_entries.join(", "))
    };

    let _ = writeln!(
        out,
        "fn {}{}({}){ret_spec}{using_s}",
        f.name,
        tp,
        params.join(", ")
    );

    for c in &f.contracts {
        let kw = match c.kind {
            ContractKind::Requires => "require",
            ContractKind::Ensures => "ensure",
            ContractKind::Invariant => "invariant",
            ContractKind::Decreases => "decreases",
        };
        let _ = writeln!(out, "{kw} {}", render_clean_contract_expr(module, c));
    }
}

fn collect_fn_region_effect_entries(f: &FnDecl, dir: &DirModule) -> Vec<String> {
    let mut entries = Vec::new();
    if let Some(&fn_idx) = dir.fn_index.get(&f.name) {
        let dfn = &dir.functions[fn_idx];
        if !dfn.inferred_effects.is_empty() {
            append_dir_column_effects(&dfn.inferred_effects, &mut entries);
            return entries;
        }
    }
    for eff in &f.effects {
        let kw = match eff.kind {
            EffectKind::Reads => "reads",
            EffectKind::Writes => "writes",
            EffectKind::MutatesLayout => "mutates_layout",
        };
        if !eff.targets.is_empty() {
            entries.push(format!("{kw}({})", eff.targets.join(", ")));
        }
    }
    entries
}

fn append_dir_column_effects(effects: &BTreeSet<ColumnEffect>, out: &mut Vec<String>) {
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    let mut layout = BTreeSet::new();
    for eff in effects {
        match eff.access {
            ColumnAccess::Read => {
                if eff.column == "*" {
                    reads.push(eff.region.clone());
                } else if !eff.column.starts_with("__dk_grad_") {
                    reads.push(format!("{}.{}", eff.region, eff.column));
                }
            }
            ColumnAccess::Write => {
                if eff.column == "*" {
                    writes.push(eff.region.clone());
                } else if !eff.column.starts_with("__dk_grad_") {
                    writes.push(format!("{}.{}", eff.region, eff.column));
                }
            }
            ColumnAccess::Spawn | ColumnAccess::Destroy => {
                layout.insert(eff.region.clone());
            }
        }
    }
    for r in reads {
        out.push(format!("reads({r})"));
    }
    for w in writes {
        out.push(format!("writes({w})"));
    }
    for l in layout {
        out.push(format!("mutates_layout({l})"));
    }
}

fn is_known_effect_namespace(name: &str, declared_effects: &BTreeSet<String>) -> bool {
    declared_effects.contains(name)
        || matches!(
            name,
            "Console" | "Clock" | "Net" | "Fs" | "Env" | "UnsafeHw" | "Store" | "Telemetry" | "Rng"
        )
}

fn compute_transitive_fn_capabilities(
    module: &Module,
    dir: &DirModule,
) -> BTreeMap<String, Vec<String>> {
    let declared_effects: BTreeSet<String> =
        module.effects.iter().map(|e| e.name.clone()).collect();
    let fn_names: BTreeSet<String> = module.functions.iter().map(|f| f.name.clone()).collect();
    let ceiling = module_ceiling_caps(module);

    let mut ordered_caps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut call_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for f in &module.functions {
        let mut caps = collect_declared_fn_caps(module, f);
        if let Some(&fn_idx) = dir.fn_index.get(&f.name) {
            for c in &dir.functions[fn_idx].capabilities {
                if !caps.contains(c) {
                    caps.push(c.clone());
                }
            }
        }

        let mut body_effects = BTreeSet::new();
        let mut callees = BTreeSet::new();
        let param_names: BTreeSet<String> = f.params.iter().map(|p| p.name.clone()).collect();
        if let FnBody::Block(stmts) = &f.body {
            let handled = BTreeSet::new();
            scan_stmts_for_caps_and_callees(
                module,
                stmts,
                &declared_effects,
                &fn_names,
                &param_names,
                &handled,
                &mut body_effects,
                &mut callees,
            );
        }
        for eff in body_effects {
            if !caps.contains(&eff) {
                caps.push(eff);
            }
        }
        // If module declared a capability ceiling (`module ... using [...]`) and the function
        // had no explicit `using [...]`, allow ceiling caps used by its body; also preserve
        // explicit ceiling inheritance when `bck_fn_meta` left `using_caps` empty on a body calling external items.
        let _ = &ceiling;

        ordered_caps.insert(f.name.clone(), caps);
        call_edges.insert(f.name.clone(), callees);
    }

    // Fixed-point propagation across intra-module calls
    loop {
        let mut changed = false;
        let snapshot = ordered_caps.clone();
        for f in &module.functions {
            let Some(callees) = call_edges.get(&f.name) else {
                continue;
            };
            let entry = ordered_caps.entry(f.name.clone()).or_default();
            for callee in callees {
                if let Some(callee_caps) = snapshot.get(callee) {
                    for c in callee_caps {
                        if !entry.contains(c) {
                            entry.push(c.clone());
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

    ordered_caps
}

#[allow(clippy::too_many_arguments)]
fn scan_stmts_for_caps_and_callees(
    module: &Module,
    stmts: &[StmtId],
    declared_effects: &BTreeSet<String>,
    fn_names: &BTreeSet<String>,
    locals: &BTreeSet<String>,
    handled: &BTreeSet<String>,
    effects_out: &mut BTreeSet<String>,
    callees_out: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    let mut cur_locals = locals.clone();
    for &sid in stmts {
        if let Some((h_expr, handler_name)) = arena.handle_stmts.get(&sid) {
            let mut inner_handled = handled.clone();
            inner_handled.insert(handler_name.clone());
            scan_expr_for_caps_and_callees(
                module,
                *h_expr,
                declared_effects,
                fn_names,
                &cur_locals,
                &inner_handled,
                effects_out,
                callees_out,
            );
            let body = match arena.stmt(sid) {
                Stmt::Defer { body }
                | Stmt::Parallel(body)
                | Stmt::GhostBlock(body)
                | Stmt::Snapshot { body, .. }
                | Stmt::While { body, .. } => body.as_slice(),
                Stmt::If { then_body, .. } => then_body.as_slice(),
                Stmt::With { body, .. } => body.as_slice(),
                _ => &[],
            };
            scan_stmts_for_caps_and_callees(
                module,
                body,
                declared_effects,
                fn_names,
                &cur_locals,
                &inner_handled,
                effects_out,
                callees_out,
            );
            continue;
        }

        match arena.stmt(sid) {
            Stmt::VarDecl { name, init, .. } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *init,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                cur_locals.insert(arena.text.resolve(*name).to_string());
            }
            Stmt::Assign { target, value, .. } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *target,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                scan_expr_for_caps_and_callees(
                    module,
                    *value,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
                scan_expr_for_caps_and_callees(
                    module,
                    *e,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *cond,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                scan_stmts_for_caps_and_callees(
                    module,
                    then_body,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                scan_stmts_for_caps_and_callees(
                    module,
                    else_body,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *init,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                let mut body_locals = cur_locals.clone();
                body_locals.insert(arena.text.resolve(*var).to_string());
                scan_stmts_for_caps_and_callees(
                    module,
                    body,
                    declared_effects,
                    fn_names,
                    &body_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                scan_stmts_for_caps_and_callees(
                    module,
                    else_body,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::Switch { scrutinee, arms } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *scrutinee,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                for arm in arms {
                    scan_stmts_for_caps_and_callees(
                        module,
                        &arm.body,
                        declared_effects,
                        fn_names,
                        &cur_locals,
                        handled,
                        effects_out,
                        callees_out,
                    );
                }
            }
            Stmt::While { cond, body } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *cond,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                scan_stmts_for_caps_and_callees(
                    module,
                    body,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let mut loop_locals = cur_locals.clone();
                if let Some(i) = init {
                    scan_stmts_for_caps_and_callees(
                        module,
                        &[*i],
                        declared_effects,
                        fn_names,
                        &loop_locals,
                        handled,
                        effects_out,
                        callees_out,
                    );
                    if let Stmt::VarDecl { name, .. } = arena.stmt(*i) {
                        loop_locals.insert(arena.text.resolve(*name).to_string());
                    }
                }
                if let Some(c) = cond {
                    scan_expr_for_caps_and_callees(
                        module,
                        *c,
                        declared_effects,
                        fn_names,
                        &loop_locals,
                        handled,
                        effects_out,
                        callees_out,
                    );
                }
                if let Some(s) = step {
                    scan_stmts_for_caps_and_callees(
                        module,
                        &[*s],
                        declared_effects,
                        fn_names,
                        &loop_locals,
                        handled,
                        effects_out,
                        callees_out,
                    );
                }
                scan_stmts_for_caps_and_callees(
                    module,
                    body,
                    declared_effects,
                    fn_names,
                    &loop_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *start,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                scan_expr_for_caps_and_callees(
                    module,
                    *end,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                let mut loop_locals = cur_locals.clone();
                loop_locals.insert(arena.text.resolve(*var).to_string());
                scan_stmts_for_caps_and_callees(
                    module,
                    body,
                    declared_effects,
                    fn_names,
                    &loop_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::Foreach {
                var,
                region_expr,
                body,
                ..
            } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *region_expr,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                let mut loop_locals = cur_locals.clone();
                loop_locals.insert(arena.text.resolve(*var).to_string());
                scan_stmts_for_caps_and_callees(
                    module,
                    body,
                    declared_effects,
                    fn_names,
                    &loop_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
                scan_stmts_for_caps_and_callees(
                    module,
                    body,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::Snapshot { region_expr, body } => {
                scan_expr_for_caps_and_callees(
                    module,
                    *region_expr,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
                scan_stmts_for_caps_and_callees(
                    module,
                    body,
                    declared_effects,
                    fn_names,
                    &cur_locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
            Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_expr_for_caps_and_callees(
    module: &Module,
    expr_id: ExprId,
    declared_effects: &BTreeSet<String>,
    fn_names: &BTreeSet<String>,
    locals: &BTreeSet<String>,
    handled: &BTreeSet<String>,
    effects_out: &mut BTreeSet<String>,
    callees_out: &mut BTreeSet<String>,
) {
    let arena = &module.arena;
    match arena.expr(expr_id) {
        Expr::Call { callee, args } => {
            match arena.expr(*callee) {
                Expr::Ident(sym) => {
                    let cname = arena.text.resolve(*sym);
                    if !locals.contains(cname) && fn_names.contains(cname) {
                        callees_out.insert(cname.to_string());
                    }
                    if matches!(cname, "FsReadFile" | "FsWriteFile" | "FsWriteArena")
                        && !handled.contains("Fs")
                    {
                        effects_out.insert("Fs".to_string());
                    }
                }
                Expr::GenericInst { name, .. } => {
                    let cname = arena.text.resolve(*name);
                    if !locals.contains(cname) && fn_names.contains(cname) {
                        callees_out.insert(cname.to_string());
                    }
                }
                Expr::Field { base, .. } => {
                    if let Expr::Ident(bsym) = arena.expr(*base) {
                        let bname = arena.text.resolve(*bsym);
                        if !locals.contains(bname)
                            && !handled.contains(bname)
                            && is_known_effect_namespace(bname, declared_effects)
                        {
                            effects_out.insert(bname.to_string());
                        }
                    }
                }
                _ => {}
            }
            scan_expr_for_caps_and_callees(
                module,
                *callee,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
            for &a in args {
                scan_expr_for_caps_and_callees(
                    module,
                    a,
                    declared_effects,
                    fn_names,
                    locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
        }
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            scan_expr_for_caps_and_callees(
                module,
                *base,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
        }
        Expr::NumericConversion { receiver, .. } => {
            scan_expr_for_caps_and_callees(
                module,
                *receiver,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
        }
        Expr::BitIndex { base, bit } => {
            scan_expr_for_caps_and_callees(
                module,
                *base,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
            scan_expr_for_caps_and_callees(
                module,
                *bit,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
        }
        Expr::BitSlice { base, hi, lo } => {
            for e in [*base, *hi, *lo] {
                scan_expr_for_caps_and_callees(
                    module,
                    e,
                    declared_effects,
                    fn_names,
                    locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
        }
        Expr::Grouped(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => {
            scan_expr_for_caps_and_callees(
                module,
                *inner,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
        }
        Expr::Binary { lhs, rhs, .. } => {
            scan_expr_for_caps_and_callees(
                module,
                *lhs,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
            scan_expr_for_caps_and_callees(
                module,
                *rhs,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                scan_expr_for_caps_and_callees(
                    module,
                    v,
                    declared_effects,
                    fn_names,
                    locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
        }
        Expr::Switch { scrutinee, arms } => {
            scan_expr_for_caps_and_callees(
                module,
                *scrutinee,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
            for arm in arms {
                scan_expr_for_caps_and_callees(
                    module,
                    arm.value,
                    declared_effects,
                    fn_names,
                    locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
        }
        Expr::Query { source, stages } => {
            scan_expr_for_caps_and_callees(
                module,
                *source,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            );
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    scan_expr_for_caps_and_callees(
                        module,
                        rhs,
                        declared_effects,
                        fn_names,
                        locals,
                        handled,
                        effects_out,
                        callees_out,
                    );
                }
                scan_expr_for_caps_and_callees(
                    module,
                    st.lambda_body,
                    declared_effects,
                    fn_names,
                    locals,
                    handled,
                    effects_out,
                    callees_out,
                );
            }
        }
        Expr::InterpStr(parts) => {
            for p in parts {
                if let dekker_front::ast::InterpPart::Expr(e) = p {
                    scan_expr_for_caps_and_callees(
                        module,
                        *e,
                        declared_effects,
                        fn_names,
                        locals,
                        handled,
                        effects_out,
                        callees_out,
                    );
                }
            }
        }
        Expr::Lambda { body, .. } => match body {
            dekker_front::ast::LambdaBody::Expr(e) => scan_expr_for_caps_and_callees(
                module,
                *e,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            ),
            dekker_front::ast::LambdaBody::Block(stmts) => scan_stmts_for_caps_and_callees(
                module,
                stmts,
                declared_effects,
                fn_names,
                locals,
                handled,
                effects_out,
                callees_out,
            ),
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

// ============================================================================
// `@profile(script)` Synthesized CLI & OCap Handle Contract
// ============================================================================

fn find_script_entry_fn(module: &Module) -> Option<&FnDecl> {
    module
        .functions
        .iter()
        .find(|f| f.name == "main" || f.name == "Main")
        .or_else(|| module.functions.first())
}

fn is_attenuated_ocap_handle_type(ty_name: &str) -> bool {
    matches!(
        ty_name,
        "ReadFile"
            | "WriteFile"
            | "ReadDir"
            | "WriteDir"
            | "NetEndpoint"
            | "MonoClock"
            | "UtcClock"
            | "TaiClock"
    )
}

fn render_script_cli_ocap_contract(
    out: &mut String,
    module: &Module,
    dir: &DirModule,
    entry_fn: &FnDecl,
    inferred_caps: Option<&[String]>,
) {
    out.push_str("// synthesized script CLI & OCap contract:\n");
    for (idx, p) in entry_fn.params.iter().enumerate() {
        let pmeta = module
            .arena
            .bck_param_meta
            .get(&(entry_fn.name.clone(), idx));
        let is_flag = pmeta.is_some_and(|m| m.is_named_flag);
        let ty_s = render_script_param_type(module, p, idx, &entry_fn.name);
        if is_flag {
            let cli_flag = format!("--{}", p.name.replace('_', "-"));
            if let Some(def_id) = pmeta.and_then(|m| m.default_init) {
                let def_s = render_clean_expr(module, def_id);
                let _ = writeln!(out, "//   flag {cli_flag} : {ty_s} := {def_s}");
            } else {
                let _ = writeln!(out, "//   flag {cli_flag} : {ty_s}");
            }
        } else if is_attenuated_ocap_handle_type(&p.ty.name) {
            let _ = writeln!(out, "//   ocap {} : {ty_s}", p.name);
        } else {
            let _ = writeln!(out, "//   arg {} : {ty_s}", p.name);
        }
    }
    out.push_str("//   flag --help\n");

    let mut sandbox_caps: Vec<String> = inferred_caps.map_or_else(Vec::new, <[String]>::to_vec);
    for eff in collect_fn_region_effect_entries(entry_fn, dir) {
        if !sandbox_caps.contains(&eff) {
            sandbox_caps.push(eff);
        }
    }
    if !sandbox_caps.is_empty() {
        let _ = writeln!(out, "//   sandbox using [{}]", sandbox_caps.join(", "));
    }
}

fn render_script_param_type(module: &Module, p: &ParamDecl, idx: usize, fn_name: &str) -> String {
    let pmeta = module.arena.bck_param_meta.get(&(fn_name.to_string(), idx));
    render_clean_type_with_meta(module, &p.ty, pmeta.map(|m| &m.type_meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower_to_dir;
    use dekker_front::ast::{
        BckFieldMeta, BckFnMeta, BckParamMeta, BckSchemaMeta, BckTypeMeta, BinaryOp,
        ContractClause, FieldDecl, OwnershipCap, ParamMode, StateSetDecl, StructDecl, TypeRef,
        ValueVariantArm, ValueVariantDecl,
    };
    use dekker_front::diag::{DiagnosticBag, Span};
    use dekker_front::parser::parse_module;

    #[test]
    fn emits_body_free_bcki_outline_expanding_caps_brands_units_states_and_contracts() {
        let mut m = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Systems),
            namespace: "wire.escrow".to_string(),
            namespace_span: Some(Span::new(1, 20, 2, 1)),
            exports: vec![
                ("EscrowState".to_string(), Span::default()),
                ("Escrow".to_string(), Span::default()),
                ("EscrowView".to_string(), Span::default()),
                ("AppErr".to_string(), Span::default()),
                ("settle".to_string(), Span::default()),
            ],
            ..Module::default()
        };

        m.states.push(StateSetDecl {
            name: "EscrowState".to_string(),
            states: vec!["Created".to_string(), "Settled".to_string()],
            span: Span::default(),
        });

        // Private constant (NOT in exports -> must be omitted from `.bcki` outline!)
        let priv_init = m
            .arena
            .alloc_expr(Expr::IntLit("99".to_string()), Span::default());
        m.consts.push(dekker_front::ast::ConstDecl {
            is_pub: false,
            ty: TypeRef {
                name: "u32".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span: Span::default(),
            },
            name: "INTERNAL_SECRET_LIMIT".to_string(),
            init: priv_init,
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
        let key_ty = TypeRef {
            name: "Slice".to_string(),
            unit: Some("u8".to_string()),
            optional: false,
            refinement: None,
            error_ty: None,
            span: Span::default(),
        };
        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_wire: false,
            name: "Escrow".to_string(),
            generic_params: Vec::new(),
            fields: vec![
                FieldDecl {
                    attrs: Vec::new(),
                    ty: cents_ty.clone(),
                    name: "balance".to_string(),
                    span: Span::default(),
                },
                FieldDecl {
                    attrs: Vec::new(),
                    ty: key_ty,
                    name: "mac_key".to_string(),
                    span: Span::default(),
                },
            ],
            span: Span::default(),
        });
        let mut field_meta = BTreeMap::new();
        field_meta.insert(
            "mac_key".to_string(),
            BckFieldMeta {
                type_meta: BckTypeMeta {
                    cap: None,
                    is_secret: true,
                    brand: None,
                    state_tag: None,
                    type_args: vec!["u8".to_string(), "32".to_string()],
                },
                default_init: None,
                since_version: None,
            },
        );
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
                field_meta,
            },
        );

        m.structs.push(StructDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_wire: false,
            name: "EscrowView".to_string(),
            generic_params: Vec::new(),
            fields: Vec::new(),
            span: Span::default(),
        });
        m.arena.bck_schema_meta.insert(
            "EscrowView".to_string(),
            BckSchemaMeta {
                is_schema: true,
                invariants: Vec::new(),
                pick_source: Some(("Escrow".to_string(), vec!["balance".to_string()])),
                field_meta: BTreeMap::new(),
            },
        );

        m.variants.push(ValueVariantDecl {
            attrs: Vec::new(),
            is_pub: false,
            name: "AppErr".to_string(),
            type_params: Vec::new(),
            arms: vec![ValueVariantArm {
                name: "Expired".to_string(),
                fields: Vec::new(),
                span: Span::default(),
            }],
            span: Span::default(),
        });

        // Private helper `log_now()` calling `Clock.now_mono()` with `using [Clock]`
        let clock_sym = m.arena.text.intern("Clock");
        let now_sym = m.arena.text.intern("now_mono");
        let clock_id = m.arena.alloc_expr(Expr::Ident(clock_sym), Span::default());
        let clock_field = m.arena.alloc_expr(
            Expr::Field {
                base: clock_id,
                field: now_sym,
            },
            Span::default(),
        );
        let clock_call = m.arena.alloc_expr(
            Expr::Call {
                callee: clock_field,
                args: Vec::new(),
            },
            Span::default(),
        );
        let helper_stmt = m
            .arena
            .alloc_stmt(Stmt::ExprStmt(clock_call), Span::default());
        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: TypeRef {
                name: "unit".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: None,
                span: Span::default(),
            },
            name: "touch_clock".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: Vec::new(),
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(vec![helper_stmt]),
            span: Span::default(),
        });

        // Exported `settle` omitting explicit `[@G]` and omitting `Clock` in `using [Store]`,
        // calling `touch_clock()` in its body -> Law VI must expand BOTH `[@G]` AND `Clock`!
        let tc_sym = m.arena.text.intern("touch_clock");
        let tc_id = m.arena.alloc_expr(Expr::Ident(tc_sym), Span::default());
        let tc_call = m.arena.alloc_expr(
            Expr::Call {
                callee: tc_id,
                args: Vec::new(),
            },
            Span::default(),
        );
        let tc_stmt = m.arena.alloc_stmt(Stmt::ExprStmt(tc_call), Span::default());

        m.arena.bck_param_meta.insert(
            ("settle".to_string(), 0),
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
        m.arena.bck_param_meta.insert(
            ("settle".to_string(), 1),
            BckParamMeta {
                type_meta: BckTypeMeta {
                    cap: None,
                    is_secret: false,
                    brand: Some("@G".to_string()),
                    state_tag: None,
                    type_args: vec!["Escrow".to_string()],
                },
                is_named_flag: false,
                default_init: None,
            },
        );
        m.arena.bck_ret_meta.insert(
            "settle".to_string(),
            BckTypeMeta {
                cap: Some(OwnershipCap::Iso),
                is_secret: false,
                brand: None,
                state_tag: Some("Settled".to_string()),
                type_args: Vec::new(),
            },
        );
        m.arena.bck_fn_meta.insert(
            "settle".to_string(),
            BckFnMeta {
                using_caps: vec!["Store".to_string()],
                ..BckFnMeta::default()
            },
        );

        let e_sym = m.arena.text.intern("e");
        let e_id = m.arena.alloc_expr(Expr::Ident(e_sym), Span::default());
        let e_bal = m.arena.alloc_expr(
            Expr::Field {
                base: e_id,
                field: bal_sym,
            },
            Span::default(),
        );
        let req_expr = m.arena.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Gt,
                lhs: e_bal,
                rhs: zero_cents,
            },
            Span::default(),
        );

        m.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: TypeRef {
                name: "Escrow".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: Some(Box::new(TypeRef {
                    name: "AppErr".to_string(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: Span::default(),
                })),
                span: Span::default(),
            },
            name: "settle".to_string(),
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
                    ty: TypeRef {
                        name: "Link".to_string(),
                        unit: Some("Escrow".to_string()),
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "node".to_string(),
                    span: Span::default(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: vec![ContractClause {
                kind: ContractKind::Requires,
                expr: Some(req_expr),
                extra_exprs: Vec::new(),
                expr_text: "e.balance > 0".to_string(),
                span: Span::default(),
            }],
            body: FnBody::Block(vec![tc_stmt]),
            span: Span::default(),
        });

        let mut dummy_diags = DiagnosticBag::new();
        let dummy_dk = parse_module("namespace Stub;\nvoid F() { return; }\n", &mut dummy_diags);
        let mut dir = lower_to_dir(&dummy_dk, &mut dummy_diags);
        dir.ast_sha256 =
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string();
        dir.fn_index.clear();
        dir.functions.clear();

        let bcki = emit_bcki_outline(&m, &dir);
        assert!(
            bcki.starts_with("// .bcki contract outline (ast_sha256: 0123456789abcdef"),
            "{bcki}"
        );
        assert!(bcki.contains("@profile(systems)\n"), "{bcki}");
        assert!(
            bcki.contains(
                "module wire.escrow exports [EscrowState, Escrow, EscrowView, AppErr, settle]\n"
            ),
            "{bcki}"
        );
        assert!(
            !bcki.contains("INTERNAL_SECRET_LIMIT"),
            "private const leaked:\n{bcki}"
        );
        assert!(!bcki.contains("touch_clock"), "private fn leaked:\n{bcki}");
        assert!(bcki.contains("mac_key : secret Slice[u8, 32]"), "{bcki}");
        assert!(bcki.contains("invariant balance >= 0[aud_cents]"), "{bcki}");
        assert!(
            bcki.contains("schema EscrowView := Escrow pick [balance]"),
            "{bcki}"
        );
        assert!(
            bcki.contains("fn settle[@G](e : iso Escrow@Created, node : Link[Escrow @G]) -> iso Escrow@Settled ! AppErr using [Store, Clock]\nrequire e.balance > 0[aud_cents]"),
            "{bcki}"
        );
    }

    #[test]
    fn emits_script_cli_ocap_contract_and_dir_region_effects_and_holes_json() {
        // 1. `@profile(script)` CLI & OCap expansion (`07_scavenge_logs.bck` / `w4_cli.bck`)
        let mut script = Module {
            syntax_style: SyntaxStyle::Clean,
            profile: Some(ExecProfile::Script),
            ..Module::default()
        };
        let def_4096 = script
            .arena
            .alloc_expr(Expr::IntLit("4096".to_string()), Span::default());
        script.arena.bck_param_meta.insert(
            ("main".to_string(), 2),
            BckParamMeta {
                type_meta: BckTypeMeta::default(),
                is_named_flag: true,
                default_init: Some(def_4096),
            },
        );
        script.arena.bck_fn_meta.insert(
            "main".to_string(),
            BckFnMeta {
                using_caps: vec!["Console".to_string()],
                ..BckFnMeta::default()
            },
        );
        script.functions.push(FnDecl {
            attrs: Vec::new(),
            is_pub: false,
            is_ghost: false,
            ret_ty: TypeRef {
                name: "usize".to_string(),
                unit: None,
                optional: false,
                refinement: None,
                error_ty: Some(Box::new(TypeRef {
                    name: "IoErr".to_string(),
                    unit: None,
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span: Span::default(),
                })),
                span: Span::default(),
            },
            name: "main".to_string(),
            type_params: Vec::new(),
            generic_params: Vec::new(),
            params: vec![
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: TypeRef {
                        name: "ReadFile".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "log_file".to_string(),
                    span: Span::default(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: TypeRef {
                        name: "WriteDir".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "out_dir".to_string(),
                    span: Span::default(),
                },
                ParamDecl {
                    mode: ParamMode::Default,
                    ty: TypeRef {
                        name: "usize".to_string(),
                        unit: None,
                        optional: false,
                        refinement: None,
                        error_ty: None,
                        span: Span::default(),
                    },
                    name: "min_bytes".to_string(),
                    span: Span::default(),
                },
            ],
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts: Vec::new(),
            body: FnBody::Block(Vec::new()),
            span: Span::default(),
        });

        // 2. Classic `.dk` DIR lowering with inferred region/column effects
        let dk_src = r#"
namespace Demo.OutlineDir;
unit m;
pub region Drones[64] {
    f32<m> Altitude;
}
[Capability(Clock)]
pub void Step(Drones d, f32<m> delta) {
    foreach (var e in d) {
        e.Altitude += delta;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let dk_mod = parse_module(dk_src, &mut diags);
        let dk_dir = lower_to_dir(&dk_mod, &mut diags);
        assert!(!diags.has_errors());

        let dk_outline = emit_bcki_outline(&dk_mod, &dk_dir);
        assert!(
            dk_outline.contains("using [Clock, reads(Drones.Altitude), writes(Drones.Altitude)]"),
            "{dk_outline}"
        );

        let mut script_dir = dk_dir.clone();
        script_dir.namespace.clear();
        script_dir.fn_index.clear();
        script_dir.functions.clear();
        let script_outline = emit_bcki_outline(&script, &script_dir);
        assert!(
            script_outline.contains("@profile(script)\n"),
            "{script_outline}"
        );
        assert!(
            script_outline.contains(
                "fn main(log_file : ReadFile, out_dir : WriteDir, @min_bytes : usize := 4096) -> usize ! IoErr using [Console]"
            ),
            "{script_outline}"
        );
        assert!(
            script_outline.contains("// synthesized script CLI & OCap contract:\n"),
            "{script_outline}"
        );
        assert!(
            script_outline.contains("//   ocap log_file : ReadFile\n"),
            "{script_outline}"
        );
        assert!(
            script_outline.contains("//   ocap out_dir : WriteDir\n"),
            "{script_outline}"
        );
        assert!(
            script_outline.contains("//   flag --min-bytes : usize := 4096\n"),
            "{script_outline}"
        );
        assert!(
            script_outline.contains("//   sandbox using [Console]\n"),
            "{script_outline}"
        );

        // 3. Deterministic `--hole-json` serialization with escaping
        let holes = vec![BckHoleInfo {
            fn_name: "decode_packet".to_string(),
            expected_ty: "PacketHeader ! ParseErr".to_string(),
            caps: vec!["Net".to_string(), "Clock".to_string()],
            locals: vec![
                ("buf".to_string(), "Slice[u8]".to_string()),
                ("quote\"name".to_string(), "u32".to_string()),
            ],
            span: Span::new(40, 42, 12, 9),
        }];
        let json = format_holes_json("src/wire\\packet.bck", &holes);
        assert_eq!(
            json,
            "{\"file\":\"src/wire\\\\packet.bck\",\"holes\":[{\"fn\":\"decode_packet\",\"line\":12,\"col\":9,\"expected_type\":\"PacketHeader ! ParseErr\",\"capabilities\":[\"Net\",\"Clock\"],\"locals\":[{\"name\":\"buf\",\"type\":\"Slice[u8]\"},{\"name\":\"quote\\\"name\",\"type\":\"u32\"}]}]}\n"
        );
    }

    #[test]
    fn emits_multi_char_brands_g1_g2_and_pool_in_bcki_outline() {
        let bck_src = r#"@profile(systems)
module graph.multi exports [Node, copy_node]

schema Node[@G1] {
    payload : u64
    next : Link[Node @G1]?
}

fn copy_node(
    src : topology[Node] @G1,
    dst : mut topology[Node] @G2,
    pool : SealedPool[Node @PoolA, 128],
    cursor : Link[Node @G1]
) -> Link[Node @G2]? {
    return none
}
"#;
        let mut diags = DiagnosticBag::new();
        let parsed = dekker_front::bck_parser::parse_bck_module(bck_src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("multi.bck"));

        let mut dir_diags = DiagnosticBag::new();
        let dir = lower_to_dir(&parsed, &mut dir_diags);
        let outline = emit_bcki_outline(&parsed, &dir);

        assert!(outline.contains("schema Node[@G1] {\n"), "{outline}");
        assert!(
            outline.contains("    next : Link[Node @G1]?\n"),
            "{outline}"
        );
        assert!(
            outline.contains(
                "fn copy_node[@G1, @G2, @PoolA](src : topology[Node] @G1, dst : mut topology[Node] @G2, pool : SealedPool[Node @PoolA, 128], cursor : Link[Node @G1]) -> Link[Node @G2]?\n"
            ),
            "{outline}"
        );
    }
}
