#![forbid(unsafe_code)]

//! Zero-config canonical Dekker source formatter (`dekker0 fmt` / `dekker0 fmt --check`).
//!
//! Enforces One Canonical Form (`rustfmt`-inspired):
//! - UTF-8 (no BOM), LF line endings, 4-space indentation, no hard tabs, 1 trailing newline
//! - No trailing whitespace; at most one consecutive blank line
//! - Spaces around binary operators; tight unary `!x` / `-x`; tight `.` and `..`
//! - No space before `,` or `;`; space after `,` and `:`; no space between a callee and `(`
//! - 100-character target line width (`MAX_WIDTH = 100`) with automatic block-indent wrapping
//!   for function/pipeline parameters, call arguments, struct literals, and `&&`/`||` chains
//! - Trailing commas on all multi-line lists (`[ModulePolicy]`, `enum`, wrapped params/args/structs)
//! - Same-line opening `{` everywhere (1TBS style)
//! - Grouped, alphabetically sorted, deduplicated `using` imports (`Std.*` -> external -> local)
//! - Preserves at most 1 intentional blank line between statements inside blocks
//! - First-class `//!` (module) and `///` (outer item) Markdown doc comments with normalized spacing
//! - Strictly idempotent: `format_source(&format_source(s)) == format_source(s)`

use std::fmt::Write;

use dekker_front::ast::{
    AssignOp, AstArena, Attr, BinaryOp, ClaimDecl, ColumnDecl, ColumnsDecl, ContractClause,
    EffectClause, EffectKind, EnumDecl, Expr, ExprId, FnBody, FnDecl, ImplementDecl, InterfaceDecl,
    InterpPart, LambdaBody, LatticeColSpec, MigrateClause, MigrateDecl, Module, ParamDecl,
    PatternKind, PhaseDecl, PipelineDecl, ProtocolDecl, ReduceClause, RegionDecl, RegionMember,
    Stmt, StmtId, StructDecl, SwitchPattern, TypeAliasDecl, UnaryOp, UnitDecl,
};
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_module;

use crate::scan::{
    advance_block_comment, advance_line_comment, advance_quoted_literal, classify_line_comment,
    starts_with_pair, LineCommentKind,
};

/// Canonical maximum target line width (matching `rustfmt` defaults).
pub const MAX_WIDTH: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommentKind {
    ModuleDoc,
    OuterDoc,
    Line,
    Block,
}

#[derive(Debug, Clone)]
struct Comment {
    start: u32,
    end: u32,
    kind: CommentKind,
    text: String,
}

/// Formats a `.dk` source string into Dekker's single zero-config canonical representation.
/// Returns `Err(DiagnosticBag)` if the source contains syntax errors.
pub fn format_source(source: &str) -> Result<String, DiagnosticBag> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut diags = DiagnosticBag::new();
    let module = parse_module(source, &mut diags);
    if diags.has_errors() {
        return Err(diags);
    }
    let comments = extract_comments(source);
    let mut fmt = Formatter {
        source,
        module: &module,
        comments,
        comment_idx: 0,
        out: String::with_capacity(source.len() + 128),
    };
    fmt.format_module();
    Ok(canonicalize_formatted_output(&fmt.out))
}

/// Canonical rustfmt-style whitespace: LF endings, no tabs, no trailing whitespace,
/// at most one consecutive blank line, and exactly one trailing newline.
fn canonicalize_formatted_output(source: &str) -> String {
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

fn normalize_doc_line(prefix: &str, raw: &str) -> String {
    let rest = &raw[prefix.len()..];
    let trimmed_end = rest.trim_end();
    if trimmed_end.is_empty() {
        prefix.to_string()
    } else if let Some(after_space) = trimmed_end.strip_prefix(' ') {
        format!("{} {}", prefix, after_space)
    } else {
        format!("{} {}", prefix, trimmed_end)
    }
}

fn extract_comments(source: &str) -> Vec<Comment> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    let mut out = Vec::new();

    while pos < len {
        let b = bytes[pos];
        if b == b'\'' || b == b'"' {
            pos = advance_quoted_literal(bytes, pos, b);
            continue;
        }
        if starts_with_pair(bytes, pos, b'/', b'/') {
            let start = pos;
            pos = advance_line_comment(bytes, pos);
            let raw = source[start..pos].trim_end();
            let (kind, text) = match classify_line_comment(raw) {
                (LineCommentKind::ModuleDoc, _) => {
                    (CommentKind::ModuleDoc, normalize_doc_line("//!", raw))
                }
                (LineCommentKind::OuterDoc, _) => {
                    (CommentKind::OuterDoc, normalize_doc_line("///", raw))
                }
                (LineCommentKind::Line, _) => (CommentKind::Line, raw.to_string()),
            };
            out.push(Comment {
                start: start as u32,
                end: pos as u32,
                kind,
                text,
            });
            continue;
        }
        if starts_with_pair(bytes, pos, b'/', b'*') {
            let start = pos;
            pos = advance_block_comment(bytes, pos);
            let text = source[start..pos].trim_end().to_string();
            out.push(Comment {
                start: start as u32,
                end: pos as u32,
                kind: CommentKind::Block,
                text,
            });
            continue;
        }
        pos += 1;
    }
    out
}

