//! Expanded `.vdi` Contract Outliner (`emit_vdi_outline`) for Verid.
//!
//! Emits body-free module interfaces printing normalized Abelian units, policies,
//! records/wires/sums, expanded SoA tables, algebraic effects, typestate protocols,
//! and full inferred + declared `with [...]` capabilities and `requires`/`ensures` contracts.

use crate::checker::SemaReport;
use verid_front::ast::{
    ContractClause, ImportTarget, Module, StateKind, TableFlavor, TopDecl, TypeBody,
};

#[must_use]
pub fn emit_vdi_outline(module: &Module, report: &SemaReport) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("// Verid Expanded Contract Outline (.vdi) — {}", report.module_name));
    lines.push(format!("module {}", report.module_name));

    // Module policy summary
    let mut pol_items = Vec::new();
    if let Some(d) = report.policy.deterministic {
        pol_items.push(format!(".deterministic := {d}"));
    }
    if let Some(h) = report.policy.dynamic_heap {
        pol_items.push(format!(".dynamic_heap := {h}"));
    }
    if let Some(ms) = report.policy.max_stack {
        pol_items.push(format!(".max_stack := {ms}"));
    }
    if !report.policy.forbid.is_empty() {
        let fb: Vec<String> = report.policy.forbid.iter().cloned().collect();
        pol_items.push(format!(".forbid := [{}]", fb.join(", ")));
    }
    if !pol_items.is_empty() {
        lines.push(format!("policy [{}]", pol_items.join(", ")));
    }

    // Imports
    for imp in &module.imports {
        let base = imp.path.join(".");
        let line = match &imp.target {
            ImportTarget::Module => format!("import {base}"),
            ImportTarget::Alias(a) => format!("import {base} as {a}"),
            ImportTarget::Group(g) => format!("import {base}.{{{}}}", g.join(", ")),
        };
        lines.push(line);
    }

    // Top-level declarations in deterministic source order with expanded semantics
    for decl in &module.decls {
        match decl {
            TopDecl::Unit(u) => {
                let vis = if u.is_pub { "pub " } else { "" };
                if let Some(uvec) = report.units.get(&u.name) {
                    if u.def.is_some() {
                        lines.push(format!(
                            "{vis}unit {} := {}",
                            u.name,
                            uvec.display_canonical()
                        ));
                    } else {
                        lines.push(format!("{vis}unit {}", u.name));
                    }
                }
            }
            TopDecl::Const(c) => {
                let vis = if c.is_pub { "pub " } else { "" };
                let ty_s = report
                    .constants
                    .get(&c.name)
                    .map_or_else(|| c.ty.to_string(), |qt| qt.display_canonical());
                lines.push(format!("{vis}const {}: {ty_s}", c.name));
            }
            TopDecl::Type(td) => {
                let vis = if td.is_pub { "pub " } else { "" };
                let tparams = if td.type_params.is_empty() {
                    String::new()
                } else {
                    format!("[{}]", td.type_params.join(", "))
                };
                match &td.body {
                    TypeBody::Alias(te) => {
                        lines.push(format!("{vis}type {}{tparams} := {te}", td.name));
                    }
                    TypeBody::Record(_) => {
                        if let Some(rec) = report.records.get(&td.name) {
                            let fs: Vec<String> = rec
                                .field_order
                                .iter()
                                .filter_map(|fnm| {
                                    rec.fields
                                        .get(fnm)
                                        .map(|qt| format!("{fnm}: {}", qt.display_canonical()))
                                })
                                .collect();
                            lines.push(format!(
                                "{vis}type {}{tparams} record {{ {} }}",
                                td.name,
                                fs.join(", ")
                            ));
                        }
                    }
                    TypeBody::Wire { attrs, .. } => {
                        if let Some(rec) = report.records.get(&td.name) {
                            let fs: Vec<String> = rec
                                .field_order
                                .iter()
                                .filter_map(|fnm| {
                                    rec.fields
                                        .get(fnm)
                                        .map(|qt| format!("{fnm}: {}", qt.display_canonical()))
                                })
                                .collect();
                            lines.push(format!(
                                "{vis}type {}{tparams} wire({}) {{ {} }}",
                                td.name,
                                attrs.join(", "),
                                fs.join(", ")
                            ));
                        }
                    }
                    TypeBody::Sum(variants) => {
                        let vs: Vec<String> = variants
                            .iter()
                            .map(|v| {
                                if v.payload.is_empty() {
                                    v.name.clone()
                                } else {
                                    let ps: Vec<String> =
                                        v.payload.iter().map(ToString::to_string).collect();
                                    format!("{}({})", v.name, ps.join(", "))
                                }
                            })
                            .collect();
                        lines.push(format!(
                            "{vis}type {}{tparams} sum {{ {} }}",
                            td.name,
                            vs.join(", ")
                        ));
                    }
                }
            }
            TopDecl::Table(tbl) => {
                let vis = if tbl.is_pub { "pub " } else { "" };
                let head = match &tbl.flavor {
                    TableFlavor::Columns => format!("{vis}table {} columns", tbl.name),
                    TableFlavor::Sized { capacity, props } => {
                        if props.is_empty() {
                            format!("{vis}table {}[{capacity}]", tbl.name)
                        } else {
                            let ps: Vec<String> = props.iter().map(ToString::to_string).collect();
                            format!("{vis}table {}[{capacity}] with [{}]", tbl.name, ps.join(", "))
                        }
                    }
                };
                if let Some(ts) = report.tables.get(&tbl.name) {
                    let cols: Vec<String> = ts
                        .column_order
                        .iter()
                        .filter_map(|cn| {
                            ts.columns
                                .get(cn)
                                .map(|qt| format!("{cn}: {}", qt.display_canonical()))
                        })
                        .collect();
                    lines.push(format!("{head} {{ {} }}", cols.join(", ")));
                }
            }
            TopDecl::Effect(eff) => {
                let vis = if eff.is_pub { "pub " } else { "" };
                lines.push(format!("{vis}effect {} {{", eff.name));
                for op in &eff.ops {
                    let ps: Vec<String> = op
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, p.ty))
                        .collect();
                    let ret_s = op
                        .ret
                        .as_ref()
                        .map_or_else(String::new, |r| format!(" -> {r}"));
                    lines.push(format!("    fn {}({}){ret_s}", op.name, ps.join(", ")));
                }
                lines.push("}".to_owned());
            }
            TopDecl::Protocol(proto) => {
                let vis = if proto.is_pub { "pub " } else { "" };
                lines.push(format!("{vis}protocol {} {{", proto.name));
                for st in &proto.states {
                    let kw = match st.kind {
                        StateKind::Initial => "initial state",
                        StateKind::Normal => "state",
                        StateKind::Terminal => "terminal state",
                    };
                    if st.transitions.is_empty() {
                        lines.push(format!("    {kw} {} {{}}", st.name));
                    } else {
                        let trs: Vec<String> = st
                            .transitions
                            .iter()
                            .map(|t| format!("on {} -> {}", t.event, t.target))
                            .collect();
                        lines.push(format!("    {kw} {} {{ {} }}", st.name, trs.join(", ")));
                    }
                }
                lines.push("}".to_owned());
            }
            TopDecl::Fn(f) => {
                let vis = if f.is_pub { "pub " } else { "" };
                let tparams = if f.type_params.is_empty() {
                    String::new()
                } else {
                    format!("[{}]", f.type_params.join(", "))
                };
                let sig = report.functions.get(&f.name);
                let ps: Vec<String> = match sig {
                    Some(s) => s
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, p.ty.display_canonical()))
                        .collect(),
                    None => f
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, p.ty))
                        .collect(),
                };
                let ret_s = match (&f.ret, sig) {
                    (Some(_), Some(s)) => format!(" -> {}", s.ret.display_canonical()),
                    (Some(r), None) => format!(" -> {r}"),
                    (None, _) => String::new(),
                };
                let caps_s = report
                    .fn_caps
                    .get(&f.name)
                    .map(|c| {
                        if c.expanded_caps.is_empty() {
                            " with []".to_owned()
                        } else {
                            format!(" with [{}]", c.expanded_caps.join(", "))
                        }
                    })
                    .unwrap_or_default();
                lines.push(format!(
                    "{vis}fn {}{tparams}({}){ret_s}{caps_s}",
                    f.name,
                    ps.join(", ")
                ));
                for c in &f.contracts {
                    match c {
                        ContractClause::Requires(e, _) => lines.push(format!("    requires {e}")),
                        ContractClause::Ensures(e, _) => lines.push(format!("    ensures {e}")),
                    }
                }
            }
            TopDecl::Pipeline(p) => {
                let vis = if p.is_pub { "pub " } else { "" };
                let ps: Vec<String> = p
                    .params
                    .iter()
                    .map(|pr| format!("{}: {}", pr.name, pr.ty))
                    .collect();
                let caps = report
                    .pipeline_caps
                    .get(&p.name)
                    .cloned()
                    .unwrap_or_default();
                let caps_s = if caps.is_empty() {
                    String::new()
                } else {
                    format!(" with [{}]", caps.join(", "))
                };
                lines.push(format!("{vis}pipeline {}({}){caps_s}", p.name, ps.join(", ")));
            }
            TopDecl::Law(l) => {
                lines.push(format!("law {} // {} forall clause(s)", l.name, l.clauses.len()));
            }
            TopDecl::Verify(v) => {
                lines.push(format!("verify {}", v.name));
            }
        }
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}