fn has_blank_line_between(source: &str, prev_end: u32, next_start: u32) -> bool {
    let start = prev_end as usize;
    let end = next_start as usize;
    if start >= end || end > source.len() {
        return false;
    }
    let slice = &source[start..end];
    let mut newlines = 0usize;
    for b in slice.bytes() {
        if b == b'\n' {
            newlines += 1;
            if newlines >= 2 {
                return true;
            }
        }
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopItem {
    Unit(usize),
    TypeAlias(usize),
    Const(usize),
    Enum(usize),
    Struct(usize),
    Columns(usize),
    Interface(usize),
    Protocol(usize),
    Phase(usize),
    Region(usize),
    Implement(usize),
    Fn(usize),
    Lattice(usize),
    Pipeline(usize),
    Migrate(usize),
    Claim(usize),
}

struct Formatter<'a> {
    source: &'a str,
    module: &'a Module,
    comments: Vec<Comment>,
    comment_idx: usize,
    out: String,
}

impl<'a> Formatter<'a> {
    fn flush_module_docs(&mut self, limit_offset: u32) -> bool {
        let mut emitted = false;
        while self.comment_idx < self.comments.len()
            && self.comments[self.comment_idx].end <= limit_offset
            && self.comments[self.comment_idx].kind == CommentKind::ModuleDoc
        {
            let text = self.comments[self.comment_idx].text.clone();
            let _ = writeln!(self.out, "{}", text);
            self.comment_idx += 1;
            emitted = true;
        }
        emitted
    }

    fn flush_comments_before(
        &mut self,
        byte_offset: u32,
        indent: &str,
        blank_before_in_block: bool,
    ) {
        let mut emitted = false;
        while self.comment_idx < self.comments.len()
            && self.comments[self.comment_idx].end <= byte_offset
        {
            if !emitted
                && blank_before_in_block
                && !self.out.ends_with("\n\n")
                && !self.out.is_empty()
            {
                self.out.push('\n');
            }
            let text = self.comments[self.comment_idx].text.clone();
            let _ = writeln!(self.out, "{}{}", indent, text);
            self.comment_idx += 1;
            emitted = true;
        }
    }

    fn flush_remaining_comments(&mut self, indent: &str) {
        while self.comment_idx < self.comments.len() {
            let text = self.comments[self.comment_idx].text.clone();
            let _ = writeln!(self.out, "{}{}", indent, text);
            self.comment_idx += 1;
        }
    }

    fn format_module(&mut self) {
        let earliest_item = self
            .module
            .usings
            .first()
            .map(|u| u.2.start)
            .into_iter()
            .chain(self.module.units.iter().map(|u| u.span.start))
            .chain(
                self.module
                    .type_aliases
                    .iter()
                    .map(|t| decl_start(&t.attrs, t.span.start)),
            )
            .chain(self.module.consts.iter().map(|c| c.span.start))
            .chain(
                self.module
                    .enums
                    .iter()
                    .map(|e| decl_start(&e.attrs, e.span.start)),
            )
            .chain(
                self.module
                    .structs
                    .iter()
                    .map(|s| decl_start(&s.attrs, s.span.start)),
            )
            .chain(
                self.module
                    .columns
                    .iter()
                    .map(|c| decl_start(&c.attrs, c.span.start)),
            )
            .chain(
                self.module
                    .interfaces
                    .iter()
                    .map(|i| decl_start(&i.attrs, i.span.start)),
            )
            .chain(
                self.module
                    .protocols
                    .iter()
                    .map(|p| decl_start(&p.attrs, p.span.start)),
            )
            .chain(
                self.module
                    .phases
                    .iter()
                    .map(|p| decl_start(&p.attrs, p.span.start)),
            )
            .chain(
                self.module
                    .regions
                    .iter()
                    .map(|r| decl_start(&r.attrs, r.span.start)),
            )
            .chain(
                self.module
                    .implements
                    .iter()
                    .map(|i| decl_start(&i.attrs, i.span.start)),
            )
            .chain(
                self.module
                    .functions
                    .iter()
                    .map(|f| decl_start(&f.attrs, f.ret_ty.span.start)),
            )
            .chain(
                self.module
                    .lattices
                    .iter()
                    .map(|f| decl_start(&f.attrs, f.span.start.min(f.ret_ty.span.start))),
            )
            .chain(
                self.module
                    .pipelines
                    .iter()
                    .map(|p| decl_start(&p.attrs, p.span.start)),
            )
            .chain(
                self.module
                    .migrations
                    .iter()
                    .map(|m| decl_start(&m.attrs, m.span.start)),
            )
            .chain(self.module.claims.iter().map(|c| c.span.start))
            .min();
        let header_start = self
            .module
            .policy_span
            .map(|s| s.start.saturating_sub(1))
            .or_else(|| self.module.namespace_span.map(|s| s.start))
            .or(earliest_item)
            .unwrap_or(u32::MAX);

        // 0. Leading `//!` inner module doc comments
        if self.flush_module_docs(header_start) {
            self.out.push('\n');
        }

        // 1. Optional `[ModulePolicy(...)]`
        if let Some(p_span) = self.module.policy_span {
            self.flush_comments_before(p_span.start.saturating_sub(1), "", false);
            self.format_module_policy();
        }

        // 2. Explicit `namespace ...;` (omitted for script/app entry files without one)
        if let Some(ns_span) = self.module.namespace_span {
            self.flush_comments_before(ns_span.start, "", false);
            if !self.module.namespace.is_empty() {
                let _ = writeln!(self.out, "namespace {};", self.module.namespace);
            }
        }

        // 3. Grouped, sorted, deduplicated `using` imports (`Std.*` -> external -> local)
        if !self.module.usings.is_empty() {
            if let Some(first_u) = self.module.usings.first() {
                self.flush_comments_before(first_u.2.start, "", false);
            }
            self.format_grouped_usings();
        }

        // 4. Collect all top-level items sorted by source byte offset
        let mut items: Vec<(u32, TopItem)> = Vec::new();
        for (i, u) in self.module.units.iter().enumerate() {
            items.push((u.span.start, TopItem::Unit(i)));
        }
        for (i, ta) in self.module.type_aliases.iter().enumerate() {
            items.push((decl_start(&ta.attrs, ta.span.start), TopItem::TypeAlias(i)));
        }
        for (i, c) in self.module.consts.iter().enumerate() {
            items.push((c.span.start, TopItem::Const(i)));
        }
        for (i, en) in self.module.enums.iter().enumerate() {
            items.push((decl_start(&en.attrs, en.span.start), TopItem::Enum(i)));
        }
        for (i, st) in self.module.structs.iter().enumerate() {
            items.push((decl_start(&st.attrs, st.span.start), TopItem::Struct(i)));
        }
        for (i, cols) in self.module.columns.iter().enumerate() {
            items.push((
                decl_start(&cols.attrs, cols.span.start),
                TopItem::Columns(i),
            ));
        }
        for (i, iface) in self.module.interfaces.iter().enumerate() {
            items.push((
                decl_start(&iface.attrs, iface.span.start),
                TopItem::Interface(i),
            ));
        }
        for (i, proto) in self.module.protocols.iter().enumerate() {
            items.push((
                decl_start(&proto.attrs, proto.span.start),
                TopItem::Protocol(i),
            ));
        }
        for (i, ph) in self.module.phases.iter().enumerate() {
            items.push((decl_start(&ph.attrs, ph.span.start), TopItem::Phase(i)));
        }
        for (i, r) in self.module.regions.iter().enumerate() {
            items.push((decl_start(&r.attrs, r.span.start), TopItem::Region(i)));
        }
        for (i, imp) in self.module.implements.iter().enumerate() {
            items.push((
                decl_start(&imp.attrs, imp.span.start),
                TopItem::Implement(i),
            ));
        }
        for (i, f) in self.module.functions.iter().enumerate() {
            items.push((decl_start(&f.attrs, f.ret_ty.span.start), TopItem::Fn(i)));
        }
        for (i, f) in self.module.lattices.iter().enumerate() {
            items.push((
                decl_start(&f.attrs, f.span.start.min(f.ret_ty.span.start)),
                TopItem::Lattice(i),
            ));
        }
        for (i, pipe) in self.module.pipelines.iter().enumerate() {
            items.push((
                decl_start(&pipe.attrs, pipe.span.start),
                TopItem::Pipeline(i),
            ));
        }
        for (i, mig) in self.module.migrations.iter().enumerate() {
            items.push((decl_start(&mig.attrs, mig.span.start), TopItem::Migrate(i)));
        }
        for (i, cl) in self.module.claims.iter().enumerate() {
            items.push((cl.span.start, TopItem::Claim(i)));
        }
        items.sort_by_key(|(start, _)| *start);

        let mut prev_was_unit = false;
        for (start, item) in items {
            let is_unit = matches!(item, TopItem::Unit(_));
            if !(is_unit && prev_was_unit) && !self.out.is_empty() {
                self.out.push('\n');
            }
            self.flush_comments_before(start, "", false);
            match item {
                TopItem::Unit(i) => self.format_unit(&self.module.units[i]),
                TopItem::TypeAlias(i) => self.format_type_alias(&self.module.type_aliases[i]),
                TopItem::Const(i) => self.format_const(&self.module.consts[i]),
                TopItem::Enum(i) => self.format_enum(&self.module.enums[i]),
                TopItem::Struct(i) => self.format_struct(&self.module.structs[i]),
                TopItem::Columns(i) => self.format_columns(&self.module.columns[i]),
                TopItem::Interface(i) => self.format_interface(&self.module.interfaces[i]),
                TopItem::Protocol(i) => self.format_protocol(&self.module.protocols[i]),
                TopItem::Phase(i) => self.format_phase(&self.module.phases[i]),
                TopItem::Region(i) => self.format_region(&self.module.regions[i]),
                TopItem::Implement(i) => self.format_implement(&self.module.implements[i]),
                TopItem::Fn(i) => self.format_fn(&self.module.functions[i], ""),
                TopItem::Lattice(i) => {
                    self.format_fn_with_kw(&self.module.lattices[i], "", "lattice ")
                }
                TopItem::Pipeline(i) => self.format_pipeline(&self.module.pipelines[i]),
                TopItem::Migrate(i) => self.format_migrate(&self.module.migrations[i]),
                TopItem::Claim(i) => self.format_claim(&self.module.claims[i]),
            }
            prev_was_unit = is_unit;
        }

        if self.comment_idx < self.comments.len() {
            if !self.out.ends_with("\n\n") && !self.out.is_empty() {
                self.out.push('\n');
            }
            self.flush_remaining_comments("");
        }

        // Guarantee single trailing LF newline
        while self.out.ends_with("\n\n") {
            self.out.pop();
        }
        if !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    fn format_grouped_usings(&mut self) {
        let local_root = self.module.namespace.split('.').next().unwrap_or("");
        let mut std_group: Vec<(String, Option<String>)> = Vec::new();
        let mut ext_group: Vec<(String, Option<String>)> = Vec::new();
        let mut local_group: Vec<(String, Option<String>)> = Vec::new();

        for (path, alias, _) in &self.module.usings {
            let root = path.split('.').next().unwrap_or("");
            let entry = (path.clone(), alias.clone());
            if root == "Std" {
                std_group.push(entry);
            } else if !local_root.is_empty() && root == local_root {
                local_group.push(entry);
            } else {
                ext_group.push(entry);
            }
        }

        for grp in [&mut std_group, &mut ext_group, &mut local_group] {
            grp.sort();
            grp.dedup();
            if grp.is_empty() {
                continue;
            }
            self.out.push('\n');
            for (path, alias) in grp.iter() {
                if let Some(al) = alias {
                    let _ = writeln!(self.out, "using {} as {};", path, al);
                } else {
                    let _ = writeln!(self.out, "using {};", path);
                }
            }
        }
    }

    fn format_module_policy(&mut self) {
        let args = &self.module.policy;
        let single_line = {
            let mut s = String::from("[ModulePolicy(");
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                if let Some(k) = &arg.key {
                    let _ = write!(s, "{} = {}", k, canonicalize_fragment(&arg.value));
                } else {
                    s.push_str(&canonicalize_fragment(&arg.value));
                }
            }
            s.push_str(")]");
            s
        };

        if args.len() <= 2 && single_line.len() <= MAX_WIDTH {
            let _ = writeln!(self.out, "{}", single_line);
        } else {
            self.out.push_str("[ModulePolicy(\n");
            for arg in args {
                if let Some(k) = &arg.key {
                    let _ = writeln!(
                        self.out,
                        "    {} = {},",
                        k,
                        canonicalize_fragment(&arg.value)
                    );
                } else {
                    let _ = writeln!(self.out, "    {},", canonicalize_fragment(&arg.value));
                }
            }
            self.out.push_str(")]\n");
        }
    }

    fn format_attrs_line(&mut self, attrs: &[Attr], indent: &str) {
        if attrs.is_empty() {
            return;
        }
        let _ = writeln!(self.out, "{}[{}]", indent, render_attrs(attrs));
    }

    fn format_unit(&mut self, u: &UnitDecl) {
        let vis = if u.is_pub { "pub " } else { "" };
        if let Some(expr) = &u.expr {
            let _ = writeln!(
                self.out,
                "{}unit {} = {};",
                vis,
                u.name,
                canonicalize_fragment(expr)
            );
        } else {
            let _ = writeln!(self.out, "{}unit {};", vis, u.name);
        }
    }

    fn format_type_alias(&mut self, ta: &TypeAliasDecl) {
        self.format_attrs_line(&ta.attrs, "");
        let vis = if ta.is_pub { "pub " } else { "" };
        let _ = writeln!(
            self.out,
            "{}type {} = {};",
            vis,
            ta.name,
            ta.base_ty.format_dekker()
        );
    }

    fn format_const(&mut self, c: &dekker_front::ast::ConstDecl) {
        let vis = if c.is_pub { "pub " } else { "" };
        let init = format_expr(c.init, &self.module.arena);
        let _ = writeln!(
            self.out,
            "{}const {} {} = {};",
            vis,
            c.ty.format_dekker(),
            c.name,
            init
        );
    }

    fn format_enum(&mut self, en: &EnumDecl) {
        self.format_attrs_line(&en.attrs, "");
        let vis = if en.is_pub { "pub " } else { "" };
        let backing = en
            .backing_ty
            .as_ref()
            .map(|b| format!(" : {}", b))
            .unwrap_or_default();
        let _ = writeln!(self.out, "{}enum {}{} {{", vis, en.name, backing);
        for v in &en.variants {
            if let Some(val) = v.value {
                let _ = writeln!(self.out, "    {} = {},", v.name, val);
            } else {
                let _ = writeln!(self.out, "    {},", v.name);
            }
        }
        self.out.push_str("}\n");
    }

    fn format_struct(&mut self, st: &StructDecl) {
        self.format_attrs_line(&st.attrs, "");
        let vis = if st.is_pub { "pub " } else { "" };
        let wire = if st.is_wire { "wire " } else { "" };
        let gp = format_generic_params(&st.generic_params);
        let _ = writeln!(self.out, "{}{}struct {}{} {{", vis, wire, st.name, gp);
        for f in &st.fields {
            let prefix = if f.attrs.is_empty() {
                String::new()
            } else {
                format!("[{}] ", render_attrs(&f.attrs))
            };
            let _ = writeln!(
                self.out,
                "    {}{} {};",
                prefix,
                f.ty.format_dekker(),
                f.name
            );
        }
        self.out.push_str("}\n");
    }

    fn format_protocol(&mut self, proto: &ProtocolDecl) {
        self.format_attrs_line(&proto.attrs, "");
        let vis = if proto.is_pub { "pub " } else { "" };
        let _ = writeln!(self.out, "{}protocol {} {{", vis, proto.name);
        for st in &proto.states {
            self.format_attrs_line(&st.attrs, "    ");
            if st.transitions.is_empty() {
                let _ = writeln!(self.out, "    state {};", st.name);
            } else {
                let _ = writeln!(self.out, "    state {} {{", st.name);
                for tr in &st.transitions {
                    let _ = writeln!(self.out, "        on {} -> {};", tr.event, tr.target);
                }
                self.out.push_str("    }\n");
            }
        }
        self.out.push_str("}\n");
    }

    fn format_columns(&mut self, cols: &ColumnsDecl) {
        self.format_attrs_line(&cols.attrs, "");
        let vis = if cols.is_pub { "pub " } else { "" };
        let _ = writeln!(self.out, "{}columns {} {{", vis, cols.name);
        for c in &cols.columns {
            self.format_column_decl(c, "    ");
        }
        self.out.push_str("}\n");
    }

    fn format_column_decl(&mut self, c: &ColumnDecl, indent: &str) {
        let prefix = if c.attrs.is_empty() {
            String::new()
        } else {
            format!("[{}] ", render_attrs(&c.attrs))
        };
        let lat_prefix = c
            .lattice_spec
            .as_ref()
            .map_or_else(String::new, render_lattice_spec);
        let ghost_prefix = if c.is_ghost { "ghost " } else { "" };
        if let Some(expr_id) = c.derived_expr {
            let expr_s = format_expr(expr_id, &self.module.arena);
            let _ = writeln!(
                self.out,
                "{}{}{}{}derived {} {} = {};",
                indent,
                prefix,
                lat_prefix,
                ghost_prefix,
                c.ty.format_dekker(),
                c.name,
                expr_s
            );
        } else {
            let _ = writeln!(
                self.out,
                "{}{}{}{}{} {};",
                indent,
                prefix,
                lat_prefix,
                ghost_prefix,
                c.ty.format_dekker(),
                c.name
            );
        }
    }

    fn format_interface(&mut self, iface: &InterfaceDecl) {
        self.format_attrs_line(&iface.attrs, "");
        let vis = if iface.is_pub { "pub " } else { "" };
        let _ = writeln!(self.out, "{}interface {} {{", vis, iface.name);
        for m in &iface.methods {
            let prefix = if m.attrs.is_empty() {
                String::new()
            } else {
                format!("[{}] ", render_attrs(&m.attrs))
            };
            let mut single = format!(
                "    {}{} {}({})",
                prefix,
                m.ret_ty.format_dekker(),
                m.name,
                render_params(&m.params)
            );
            for eff in &m.effects {
                let _ = write!(single, " {}", render_effect(eff));
            }
            for c in &m.contracts {
                let _ = write!(single, " {}", render_contract(c, &self.module.arena));
            }
            single.push(';');
            if single.len() <= MAX_WIDTH || m.params.is_empty() {
                let _ = writeln!(self.out, "{}", single);
            } else {
                let _ = writeln!(
                    self.out,
                    "    {}{} {}(",
                    prefix,
                    m.ret_ty.format_dekker(),
                    m.name
                );
                for p in &m.params {
                    let _ = writeln!(
                        self.out,
                        "        {}{} {},",
                        p.mode.as_prefix(),
                        p.ty.format_dekker(),
                        p.name
                    );
                }
                self.out.push_str("    )");
                for eff in &m.effects {
                    let _ = write!(self.out, " {}", render_effect(eff));
                }
                for c in &m.contracts {
                    let _ = write!(self.out, " {}", render_contract(c, &self.module.arena));
                }
                self.out.push_str(";\n");
            }
        }
        self.out.push_str("}\n");
    }

    fn format_region_member(&mut self, member: &RegionMember, indent: &str) {
        match member {
            RegionMember::Include { schema, .. } => {
                let _ = writeln!(self.out, "{}include {};", indent, schema);
            }
            RegionMember::Column(col) => {
                self.format_column_decl(col, indent);
            }
        }
    }

    fn format_phase(&mut self, ph: &PhaseDecl) {
        self.format_attrs_line(&ph.attrs, "");
        let vis = if ph.is_pub { "pub " } else { "" };
        let stages = ph.stages.join(" -> ");
        let single = format!("{}phase {} {{ {}; }}", vis, ph.name, stages);
        if single.len() <= MAX_WIDTH {
            let _ = writeln!(self.out, "{}", single);
        } else {
            let _ = writeln!(self.out, "{}phase {} {{", vis, ph.name);
            let _ = writeln!(self.out, "    {};", stages);
            self.out.push_str("}\n");
        }
    }

    fn format_migrate(&mut self, mig: &MigrateDecl) {
        self.format_attrs_line(&mig.attrs, "");
        let vis = if mig.is_pub { "pub " } else { "" };
        let head = format!(
            "{}migrate region {} -> {}",
            vis, mig.from_region, mig.to_region
        );
        if mig.contracts.is_empty() {
            let _ = writeln!(self.out, "{} {{", head);
        } else {
            let _ = writeln!(self.out, "{}", head);
            for (idx, c) in mig.contracts.iter().enumerate() {
                self.out.push_str("    ");
                self.out.push_str(&render_contract(c, &self.module.arena));
                if idx + 1 < mig.contracts.len() {
                    self.out.push('\n');
                }
            }
            self.out.push_str(" {\n");
        }
        for clause in &mig.clauses {
            match clause {
                MigrateClause::Keep { col, .. } => {
                    let _ = writeln!(self.out, "    keep {};", col);
                }
                MigrateClause::Rename { from, to, .. } => {
                    let _ = writeln!(self.out, "    rename {} -> {};", from, to);
                }
                MigrateClause::Drop { col, .. } => {
                    let _ = writeln!(self.out, "    drop {};", col);
                }
                MigrateClause::Add { col, expr, .. } => {
                    let expr_s = format_expr(*expr, &self.module.arena);
                    let _ = writeln!(self.out, "    add {} = {};", col, expr_s);
                }
                MigrateClause::Transform { from, to, expr, .. } => {
                    let expr_s = format_expr(*expr, &self.module.arena);
                    let _ = writeln!(self.out, "    transform {} -> {} = {};", from, to, expr_s);
                }
            }
        }
        self.out.push_str("}\n");
    }

    fn format_region(&mut self, r: &RegionDecl) {
        self.format_attrs_line(&r.attrs, "");
        let vis = if r.is_pub { "pub " } else { "" };
        let prefix = if r.is_variant { "variant " } else { "" };
        let gp = format_generic_params(&r.generic_params);
        let phase_suffix = match &r.phase {
            Some((ph, st)) => format!(" in {}.{}", ph, st),
            None => String::new(),
        };
        let _ = writeln!(
            self.out,
            "{}{}region {}{}[{}]{} {{",
            vis,
            prefix,
            r.name,
            gp,
            r.capacity_const
                .as_deref()
                .map(str::to_string)
                .unwrap_or_else(|| format_grouped_u32(r.capacity)),
            phase_suffix
        );
        for member in &r.members {
            self.format_region_member(member, "    ");
        }
        for case_decl in &r.cases {
            self.flush_comments_before(case_decl.span.start, "    ", false);
            let _ = writeln!(self.out, "    case {} {{", case_decl.name);
            for member in &case_decl.members {
                self.format_region_member(member, "        ");
            }
            self.out.push_str("    }\n");
        }
        self.out.push_str("}\n");
    }

    fn format_implement(&mut self, imp: &ImplementDecl) {
        self.format_attrs_line(&imp.attrs, "");
        let _ = writeln!(
            self.out,
            "implement {} for {} {{",
            imp.interface_name, imp.target_ty
        );
        for (i, m) in imp.methods.iter().enumerate() {
            if i > 0 {
                self.out.push('\n');
            }
            self.format_fn(m, "    ");
        }
        self.out.push_str("}\n");
    }

    fn format_fn(&mut self, f: &FnDecl, indent: &str) {
        self.format_fn_with_kw(f, indent, "");
    }

    fn format_fn_with_kw(&mut self, f: &FnDecl, indent: &str, kw_prefix: &str) {
        self.format_attrs_line(&f.attrs, indent);
        let vis = if f.is_pub { "pub " } else { "" };
        let ghost = if f.is_ghost { "ghost " } else { "" };
        let mut head = format!(
            "{}{}{}{}{} {}",
            indent,
            vis,
            kw_prefix,
            ghost,
            f.ret_ty.format_dekker(),
            f.name
        );
        if !f.generic_params.is_empty() {
            head.push_str(&format_generic_params(&f.generic_params));
        } else if !f.type_params.is_empty() {
            let _ = write!(head, "<{}>", f.type_params.join(", "));
        }
        let where_str = if f.where_preds.is_empty() {
            String::new()
        } else {
            let mut w = String::from(" where ");
            for (i, wp) in f.where_preds.iter().enumerate() {
                if i > 0 {
                    w.push_str(", ");
                }
                if wp.is_has {
                    let _ = write!(w, "{} : has {}", wp.param, wp.target);
                } else {
                    let _ = write!(w, "{} : {}", wp.param, wp.target);
                }
            }
            w
        };

        let has_clauses = !f.effects.is_empty() || !f.contracts.is_empty();
        let tail_len = if has_clauses {
            0
        } else if matches!(f.body, FnBody::Todo) {
            " todo;".len()
        } else {
            " {".len()
        };
        let single_sig = format!("{}({}){}", head, render_params(&f.params), where_str);

        if single_sig.len() + tail_len <= MAX_WIDTH || f.params.is_empty() {
            self.out.push_str(&single_sig);
        } else {
            let _ = writeln!(self.out, "{}(", head);
            for p in &f.params {
                let _ = writeln!(
                    self.out,
                    "{}    {}{} {},",
                    indent,
                    p.mode.as_prefix(),
                    p.ty.format_dekker(),
                    p.name
                );
            }
            let _ = write!(self.out, "{}){}", indent, where_str);
        }

        let clause_indent = format!("{}    ", indent);
        if has_clauses {
            self.out.push('\n');
            let total = f.effects.len() + f.contracts.len();
            let mut idx = 0usize;
            for eff in &f.effects {
                idx += 1;
                self.out.push_str(&clause_indent);
                self.out.push_str(&render_effect(eff));
                if idx < total {
                    self.out.push('\n');
                }
            }
            for c in &f.contracts {
                idx += 1;
                self.out.push_str(&clause_indent);
                self.out.push_str(&render_contract(c, &self.module.arena));
                if idx < total {
                    self.out.push('\n');
                }
            }
        }

        match &f.body {
            FnBody::Todo => {
                if has_clauses {
                    let _ = writeln!(self.out, "\n{}todo;", clause_indent);
                } else {
                    self.out.push_str(" todo;\n");
                }
            }
            FnBody::Block(stmts) => {
                self.out.push_str(" {\n");
                let body_indent = format!("{}    ", indent);
                self.format_stmt_list(stmts, &body_indent);
                let _ = writeln!(self.out, "{}}}", indent);
            }
        }
    }

    fn format_pipeline(&mut self, pipe: &PipelineDecl) {
        self.format_attrs_line(&pipe.attrs, "");
        let vis = if pipe.is_pub { "pub " } else { "" };
        let single = format!(
            "{}pipeline {}({}) {{",
            vis,
            pipe.name,
            render_params(&pipe.params)
        );
        if single.len() <= MAX_WIDTH || pipe.params.is_empty() {
            let _ = writeln!(self.out, "{}", single);
        } else {
            let _ = writeln!(self.out, "{}pipeline {}(", vis, pipe.name);
            for p in &pipe.params {
                let _ = writeln!(
                    self.out,
                    "    {}{} {},",
                    p.mode.as_prefix(),
                    p.ty.format_dekker(),
                    p.name
                );
            }
            self.out.push_str(") {\n");
        }
        self.format_stmt_list(&pipe.steps, "    ");
        self.out.push_str("}\n");
    }

    fn format_claim(&mut self, cl: &ClaimDecl) {
        let _ = writeln!(self.out, "claim \"{}\" {{", escape_str(&cl.description));
        for v in &cl.verifies {
            let _ = writeln!(
                self.out,
                "    verify {}({});",
                v.kind,
                canonicalize_fragment(&v.args)
            );
        }
        self.out.push_str("}\n");
    }

    fn format_stmt_list(&mut self, stmts: &[StmtId], indent: &str) {
        let mut prev_end: Option<u32> = None;
        for (idx, &stmt_id) in stmts.iter().enumerate() {
            let span = self.module.arena.stmt_span(stmt_id);
            let next_comment_before = self
                .comments
                .get(self.comment_idx)
                .filter(|c| c.end <= span.start)
                .map(|c| c.start);
            if idx > 0 {
                if let Some(pe) = prev_end {
                    let target = next_comment_before.unwrap_or(span.start);
                    if has_blank_line_between(self.source, pe, target)
                        && !self.out.ends_with("\n\n")
                    {
                        self.out.push('\n');
                    }
                }
            }
            self.flush_comments_before(span.start, indent, idx > 0);
            self.format_stmt(stmt_id, indent);
            prev_end = Some(stmt_end_offset(stmt_id, &self.module.arena, self.source));
        }
    }

    fn format_stmt(&mut self, stmt_id: StmtId, indent: &str) {
        let arena = &self.module.arena;
        match arena.stmt(stmt_id) {
            Stmt::VarDecl { .. } | Stmt::Assign { .. } | Stmt::ExprStmt(_) => {
                let text = format_simple_stmt_wrapped(stmt_id, arena, indent);
                let _ = writeln!(self.out, "{}{};", indent, text);
            }
            Stmt::Break => {
                let _ = writeln!(self.out, "{}break;", indent);
            }
            Stmt::Continue => {
                let _ = writeln!(self.out, "{}continue;", indent);
            }
            Stmt::Return(None) => {
                let _ = writeln!(self.out, "{}return;", indent);
            }
            Stmt::Return(Some(expr_id)) => {
                if is_query_or_coalesced_query(*expr_id, arena) {
                    let q = format_query_multiline(*expr_id, arena, indent);
                    let _ = writeln!(self.out, "{}return {};", indent, q);
                } else {
                    let e = format_expr_wrapped(
                        *expr_id,
                        arena,
                        indent,
                        indent.len() + "return ".len(),
                        1,
                    );
                    let _ = writeln!(self.out, "{}return {};", indent, e);
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let keyword = if arena.comptime_if_stmts.contains(&stmt_id) {
                    "comptime if"
                } else {
                    "if"
                };
                self.write_cond_header(indent, keyword, *cond);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(then_body, &inner);
                if else_body.is_empty() {
                    let _ = writeln!(self.out, "{}}}", indent);
                } else if else_body.len() == 1
                    && matches!(arena.stmt(else_body[0]), Stmt::If { .. })
                {
                    let _ = write!(self.out, "{}}} else ", indent);
                    self.format_else_if(else_body[0], indent);
                } else {
                    let _ = writeln!(self.out, "{}}} else {{", indent);
                    self.format_stmt_list(else_body, &inner);
                    let _ = writeln!(self.out, "{}}}", indent);
                }
            }
            Stmt::With {
                var,
                init,
                body,
                else_body,
            } => {
                let var_name = arena.text.resolve(*var);
                let init_s = format_expr(*init, arena);
                let single = format!("{}with (var {} = {}) {{", indent, var_name, init_s);
                if single.len() <= MAX_WIDTH {
                    let _ = writeln!(self.out, "{}", single);
                } else {
                    let prefix_len =
                        indent.len() + "with (var ".len() + var_name.len() + " = ".len();
                    let init_w = format_expr_wrapped(*init, arena, indent, prefix_len, 3);
                    let _ = writeln!(
                        self.out,
                        "{}with (var {} = {}) {{",
                        indent, var_name, init_w
                    );
                }
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                if else_body.is_empty() {
                    let _ = writeln!(self.out, "{}}}", indent);
                } else {
                    let _ = writeln!(self.out, "{}}} else {{", indent);
                    self.format_stmt_list(else_body, &inner);
                    let _ = writeln!(self.out, "{}}}", indent);
                }
            }
            Stmt::Switch { scrutinee, arms } => {
                let scr_s = format_expr(*scrutinee, arena);
                let _ = writeln!(self.out, "{}switch ({}) {{", indent, scr_s);
                let arm_indent = format!("{}    ", indent);
                let body_indent = format!("{}        ", indent);
                for arm in arms {
                    self.flush_comments_before(arm.span.start, &arm_indent, false);
                    let pat_s = format_switch_pattern(&arm.pattern, arena);
                    let _ = writeln!(self.out, "{}{}: {{", arm_indent, pat_s);
                    self.format_stmt_list(&arm.body, &body_indent);
                    let _ = writeln!(self.out, "{}}}", arm_indent);
                }
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::While { cond, body } => {
                self.write_cond_header_no_brace(indent, "while", *cond);
                self.write_loop_contracts_and_open_brace(stmt_id, indent);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                let init_s = init
                    .map(|s| format_simple_stmt(s, arena))
                    .unwrap_or_default();
                let cond_s = cond.map(|c| format_expr(c, arena)).unwrap_or_default();
                let step_s = step
                    .map(|s| format_simple_stmt(s, arena))
                    .unwrap_or_default();
                let _ = write!(
                    self.out,
                    "{}for ({}; {}; {})",
                    indent, init_s, cond_s, step_s
                );
                self.write_loop_contracts_and_open_brace(stmt_id, indent);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::ForRange {
                var,
                start,
                end,
                body,
            } => {
                let var_name = arena.text.resolve(*var);
                let start_s = format_expr(*start, arena);
                let end_s = format_expr(*end, arena);
                let _ = write!(
                    self.out,
                    "{}for (var {} in {}..{})",
                    indent, var_name, start_s, end_s
                );
                self.write_loop_contracts_and_open_brace(stmt_id, indent);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::Defer { body } => {
                let _ = writeln!(self.out, "{}defer {{", indent);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::Parallel(branches) => {
                let _ = writeln!(self.out, "{}parallel {{", indent);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(branches, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions,
                body,
            } => {
                let par = if *parallel { "parallel " } else { "" };
                let var_name = arena.text.resolve(*var);
                let reg_s = format_expr(*region_expr, arena);
                let red_s = render_reductions(reductions, arena);
                let _ = write!(
                    self.out,
                    "{}{}foreach (var {} in {}){}",
                    indent, par, var_name, reg_s, red_s
                );
                self.write_loop_contracts_and_open_brace(stmt_id, indent);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::Snapshot { region_expr, body } => {
                let reg_s = format_expr(*region_expr, arena);
                let single = format!("{}snapshot ({}) {{", indent, reg_s);
                if single.len() <= MAX_WIDTH {
                    let _ = writeln!(self.out, "{}", single);
                } else {
                    let prefix_len = indent.len() + "snapshot (".len();
                    let reg_w = format_expr_wrapped(*region_expr, arena, indent, prefix_len, 3);
                    let _ = writeln!(self.out, "{}snapshot ({}) {{", indent, reg_w);
                }
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
            Stmt::GhostBlock(body) => {
                let _ = writeln!(self.out, "{}ghost {{", indent);
                let inner = format!("{}    ", indent);
                self.format_stmt_list(body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
        }
    }

    fn write_cond_header(&mut self, indent: &str, kw: &str, cond: ExprId) {
        self.write_cond_header_no_brace(indent, kw, cond);
        self.out.push_str(" {\n");
    }

    fn write_cond_header_no_brace(&mut self, indent: &str, kw: &str, cond: ExprId) {
        let arena = &self.module.arena;
        let cond_s = format_expr(cond, arena);
        let single = format!("{}{} ({})", indent, kw, cond_s);
        if single.len() + " {".len() <= MAX_WIDTH {
            self.out.push_str(&single);
            return;
        }
        if let Some((op_str, parts)) = flatten_logical_chain(cond, arena) {
            let _ = writeln!(self.out, "{}{} (", indent, kw);
            let inner = format!("{}    ", indent);
            for (i, part) in parts.iter().enumerate() {
                let p_s = format_expr(*part, arena);
                if i == 0 {
                    let _ = writeln!(self.out, "{}{}", inner, p_s);
                } else {
                    let _ = writeln!(self.out, "{}{} {}", inner, op_str, p_s);
                }
            }
            let _ = write!(self.out, "{})", indent);
        } else {
            let cond_w = format_expr_wrapped(cond, arena, indent, indent.len() + kw.len() + 2, 3);
            let _ = write!(self.out, "{}{} ({})", indent, kw, cond_w);
        }
    }

    fn write_loop_contracts_and_open_brace(&mut self, stmt_id: StmtId, indent: &str) {
        let Some(contracts) = self.module.arena.loop_contracts.get(&stmt_id) else {
            self.out.push_str(" {\n");
            return;
        };
        if contracts.is_empty() {
            self.out.push_str(" {\n");
            return;
        }
        let clause_indent = format!("{}    ", indent);
        self.out.push('\n');
        for (idx, c) in contracts.iter().enumerate() {
            self.out.push_str(&clause_indent);
            self.out.push_str(&render_contract(c, &self.module.arena));
            if idx + 1 < contracts.len() {
                self.out.push('\n');
            }
        }
        self.out.push_str(" {\n");
    }

    fn format_else_if(&mut self, stmt_id: StmtId, indent: &str) {
        let arena = &self.module.arena;
        if let Stmt::If {
            cond,
            then_body,
            else_body,
        } = arena.stmt(stmt_id)
        {
            let cond_s = format_expr(*cond, arena);
            let single_len = indent.len() + "} else if (".len() + cond_s.len() + ") {".len();
            if single_len <= MAX_WIDTH {
                let _ = writeln!(self.out, "if ({}) {{", cond_s);
            } else if let Some((op_str, parts)) = flatten_logical_chain(*cond, arena) {
                self.out.push_str("if (\n");
                let inner = format!("{}    ", indent);
                for (i, part) in parts.iter().enumerate() {
                    let p_s = format_expr(*part, arena);
                    if i == 0 {
                        let _ = writeln!(self.out, "{}{}", inner, p_s);
                    } else {
                        let _ = writeln!(self.out, "{}{} {}", inner, op_str, p_s);
                    }
                }
                let _ = writeln!(self.out, "{}) {{", indent);
            } else {
                let cond_w = format_expr_wrapped(
                    *cond,
                    arena,
                    indent,
                    indent.len() + "} else if (".len(),
                    3,
                );
                let _ = writeln!(self.out, "if ({}) {{", cond_w);
            }
            let inner = format!("{}    ", indent);
            self.format_stmt_list(then_body, &inner);
            if else_body.is_empty() {
                let _ = writeln!(self.out, "{}}}", indent);
            } else if else_body.len() == 1 && matches!(arena.stmt(else_body[0]), Stmt::If { .. }) {
                let _ = write!(self.out, "{}}} else ", indent);
                self.format_else_if(else_body[0], indent);
            } else {
                let _ = writeln!(self.out, "{}}} else {{", indent);
                self.format_stmt_list(else_body, &inner);
                let _ = writeln!(self.out, "{}}}", indent);
            }
        }
    }
}

fn stmt_end_offset(stmt_id: StmtId, arena: &AstArena, source: &str) -> u32 {
    let mut best = arena.stmt_span(stmt_id).end;
    if let Some(cs) = arena.loop_contracts.get(&stmt_id) {
        for c in cs {
            best = best.max(c.span.end);
            if let Some(e) = c.expr {
                best = best.max(expr_end_offset(e, arena));
            }
            for &e in &c.extra_exprs {
                best = best.max(expr_end_offset(e, arena));
            }
        }
    }
    match arena.stmt(stmt_id) {
        Stmt::VarDecl { init, .. } => {
            best = consume_stmt_semi(source, best.max(expr_end_offset(*init, arena)));
        }
        Stmt::Assign { target, value, .. } => {
            best = consume_stmt_semi(
                source,
                best.max(expr_end_offset(*target, arena))
                    .max(expr_end_offset(*value, arena)),
            );
        }
        Stmt::ExprStmt(e) | Stmt::Return(Some(e)) => {
            best = consume_stmt_semi(source, best.max(expr_end_offset(*e, arena)));
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            best = best.max(expr_end_offset(*cond, arena));
            for &s in then_body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
            for &s in else_body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            let else_is_if =
                else_body.len() == 1 && matches!(arena.stmt(else_body[0]), Stmt::If { .. });
            if !else_body.is_empty() && !else_is_if {
                best = consume_closing_brace(source, best);
            }
        }
        Stmt::With {
            init,
            body,
            else_body,
            ..
        } => {
            best = best.max(expr_end_offset(*init, arena));
            for &s in body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
            for &s in else_body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            if !else_body.is_empty() {
                best = consume_closing_brace(source, best);
            }
        }
        Stmt::Switch { scrutinee, arms } => {
            best = best.max(expr_end_offset(*scrutinee, arena));
            for arm in arms {
                best = best.max(arm.span.end);
                for &s in &arm.body {
                    best = best.max(stmt_end_offset(s, arena, source));
                }
                best = consume_closing_brace(source, best);
            }
            best = consume_closing_brace(source, best);
        }
        Stmt::While { cond, body } => {
            best = best.max(expr_end_offset(*cond, arena));
            for &s in body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            if let Some(i) = init {
                best = best.max(stmt_end_offset(*i, arena, source));
            }
            if let Some(c) = cond {
                best = best.max(expr_end_offset(*c, arena));
            }
            if let Some(st) = step {
                best = best.max(stmt_end_offset(*st, arena, source));
            }
            for &s in body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
        }
        Stmt::ForRange {
            start, end, body, ..
        } => {
            best = best.max(expr_end_offset(*start, arena));
            best = best.max(expr_end_offset(*end, arena));
            for &s in body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
        }
        Stmt::Defer { body } | Stmt::Parallel(body) | Stmt::GhostBlock(body) => {
            for &s in body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
        }
        Stmt::Foreach {
            region_expr,
            reductions,
            body,
            ..
        } => {
            best = best.max(expr_end_offset(*region_expr, arena));
            for r in reductions {
                best = best.max(r.span.end);
            }
            for &s in body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
        }
        Stmt::Snapshot { region_expr, body } => {
            best = best.max(expr_end_offset(*region_expr, arena));
            for &s in body {
                best = best.max(stmt_end_offset(s, arena, source));
            }
            best = consume_closing_brace(source, best);
        }
        Stmt::Return(None) | Stmt::Break | Stmt::Continue => {}
    }
    best
}

fn consume_stmt_semi(source: &str, from: u32) -> u32 {
    let bytes = source.as_bytes();
    let mut i = from as usize;
    while i < bytes.len() {
        match bytes[i] {
            b';' => return (i + 1) as u32,
            b' ' | b'\t' | b'\r' | b'(' | b')' | b']' => i += 1,
            b if b.is_ascii_alphanumeric() || b == b'_' => i += 1,
            _ => return from,
        }
    }
    from
}

fn consume_closing_brace(source: &str, from: u32) -> u32 {
    let bytes = source.as_bytes();
    let mut i = from as usize;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' | b';' | b')' | b'{' => i += 1,
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'}' => return (i + 1) as u32,
            _ => return from,
        }
    }
    from
}

fn expr_end_offset(expr_id: ExprId, arena: &AstArena) -> u32 {
    let mut best = arena.expr_span(expr_id).end;
    match arena.expr(expr_id) {
        Expr::Field { base, .. } | Expr::OptionalField { base, .. } => {
            best = best.max(expr_end_offset(*base, arena));
        }
        Expr::NumericConversion { receiver, .. } => {
            best = best.max(expr_end_offset(*receiver, arena));
        }
        Expr::BitIndex { base, bit } => {
            best = best
                .max(expr_end_offset(*base, arena))
                .max(expr_end_offset(*bit, arena));
        }
        Expr::BitSlice { base, hi, lo } => {
            best = best
                .max(expr_end_offset(*base, arena))
                .max(expr_end_offset(*hi, arena))
                .max(expr_end_offset(*lo, arena));
        }
        Expr::Grouped(inner)
        | Expr::Ref(inner)
        | Expr::Move(inner)
        | Expr::Unary { rhs: inner, .. }
        | Expr::Try(inner)
        | Expr::OkVal(Some(inner))
        | Expr::ErrVal(inner)
        | Expr::IsPattern {
            scrutinee: inner, ..
        } => best = best.max(expr_end_offset(*inner, arena)),
        Expr::Binary { lhs, rhs, .. } => {
            best = best
                .max(expr_end_offset(*lhs, arena))
                .max(expr_end_offset(*rhs, arena));
        }
        Expr::Call { callee, args } => {
            best = best.max(expr_end_offset(*callee, arena));
            for &a in args {
                best = best.max(expr_end_offset(a, arena));
            }
        }
        Expr::StructLit { fields, .. } => {
            for &(_, v) in fields {
                best = best.max(expr_end_offset(v, arena));
            }
        }
        Expr::Switch { scrutinee, arms } => {
            best = best.max(expr_end_offset(*scrutinee, arena));
            for arm in arms {
                best = best.max(arm.span.end);
                if let SwitchPattern::Expr(pat) = arm.pattern {
                    best = best.max(expr_end_offset(pat, arena));
                }
                best = best.max(expr_end_offset(arm.value, arena));
            }
        }
        Expr::Query { source, stages } => {
            best = best.max(expr_end_offset(*source, arena));
            for st in stages {
                if let Some(rhs) = st.rhs_region {
                    best = best.max(expr_end_offset(rhs, arena));
                }
                best = best.max(expr_end_offset(st.lambda_body, arena));
            }
        }
        Expr::InterpStr(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    best = best.max(expr_end_offset(*e, arena));
                }
            }
        }
        Expr::Lambda { params, body } => {
            for p in params {
                best = best.max(p.span.end);
            }
            match body {
                LambdaBody::Expr(e) => best = best.max(expr_end_offset(*e, arena)),
                LambdaBody::Block(stmts) => {
                    for &s in stmts {
                        best = best.max(arena.stmt_span(s).end);
                    }
                }
            }
        }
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
    best
}

fn flatten_logical_chain(expr_id: ExprId, arena: &AstArena) -> Option<(&'static str, Vec<ExprId>)> {
    let target_op = match arena.expr(expr_id) {
        Expr::Binary {
            op: BinaryOp::And, ..
        } => BinaryOp::And,
        Expr::Binary {
            op: BinaryOp::Or, ..
        } => BinaryOp::Or,
        _ => return None,
    };
    let mut parts = Vec::new();
    collect_logical_parts(expr_id, target_op, arena, &mut parts);
    if parts.len() >= 2 {
        let op_str = if target_op == BinaryOp::And {
            "&&"
        } else {
            "||"
        };
        Some((op_str, parts))
    } else {
        None
    }
}

fn collect_logical_parts(
    expr_id: ExprId,
    target_op: BinaryOp,
    arena: &AstArena,
    out: &mut Vec<ExprId>,
) {
    if let Expr::Binary { op, lhs, rhs } = arena.expr(expr_id) {
        if *op == target_op {
            collect_logical_parts(*lhs, target_op, arena, out);
            collect_logical_parts(*rhs, target_op, arena, out);
            return;
        }
    }
    out.push(expr_id);
}

fn decl_start(attrs: &[Attr], fallback: u32) -> u32 {
    attrs
        .first()
        .map(|a| a.span.start.saturating_sub(1))
        .unwrap_or(fallback)
}

fn render_attrs(attrs: &[Attr]) -> String {
    let mut parts = Vec::with_capacity(attrs.len());
    for a in attrs {
        if a.args.is_empty() {
            parts.push(a.name.clone());
        } else {
            let rendered_args: Vec<String> = a
                .args
                .iter()
                .map(|arg| match &arg.key {
                    Some(k) => format!("{} = {}", k, canonicalize_fragment(&arg.value)),
                    None => canonicalize_fragment(&arg.value),
                })
                .collect();
            parts.push(format!("{}({})", a.name, rendered_args.join(", ")));
        }
    }
    parts.join(", ")
}

fn render_lattice_spec(spec: &LatticeColSpec) -> String {
    if spec.args.is_empty() {
        format!("lattice({}) ", spec.kind)
    } else {
        let rendered_args: Vec<String> = spec
            .args
            .iter()
            .map(|arg| match &arg.key {
                Some(k) => format!("{} = {}", k, canonicalize_fragment(&arg.value)),
                None => canonicalize_fragment(&arg.value),
            })
            .collect();
        format!("lattice({}, {}) ", spec.kind, rendered_args.join(", "))
    }
}

fn render_reductions(reductions: &[ReduceClause], arena: &AstArena) -> String {
    if reductions.is_empty() {
        return String::new();
    }
    let items: Vec<String> = reductions
        .iter()
        .map(|r| format!("{} : {}", arena.text.resolve(r.acc), r.op.as_str()))
        .collect();
    format!(" reduce({})", items.join(", "))
}

fn render_params(params: &[ParamDecl]) -> String {
    params
        .iter()
        .map(|p| format!("{}{} {}", p.mode.as_prefix(), p.ty.format_dekker(), p.name))
        .collect::<Vec<String>>()
        .join(", ")
}

fn render_effect(eff: &EffectClause) -> String {
    let kw = match eff.kind {
        EffectKind::Reads => "reads",
        EffectKind::Writes => "writes",
        EffectKind::MutatesLayout => "mutates_layout",
    };
    format!("{}({})", kw, eff.targets.join(", "))
}

fn render_contract(c: &ContractClause, arena: &AstArena) -> String {
    let body = if let Some(first_id) = c.expr {
        let mut parts = Vec::with_capacity(1 + c.extra_exprs.len());
        parts.push(format_expr(first_id, arena));
        for &extra_id in &c.extra_exprs {
            parts.push(format_expr(extra_id, arena));
        }
        parts.join(", ")
    } else {
        canonicalize_fragment(&c.expr_text)
    };
    format!("{}({})", c.kind.as_str(), body)
}

fn render_loop_contracts_inline(stmt_id: StmtId, arena: &AstArena) -> String {
    let Some(contracts) = arena.loop_contracts.get(&stmt_id) else {
        return String::new();
    };
    if contracts.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for c in contracts {
        out.push(' ');
        out.push_str(&render_contract(c, arena));
    }
    out
}

fn format_grouped_u32(val: u32) -> String {
    let digits = val.to_string();
    if digits.len() < 4 {
        return digits;
    }
    let mut rev = Vec::with_capacity(digits.len() + digits.len() / 3);
    let mut count = 0u32;
    for b in digits.bytes().rev() {
        if count == 3 {
            rev.push(b'_');
            count = 0;
        }
        rev.push(b);
        count += 1;
    }
    rev.reverse();
    String::from_utf8(rev).unwrap_or(digits)
}

fn format_simple_stmt(stmt_id: StmtId, arena: &AstArena) -> String {
    let ghost_p = if arena.ghost_stmts.contains(&stmt_id) {
        "ghost "
    } else {
        ""
    };
    match arena.stmt(stmt_id) {
        Stmt::VarDecl {
            is_using,
            ty,
            name,
            init,
        } => {
            let using_p = if *is_using { "using " } else { "" };
            let vname = arena.text.resolve(*name);
            let init_s = format_expr(*init, arena);
            match ty {
                Some(t) if arena.const_stmts.contains(&stmt_id) => {
                    format!(
                        "{ghost_p}const {} {} = {}",
                        t.format_dekker(),
                        vname,
                        init_s
                    )
                }
                Some(t) => format!(
                    "{ghost_p}{}{} {} = {}",
                    using_p,
                    t.format_dekker(),
                    vname,
                    init_s
                ),
                None => format!("{ghost_p}{}var {} = {}", using_p, vname, init_s),
            }
        }
        Stmt::Assign { target, op, value } => {
            format!(
                "{ghost_p}{} {} {}",
                format_expr(*target, arena),
                assign_op_str(*op),
                format_expr(*value, arena)
            )
        }
        Stmt::ExprStmt(e) => format!("{ghost_p}{}", format_expr(*e, arena)),
        _ => String::new(),
    }
}

fn format_simple_stmt_wrapped(stmt_id: StmtId, arena: &AstArena, indent: &str) -> String {
    let force_multiline = match arena.stmt(stmt_id) {
        Stmt::VarDecl { init, .. } => matches!(arena.expr(*init), Expr::Switch { .. }),
        Stmt::Assign { value, .. } => matches!(arena.expr(*value), Expr::Switch { .. }),
        Stmt::ExprStmt(e) => matches!(arena.expr(*e), Expr::Switch { .. }),
        _ => false,
    };
    let single = format_simple_stmt(stmt_id, arena);
    if !force_multiline && indent.len() + single.len() < MAX_WIDTH {
        return single;
    }
    let ghost_p = if arena.ghost_stmts.contains(&stmt_id) {
        "ghost "
    } else {
        ""
    };
    match arena.stmt(stmt_id) {
        Stmt::VarDecl {
            is_using,
            ty,
            name,
            init,
        } => {
            let using_p = if *is_using { "using " } else { "" };
            let vname = arena.text.resolve(*name);
            let lhs = match ty {
                Some(t) if arena.const_stmts.contains(&stmt_id) => {
                    format!("{ghost_p}const {} {} = ", t.format_dekker(), vname)
                }
                Some(t) => format!("{ghost_p}{}{} {} = ", using_p, t.format_dekker(), vname),
                None => format!("{ghost_p}{}var {} = ", using_p, vname),
            };
            let rhs = format_expr_wrapped(*init, arena, indent, indent.len() + lhs.len(), 1);
            format!("{}{}", lhs, rhs)
        }
        Stmt::Assign { target, op, value } => {
            let lhs = format!(
                "{ghost_p}{} {} ",
                format_expr(*target, arena),
                assign_op_str(*op)
            );
            let rhs = format_expr_wrapped(*value, arena, indent, indent.len() + lhs.len(), 1);
            format!("{}{}", lhs, rhs)
        }
        Stmt::ExprStmt(e) => format!(
            "{ghost_p}{}",
            format_expr_wrapped(*e, arena, indent, indent.len() + ghost_p.len(), 1)
        ),
        _ => single,
    }
}

fn assign_op_str(op: AssignOp) -> &'static str {
    match op {
        AssignOp::Assign => "=",
        AssignOp::AddAssign => "+=",
        AssignOp::SubAssign => "-=",
        AssignOp::MulAssign => "*=",
        AssignOp::DivAssign => "/=",
    }
}

fn format_expr_wrapped(
    expr_id: ExprId,
    arena: &AstArena,
    indent: &str,
    col_offset: usize,
    trailing_len: usize,
) -> String {
    if let Expr::Switch { scrutinee, arms } = arena.expr(expr_id) {
        let scr_s = format_expr(*scrutinee, arena);
        let arm_indent = format!("{}    ", indent);
        let mut out = format!("switch ({}) {{\n", scr_s);
        for arm in arms {
            let pat_s = format_switch_pattern(&arm.pattern, arena);
            let prefix = format!("{}{}: ", arm_indent, pat_s);
            let val_s = format_expr_wrapped(arm.value, arena, &arm_indent, prefix.len(), 1);
            let _ = writeln!(out, "{}{};", prefix, val_s);
        }
        let _ = write!(out, "{}}}", indent);
        return out;
    }
    let single = format_expr(expr_id, arena);
    if col_offset + single.len() + trailing_len <= MAX_WIDTH {
        return single;
    }
    match arena.expr(expr_id) {
        Expr::Try(inner) => format!(
            "{}?",
            format_expr_wrapped(*inner, arena, indent, col_offset, trailing_len + 1)
        ),
        Expr::OkVal(Some(inner)) => format!(
            "ok {}",
            format_expr_wrapped(*inner, arena, indent, col_offset + 3, trailing_len)
        ),
        Expr::ErrVal(inner) => format!(
            "err {}",
            format_expr_wrapped(*inner, arena, indent, col_offset + 4, trailing_len)
        ),
        Expr::Ref(inner) => format!(
            "ref {}",
            format_expr_wrapped(*inner, arena, indent, col_offset + 4, trailing_len)
        ),
        Expr::Move(inner) => format!(
            "move {}",
            format_expr_wrapped(*inner, arena, indent, col_offset + 5, trailing_len)
        ),
        Expr::Unary { op, rhs } => {
            let op_s = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
            };
            format!(
                "{}{}",
                op_s,
                format_expr_wrapped(*rhs, arena, indent, col_offset + 1, trailing_len)
            )
        }
        Expr::Call { callee, args } if args.len() >= 2 => {
            let callee_s = format_expr(*callee, arena);
            let child_indent = format!("{}    ", indent);
            let mut out = format!("{}(\n", callee_s);
            for &a in args {
                let a_s = format_expr_wrapped(a, arena, &child_indent, child_indent.len(), 1);
                let _ = writeln!(out, "{}{},", child_indent, a_s);
            }
            let _ = write!(out, "{})", indent);
            out
        }
        Expr::StructLit {
            ty_name,
            type_args,
            fields,
            has_default_rest,
        } if !fields.is_empty() => {
            let child_indent = format!("{}    ", indent);
            let mut out = match ty_name {
                Some(sym) if !type_args.is_empty() => {
                    format!(
                        "{}<{}> {{\n",
                        arena.text.resolve(*sym),
                        type_args.join(", ")
                    )
                }
                Some(sym) => format!("{} {{\n", arena.text.resolve(*sym)),
                None => "{\n".to_string(),
            };
            for &(fsym, val) in fields {
                let fname = arena.text.resolve(fsym);
                let prefix = format!("{}{} = ", child_indent, fname);
                let v_s = format_expr_wrapped(val, arena, &child_indent, prefix.len(), 1);
                let _ = writeln!(out, "{}{},", prefix, v_s);
            }
            if *has_default_rest {
                let _ = writeln!(out, "{}..", child_indent);
            }
            let _ = write!(out, "{}}}", indent);
            out
        }
        _ => single,
    }
}

fn is_query_or_coalesced_query(expr_id: ExprId, arena: &AstArena) -> bool {
    match arena.expr(expr_id) {
        Expr::Query { .. } => true,
        Expr::Binary {
            op: BinaryOp::Coalesce,
            lhs,
            ..
        } => matches!(arena.expr(*lhs), Expr::Query { .. }),
        _ => false,
    }
}

fn format_query_multiline(expr_id: ExprId, arena: &AstArena, indent: &str) -> String {
    let stage_indent = format!("{}    ", indent);
    match arena.expr(expr_id) {
        Expr::Binary {
            op: BinaryOp::Coalesce,
            lhs,
            rhs,
        } if matches!(arena.expr(*lhs), Expr::Query { .. }) => {
            let mut out = format_query_multiline(*lhs, arena, indent);
            let _ = write!(out, "\n{}?? {}", stage_indent, format_expr(*rhs, arena));
            out
        }
        Expr::Query { source, stages } => {
            let mut out = format!("query({})", format_expr(*source, arena));
            for st in stages {
                if st.is_zero_arg(arena) {
                    let _ = write!(out, "\n{}|> {}()", stage_indent, st.op);
                } else {
                    let p1 = arena.text.resolve(st.lambda_param);
                    let body = format_expr(st.lambda_body, arena);
                    let lam = match st.second_param {
                        Some(p2) => format!("({}, {}) => {}", p1, arena.text.resolve(p2), body),
                        None => format!("{} => {}", p1, body),
                    };
                    if let Some(rhs) = st.rhs_region {
                        let rhs_s = format_expr(rhs, arena);
                        let _ = write!(out, "\n{}|> {}({}, {})", stage_indent, st.op, rhs_s, lam);
                    } else {
                        let _ = write!(out, "\n{}|> {}({})", stage_indent, st.op, lam);
                    }
                }
            }
            out
        }
        _ => format_expr(expr_id, arena),
    }
}

fn format_expr(expr_id: ExprId, arena: &AstArena) -> String {
    match arena.expr(expr_id) {
        Expr::IntLit(raw) | Expr::FloatLit(raw) => raw.clone(),
        Expr::StrLit(s) => format!("\"{}\"", escape_str(s)),
        Expr::InterpStr(parts) => {
            let mut out = String::from("$\"");
            for part in parts {
                match part {
                    InterpPart::Literal(s) => out.push_str(&escape_interp_str(s)),
                    InterpPart::Expr(e) => {
                        out.push('{');
                        out.push_str(&format_expr(*e, arena));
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
            format!("{}<{}>", arena.text.resolve(*name), type_args.join(", "))
        }
        Expr::Field { base, field } => {
            format!(
                "{}.{}",
                format_expr(*base, arena),
                arena.text.resolve(*field)
            )
        }
        Expr::OptionalField { base, field } => {
            format!(
                "{}?.{}",
                format_expr(*base, arena),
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
                format_expr(*receiver, arena),
                arena.text.resolve(*method),
                arena.text.resolve(*target)
            )
        }
        Expr::BitIndex { base, bit } => {
            format!(
                "{}[{}]",
                format_expr(*base, arena),
                format_expr(*bit, arena)
            )
        }
        Expr::BitSlice { base, hi, lo } => {
            format!(
                "{}[{}..{}]",
                format_expr(*base, arena),
                format_expr(*hi, arena),
                format_expr(*lo, arena)
            )
        }
        Expr::Grouped(inner) => format!("({})", format_expr(*inner, arena)),
        Expr::Unary { op, rhs } => {
            let op_s = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
            };
            format!("{}{}", op_s, format_expr(*rhs, arena))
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
                "{} {} {}",
                format_expr(*lhs, arena),
                op_s,
                format_expr(*rhs, arena)
            )
        }
        Expr::Call { callee, args } => {
            let rendered: Vec<String> = args.iter().map(|&a| format_expr(a, arena)).collect();
            format!("{}({})", format_expr(*callee, arena), rendered.join(", "))
        }
        Expr::StructLit {
            ty_name,
            type_args,
            fields,
            has_default_rest,
        } => {
            let prefix = match ty_name {
                Some(s) if !type_args.is_empty() => {
                    format!("{}<{}> ", arena.text.resolve(*s), type_args.join(", "))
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
                        format!("{} = {}", arena.text.resolve(fsym), format_expr(val, arena))
                    })
                    .collect();
                if *has_default_rest {
                    rendered.push("..".to_string());
                }
                format!("{prefix}{{ {} }}", rendered.join(", "))
            }
        }
        Expr::Switch { scrutinee, arms } => {
            let scr_s = format_expr(*scrutinee, arena);
            let rendered: Vec<String> = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{}: {};",
                        format_switch_pattern(&arm.pattern, arena),
                        format_expr(arm.value, arena)
                    )
                })
                .collect();
            format!("switch ({}) {{ {} }}", scr_s, rendered.join(" "))
        }
        Expr::Try(inner) => format!("{}?", format_expr(*inner, arena)),
        Expr::OutVar(sym) => format!("out var {}", arena.text.resolve(*sym)),
        Expr::Ref(inner) => format!("ref {}", format_expr(*inner, arena)),
        Expr::Move(inner) => format!("move {}", format_expr(*inner, arena)),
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
                Some(bsym) => format!(
                    "{} is {} var {}",
                    format_expr(*scrutinee, arena),
                    kw,
                    arena.text.resolve(*bsym)
                ),
                None => format!("{} is {}", format_expr(*scrutinee, arena), kw),
            }
        }
        Expr::Query { .. } => format_query_multiline(expr_id, arena, ""),
        Expr::Lambda { params, body } => {
            let params_s: Vec<String> = params
                .iter()
                .map(|p| {
                    let pname = arena.text.resolve(p.name);
                    match &p.ty {
                        Some(ty) => format!("{} {}", ty.format_dekker(), pname),
                        None => pname.to_string(),
                    }
                })
                .collect();
            let head = format!("({})", params_s.join(", "));
            match body {
                LambdaBody::Expr(e) => format!("{head} => {}", format_expr(*e, arena)),
                LambdaBody::Block(stmts) => {
                    let body_s: Vec<String> = stmts
                        .iter()
                        .map(|&s| format_lambda_block_stmt(s, arena))
                        .collect();
                    format!("{head} => {{ {} }}", body_s.join(" "))
                }
            }
        }
        Expr::OkVal(None) => "ok".to_string(),
        Expr::OkVal(Some(e)) => format!("ok {}", format_expr(*e, arena)),
        Expr::ErrVal(e) => format!("err {}", format_expr(*e, arena)),
    }
}

fn format_lambda_block_stmts(stmts: &[StmtId], arena: &AstArena) -> String {
    let rendered: Vec<String> = stmts
        .iter()
        .map(|&s| format_lambda_block_stmt(s, arena))
        .collect();
    if rendered.is_empty() {
        "{ }".to_string()
    } else {
        format!("{{ {} }}", rendered.join(" "))
    }
}

fn format_lambda_block_stmt(stmt_id: StmtId, arena: &AstArena) -> String {
    match arena.stmt(stmt_id) {
        Stmt::Return(Some(e)) => format!("return {};", format_expr(*e, arena)),
        Stmt::Return(None) => "return;".to_string(),
        Stmt::Break => "break;".to_string(),
        Stmt::Continue => "continue;".to_string(),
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
            let mut s = format!(
                "{} ({}) {}",
                kw,
                format_expr(*cond, arena),
                format_lambda_block_stmts(then_body, arena)
            );
            if !else_body.is_empty() {
                s.push_str(" else ");
                s.push_str(&format_lambda_block_stmts(else_body, arena));
            }
            s
        }
        Stmt::With {
            var,
            init,
            body,
            else_body,
        } => {
            let mut s = format!(
                "with (var {} = {}) {}",
                arena.text.resolve(*var),
                format_expr(*init, arena),
                format_lambda_block_stmts(body, arena)
            );
            if !else_body.is_empty() {
                s.push_str(" else ");
                s.push_str(&format_lambda_block_stmts(else_body, arena));
            }
            s
        }
        Stmt::While { cond, body } => format!(
            "while ({}){} {}",
            format_expr(*cond, arena),
            render_loop_contracts_inline(stmt_id, arena),
            format_lambda_block_stmts(body, arena)
        ),
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            let init_s = init
                .map(|i| format_simple_stmt(i, arena))
                .unwrap_or_default();
            let cond_s = cond.map(|c| format_expr(c, arena)).unwrap_or_default();
            let step_s = step
                .map(|s| format_simple_stmt(s, arena))
                .unwrap_or_default();
            format!(
                "for ({}; {}; {}){} {}",
                init_s,
                cond_s,
                step_s,
                render_loop_contracts_inline(stmt_id, arena),
                format_lambda_block_stmts(body, arena)
            )
        }
        Stmt::ForRange {
            var,
            start,
            end,
            body,
        } => format!(
            "for (var {} in {}..{}){} {}",
            arena.text.resolve(*var),
            format_expr(*start, arena),
            format_expr(*end, arena),
            render_loop_contracts_inline(stmt_id, arena),
            format_lambda_block_stmts(body, arena)
        ),
        Stmt::Foreach {
            parallel,
            var,
            region_expr,
            reductions,
            body,
        } => {
            let pfx = if *parallel { "parallel " } else { "" };
            let red_s = render_reductions(reductions, arena);
            format!(
                "{}foreach (var {} in {}){}{} {}",
                pfx,
                arena.text.resolve(*var),
                format_expr(*region_expr, arena),
                red_s,
                render_loop_contracts_inline(stmt_id, arena),
                format_lambda_block_stmts(body, arena)
            )
        }
        Stmt::Switch { scrutinee, arms } => {
            let arms_s: Vec<String> = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{}: {}",
                        format_switch_pattern(&arm.pattern, arena),
                        format_lambda_block_stmts(&arm.body, arena)
                    )
                })
                .collect();
            format!(
                "switch ({}) {{ {} }}",
                format_expr(*scrutinee, arena),
                arms_s.join(" ")
            )
        }
        Stmt::Defer { body } => format!("defer {}", format_lambda_block_stmts(body, arena)),
        Stmt::Parallel(body) => format!("parallel {}", format_lambda_block_stmts(body, arena)),
        Stmt::Snapshot { region_expr, body } => format!(
            "snapshot ({}) {}",
            format_expr(*region_expr, arena),
            format_lambda_block_stmts(body, arena)
        ),
        Stmt::GhostBlock(body) => format!("ghost {}", format_lambda_block_stmts(body, arena)),
        _ => format!("{};", format_simple_stmt(stmt_id, arena)),
    }
}

fn format_generic_params(params: &[dekker_front::ast::GenericParam]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let rendered: Vec<String> = params.iter().map(|p| p.format_dekker()).collect();
    format!("<{}>", rendered.join(", "))
}

fn format_switch_pattern(pattern: &SwitchPattern, arena: &AstArena) -> String {
    match pattern {
        SwitchPattern::Expr(pat) => format!("case {}", format_expr(*pat, arena)),
        SwitchPattern::Ok(Some(sym)) => format!("case ok var {}", arena.text.resolve(*sym)),
        SwitchPattern::Ok(None) => "case ok".to_string(),
        SwitchPattern::Err(Some(sym)) => format!("case err var {}", arena.text.resolve(*sym)),
        SwitchPattern::Err(None) => "case err".to_string(),
        SwitchPattern::Some(Some(sym)) => format!("case some var {}", arena.text.resolve(*sym)),
        SwitchPattern::Some(None) => "case some".to_string(),
        SwitchPattern::None => "case none".to_string(),
        SwitchPattern::Default => "default".to_string(),
    }
}

fn escape_interp_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

/// Re-spaces parser-joined fragments (contracts, unit exprs, claim args, attr values)
/// using the same rustfmt whitespace rules as AST expression printing.
fn canonicalize_fragment(src: &str) -> String {
    let tokens = tokenize_fragment(src);
    join_canonical_fragment_tokens(&tokens)
}

fn tokenize_fragment(src: &str) -> Vec<String> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    let mut tokens = Vec::new();
    while pos < len {
        let b = bytes[pos];
        if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
            pos += 1;
            continue;
        }
        if b == b'"' {
            let start = pos;
            pos += 1;
            while pos < len {
                if bytes[pos] == b'\\' && pos + 1 < len {
                    pos += 2;
                } else if bytes[pos] == b'"' {
                    pos += 1;
                    break;
                } else {
                    pos += 1;
                }
            }
            tokens.push(src[start..pos].to_string());
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = pos;
            pos += 1;
            while pos < len && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
            }
            tokens.push(src[start..pos].to_string());
            continue;
        }
        if b.is_ascii_digit() {
            let start = pos;
            if b == b'0' && pos + 1 < len && matches!(bytes[pos + 1], b'x' | b'X' | b'b' | b'B') {
                pos += 2;
                while pos < len && (bytes[pos].is_ascii_hexdigit() || bytes[pos] == b'_') {
                    pos += 1;
                }
            } else {
                while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                    pos += 1;
                }
                if pos + 1 < len && bytes[pos] == b'.' && bytes[pos + 1].is_ascii_digit() {
                    pos += 1;
                    while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                        pos += 1;
                    }
                }
                if pos < len && matches!(bytes[pos], b'f' | b'F' | b'm') {
                    pos += 1;
                }
                if pos + 2 < len && bytes[pos] == b'<' {
                    let mut look = pos + 1;
                    if look < len && (bytes[look].is_ascii_alphabetic() || bytes[look] == b'_') {
                        look += 1;
                        while look < len
                            && (bytes[look].is_ascii_alphanumeric() || bytes[look] == b'_')
                        {
                            look += 1;
                        }
                        if look < len && bytes[look] == b'>' {
                            pos = look + 1;
                        }
                    }
                }
            }
            tokens.push(src[start..pos].to_string());
            continue;
        }
        let next = if pos + 1 < len { bytes[pos + 1] } else { 0 };
        let width = match (b, next) {
            (b'|', b'>')
            | (b'|', b'|')
            | (b'&', b'&')
            | (b'=', b'=')
            | (b'=', b'>')
            | (b'!', b'=')
            | (b'<', b'<')
            | (b'<', b'=')
            | (b'>', b'>')
            | (b'>', b'=')
            | (b'-', b'>')
            | (b'.', b'.')
            | (b':', b':')
            | (b'?', b'?')
            | (b'?', b'.')
            | (b'+', b'%')
            | (b'-', b'%')
            | (b'*', b'%')
            | (b'+', b'|')
            | (b'-', b'|')
            | (b'*', b'|')
            | (b'+', b'=')
            | (b'-', b'=')
            | (b'*', b'=')
            | (b'/', b'=') => 2,
            _ => 1,
        };
        tokens.push(src[pos..pos + width].to_string());
        pos += width;
    }
    tokens
}

fn join_canonical_fragment_tokens(tokens: &[String]) -> String {
    let generic_angle = mark_generic_angles(tokens);
    let mut out = String::new();
    for (i, tok) in tokens.iter().enumerate() {
        if i > 0 && needs_space_before(tokens, i, &generic_angle) {
            out.push(' ');
        }
        out.push_str(tok);
    }
    out
}

fn mark_generic_angles(tokens: &[String]) -> Vec<bool> {
    let mut flags = vec![false; tokens.len()];
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i] == "<" && i > 0 && token_is_value(&tokens[i - 1]) {
            if let Some(close) = generic_close_index(tokens, i) {
                for slot in flags.iter_mut().take(close + 1).skip(i) {
                    *slot = true;
                }
                i = close + 1;
                continue;
            }
        }
        i += 1;
    }
    flags
}

fn generic_close_index(tokens: &[String], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut saw_type_token = false;
    for (j, tok) in tokens.iter().enumerate().skip(open) {
        match tok.as_str() {
            "<" => depth += 1,
            ">" => {
                depth -= 1;
                if depth == 0 {
                    return if saw_type_token { Some(j) } else { None };
                }
            }
            ">>" => {
                if depth < 2 {
                    return None;
                }
                depth -= 2;
                if depth == 0 {
                    return if saw_type_token { Some(j) } else { None };
                }
            }
            "," | "." | "?" => {}
            t if token_is_ident(t) => saw_type_token = true,
            _ => return None,
        }
    }
    None
}

fn needs_space_before(tokens: &[String], i: usize, generic_angle: &[bool]) -> bool {
    let prev = tokens[i - 1].as_str();
    let curr = tokens[i].as_str();

    if curr == ","
        || curr == ";"
        || curr == ")"
        || curr == "]"
        || curr == "."
        || curr == ".."
        || curr == "?"
        || curr == "?."
    {
        return false;
    }
    if prev == "("
        || prev == "["
        || prev == "."
        || prev == ".."
        || prev == "?."
        || prev == "::"
        || curr == "::"
    {
        return false;
    }
    if prev == "!" || prev == "~" {
        return false;
    }
    if prev == "-" && is_unary_minus(tokens, i - 1) {
        return false;
    }
    if curr == "(" && (token_is_value(prev) || prev == ")" || prev == "]") {
        return false;
    }
    if curr == "[" && (token_is_value(prev) || prev == ")" || prev == "]") {
        return false;
    }
    if generic_angle[i] && generic_angle[i - 1] {
        return curr == ",";
    }
    if generic_angle[i] && (prev == "<" || curr == ">" || curr == ">>") {
        return false;
    }
    if generic_angle[i - 1] && (prev == "<" || prev == ">>" || curr == ">") {
        return false;
    }
    if curr == "<" && generic_angle[i] {
        return false;
    }
    if (prev == ">" || prev == ">>")
        && generic_angle[i - 1]
        && (curr == "(" || curr == "[" || curr == "." || curr == "?")
    {
        return false;
    }
    true
}

fn is_unary_minus(tokens: &[String], i: usize) -> bool {
    if tokens.get(i).map(String::as_str) != Some("-") {
        return false;
    }
    if i == 0 {
        return true;
    }
    !token_ends_expression(tokens[i - 1].as_str())
}

fn token_is_ident(tok: &str) -> bool {
    tok.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

fn token_is_number(tok: &str) -> bool {
    tok.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn token_is_value(tok: &str) -> bool {
    token_is_ident(tok) || token_is_number(tok) || tok.starts_with('"')
}

fn token_ends_expression(tok: &str) -> bool {
    token_is_value(tok) || tok == ")" || tok == "]" || tok == "?"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_to_same_line_braces_grouped_usings_doc_comments_and_is_idempotent() {
        let messy = r#"
//!Module level doc
//!Second line

[ModulePolicy(Environment = Std.Env.Sys, Deterministic = true, NoDynamicGrowth = true)]
namespace Demo.Fmt;
using Demo.Core;
using Std.Math;
using Ext.Audio;
using Std.Dsp;
using Std.Math;

///Drone region doc
[Static, Tmr]
region Drones[4096]
{
    f32<m> Altitude;
}

///Steps drones forward.
void Step(Drones d, f32<s> dt)
{
    u32 a = 1;


    u32 b = 2;
    foreach (var e in d)
    {
        if ((e.Altitude > 0.0f<m>) && (dt > 0.0f<s>))
        {
            e.Altitude += 1.0f<m>;
        }
        else
        {
            e.Altitude = 0.0f<m>;
        }
    }
}
"#;
        let first = format_source(messy).expect("format failed");
        assert!(first.starts_with("//! Module level doc\n//! Second line\n\n[ModulePolicy(\n"));
        assert!(first.contains("    NoDynamicGrowth = true,\n)]\n"));
        assert!(first
            .contains("using Std.Dsp;\nusing Std.Math;\n\nusing Ext.Audio;\n\nusing Demo.Core;\n"));
        assert!(first.contains("/// Drone region doc\n[Static, Tmr]\nregion Drones[4_096] {\n"));
        assert!(first.contains("    u32 a = 1;\n\n    u32 b = 2;\n"));
        assert!(first.contains("} else {\n"));

        // Strictly idempotent: fmt(fmt(src)) == fmt(src)
        let second = format_source(&first).expect("second format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn wraps_long_signatures_calls_structs_and_conditions_at_100_chars() {
        let wide = r#"
namespace Demo.Wrap;

enum Mode : u8 { Alpha = 1, Beta = 2 }

struct LongResult { u64 FirstFieldName; u64 SecondFieldName; u64 ThirdFieldName; u64 FourthFieldName; }

LongResult ComputeVeryLongFunctionName(u64 firstParameterValue, u64 secondParameterValue, u64 thirdParameterValue, u64 fourthParameterValue) {
    if (firstParameterValue > 10 && secondParameterValue > 20 && thirdParameterValue > 30 && fourthParameterValue > 40) {
        return LongResult { FirstFieldName = firstParameterValue, SecondFieldName = secondParameterValue, ThirdFieldName = thirdParameterValue, FourthFieldName = fourthParameterValue };
    }
    return ComputeVeryLongFunctionName(firstParameterValue + 1, secondParameterValue + 2, thirdParameterValue + 3, fourthParameterValue + 4);
}
"#;
        let first = format_source(wide).expect("wrap format failed");
        assert!(first.contains("    Alpha = 1,\n    Beta = 2,\n"));
        assert!(first
            .contains("LongResult ComputeVeryLongFunctionName(\n    u64 firstParameterValue,\n"));
        assert!(first.contains("        && secondParameterValue > 20\n"));
        assert!(first.contains(
            "        return LongResult {\n            FirstFieldName = firstParameterValue,\n"
        ));
        assert!(first.contains(
            "    return ComputeVeryLongFunctionName(\n        firstParameterValue + 1,\n"
        ));
        for line in first.lines() {
            assert!(
                line.len() <= MAX_WIDTH,
                "line exceeded {} chars ({}): {}",
                MAX_WIDTH,
                line.len(),
                line
            );
        }
        let second = format_source(&first).expect("second wrap format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn formats_variant_region_and_switch_idempotently() {
        let messy = r#"
namespace Demo.VariantFmt;

[Static]
variant region Nodes[1024]
{
    u32 Line;
    case Lit
    {
        u64 Value;
    }
    case Add
    {
        Id<Nodes> Left;
    }
}

u64 Eval(in Nodes n, Id<Nodes> id)
{
    if (!n.TryGet(id, out var cur))
    {
        return 0;
    }
    switch (cur.Tag)
    {
        case NodesTag.Lit:
        {
            return cur.Value;
        }
        default:
        {
            return 0;
        }
    }
}
"#;
        let first = format_source(messy).expect("variant format failed");
        assert!(first.contains("variant region Nodes[1_024] {\n"));
        assert!(first.contains("    case Lit {\n"));
        assert!(first.contains("    switch (cur.Tag) {\n"));
        assert!(first.contains("        case NodesTag.Lit: {\n"));
        let second = format_source(&first).expect("second variant format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn formats_contract_is_keyword_and_typed_optional_locals() {
        let src = r#"
namespace Demo.Contracts;
unit mps = m / s;
i32 Clamp(i32 x)
    requires(x is ok)
    ensures(result is some)
{
    i32? maybe = 1;
    i32? missing = none;
    return x;
}
"#;
        let formatted = format_source(src).expect("contract format failed");
        assert!(
            formatted.contains("requires(x is ok)"),
            "formatted contracts must reprint `is`, got:\n{}",
            formatted
        );
        assert!(
            !formatted.contains("KwIs"),
            "formatter leaked Debug token names:\n{}",
            formatted
        );
        assert!(formatted.contains("ensures(result is some)"));
        assert!(formatted.contains("i32? maybe = 1;"));
        assert!(formatted.contains("i32? missing = none;"));
        let second = format_source(&formatted).expect("second contract format failed");
        assert_eq!(formatted, second);
    }

    #[test]
    fn formats_numeric_conversions_and_preserves_comparison_angles() {
        let src = r#"
namespace Demo.NumericConversions;
u16 Narrow(u64 value) { return value.ClampTo<u16>(); }
u16? Maybe(u64 value) { return value.TryTo<u16>(); }
u64 Widen(u32 value) { return value.ProvenTo<u64>(); }
bool IsBelow(u64 value, u64 limit) { return value < limit; }
"#;
        let formatted = format_source(src).expect("conversion format failed");
        assert!(formatted.contains("value.ClampTo<u16>()"));
        assert!(formatted.contains("value.TryTo<u16>()"));
        assert!(formatted.contains("value.ProvenTo<u64>()"));
        assert!(formatted.contains("value < limit"));
        assert_eq!(
            format_source(&formatted).expect("second conversion format failed"),
            formatted
        );
    }

    #[test]
    fn enforces_rustfmt_whitespace_rules_and_is_idempotent() {
        let messy = "namespace Demo.Ws;\r\n\r\nenum Mode:u8 {\r\n    Alpha=1,\r\n    Beta=2,\r\n}\r\n\r\ni32 Clamp(i32 x,i32 lo,i32 hi)\r\n    requires(-1<0)\r\n    requires(!false)\r\n{\r\n    i32 y = x+1;   \r\n    i32 z = -y;\r\n    if(!true) {\r\n        return lo;\r\n    }\r\n    var bits = x[1..3];\r\n    var field = Mode.Alpha;\r\n    return Clamp(x,lo,hi);\r\n}\r\n";
        let formatted = format_source(messy).expect("whitespace format failed");

        assert!(
            !formatted.contains('\t'),
            "formatted output must not contain tabs:\n{}",
            formatted
        );
        assert!(
            !formatted.contains('\r'),
            "CRLF input must become LF:\n{}",
            formatted
        );
        assert!(
            formatted.lines().all(|line| line == line.trim_end()),
            "formatted output must not keep trailing whitespace:\n{}",
            formatted
        );
        assert!(
            formatted.ends_with('\n') && !formatted.ends_with("\n\n"),
            "formatted output must end with exactly one trailing newline"
        );
        assert!(
            formatted.contains("enum Mode : u8 {"),
            "space after colon required:\n{}",
            formatted
        );
        assert!(
            formatted.contains("i32 Clamp(i32 x, i32 lo, i32 hi)"),
            "space after comma required:\n{}",
            formatted
        );
        assert!(
            !formatted.contains(" ,") && !formatted.contains(" ;"),
            "no space before comma or semicolon:\n{}",
            formatted
        );
        assert!(
            formatted.contains("x + 1"),
            "spaces around binary operators required:\n{}",
            formatted
        );
        assert!(
            formatted.contains("requires(-1 < 0)"),
            "tight unary minus and spaced comparison required:\n{}",
            formatted
        );
        assert!(
            formatted.contains("requires(!false)"),
            "tight unary bang required:\n{}",
            formatted
        );
        assert!(
            formatted.contains("i32 z = -y;"),
            "tight unary minus on locals required:\n{}",
            formatted
        );
        assert!(
            formatted.contains("if (!true)"),
            "tight unary bang in conditions required:\n{}",
            formatted
        );
        assert!(
            formatted.contains("Mode.Alpha"),
            "tight dots required:\n{}",
            formatted
        );
        assert!(
            formatted.contains("x[1..3]"),
            "tight ranges required:\n{}",
            formatted
        );
        assert!(
            !formatted.contains(". ") && !formatted.contains(" .") && !formatted.contains(".. "),
            "no spaces around `.` or `..`:\n{}",
            formatted
        );

        let compact_if =
            "namespace Demo.If;\nvoid F() {\n    if(!true) { return; }\n    return;\n}\n";
        let compact_fmt = format_source(compact_if).expect("compact if format failed");
        let compact_again = format_source(&compact_fmt).expect("second compact if format failed");
        assert_eq!(compact_fmt, compact_again);

        let with_tabs = "namespace Demo.Tabs;\nvoid F() {\n\treturn;\n}\n";
        let tabbed = format_source(with_tabs).expect("tab format failed");
        assert!(
            !tabbed.contains('\t'),
            "tab indentation must become spaces:\n{}",
            tabbed
        );

        let second = format_source(&formatted).expect("second whitespace format failed");
        assert_eq!(formatted, second);
        let second_tabs = format_source(&tabbed).expect("second tab format failed");
        assert_eq!(tabbed, second_tabs);
    }

    #[test]
    fn formats_constants_comptime_branches_characters_and_shifts_idempotently() {
        let src = r#"
namespace Demo.Comptime;
const u32 CAPACITY=1<<4;
region Items[CAPACITY]{u32 Value;}
u32 Read() {
    const u32 Local=1+2<<3;
    var ch='x';
    var quote='"'; // retained after a quote character
    comptime if(true) { return Local>>1; } else { return ch; }
}
"#;
        let formatted = format_source(src).expect("comptime format failed");
        assert!(formatted.contains("const u32 CAPACITY = 1 << 4;"));
        assert!(formatted.contains("region Items[CAPACITY] {"));
        assert!(formatted.contains("const u32 Local = 1 + 2 << 3;"));
        assert!(formatted.contains("var ch = 'x';"));
        assert!(formatted.contains("var quote = '\"';"));
        assert!(formatted.contains("// retained after a quote character"));
        assert!(formatted.contains("comptime if (true) {"));
        assert!(formatted.contains("return Local >> 1;"));
        assert_eq!(
            format_source(&formatted).expect("second comptime format failed"),
            formatted
        );
        assert_eq!(canonicalize_fragment("Outer<Inner<T>>"), "Outer<Inner<T>>");
        assert_eq!(canonicalize_fragment("value >> 1"), "value >> 1");
        assert_eq!(canonicalize_fragment("value << 1"), "value << 1");
    }

    #[test]
    fn in_tree_stage0_examples_are_already_canonical() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        let mut stack = vec![root];
        let mut checked = 0usize;
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("read examples dir") {
                let entry = entry.expect("example entry");
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("dk") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("read example");
                let formatted = format_source(&source).unwrap_or_else(|_| {
                    panic!("example failed to parse: {}", path.display());
                });
                assert_eq!(
                    source.replace("\r\n", "\n"),
                    formatted,
                    "example is not fmt-clean: {}",
                    path.display()
                );
                checked += 1;
            }
        }
        assert!(checked >= 6, "expected to check Stage 0 example modules");
    }

    #[test]
    fn formats_proven_id_with_and_optional_field_idempotently() {
        let messy = r#"
namespace Demo.ProvenFmt;

[Monotonic]
region Nodes[64]
{
    u32 Val;
    u32 Out;
}

u32 Demo(Nodes nodes, ProvenId<Nodes> pid, Id<Nodes> id)
{
    nodes[pid].Out = nodes[pid].Val;
    u32 fallback = nodes.Get(id)?.Val ?? 0;
    with (var e = nodes.Get(id))
    {
        e.Out = e.Val + fallback;
    }
    else
    {
        return 0;
    }
    return nodes[pid].Out;
}
"#;
        let first = format_source(messy).expect("proven/with format failed");
        assert!(first.contains("ProvenId<Nodes> pid"));
        assert!(first.contains("nodes[pid].Out = nodes[pid].Val;"));
        assert!(first.contains("u32 fallback = nodes.Get(id)?.Val ?? 0;"));
        assert!(first.contains("with (var e = nodes.Get(id)) {\n"));
        assert!(first.contains("} else {\n"));
        let second = format_source(&first).expect("second proven/with format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn formats_frame_resizable_and_flip_frame_idempotently() {
        let messy = r#"
namespace Demo.FrameResizableFmt;

[Frame]
region Scratch[64]
{
    u32 Val;
}

[Resizable]
region DynA[32]
{
    u32 Val;
}

[Resizable(4096)]
region DynB[32]
{
    u32 Val;
}

[Resizable(Max=8192)]
region DynC[32]
{
    u32 Val;
}

void Reset(Scratch s)
{
    s.FlipFrame();
}
"#;
        let first = format_source(messy).expect("frame/resizable format failed");
        assert!(first.contains("[Frame]\nregion Scratch[64] {\n"));
        assert!(first.contains("[Resizable]\nregion DynA[32] {\n"));
        assert!(first.contains("[Resizable(4096)]\nregion DynB[32] {\n"));
        assert!(first.contains("[Resizable(Max = 8192)]\nregion DynC[32] {\n"));
        assert!(first.contains("    s.FlipFrame();\n"));
        let second = format_source(&first).expect("second frame/resizable format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn formats_strict_epoch_try_spawn_and_retired_count_idempotently() {
        let messy = r#"
namespace Demo.StrictEpochFmt;

[Static,StrictEpoch]
region Slots[1024]
{
    u32 Value;
}

u32 Exercise(Slots r)
{
    if(r.TrySpawn() is some var id1)
    {
        if(r.TryGet(id1,out var cur))
        {
            cur.Value=r.RetiredCount;
        }
        r.Destroy(id1);
    }
    var opt=r.TrySpawnDefault();
    if(opt is some var id2)
    {
        r.Destroy(id2);
    }
    return r.RetiredCount;
}
"#;
        let first = format_source(messy).expect("strict epoch format failed");
        assert!(first.contains("[Static, StrictEpoch]\nregion Slots[1_024] {\n"));
        assert!(first.contains("    if (r.TrySpawn() is some var id1) {\n"));
        assert!(first.contains("            cur.Value = r.RetiredCount;\n"));
        assert!(first.contains("    var opt = r.TrySpawnDefault();\n"));
        assert!(first.contains("    return r.RetiredCount;\n"));
        let second = format_source(&first).expect("second strict epoch format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn formats_compact_and_ref_args_idempotently() {
        let messy = r#"
namespace Demo.CompactFmt;

region Nodes[64]
{
    u32 Val;
}

region Edges[64]
{
    Id<Nodes> From;
    Id<Nodes>? To;
}

region Items[64]
{
    Id<Nodes> Owner;
}

void Tidy(Nodes r,Edges edges,Items items)
{
    r.Compact();
    r.Compact(ref edges,ref items);
}
"#;
        let first = format_source(messy).expect("compact format failed");
        assert!(first.contains("    r.Compact();\n"));
        assert!(first.contains("    r.Compact(ref edges, ref items);\n"));
        let second = format_source(&first).expect("second compact format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn formats_move_owned_id_span_owned_region_and_page_flip_idempotently() {
        let messy = r#"
namespace Demo.P25Fmt;

columns NodeCols
{
    u32 Val;
    Id<Self>? Next;
}

[PageFlip]
region Buffers[64]
{
    u32 Value;
}

OwnedRegion<NodeCols,64> BuildIsland()
{
    var g=OwnedRegion<NodeCols,64>.Init();
    var a=g.Spawn();
    g[a].Val=7;
    return move g;
}

u32 ReadSpan(ReadOnlySpan<u8> ro,Span<u32> rw)
{
    rw[0]=ro.Len;
    return rw[0];
}

void Exercise(Buffers dst,Buffers src,move OwnedId<Buffers> h)
{
    var moved=move h;
    dst.Release(move moved);
    dst.PageFlip(move src);
    var isl=BuildIsland();
    isl.Drop();
}
"#;
        let first = format_source(messy).expect("p25 format failed");
        assert!(first.contains("[PageFlip]\nregion Buffers[64] {\n"));
        assert!(first.contains("OwnedRegion<NodeCols, 64> BuildIsland() {\n"));
        assert!(first.contains("    var g = OwnedRegion<NodeCols, 64>.Init();\n"));
        assert!(first.contains("    return move g;\n"));
        assert!(first.contains("u32 ReadSpan(ReadOnlySpan<u8> ro, Span<u32> rw) {\n"));
        assert!(
            first.contains("void Exercise(Buffers dst, Buffers src, move OwnedId<Buffers> h) {\n")
        );
        assert!(first.contains("    var moved = move h;\n"));
        assert!(first.contains("    dst.Release(move moved);\n"));
        assert!(first.contains("    dst.PageFlip(move src);\n"));
        let second = format_source(&first).expect("second p25 format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn formats_derived_cascade_snapshot_interned_append_delta_and_chunks_idempotently() {
        let messy = r#"
namespace Demo.P26Fmt;

columns RectCols
{
    u32 W;
    u32 H;
    derived u32 Area=W*H;
}

[Snapshot]
region World[64]
{
    include RectCols;
    u32 Scale;
    derived u32 ScaledArea=Area*Scale;
}

region Entities[64]
{
    [CascadeFrom(World)]Id<World> Parent;
    u32 Hp;
}

[Interned]
region Symbols[128]
{
    u64 Hash;
    u32 Len;
}

[AppendDelta(64)]
region Events[128]
{
    u64 Seq;
}

variant region Shapes[64]
{
    u32 TagId;
    case Box
    {
        u32 Side;
        derived u32 Perim=Side*4;
    }
}

void RunSnap(World w)
{
    snapshot(w)
    {
        foreach (var row in w)
        {
            row.Scale+=1;
        }
    }
}

void RunChunks(ChunkPool<Entities> pool,ChunkRange<Entities> range,SliceBuilder<Entities> sb)
{
    return;
}
"#;
        let first = format_source(messy).expect("p26 format failed");
        assert!(first.contains("    derived u32 Area = W * H;\n"));
        assert!(first.contains("[Snapshot]\nregion World[64] {\n"));
        assert!(first.contains("    derived u32 ScaledArea = Area * Scale;\n"));
        assert!(first.contains("    [CascadeFrom(World)] Id<World> Parent;\n"));
        assert!(first.contains("[Interned]\nregion Symbols[128] {\n"));
        assert!(first.contains("[AppendDelta(64)]\nregion Events[128] {\n"));
        assert!(first.contains("        derived u32 Perim = Side * 4;\n"));
        assert!(first.contains("    snapshot (w) {\n"));
        assert!(first.contains(
            "void RunChunks(ChunkPool<Entities> pool, ChunkRange<Entities> range, SliceBuilder<Entities> sb) {\n"
        ));
        let second = format_source(&first).expect("second p26 format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn p27_formats_phases_phased_regions_and_migrations_idempotently() {
        let messy = r#"
namespace P27.Fmt;

pub phase Life{Boot->Active->Persist;}

[Persistent]
region StoreV1[128] in Life.Active
{
    u64 Key;
    u32 Score;
    u8 Old;
}

[Persistent]
region StoreV2[128] in Life.Persist
{
    u64 Key;
    u64 Points;
    u32 Bonus;
}

migrate region StoreV1->StoreV2
{
    keep Key;
    transform Score->Points=Score.ProvenTo<u64>()*2;
    drop Old;
    add Bonus=100;
}
"#;
        let first = format_source(messy).expect("p27 format failed");
        assert!(first.contains("pub phase Life { Boot -> Active -> Persist; }\n"));
        assert!(first.contains("region StoreV1[128] in Life.Active {\n"));
        assert!(first.contains("region StoreV2[128] in Life.Persist {\n"));
        assert!(first.contains("migrate region StoreV1 -> StoreV2 {\n"));
        assert!(first.contains("    keep Key;\n"));
        assert!(first.contains("    transform Score -> Points = Score.ProvenTo<u64>() * 2;\n"));
        assert!(first.contains("    drop Old;\n"));
        assert!(first.contains("    add Bonus = 100;\n"));
        let second = format_source(&first).expect("second p27 format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn p29_formats_reduce_interface_effects_multiquery_and_lattice_idempotently() {
        let messy = r#"
namespace P29.Fmt;

pub lattice u64 MaxJoin(u64 a,u64 b){if(a>=b){return a;}return b;}

interface Stepper{void Step(Nodes n)reads(n.Key)writes(n.Score)requires(true);}

[Replicated]
region Nodes[64]
{
    u32 Key;
    lattice(MaxJoin) u64 Score;
    lattice(Lww,clock=UpdatedAt) u64 Payload;
    u64 UpdatedAt;
}

region Orders[64]{u32 NodeKey;u64 Amount;}

u64 Run(in Nodes n,in Orders o)
{
    u64 total=0;
    u64 peak=0;
    parallel foreach(var e in n)reduce(total:+,peak:max){total+=e.Score;peak=e.Score;}
    u32 cnt=query(n)|>where(x=>x.Score>0)|>count();
    return query(n)|>join(o,(a,b)=>a.Key==b.NodeKey)|>sum((a,b)=>b.Amount)??total;
}
"#;
        let first = format_source(messy).expect("p29 format failed");
        assert!(first.contains("pub lattice u64 MaxJoin(u64 a, u64 b) {\n"));
        assert!(
            first.contains("    void Step(Nodes n) reads(n.Key) writes(n.Score) requires(true);\n")
        );
        assert!(first.contains("    lattice(MaxJoin) u64 Score;\n"));
        assert!(first.contains("    lattice(Lww, clock = UpdatedAt) u64 Payload;\n"));
        assert!(
            first.contains("    parallel foreach (var e in n) reduce(total : +, peak : max) {\n")
        );
        assert!(first.contains("|> count()"));
        assert!(first.contains("|> join(o, (a, b) => a.Key == b.NodeKey)"));
        assert!(first.contains("|> sum((a, b) => b.Amount)"));
        let second = format_source(&first).expect("second p29 format failed");
        assert_eq!(first, second);
    }

    #[test]
    fn p31_formats_typed_contracts_loop_contracts_and_ghost_items_idempotently() {
        let messy = r#"
namespace P31.Fmt;

columns AuditCols
{
    ghost u64 ShadowTotal;
}

region Accounts[64]
{
    include AuditCols;
    u64 Balance;
    ghost u64 GhostCount;
}

interface Meter
{
    u64 Measure(u64 x,u64 y)requires(x>0=>y>0)decreases(x);
}

pub ghost u64 SpecAdd(u64 a,u64 b)requires(a>0=>b>=0)ensures(result==a+b)decreases(a,b)
{
    return a+b;
}

u64 Accumulate(Accounts a,u64 n)requires(n>0=>n<=100)ensures(result>=old(n))decreases(n)
{
    ghost u64 seen=0;
    u64 total=n;
    u64 i=0;
    while(i<n)invariant(i<=n)decreases(n-i)
    {
        ghost{seen+=1;}
        i+=1;
    }
    for(u64 j=0;j<n;j+=1)invariant(j<=n)decreases(n-j)
    {
        ghost seen+=1;
    }
    for(var k in 0..n)invariant(k<=n)decreases(n-k)
    {
        total+=k;
    }
    foreach(var e in a)invariant(total>=0)
    {
        total+=e.Balance;
    }
    return total;
}
"#;
        let first = format_source(messy).expect("p31 format failed");
        assert!(first.contains("    ghost u64 ShadowTotal;\n"), "{first}");
        assert!(first.contains("    ghost u64 GhostCount;\n"), "{first}");
        assert!(
            first
                .contains("    u64 Measure(u64 x, u64 y) requires(x > 0 => y > 0) decreases(x);\n"),
            "{first}"
        );
        assert!(
            first.contains(
                "pub ghost u64 SpecAdd(u64 a, u64 b)\n    requires(a > 0 => b >= 0)\n    ensures(result == a + b)\n    decreases(a, b) {\n"
            ),
            "{first}"
        );
        assert!(
            first.contains(
                "u64 Accumulate(Accounts a, u64 n)\n    requires(n > 0 => n <= 100)\n    ensures(result >= old(n))\n    decreases(n) {\n"
            ),
            "{first}"
        );
        assert!(first.contains("    ghost u64 seen = 0;\n"), "{first}");
        assert!(
            first.contains(
                "    while (i < n)\n        invariant(i <= n)\n        decreases(n - i) {\n"
            ),
            "{first}"
        );
        assert!(
            first.contains("        ghost {\n            seen += 1;\n        }\n"),
            "{first}"
        );
        assert!(
            first.contains(
                "    for (u64 j = 0; j < n; j += 1)\n        invariant(j <= n)\n        decreases(n - j) {\n"
            ),
            "{first}"
        );
        assert!(first.contains("        ghost seen += 1;\n"), "{first}");
        assert!(
            first.contains(
                "    for (var k in 0..n)\n        invariant(k <= n)\n        decreases(n - k) {\n"
            ),
            "{first}"
        );
        assert!(
            first.contains("    foreach (var e in a)\n        invariant(total >= 0) {\n"),
            "{first}"
        );
        let second = format_source(&first).expect("second p31 format failed");
        assert_eq!(first, second);
    }
}
