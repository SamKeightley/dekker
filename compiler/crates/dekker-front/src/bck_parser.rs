#![forbid(unsafe_code)]

//! Strict `k=1` `LL(1)` Clean C-Brace (`.bck`) recursive-descent parser targeting
//! Dekker's unified SoA `Module` AST (Phase U1).

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{
    format_expr_canonical, AssignOp, Attr, AttrArg, BckFieldMeta, BckFnMeta, BckParamMeta,
    BckSchemaMeta, BckTypeMeta, BinaryOp, ConstDecl, ContractClause, ContractKind, EffectDecl,
    ExecProfile, Expr, ExprId, FieldDecl, FnBody, FnDecl, GenericParam, InterfaceMethodSig, Module,
    OwnershipCap, ParamDecl, ParamMode, StateSetDecl, Stmt, StmtId, StructDecl, SwitchArm,
    SwitchPattern, SyntaxStyle, TypeAliasDecl, TypeRef, UnaryOp, ValueVariantArm, ValueVariantDecl,
    VerifyBlockDecl,
};
use crate::bck_lexer::{lex_bck, BckToken, BckTokenKind};
use crate::diag::{is_bck_builtin_type_name, DiagnosticBag, Span};

const MAX_PARSE_DEPTH: usize = 128;

/// Parses Clean C-Brace (`.bck`) source into Dekker's unified SoA `Module` AST.
pub fn parse_bck_module(source: &str, diags: &mut DiagnosticBag) -> Module {
    let tokens = lex_bck(source, diags);
    let mut parser = BckParser {
        tokens,
        pos: 0,
        diags,
        module: Module {
            syntax_style: SyntaxStyle::Clean,
            ..Module::default()
        },
        depth: 0,
        range_exprs: BTreeMap::new(),
        active_brands: BTreeSet::new(),
    };
    parser.parse_file();
    parser.apply_export_visibility();
    parser.module
}

#[derive(Default)]
struct ParsedDeclAttrs {
    attrs: Vec<Attr>,
    profiles: Vec<(ExecProfile, Span)>,
    is_tail: bool,
    isr_vector: Option<u32>,
    isr_max_stack: Option<u64>,
    max_scratch: Option<u64>,
    since_version: Option<u32>,
}

struct ParsedTypeParams {
    type_params: Vec<String>,
    generic_params: Vec<GenericParam>,
    raw_params: Vec<String>,
    brands: Vec<String>,
}

struct BckParser<'a> {
    tokens: Vec<BckToken>,
    pos: usize,
    diags: &'a mut DiagnosticBag,
    module: Module,
    depth: usize,
    range_exprs: BTreeMap<ExprId, (ExprId, ExprId)>,
    active_brands: BTreeSet<String>,
}

impl<'a> BckParser<'a> {
    fn with_depth<T>(&mut self, fallback: T, f: impl FnOnce(&mut Self) -> T) -> T {
        if self.depth >= MAX_PARSE_DEPTH {
            let span = self.peek_span();
            self.diags
                .error("DK-E140", "parse", "maximum nesting depth exceeded", span);
            if !matches!(
                self.peek(),
                BckTokenKind::RBrace
                    | BckTokenKind::RParen
                    | BckTokenKind::RBracket
                    | BckTokenKind::Newline
                    | BckTokenKind::Eof
            ) {
                self.advance();
            }
            return fallback;
        }
        self.depth += 1;
        let res = f(self);
        self.depth -= 1;
        res
    }

    fn peek(&self) -> &BckTokenKind {
        self.tokens
            .get(self.pos)
            .map(|t| &t.kind)
            .unwrap_or(&BckTokenKind::Eof)
    }

    fn peek_at(&self, offset: usize) -> &BckTokenKind {
        self.tokens
            .get(self.pos + offset)
            .map(|t| &t.kind)
            .unwrap_or(&BckTokenKind::Eof)
    }

    fn peek_span(&self) -> Span {
        self.tokens
            .get(self.pos)
            .map(|t| t.span)
            .unwrap_or_default()
    }

    fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens
                .get(self.pos - 1)
                .map(|t| t.span)
                .unwrap_or_default()
        } else {
            self.peek_span()
        }
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek(), BckTokenKind::Eof)
    }

    fn advance(&mut self) -> BckToken {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            if !matches!(tok.kind, BckTokenKind::Eof) {
                self.pos += 1;
            }
            tok
        } else {
            BckToken {
                kind: BckTokenKind::Eof,
                span: Span::default(),
            }
        }
    }

    fn eat(&mut self, expected: &BckTokenKind) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    /// Consumes `:=` (`Bind`) or recovers silently from `BareEq` (which already emitted `DK-E150`).
    fn eat_bind(&mut self) -> bool {
        if matches!(self.peek(), BckTokenKind::Bind | BckTokenKind::BareEq) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_bind(&mut self, context: &str) -> bool {
        if self.eat_bind() {
            true
        } else {
            let span = self.peek_span();
            self.diags.error(
                "DK-E100",
                "parse",
                format!("expected `:=` in {context}, found {:?}", self.peek()),
                span,
            );
            false
        }
    }

    fn expect(&mut self, expected: &BckTokenKind, label: &str) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            let span = self.peek_span();
            self.diags.error(
                "DK-E100",
                "parse",
                format!("expected {label}, found {:?}", self.peek()),
                span,
            );
            false
        }
    }

    fn expect_ident(&mut self, label: &str) -> Option<(String, Span)> {
        let tok = self.advance();
        match tok.kind {
            BckTokenKind::Ident(name) => Some((name, tok.span)),
            other => {
                self.diags.error(
                    "DK-E100",
                    "parse",
                    format!("expected {label} identifier, found {other:?}"),
                    tok.span,
                );
                None
            }
        }
    }

    fn skip_newlines(&mut self) {
        while self.eat(&BckTokenKind::Newline) {}
    }

    fn eat_terminator(&mut self) {
        if !self.eat(&BckTokenKind::Newline)
            && !matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof)
        {
            let span = self.peek_span();
            self.diags.error(
                "DK-E100",
                "parse",
                format!(
                    "expected newline at end of statement, found {:?}",
                    self.peek()
                ),
                span,
            );
            self.sync_to_line_or_brace();
        }
    }

    fn sync_to_line_or_brace(&mut self) {
        let start = self.pos;
        let mut paren = 0u32;
        let mut bracket = 0u32;
        while !self.is_eof() {
            match self.peek() {
                BckTokenKind::LParen => {
                    paren += 1;
                    self.advance();
                }
                BckTokenKind::RParen if paren > 0 => {
                    paren -= 1;
                    self.advance();
                }
                BckTokenKind::LBracket => {
                    bracket += 1;
                    self.advance();
                }
                BckTokenKind::RBracket if bracket > 0 => {
                    bracket -= 1;
                    self.advance();
                }
                BckTokenKind::Newline if paren == 0 && bracket == 0 => {
                    self.advance();
                    break;
                }
                BckTokenKind::RBrace if paren == 0 && bracket == 0 => {
                    break;
                }
                _ => {
                    self.advance();
                }
            }
        }
        if self.pos == start && !self.is_eof() {
            self.advance();
        }
    }

    fn skip_balanced_parens(&mut self) -> Span {
        let mut depth = 1u32;
        let mut last = self.prev_span();
        while !self.is_eof() && depth > 0 {
            let tok = self.advance();
            last = tok.span;
            match tok.kind {
                BckTokenKind::LParen => depth += 1,
                BckTokenKind::RParen => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        last
    }

    fn skip_balanced_braces_if_open(&mut self) {
        self.skip_newlines();
        if !self.eat(&BckTokenKind::LBrace) {
            return;
        }
        let mut depth = 1u32;
        while !self.is_eof() && depth > 0 {
            match self.advance().kind {
                BckTokenKind::LBrace => depth += 1,
                BckTokenKind::RBrace => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        self.eat(&BckTokenKind::Newline);
    }

    fn parse_file(&mut self) {
        self.skip_newlines();
        let mut pending_attrs = self.parse_decl_attrs();
        let header_attr_end_line = self.prev_span().line;
        self.skip_newlines();

        if matches!(self.peek(), BckTokenKind::KwModule) {
            for (prof, pspan) in pending_attrs.profiles.drain(..) {
                self.apply_profile(prof, pspan);
            }
            self.parse_module_header();
            pending_attrs = ParsedDeclAttrs::default();
        } else if !pending_attrs.profiles.is_empty() {
            // Standalone file-header `@profile(...)` when `module` is omitted (EOF, before `import`,
            // or separated by a blank line from the first top-level declaration).
            let next_line = self.peek_span().line;
            let detached_from_item = self.is_eof()
                || matches!(self.peek(), BckTokenKind::KwImport)
                || (header_attr_end_line > 0 && next_line > header_attr_end_line + 1);
            if detached_from_item {
                for (prof, pspan) in pending_attrs.profiles.drain(..) {
                    self.apply_profile(prof, pspan);
                }
            }
        }

        while !self.is_eof() {
            self.skip_newlines();
            if self.is_eof() {
                break;
            }
            let decl_attrs = if matches!(self.peek(), BckTokenKind::At) {
                let mut parsed = self.parse_decl_attrs();
                if !pending_attrs.attrs.is_empty() {
                    let mut combined = pending_attrs.attrs;
                    combined.append(&mut parsed.attrs);
                    parsed.attrs = combined;
                }
                if !pending_attrs.profiles.is_empty() {
                    let mut combined_profs = pending_attrs.profiles;
                    combined_profs.append(&mut parsed.profiles);
                    parsed.profiles = combined_profs;
                }
                parsed.is_tail |= pending_attrs.is_tail;
                if parsed.isr_vector.is_none() {
                    parsed.isr_vector = pending_attrs.isr_vector;
                }
                if parsed.isr_max_stack.is_none() {
                    parsed.isr_max_stack = pending_attrs.isr_max_stack;
                }
                if parsed.max_scratch.is_none() {
                    parsed.max_scratch = pending_attrs.max_scratch;
                }
                if parsed.since_version.is_none() {
                    parsed.since_version = pending_attrs.since_version;
                }
                pending_attrs = ParsedDeclAttrs::default();
                parsed
            } else {
                std::mem::take(&mut pending_attrs)
            };

            self.skip_newlines();
            if self.is_eof() {
                self.reject_non_main_profiles(&decl_attrs);
                break;
            }

            let before = self.pos;
            match self.peek() {
                BckTokenKind::KwImport => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_import();
                }
                BckTokenKind::KwConst => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_const();
                }
                BckTokenKind::KwType => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_type_alias(decl_attrs);
                }
                BckTokenKind::KwState => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_state_decl();
                }
                BckTokenKind::KwSchema => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_schema_decl(decl_attrs);
                }
                BckTokenKind::KwVariant => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_variant_decl(decl_attrs);
                }
                BckTokenKind::KwEffect => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_effect_decl(decl_attrs);
                }
                BckTokenKind::KwFn => self.parse_fn_decl(decl_attrs),
                BckTokenKind::KwVerify => {
                    self.reject_non_main_profiles(&decl_attrs);
                    self.parse_verify_decl();
                }
                _ => {
                    self.reject_non_main_profiles(&decl_attrs);
                    if self.looks_like_prefix_type_decl() {
                        let span = self.peek_span();
                        self.diags.error(
                            "DK-E154",
                            "syntax",
                            "C-style prefix type declarations are forbidden in Clean C-Brace (`.bck`) syntax; use postfix types (`let x : T := ...` or `fn name(x : T) -> R`)",
                            span,
                        );
                        self.sync_to_line_or_brace();
                        self.skip_balanced_braces_if_open();
                    } else if let Some(sid) = self.parse_stmt() {
                        self.module.top_stmts.push(sid);
                    }
                }
            }
            if self.pos == before && !self.is_eof() {
                self.advance();
            }
        }
    }

    fn apply_profile(&mut self, prof: ExecProfile, span: Span) {
        match self.module.profile {
            None => self.module.profile = Some(prof),
            Some(existing) if existing == prof => {}
            Some(existing) => {
                self.diags.error(
                    "DK-E338",
                    "profile",
                    format!(
                        "conflicting `@profile` declaration `{prof:?}` cannot override active module profile `{existing:?}`"
                    ),
                    span,
                );
            }
        }
    }

    fn reject_non_main_profiles(&mut self, decl_attrs: &ParsedDeclAttrs) {
        for &(_, pspan) in &decl_attrs.profiles {
            self.diags.error(
                "DK-E338",
                "profile",
                "`@profile(...)` is only permitted at the module header or on `fn main`",
                pspan,
            );
        }
    }

    fn apply_export_visibility(&mut self) {
        if !self.module.exports.is_empty() {
            let exported: BTreeSet<&str> = self
                .module
                .exports
                .iter()
                .map(|(name, _)| name.as_str())
                .collect();
            for item in &mut self.module.consts {
                item.is_pub = exported.contains(item.name.as_str());
            }
            for item in &mut self.module.type_aliases {
                item.is_pub = exported.contains(item.name.as_str());
            }
            for item in &mut self.module.variants {
                item.is_pub = exported.contains(item.name.as_str());
            }
            for item in &mut self.module.structs {
                item.is_pub = exported.contains(item.name.as_str());
            }
            for item in &mut self.module.effects {
                item.is_pub = exported.contains(item.name.as_str());
            }
            for item in &mut self.module.functions {
                item.is_pub = exported.contains(item.name.as_str());
            }
        } else if self.module.namespace.is_empty() {
            // `@profile(script)` without `module`: mark `main` public, others private.
            for item in &mut self.module.functions {
                item.is_pub = item.name == "main";
            }
        }
    }

    fn parse_decl_attrs(&mut self) -> ParsedDeclAttrs {
        let mut out = ParsedDeclAttrs::default();
        while matches!(self.peek(), BckTokenKind::At) {
            let at_span = self.advance().span;
            let Some((name, name_span)) = self.expect_ident("attribute") else {
                self.sync_to_line_or_brace();
                break;
            };
            let mut end_span = name_span;
            match name.as_str() {
                "profile" => {
                    if self.expect(&BckTokenKind::LParen, "`(` after `@profile`") {
                        let parsed_prof = if let Some((prof_name, prof_span)) =
                            self.expect_ident("execution profile")
                        {
                            match prof_name.as_str() {
                                "freestanding" => Some(ExecProfile::Freestanding),
                                "systems" => Some(ExecProfile::Systems),
                                "app" => Some(ExecProfile::App),
                                "script" => Some(ExecProfile::Script),
                                _ => {
                                    self.diags.error(
                                        "DK-E156",
                                        "parse",
                                        format!(
                                            "unknown execution profile `{prof_name}` in `@profile(...)`"
                                        ),
                                        prof_span,
                                    );
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        end_span = self.peek_span();
                        self.expect(&BckTokenKind::RParen, "`)` after `@profile(...)`");
                        if let Some(prof) = parsed_prof {
                            out.profiles.push((
                                prof,
                                Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                            ));
                        }
                    }
                }
                "hot" => {
                    if self.eat(&BckTokenKind::LParen) {
                        end_span = self.peek_span();
                        self.expect(&BckTokenKind::RParen, "`)` after `@hot`");
                    }
                    out.attrs.push(Attr {
                        name: "Hot".to_string(),
                        args: Vec::new(),
                        span: Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                    });
                }
                "tail" => {
                    if self.eat(&BckTokenKind::LParen) {
                        end_span = self.peek_span();
                        self.expect(&BckTokenKind::RParen, "`)` after `@tail`");
                    }
                    out.is_tail = true;
                    out.attrs.push(Attr {
                        name: "Tail".to_string(),
                        args: Vec::new(),
                        span: Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                    });
                }
                "since" => {
                    if self.expect(&BckTokenKind::LParen, "`(` after `@since`") {
                        let ver = self.parse_u64_attr_arg("@since").unwrap_or(0);
                        end_span = self.peek_span();
                        self.expect(&BckTokenKind::RParen, "`)` after `@since(...)`");
                        out.since_version = Some(ver as u32);
                        out.attrs.push(Attr {
                            name: "Since".to_string(),
                            args: vec![AttrArg {
                                key: None,
                                value: ver.to_string(),
                            }],
                            span: Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                        });
                    }
                }
                "max_scratch" => {
                    let budget = if self.eat(&BckTokenKind::LParen) {
                        let val = self.parse_u64_attr_arg("@max_scratch").unwrap_or(0);
                        end_span = self.peek_span();
                        self.expect(&BckTokenKind::RParen, "`)` after `@max_scratch(...)`");
                        val
                    } else {
                        let val = self.parse_u64_attr_arg("@max_scratch").unwrap_or(0);
                        end_span = self.prev_span();
                        val
                    };
                    out.max_scratch = Some(budget);
                    out.attrs.push(Attr {
                        name: "MaxScratch".to_string(),
                        args: vec![AttrArg {
                            key: None,
                            value: budget.to_string(),
                        }],
                        span: Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                    });
                }
                "isr" => {
                    let mut attr_args = Vec::new();
                    if self.expect(&BckTokenKind::LParen, "`(` after `@isr`") {
                        while !matches!(self.peek(), BckTokenKind::RParen | BckTokenKind::Eof) {
                            let _ = self.eat(&BckTokenKind::At);
                            let Some((key, kspan)) = self.expect_ident("`@isr` parameter") else {
                                break;
                            };
                            let _ = self.eat_bind();
                            let val = self.parse_u64_attr_arg("@isr").unwrap_or(0);
                            match key.as_str() {
                                "vector" => {
                                    out.isr_vector = Some(val as u32);
                                    attr_args.push(AttrArg {
                                        key: Some("vector".to_string()),
                                        value: val.to_string(),
                                    });
                                }
                                "max_stack" => {
                                    out.isr_max_stack = Some(val);
                                    attr_args.push(AttrArg {
                                        key: Some("max_stack".to_string()),
                                        value: val.to_string(),
                                    });
                                }
                                _ => {
                                    self.diags.error(
                                        "DK-E156",
                                        "parse",
                                        format!("unknown `@isr` parameter `@{key}`"),
                                        kspan,
                                    );
                                }
                            }
                            if !self.eat(&BckTokenKind::Comma) {
                                break;
                            }
                        }
                        end_span = self.peek_span();
                        self.expect(&BckTokenKind::RParen, "`)` closing `@isr(...)`");
                    }
                    out.attrs.push(Attr {
                        name: "Isr".to_string(),
                        args: attr_args,
                        span: Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                    });
                }
                other => {
                    if self.eat(&BckTokenKind::LParen) {
                        end_span = self.skip_balanced_parens();
                    }
                    self.diags.error(
                        "DK-E156",
                        "parse",
                        format!(
                            "unknown attribute `@{other}`; recognized attributes are `@profile`, `@hot`, `@isr`, `@max_scratch`, `@since`, `@tail`"
                        ),
                        Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                    );
                }
            }
            self.skip_newlines();
        }
        out
    }

    fn parse_u64_attr_arg(&mut self, attr_label: &str) -> Option<u64> {
        let tok = self.advance();
        if let BckTokenKind::IntLit(raw) = tok.kind {
            if let Some(n) = parse_u64_literal(&raw) {
                return Some(n);
            }
        }
        self.diags.error(
            "DK-E100",
            "parse",
            format!("expected integer argument in `{attr_label}`"),
            tok.span,
        );
        None
    }

    fn parse_dotted_path(&mut self, label: &str) -> Option<(String, Span)> {
        let (mut path, start_span) = self.expect_ident(label)?;
        let mut end_span = start_span;
        while self.eat(&BckTokenKind::Dot) {
            let (seg, seg_span) = self.expect_ident(label)?;
            path.push('.');
            path.push_str(&seg);
            end_span = seg_span;
        }
        Some((
            path,
            Span::new(
                start_span.start,
                end_span.end,
                start_span.line,
                start_span.col,
            ),
        ))
    }

    fn parse_module_header(&mut self) {
        let mod_span = self.advance().span; // `module`
        if let Some((ns, ns_span)) = self.parse_dotted_path("module") {
            self.module.namespace = ns;
            self.module.namespace_span = Some(Span::new(
                mod_span.start,
                ns_span.end,
                mod_span.line,
                mod_span.col,
            ));
        }

        let mut module_using_caps: Option<Vec<String>> = None;
        loop {
            if self.eat(&BckTokenKind::KwExports) {
                if self.expect(&BckTokenKind::LBracket, "`[` after `exports`") {
                    while !matches!(self.peek(), BckTokenKind::RBracket | BckTokenKind::Eof) {
                        let Some((exp_name, exp_span)) = self.expect_ident("export") else {
                            break;
                        };
                        self.module.exports.push((exp_name, exp_span));
                        if !self.eat(&BckTokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&BckTokenKind::RBracket, "`]` closing `exports [...]`");
                }
            } else if matches!(self.peek(), BckTokenKind::KwUsing) {
                let (caps, _) = self.parse_using_clause();
                module_using_caps = Some(caps);
            } else {
                break;
            }
        }

        if let Some(using_caps) = module_using_caps {
            self.module.arena.bck_fn_meta.insert(
                "__module__".to_string(),
                BckFnMeta {
                    using_caps,
                    ..BckFnMeta::default()
                },
            );
        }

        self.eat_terminator();
    }

    fn parse_using_clause(&mut self) -> (Vec<String>, Span) {
        let start = self.advance().span; // `using`
        let mut caps = Vec::new();
        if self.expect(&BckTokenKind::LBracket, "`[` after `using`") {
            while !matches!(self.peek(), BckTokenKind::RBracket | BckTokenKind::Eof) {
                if let Some((cap_ty, cap_meta)) = self.parse_bck_type_inner(false) {
                    caps.push(format_bck_type_arg(&cap_ty, &cap_meta, true));
                } else {
                    break;
                }
                if !self.eat(&BckTokenKind::Comma) {
                    break;
                }
            }
            self.expect(&BckTokenKind::RBracket, "`]` closing `using [...]`");
        }
        let end = self.prev_span();
        (caps, Span::new(start.start, end.end, start.line, start.col))
    }

    fn parse_import(&mut self) {
        let start = self.advance().span; // `import`
        if let Some((path, path_span)) = self.parse_dotted_path("import") {
            let span = Span::new(start.start, path_span.end, start.line, start.col);
            self.module.usings.push((path, None, span));
        }
        self.eat_terminator();
    }

    fn parse_const(&mut self) {
        let start = self.advance().span; // `const`
        let Some((name, _)) = self.expect_ident("constant") else {
            self.sync_to_line_or_brace();
            return;
        };
        if matches!(self.peek(), BckTokenKind::Ident(_)) {
            let bad_span = self.peek_span();
            self.diags.error(
                "DK-E154",
                "syntax",
                "C-style prefix type in `const` declaration is forbidden; write `const NAME : Type := expr`",
                bad_span,
            );
            self.sync_to_line_or_brace();
            return;
        }
        if !self.expect(&BckTokenKind::Colon, "`:` after constant name") {
            self.sync_to_line_or_brace();
            return;
        }
        let Some((ty, _)) = self.parse_bck_type() else {
            self.sync_to_line_or_brace();
            return;
        };
        if !self.expect_bind("`const` declaration") {
            self.sync_to_line_or_brace();
            return;
        }
        let Some(init) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return;
        };
        let end = self.prev_span();
        self.eat_terminator();
        self.module.consts.push(ConstDecl {
            is_pub: false,
            ty,
            name,
            init,
            span: Span::new(start.start, end.end, start.line, start.col),
        });
    }

    fn parse_type_alias(&mut self, decl_attrs: ParsedDeclAttrs) {
        let start = self.advance().span; // `type`
        let Some((name, _)) = self.expect_ident("type alias") else {
            self.sync_to_line_or_brace();
            return;
        };
        if !self.expect_bind("`type` declaration") {
            self.sync_to_line_or_brace();
            return;
        }
        let Some((base_ty, _)) = self.parse_bck_type() else {
            self.sync_to_line_or_brace();
            return;
        };
        let end = self.prev_span();
        self.eat_terminator();
        self.module.type_aliases.push(TypeAliasDecl {
            attrs: decl_attrs.attrs,
            is_pub: false,
            name,
            base_ty,
            span: Span::new(start.start, end.end, start.line, start.col),
        });
    }

    fn parse_state_decl(&mut self) {
        let start = self.advance().span; // `state`
        let Some((name, _)) = self.expect_ident("state set") else {
            self.sync_to_line_or_brace();
            return;
        };
        if !self.expect(&BckTokenKind::LBrace, "`{` opening `state` declaration") {
            self.sync_to_line_or_brace();
            return;
        }
        self.skip_newlines();
        let mut states = Vec::new();
        let _ = self.eat(&BckTokenKind::Bar);
        while !matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                break;
            }
            let Some((st, _)) = self.expect_ident("state name") else {
                break;
            };
            states.push(st);
            self.skip_newlines();
            if !self.eat(&BckTokenKind::Bar) {
                break;
            }
        }
        self.skip_newlines();
        let close_span = self.peek_span();
        self.expect(&BckTokenKind::RBrace, "`}` closing `state` declaration");
        self.eat_terminator();
        self.module.states.push(StateSetDecl {
            name,
            states,
            span: Span::new(start.start, close_span.end, start.line, start.col),
        });
    }

    fn parse_decl_type_params(&mut self) -> ParsedTypeParams {
        let mut out = ParsedTypeParams {
            type_params: Vec::new(),
            generic_params: Vec::new(),
            raw_params: Vec::new(),
            brands: Vec::new(),
        };

        let close_tok = if self.eat(&BckTokenKind::LBracket) {
            BckTokenKind::RBracket
        } else if matches!(self.peek(), BckTokenKind::Lt) {
            let lt_span = self.advance().span;
            self.diags.error(
                "DK-E152",
                "syntax",
                "angle-bracket type parameters `<...>` are forbidden in Clean C-Brace (`.bck`) syntax; use `[...]`",
                lt_span,
            );
            BckTokenKind::Gt
        } else {
            return out;
        };

        while !self.is_eof() && self.peek() != &close_tok {
            if self.eat(&BckTokenKind::At) {
                let Some((brand, bspan)) = self.expect_ident("brand parameter") else {
                    break;
                };
                self.active_brands.insert(brand.clone());
                out.brands.push(brand.clone());
                out.raw_params.push(format!("@{brand}"));
                out.generic_params.push(GenericParam::Type {
                    name: format!("@{brand}"),
                    span: bspan,
                });
            } else {
                let Some((pname, pspan)) = self.expect_ident("type parameter") else {
                    break;
                };
                if self.eat(&BckTokenKind::Colon) {
                    let (bound_ty, bound_meta) = match self.parse_bck_type_inner(false) {
                        Some(pair) => pair,
                        None => break,
                    };
                    let bound_str = format_bck_type_arg(&bound_ty, &bound_meta, true);
                    out.raw_params.push(format!("{pname} : {bound_str}"));
                    out.generic_params.push(GenericParam::Const {
                        name: pname,
                        ty: Some(bound_ty),
                        span: pspan,
                    });
                } else {
                    out.type_params.push(pname.clone());
                    out.raw_params.push(pname.clone());
                    out.generic_params.push(GenericParam::Type {
                        name: pname,
                        span: pspan,
                    });
                }
            }
            if !self.eat(&BckTokenKind::Comma) {
                break;
            }
        }

        let close_label = if close_tok == BckTokenKind::RBracket {
            "`]` closing type parameters"
        } else {
            "`>` closing type parameters"
        };
        self.expect(&close_tok, close_label);
        out
    }

    fn parse_schema_decl(&mut self, decl_attrs: ParsedDeclAttrs) {
        let saved_brands = self.active_brands.clone();
        self.parse_schema_decl_inner(decl_attrs);
        self.active_brands = saved_brands;
    }

    fn parse_schema_decl_inner(&mut self, decl_attrs: ParsedDeclAttrs) {
        let start = self.advance().span; // `schema`
        let Some((name, _)) = self.expect_ident("schema") else {
            self.sync_to_line_or_brace();
            return;
        };
        let tp = self.parse_decl_type_params();

        // Projection lens: `schema View := Base pick [f1, f2]`
        if self.eat_bind() {
            let Some((base_name, _)) = self.expect_ident("base schema") else {
                self.sync_to_line_or_brace();
                return;
            };
            if !self.expect(&BckTokenKind::KwPick, "`pick` in schema projection") {
                self.sync_to_line_or_brace();
                return;
            }
            let mut picked_names = Vec::new();
            if self.expect(&BckTokenKind::LBracket, "`[` after `pick`") {
                while !matches!(self.peek(), BckTokenKind::RBracket | BckTokenKind::Eof) {
                    let Some((fname, _)) = self.expect_ident("picked field") else {
                        break;
                    };
                    picked_names.push(fname);
                    if !self.eat(&BckTokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&BckTokenKind::RBracket, "`]` closing `pick [...]`");
            }
            let end = self.prev_span();
            self.eat_terminator();

            let mut fields = Vec::new();
            let mut field_meta = BTreeMap::new();
            if let Some(base_struct) = self.module.structs.iter().find(|s| s.name == base_name) {
                let base_fields = base_struct.fields.clone();
                let base_fmeta = self
                    .module
                    .arena
                    .bck_schema_meta
                    .get(&base_name)
                    .map(|m| m.field_meta.clone())
                    .unwrap_or_default();
                for picked in &picked_names {
                    if let Some(fd) = base_fields.iter().find(|f| &f.name == picked) {
                        fields.push(fd.clone());
                    }
                    if let Some(fm) = base_fmeta.get(picked) {
                        field_meta.insert(picked.clone(), fm.clone());
                    }
                }
            }

            self.module.structs.push(StructDecl {
                attrs: decl_attrs.attrs,
                is_pub: false,
                is_wire: false,
                name: name.clone(),
                generic_params: tp.generic_params,
                fields,
                span: Span::new(start.start, end.end, start.line, start.col),
            });
            self.module.arena.bck_schema_meta.insert(
                name,
                BckSchemaMeta {
                    is_schema: true,
                    invariants: Vec::new(),
                    pick_source: Some((base_name, picked_names)),
                    field_meta,
                },
            );
            return;
        }

        if !self.expect(&BckTokenKind::LBrace, "`{` opening `schema` body") {
            self.sync_to_line_or_brace();
            return;
        }

        let mut fields = Vec::new();
        let mut invariants = Vec::new();
        let mut field_meta = BTreeMap::new();

        while !matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                break;
            }
            let member_attrs = self.parse_decl_attrs();
            self.reject_non_main_profiles(&member_attrs);
            self.skip_newlines();
            if matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                break;
            }

            if matches!(self.peek(), BckTokenKind::KwInvariant) {
                let inv_start = self.advance().span;
                let expr = self.parse_expr();
                let inv_end = self.prev_span();
                let expr_text = expr
                    .map(|id| format_expr_canonical(&self.module.arena, id))
                    .unwrap_or_default();
                invariants.push(ContractClause {
                    kind: ContractKind::Invariant,
                    expr,
                    extra_exprs: Vec::new(),
                    expr_text,
                    span: Span::new(inv_start.start, inv_end.end, inv_start.line, inv_start.col),
                });
                self.eat_terminator();
                continue;
            }

            if self.looks_like_prefix_type_decl() {
                let bad_span = self.peek_span();
                self.diags.error(
                    "DK-E154",
                    "syntax",
                    "C-style prefix field type is forbidden; write `field : Type`",
                    bad_span,
                );
                self.sync_to_line_or_brace();
                continue;
            }

            let Some((first_name, first_span)) = self.expect_ident("schema field") else {
                self.sync_to_line_or_brace();
                continue;
            };
            let mut names = vec![(first_name, first_span)];
            while self.eat(&BckTokenKind::Comma) {
                let Some((next_name, next_span)) = self.expect_ident("schema field") else {
                    break;
                };
                names.push((next_name, next_span));
            }
            if !self.expect(&BckTokenKind::Colon, "`:` after schema field name") {
                self.sync_to_line_or_brace();
                continue;
            }
            let Some((ty, type_meta)) = self.parse_bck_type() else {
                self.sync_to_line_or_brace();
                continue;
            };
            let default_init = if self.eat_bind() {
                self.parse_expr()
            } else {
                None
            };
            self.eat_terminator();

            for (fname, fspan) in names {
                fields.push(FieldDecl {
                    attrs: member_attrs.attrs.clone(),
                    ty: ty.clone(),
                    name: fname.clone(),
                    span: fspan,
                });
                let fm = BckFieldMeta {
                    type_meta: type_meta.clone(),
                    default_init,
                    since_version: member_attrs.since_version,
                };
                if fm != BckFieldMeta::default() {
                    field_meta.insert(fname, fm);
                }
            }
        }

        let close_span = self.peek_span();
        self.expect(&BckTokenKind::RBrace, "`}` closing `schema` body");
        self.eat_terminator();

        self.module.structs.push(StructDecl {
            attrs: decl_attrs.attrs,
            is_pub: false,
            is_wire: false,
            name: name.clone(),
            generic_params: tp.generic_params,
            fields,
            span: Span::new(start.start, close_span.end, start.line, start.col),
        });
        self.module.arena.bck_schema_meta.insert(
            name,
            BckSchemaMeta {
                is_schema: true,
                invariants,
                pick_source: None,
                field_meta,
            },
        );
    }

    fn parse_variant_decl(&mut self, decl_attrs: ParsedDeclAttrs) {
        let saved_brands = self.active_brands.clone();
        self.parse_variant_decl_inner(decl_attrs);
        self.active_brands = saved_brands;
    }

    fn parse_variant_decl_inner(&mut self, decl_attrs: ParsedDeclAttrs) {
        let start = self.advance().span; // `variant`
        let Some((name, _)) = self.expect_ident("variant") else {
            self.sync_to_line_or_brace();
            return;
        };
        let tp = self.parse_decl_type_params();
        if !self.expect(&BckTokenKind::LBrace, "`{` opening `variant` body") {
            self.sync_to_line_or_brace();
            return;
        }

        let mut arms = Vec::new();
        while !matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
            self.skip_newlines();
            if self.eat(&BckTokenKind::Comma) {
                continue;
            }
            if matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                break;
            }
            let Some((arm_name, arm_start)) = self.expect_ident("variant arm") else {
                self.sync_to_line_or_brace();
                continue;
            };
            let mut arm_end = arm_start;
            let mut arm_fields = Vec::new();
            if self.eat(&BckTokenKind::LParen) {
                let mut field_idx = 0usize;
                while !matches!(self.peek(), BckTokenKind::RParen | BckTokenKind::Eof) {
                    if matches!(self.peek(), BckTokenKind::Ident(_))
                        && matches!(self.peek_at(1), BckTokenKind::Colon)
                    {
                        let (fname, _) = self.expect_ident("variant arm field").unwrap();
                        self.advance(); // `:`
                        if let Some((fty, _)) = self.parse_bck_type() {
                            arm_fields.push((fname, fty));
                        } else {
                            break;
                        }
                    } else if let Some((fty, _)) = self.parse_bck_type() {
                        arm_fields.push((format!("_{field_idx}"), fty));
                    } else {
                        break;
                    }
                    field_idx += 1;
                    if !self.eat(&BckTokenKind::Comma) {
                        break;
                    }
                }
                arm_end = self.peek_span();
                self.expect(&BckTokenKind::RParen, "`)` closing variant arm payload");
            }
            arms.push(ValueVariantArm {
                name: arm_name,
                fields: arm_fields,
                span: Span::new(arm_start.start, arm_end.end, arm_start.line, arm_start.col),
            });
            if !self.eat(&BckTokenKind::Comma)
                && !self.eat(&BckTokenKind::Newline)
                && !matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof)
            {
                let span = self.peek_span();
                self.diags.error(
                    "DK-E100",
                    "parse",
                    format!(
                        "expected newline or `,` after variant arm, found {:?}",
                        self.peek()
                    ),
                    span,
                );
                self.sync_to_line_or_brace();
            }
        }

        let close_span = self.peek_span();
        self.expect(&BckTokenKind::RBrace, "`}` closing `variant` body");
        self.eat_terminator();

        self.module.variants.push(ValueVariantDecl {
            attrs: decl_attrs.attrs,
            is_pub: false,
            name,
            type_params: tp.raw_params,
            arms,
            span: Span::new(start.start, close_span.end, start.line, start.col),
        });
    }

    fn parse_effect_decl(&mut self, decl_attrs: ParsedDeclAttrs) {
        let saved_brands = self.active_brands.clone();
        self.parse_effect_decl_inner(decl_attrs);
        self.active_brands = saved_brands;
    }

    fn parse_effect_decl_inner(&mut self, decl_attrs: ParsedDeclAttrs) {
        let start = self.advance().span; // `effect`
        let Some((effect_name, _)) = self.expect_ident("effect") else {
            self.sync_to_line_or_brace();
            return;
        };
        let tp = self.parse_decl_type_params();
        if !self.expect(&BckTokenKind::LBrace, "`{` opening `effect` body") {
            self.sync_to_line_or_brace();
            return;
        }

        let mut methods = Vec::new();
        while !matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
            self.skip_newlines();
            if matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                break;
            }
            let m_attrs = self.parse_decl_attrs();
            self.reject_non_main_profiles(&m_attrs);
            self.skip_newlines();
            if matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                break;
            }
            let m_start = self.peek_span();
            if !self.expect(&BckTokenKind::KwFn, "`fn` in `effect` body") {
                self.sync_to_line_or_brace();
                continue;
            }
            let Some((m_name, _)) = self.expect_ident("effect operation") else {
                self.sync_to_line_or_brace();
                continue;
            };
            let qualified_key = format!("{effect_name}.{m_name}");
            let params = self.parse_param_list(&qualified_key);
            let ret_ty = if self.eat(&BckTokenKind::ThinArrow) {
                match self.parse_bck_type() {
                    Some((ty, ret_meta)) => {
                        self.module
                            .arena
                            .bck_ret_meta
                            .insert(qualified_key, ret_meta);
                        ty
                    }
                    None => self.unit_type_ref(self.peek_span()),
                }
            } else {
                self.unit_type_ref(self.prev_span())
            };
            let contracts = self.parse_fn_contracts();
            let m_end = self.prev_span();
            self.eat_terminator();
            methods.push(InterfaceMethodSig {
                attrs: m_attrs.attrs,
                ret_ty,
                name: m_name,
                params,
                effects: Vec::new(),
                contracts,
                span: Span::new(m_start.start, m_end.end, m_start.line, m_start.col),
            });
        }

        let close_span = self.peek_span();
        self.expect(&BckTokenKind::RBrace, "`}` closing `effect` body");
        self.eat_terminator();

        self.module.effects.push(EffectDecl {
            attrs: decl_attrs.attrs,
            is_pub: false,
            name: effect_name,
            type_params: tp.raw_params,
            methods,
            span: Span::new(start.start, close_span.end, start.line, start.col),
        });
    }

    fn parse_fn_decl(&mut self, decl_attrs: ParsedDeclAttrs) {
        let saved_brands = self.active_brands.clone();
        self.parse_fn_decl_inner(decl_attrs);
        self.active_brands = saved_brands;
    }

    fn parse_fn_decl_inner(&mut self, mut decl_attrs: ParsedDeclAttrs) {
        let start = self.advance().span; // `fn`
        let Some((fn_name, _)) = self.expect_ident("function") else {
            self.reject_non_main_profiles(&decl_attrs);
            self.sync_to_line_or_brace();
            self.skip_balanced_braces_if_open();
            return;
        };
        if fn_name == "main" {
            for (prof, pspan) in decl_attrs.profiles.drain(..) {
                self.apply_profile(prof, pspan);
            }
        } else {
            self.reject_non_main_profiles(&decl_attrs);
        }
        let tp = self.parse_decl_type_params();
        let params = self.parse_param_list(&fn_name);

        let (ret_ty, ret_meta) = if self.eat(&BckTokenKind::ThinArrow) {
            match self.parse_bck_type() {
                Some(pair) => pair,
                None => (self.unit_type_ref(self.peek_span()), BckTypeMeta::default()),
            }
        } else {
            (self.unit_type_ref(self.prev_span()), BckTypeMeta::default())
        };
        self.module
            .arena
            .bck_ret_meta
            .insert(fn_name.clone(), ret_meta);

        let mut using_caps = Vec::new();
        if matches!(self.peek(), BckTokenKind::KwUsing) {
            let (caps, cap_span) = self.parse_using_clause();
            for cap in &caps {
                decl_attrs.attrs.push(Attr {
                    name: "Capability".to_string(),
                    args: vec![AttrArg {
                        key: None,
                        value: cap.clone(),
                    }],
                    span: cap_span,
                });
            }
            using_caps = caps;
        }

        let contracts = self.parse_fn_contracts();
        self.skip_newlines();
        let body_stmts = self.parse_block();
        let end = self.prev_span();

        self.module.arena.bck_fn_meta.insert(
            fn_name.clone(),
            BckFnMeta {
                type_params_raw: tp.raw_params,
                brands: tp.brands,
                using_caps,
                is_tail: decl_attrs.is_tail,
                isr_vector: decl_attrs.isr_vector,
                isr_max_stack: decl_attrs.isr_max_stack,
                max_scratch: decl_attrs.max_scratch,
            },
        );

        self.module.functions.push(FnDecl {
            attrs: decl_attrs.attrs,
            is_pub: false,
            is_ghost: false,
            ret_ty,
            name: fn_name,
            type_params: tp.type_params,
            generic_params: tp.generic_params,
            params,
            where_preds: Vec::new(),
            effects: Vec::new(),
            contracts,
            body: FnBody::Block(body_stmts),
            span: Span::new(start.start, end.end, start.line, start.col),
        });
    }

    fn parse_fn_contracts(&mut self) -> Vec<ContractClause> {
        let mut contracts = Vec::new();
        loop {
            let kind = if matches!(self.peek(), BckTokenKind::KwRequire) {
                Some(ContractKind::Requires)
            } else if matches!(self.peek(), BckTokenKind::KwEnsure) {
                Some(ContractKind::Ensures)
            } else if matches!(self.peek(), BckTokenKind::Newline)
                && matches!(
                    self.peek_at(1),
                    BckTokenKind::KwRequire | BckTokenKind::KwEnsure
                )
            {
                self.advance(); // consume Newline before contract clause
                if matches!(self.peek(), BckTokenKind::KwRequire) {
                    Some(ContractKind::Requires)
                } else {
                    Some(ContractKind::Ensures)
                }
            } else {
                None
            };
            let Some(kind) = kind else {
                break;
            };
            let c_start = self.advance().span;
            let expr = self.parse_expr();
            let c_end = self.prev_span();
            let expr_text = expr
                .map(|id| format_expr_canonical(&self.module.arena, id))
                .unwrap_or_default();
            contracts.push(ContractClause {
                kind,
                expr,
                extra_exprs: Vec::new(),
                expr_text,
                span: Span::new(c_start.start, c_end.end, c_start.line, c_start.col),
            });
        }
        contracts
    }

    fn parse_param_list(&mut self, fn_name: &str) -> Vec<ParamDecl> {
        let mut params = Vec::new();
        if !self.expect(&BckTokenKind::LParen, "`(` opening parameter list") {
            return params;
        }
        let mut idx = 0usize;
        while !matches!(self.peek(), BckTokenKind::RParen | BckTokenKind::Eof) {
            let p_start = self.peek_span();
            let mut is_named_flag = false;

            // Parameter attributes `@flag`, `@short`, `@help`, `@env`, `@default`, `@unused`
            // (distinguished from shorthand flag parameter `@min_bytes : usize` where `peek_at(2)` is `:`).
            while matches!(self.peek(), BckTokenKind::At)
                && !matches!(self.peek_at(2), BckTokenKind::Colon)
            {
                let at_span = self.advance().span;
                let Some((attr_name, name_span)) = self.expect_ident("parameter attribute") else {
                    break;
                };
                let mut end_span = name_span;
                if self.eat(&BckTokenKind::LParen) {
                    end_span = self.skip_balanced_parens();
                }
                match attr_name.as_str() {
                    "flag" => is_named_flag = true,
                    "short" | "help" | "env" | "default" | "unused" => {}
                    other => {
                        self.diags.error(
                            "DK-E156",
                            "parse",
                            format!(
                                "unknown parameter attribute `@{other}`; recognized parameter attributes are `@flag`, `@short`, `@help`, `@env`, `@default`, `@unused`"
                            ),
                            Span::new(at_span.start, end_span.end, at_span.line, at_span.col),
                        );
                    }
                }
            }

            if self.eat(&BckTokenKind::At) {
                is_named_flag = true;
            }
            let mut leading_inout = false;
            if self.eat(&BckTokenKind::KwIn) {
                // explicit `in x : T`
            } else if self.eat(&BckTokenKind::KwInout) {
                leading_inout = true;
            } else if matches!(
                self.peek(),
                BckTokenKind::KwIso
                    | BckTokenKind::KwMut
                    | BckTokenKind::KwVal
                    | BckTokenKind::KwSecret
            ) {
                let bad_span = self.peek_span();
                self.diags.error(
                    "DK-E154",
                    "syntax",
                    "prefix parameter qualifier/type is forbidden; write `name : mut T` or `inout name : T`",
                    bad_span,
                );
                self.recover_in_parens();
                continue;
            }

            if self.looks_like_prefix_type_decl() {
                let bad_span = self.peek_span();
                self.diags.error(
                    "DK-E154",
                    "syntax",
                    "C-style prefix parameter type is forbidden; write `param : Type`",
                    bad_span,
                );
                self.recover_in_parens();
                continue;
            }

            let Some((pname, _)) = self.expect_ident("parameter") else {
                self.recover_in_parens();
                continue;
            };
            if !self.expect(&BckTokenKind::Colon, "`:` after parameter name") {
                self.recover_in_parens();
                continue;
            }
            let Some((ty, mut type_meta)) = self.parse_bck_type() else {
                self.recover_in_parens();
                continue;
            };
            if leading_inout && type_meta.cap.is_none() {
                type_meta.cap = Some(OwnershipCap::Mut);
                self.module
                    .arena
                    .bck_type_meta_by_span
                    .insert((ty.span.start, ty.span.end), type_meta.clone());
            }
            let default_init = if self.eat_bind() {
                self.parse_expr()
            } else {
                None
            };
            let p_end = self.prev_span();

            let mode = match type_meta.cap {
                Some(OwnershipCap::Iso) => ParamMode::Move,
                Some(OwnershipCap::Mut) => ParamMode::Ref,
                Some(OwnershipCap::Val) | None => ParamMode::In,
            };

            self.module.arena.bck_param_meta.insert(
                (fn_name.to_string(), idx),
                BckParamMeta {
                    type_meta,
                    is_named_flag,
                    default_init,
                },
            );
            params.push(ParamDecl {
                mode,
                ty,
                name: pname,
                span: Span::new(p_start.start, p_end.end, p_start.line, p_start.col),
            });
            idx += 1;

            if !self.eat(&BckTokenKind::Comma) {
                break;
            }
        }
        self.expect(&BckTokenKind::RParen, "`)` closing parameter list");
        params
    }

    fn recover_in_parens(&mut self) {
        let mut depth = 0u32;
        while !self.is_eof() {
            match self.peek() {
                BckTokenKind::LParen => {
                    depth += 1;
                    self.advance();
                }
                BckTokenKind::RParen if depth > 0 => {
                    depth -= 1;
                    self.advance();
                }
                BckTokenKind::Comma if depth == 0 => {
                    self.advance();
                    break;
                }
                BckTokenKind::RParen if depth == 0 => break,
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn parse_verify_decl(&mut self) {
        let start = self.advance().span; // `verify`
        let tok = self.advance();
        let name = match tok.kind {
            BckTokenKind::Ident(s) | BckTokenKind::StrLit(s) => s,
            other => {
                self.diags.error(
                    "DK-E100",
                    "parse",
                    format!("expected `verify` block name or string, found {other:?}"),
                    tok.span,
                );
                "unnamed".to_string()
            }
        };
        self.skip_newlines();
        let body = self.parse_block();
        let end = self.prev_span();
        self.module.verifies.push(VerifyBlockDecl {
            name,
            body,
            span: Span::new(start.start, end.end, start.line, start.col),
        });
    }

    fn unit_type_ref(&self, span: Span) -> TypeRef {
        TypeRef {
            name: "unit".to_string(),
            unit: None,
            optional: false,
            refinement: None,
            error_ty: None,
            span,
        }
    }

    // =========================================================================
    // Types & Physical Unit Algebra
    // =========================================================================

    fn parse_bck_type(&mut self) -> Option<(TypeRef, BckTypeMeta)> {
        self.parse_bck_type_inner(true)
    }

    fn parse_bck_type_inner(&mut self, allow_err: bool) -> Option<(TypeRef, BckTypeMeta)> {
        self.with_depth(None, |this| {
            let start_span = this.peek_span();
            let mut meta = BckTypeMeta::default();

            loop {
                match this.peek() {
                    BckTokenKind::KwIso => {
                        this.advance();
                        meta.cap = Some(OwnershipCap::Iso);
                    }
                    BckTokenKind::KwMut | BckTokenKind::KwInout => {
                        this.advance();
                        meta.cap = Some(OwnershipCap::Mut);
                    }
                    BckTokenKind::KwVal => {
                        this.advance();
                        meta.cap = Some(OwnershipCap::Val);
                    }
                    BckTokenKind::KwSecret => {
                        this.advance();
                        meta.is_secret = true;
                    }
                    _ => break,
                }
            }

            // Callable type `fn(P1, P2) -> R`
            if this.eat(&BckTokenKind::KwFn) {
                let mut last_span = this.prev_span();
                let mut param_strs = Vec::new();
                if this.expect(&BckTokenKind::LParen, "`(` in `fn` type") {
                    while !matches!(this.peek(), BckTokenKind::RParen | BckTokenKind::Eof) {
                        let (pty, _) = this.parse_bck_type_inner(false)?;
                        param_strs.push(pty.format_dekker());
                        if !this.eat(&BckTokenKind::Comma) {
                            break;
                        }
                    }
                    last_span = this.peek_span();
                    this.expect(&BckTokenKind::RParen, "`)` in `fn` type");
                }
                let ret_str = if this.eat(&BckTokenKind::ThinArrow) {
                    let (rty, _) = this.parse_bck_type_inner(true)?;
                    last_span = this.prev_span();
                    rty.format_dekker()
                } else {
                    "unit".to_string()
                };
                let mut optional = false;
                if matches!(this.peek(), BckTokenKind::Question) {
                    last_span = this.advance().span;
                    optional = true;
                }
                let ty_span =
                    Span::new(start_span.start, last_span.end, start_span.line, start_span.col);
                if meta != BckTypeMeta::default() {
                    this.module
                        .arena
                        .bck_type_meta_by_span
                        .insert((ty_span.start, ty_span.end), meta.clone());
                }
                let error_ty = if allow_err && this.eat(&BckTokenKind::Bang) {
                    let (err_t, _) = this.parse_bck_type_inner(false)?;
                    Some(Box::new(err_t))
                } else {
                    None
                };
                return Some((
                    TypeRef {
                        name: "fn".to_string(),
                        unit: Some(format!("({}) -> {}", param_strs.join(", "), ret_str)),
                        optional,
                        refinement: None,
                        error_ty,
                        span: ty_span,
                    },
                    meta,
                ));
            }

            let (base_name, mut last_span) = if this.eat(&BckTokenKind::KwTopology) {
                ("topology".to_string(), this.prev_span())
            } else {
                this.parse_dotted_path("type")?
            };

            // Angle-bracket generic trap `Slice<u8>` -> DK-E152 (E_ANGLE_GENERIC)
            let mut saw_angle_generic = false;
            if matches!(this.peek(), BckTokenKind::Lt) {
                let lt_span = this.advance().span;
                this.diags.error(
                    "DK-E152",
                    "syntax",
                    format!(
                        "angle-bracket generics `{base_name}<...>` are forbidden in Clean C-Brace (`.bck`) syntax; use `{base_name}[...]`"
                    ),
                    lt_span,
                );
                saw_angle_generic = true;
                let (args, brand, close_span) = this.parse_type_args_until(
                    &BckTokenKind::Gt,
                    "`>` closing generic arguments",
                    is_brand_container_name(&base_name),
                );
                meta.type_args = args;
                if let Some(b) = brand {
                    meta.brand = Some(b);
                }
                last_span = close_span;
            }

            // `Option[Inner]` lowers directly to `Inner?` (`optional = true`)
            if base_name == "Option"
                && !saw_angle_generic
                && matches!(this.peek(), BckTokenKind::LBracket)
            {
                this.advance(); // `[`
                let (mut inner_ty, mut inner_meta) = this.parse_bck_type_inner(false)?;
                let close_span = this.peek_span();
                this.expect(&BckTokenKind::RBracket, "`]` closing `Option[...]`");
                let mut end = close_span.end;
                if matches!(this.peek(), BckTokenKind::Question) {
                    end = this.advance().span.end;
                }
                inner_ty.optional = true;
                if meta.cap.is_some() {
                    inner_meta.cap = meta.cap;
                }
                if meta.is_secret {
                    inner_meta.is_secret = true;
                }
                inner_ty.span = Span::new(start_span.start, end, start_span.line, start_span.col);
                if inner_meta != BckTypeMeta::default() {
                    this.module.arena.bck_type_meta_by_span.insert(
                        (inner_ty.span.start, inner_ty.span.end),
                        inner_meta.clone(),
                    );
                }
                if allow_err && this.eat(&BckTokenKind::Bang) {
                    let (err_t, _) = this.parse_bck_type_inner(false)?;
                    inner_ty.error_ty = Some(Box::new(err_t));
                }
                return Some((inner_ty, inner_meta));
            }

            // Optional `@BrandOrState` before `[...]` (e.g. `Escrow@Created` or `Node @G2`)
            if matches!(this.peek(), BckTokenKind::At) {
                let prev_end = last_span.end;
                let at_span = this.advance().span;
                let (tag, tag_span) = this.expect_ident("brand or typestate")?;
                last_span = tag_span;
                let has_leading_space = at_span.start > prev_end;
                if is_brand_target(&base_name, &tag)
                    || this.active_brands.contains(&tag)
                    || has_leading_space
                {
                    meta.brand = Some(tag);
                } else {
                    meta.state_tag = Some(tag);
                }
            }

            // Bracket `[...]` -> unit algebra on numeric primitives, type/const args otherwise
            let mut unit = None;
            if matches!(this.peek(), BckTokenKind::LBracket) {
                if is_numeric_primitive(&base_name) {
                    let (norm_unit, close_span) = this.parse_bracket_unit_expr();
                    if !norm_unit.is_empty() {
                        unit = Some(norm_unit);
                    }
                    last_span = close_span;
                } else {
                    this.advance(); // `[`
                    let (args, brand, close_span) = this.parse_type_args_until(
                        &BckTokenKind::RBracket,
                        "`]` closing type arguments",
                        is_brand_container_name(&base_name),
                    );
                    meta.type_args = args;
                    if let Some(b) = brand {
                        meta.brand = Some(b);
                    }
                    last_span = close_span;
                }
            }

            // Optional `@BrandOrState` after `[...]` (e.g. `topology[TaskNode] @G`)
            if matches!(this.peek(), BckTokenKind::At) {
                let prev_end = last_span.end;
                let at_span = this.advance().span;
                let (tag, tag_span) = this.expect_ident("brand or typestate")?;
                last_span = tag_span;
                let has_leading_space = at_span.start > prev_end;
                if is_brand_target(&base_name, &tag)
                    || this.active_brands.contains(&tag)
                    || has_leading_space
                {
                    meta.brand = Some(tag);
                } else {
                    meta.state_tag = Some(tag);
                }
            }

            // Optional postfix `?`
            let mut optional = false;
            if matches!(this.peek(), BckTokenKind::Question) {
                last_span = this.advance().span;
                optional = true;
            }

            let ty_span =
                Span::new(start_span.start, last_span.end, start_span.line, start_span.col);
            if meta != BckTypeMeta::default() {
                this.module
                    .arena
                    .bck_type_meta_by_span
                    .insert((ty_span.start, ty_span.end), meta.clone());
            }

            let error_ty = if allow_err && this.eat(&BckTokenKind::Bang) {
                let (err_t, _) = this.parse_bck_type_inner(false)?;
                Some(Box::new(err_t))
            } else {
                None
            };

            Some((
                TypeRef {
                    name: base_name,
                    unit,
                    optional,
                    refinement: None,
                    error_ty,
                    span: ty_span,
                },
                meta,
            ))
        })
    }

    fn parse_type_args_until(
        &mut self,
        close_tok: &BckTokenKind,
        close_label: &str,
        in_brand_container: bool,
    ) -> (Vec<String>, Option<String>, Span) {
        let mut args = Vec::new();
        let mut extracted_brand = None;

        while !self.is_eof() && self.peek() != close_tok {
            if self.eat(&BckTokenKind::At) {
                let Some((b, _)) = self.expect_ident("brand") else {
                    break;
                };
                extracted_brand = Some(b);
            } else if let BckTokenKind::IntLit(raw) = self.peek().clone() {
                self.advance();
                args.push(raw);
            } else if let Some((arg_ty, mut arg_meta)) = self.parse_bck_type_inner(false) {
                // Inside brand containers (`Link[...]`, `topology[...]`, `Pool[...]`, `SealedPool[...]`),
                // promote any element `@Tag` (`Link[Node @GraphB]` or `Link[Node@GraphB]`) to `brand`.
                if in_brand_container
                    && extracted_brand.is_none()
                    && arg_meta.brand.is_none()
                    && arg_meta.state_tag.is_some()
                {
                    arg_meta.brand = arg_meta.state_tag.take();
                    self.module
                        .arena
                        .bck_type_meta_by_span
                        .insert((arg_ty.span.start, arg_ty.span.end), arg_meta.clone());
                }
                // In `Link[TaskNode @G]`, propagate `@G` onto the outer container's `brand`
                // while keeping `"TaskNode"` clean in `type_args`.
                if arg_meta.brand.is_some() && arg_meta.type_args.is_empty() {
                    if extracted_brand.is_none() {
                        extracted_brand = arg_meta.brand.clone();
                    }
                    args.push(format_bck_type_arg(&arg_ty, &arg_meta, false));
                } else {
                    args.push(format_bck_type_arg(&arg_ty, &arg_meta, true));
                }
            } else {
                break;
            }
            if !self.eat(&BckTokenKind::Comma) {
                break;
            }
        }

        let close_span = self.peek_span();
        self.expect(close_tok, close_label);
        (args, extracted_brand, close_span)
    }

    /// Parses `[m / s * s]` and normalizes denominator products after `/` to `"m / (s * s)"`
    /// so Dekker's `UnitDim` evaluator yields `m * s^-2`.
    fn parse_bracket_unit_expr(&mut self) -> (String, Span) {
        self.advance(); // `[`
        let norm = self.parse_unit_segments(&BckTokenKind::RBracket);
        let close_span = self.peek_span();
        self.expect(&BckTokenKind::RBracket, "`]` closing physical unit");
        (norm, close_span)
    }

    fn parse_unit_segments(&mut self, close_tok: &BckTokenKind) -> String {
        self.with_depth(String::new(), |this| {
            let mut slash_groups: Vec<Vec<String>> = vec![Vec::new()];

            while !this.is_eof() && this.peek() != close_tok {
                let factor = if this.eat(&BckTokenKind::LParen) {
                    let inner = this.parse_unit_segments(&BckTokenKind::RParen);
                    if !this.expect(&BckTokenKind::RParen, "`)` in physical unit expression") {
                        break;
                    }
                    format!("({inner})")
                } else {
                    let tok = this.advance();
                    let mut base = match tok.kind {
                        BckTokenKind::Ident(s) | BckTokenKind::IntLit(s) => s,
                        other => {
                            this.diags.error(
                                "DK-E100",
                                "parse",
                                format!("expected unit identifier in `[...]`, found {other:?}"),
                                tok.span,
                            );
                            break;
                        }
                    };
                    if this.eat(&BckTokenKind::Caret) {
                        base.push('^');
                        if this.eat(&BckTokenKind::Minus) {
                            base.push('-');
                        }
                        if let BckTokenKind::IntLit(exp) = this.peek().clone() {
                            this.advance();
                            base.push_str(&exp);
                        } else {
                            let span = this.peek_span();
                            this.diags.error(
                                "DK-E100",
                                "parse",
                                "expected integer exponent after `^` in physical unit",
                                span,
                            );
                        }
                    }
                    base
                };

                if let Some(last_group) = slash_groups.last_mut() {
                    last_group.push(factor);
                }

                if this.eat(&BckTokenKind::Slash) {
                    slash_groups.push(Vec::new());
                } else if !this.eat(&BckTokenKind::Star) {
                    break;
                }
            }

            let mut out = String::new();
            for (idx, group) in slash_groups.iter().enumerate() {
                if group.is_empty() {
                    continue;
                }
                if idx == 0 {
                    out.push_str(&group.join(" * "));
                } else if group.len() == 1 {
                    out.push_str(" / ");
                    out.push_str(&group[0]);
                } else {
                    out.push_str(" / (");
                    out.push_str(&group.join(" * "));
                    out.push(')');
                }
            }
            out
        })
    }

    // =========================================================================
    // Blocks & Statements
    // =========================================================================

    fn parse_block(&mut self) -> Vec<StmtId> {
        self.with_depth(Vec::new(), |this| {
            if !this.expect(&BckTokenKind::LBrace, "`{` opening block") {
                return Vec::new();
            }
            this.skip_newlines();
            let mut stmts = Vec::new();
            while !matches!(this.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                this.skip_newlines();
                if matches!(this.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                    break;
                }
                let before = this.pos;
                if let Some(sid) = this.parse_stmt() {
                    stmts.push(sid);
                }
                if this.pos == before && !this.is_eof() {
                    this.advance();
                }
            }
            this.expect(&BckTokenKind::RBrace, "`}` closing block");
            let _ = this.eat(&BckTokenKind::Newline);
            stmts
        })
    }

    fn parse_stmt(&mut self) -> Option<StmtId> {
        self.with_depth(None, |this| match this.peek() {
            BckTokenKind::KwLet => this.parse_var_decl(false),
            BckTokenKind::KwVar => this.parse_var_decl(true),
            BckTokenKind::KwMust => this.parse_must_stmt(),
            BckTokenKind::KwWhen => this.parse_when_stmt(),
            BckTokenKind::KwIf => this.parse_if_stmt(),
            BckTokenKind::KwMatch => this.parse_match_stmt(),
            BckTokenKind::KwFor => this.parse_for_stmt(),
            BckTokenKind::KwWhile => this.parse_while_stmt(),
            BckTokenKind::KwBreak => {
                let span = this.advance().span;
                this.eat_terminator();
                Some(this.module.arena.alloc_stmt(Stmt::Break, span))
            }
            BckTokenKind::KwContinue => {
                let span = this.advance().span;
                this.eat_terminator();
                Some(this.module.arena.alloc_stmt(Stmt::Continue, span))
            }
            BckTokenKind::KwReturn => {
                let sid = this.parse_return_no_term()?;
                this.eat_terminator();
                Some(sid)
            }
            BckTokenKind::KwFail => {
                let sid = this.parse_fail_no_term()?;
                this.eat_terminator();
                Some(sid)
            }
            BckTokenKind::KwCheck => this.parse_check_stmt(),
            BckTokenKind::KwHandle => this.parse_handle_stmt(),
            _ => {
                if this.looks_like_prefix_type_decl() {
                    let span = this.peek_span();
                    this.diags.error(
                        "DK-E154",
                        "syntax",
                        "C-style prefix variable declaration is forbidden in Clean C-Brace (`.bck`) syntax; write `let x : Type := expr`",
                        span,
                    );
                    this.sync_to_line_or_brace();
                    None
                } else {
                    this.parse_assign_or_expr_stmt()
                }
            }
        })
    }

    fn parse_var_decl(&mut self, is_var_kw: bool) -> Option<StmtId> {
        let start = self.advance().span; // `let` or `var`
        let Some((name_str, _)) = self.expect_ident("local binding") else {
            self.sync_to_line_or_brace();
            return None;
        };
        let name = self.module.arena.text.intern(&name_str);

        let mut ty_opt = None;
        let mut meta_opt = None;
        if self.eat(&BckTokenKind::Colon) {
            let Some((ty, meta)) = self.parse_bck_type() else {
                self.sync_to_line_or_brace();
                return None;
            };
            ty_opt = Some(ty);
            meta_opt = Some(meta);
        }

        if !self.expect_bind("local variable binding") {
            self.sync_to_line_or_brace();
            return None;
        }
        let Some(init) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        let end = self.prev_span();
        self.eat_terminator();

        let is_explicit_mut = is_var_kw
            || meta_opt
                .as_ref()
                .is_some_and(|m| m.cap == Some(OwnershipCap::Mut));
        let sid = self.module.arena.alloc_stmt(
            Stmt::VarDecl {
                is_using: false,
                ty: ty_opt,
                name,
                init,
            },
            Span::new(start.start, end.end, start.line, start.col),
        );
        if is_explicit_mut {
            self.module.arena.explicit_mut_locals.insert(sid);
        }
        if let Some(meta) = meta_opt {
            self.module.arena.bck_local_meta.insert(sid, meta);
        }
        Some(sid)
    }

    fn parse_must_stmt(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `must`
        let Some(cond) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        let cond_span = self.module.arena.expr_span(cond);
        let neg_cond = self.module.arena.alloc_expr(
            Expr::Unary {
                op: UnaryOp::Not,
                rhs: cond,
            },
            cond_span,
        );

        if !self.eat(&BckTokenKind::KwElse) {
            let err_span = Span::new(start.start, cond_span.end, start.line, start.col);
            self.diags.error(
                "DK-E155",
                "syntax",
                "`must <cond>` guard requires an `else fail ...`, `else return ...`, or `else { ... }` diverging branch",
                err_span,
            );
            let _ = self.eat(&BckTokenKind::Newline);
            let sid = self.module.arena.alloc_stmt(
                Stmt::If {
                    cond: neg_cond,
                    then_body: Vec::new(),
                    else_body: Vec::new(),
                },
                err_span,
            );
            self.module.arena.must_stmts.insert(sid);
            return Some(sid);
        }

        let else_stmts = match self.peek() {
            BckTokenKind::KwFail => {
                let s = self.parse_fail_no_term().into_iter().collect();
                self.eat_terminator();
                s
            }
            BckTokenKind::KwReturn => {
                let s = self.parse_return_no_term().into_iter().collect();
                self.eat_terminator();
                s
            }
            BckTokenKind::LBrace => self.parse_block(),
            _ => {
                let bad_span = self.peek_span();
                self.diags.error(
                    "DK-E155",
                    "syntax",
                    "`must ... else` branch must be `fail <expr>`, `return [expr]`, or `{ ... }`",
                    bad_span,
                );
                self.parse_stmt().into_iter().collect()
            }
        };

        let end = self.prev_span();
        let sid = self.module.arena.alloc_stmt(
            Stmt::If {
                cond: neg_cond,
                then_body: else_stmts,
                else_body: Vec::new(),
            },
            Span::new(start.start, end.end, start.line, start.col),
        );
        self.module.arena.must_stmts.insert(sid);
        Some(sid)
    }

    fn parse_when_stmt(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `when`
        let Some(cond) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        if !self.expect(&BckTokenKind::FatArrow, "`=>` after `when` condition") {
            self.sync_to_line_or_brace();
            return None;
        }
        self.skip_newlines();
        let then_body = if matches!(self.peek(), BckTokenKind::LBrace) {
            self.parse_block()
        } else {
            self.parse_stmt().into_iter().collect()
        };
        let end = self.prev_span();
        let sid = self.module.arena.alloc_stmt(
            Stmt::If {
                cond,
                then_body,
                else_body: Vec::new(),
            },
            Span::new(start.start, end.end, start.line, start.col),
        );
        self.module.arena.when_stmts.insert(sid);
        Some(sid)
    }

    fn parse_if_stmt(&mut self) -> Option<StmtId> {
        self.with_depth(None, |this| {
            let start = this.advance().span; // `if`
            let Some(cond) = this.parse_expr() else {
                this.sync_to_line_or_brace();
                return None;
            };
            this.skip_newlines();
            let then_body = this.parse_block();
            let else_body = if this.eat(&BckTokenKind::KwElse) {
                this.skip_newlines();
                if matches!(this.peek(), BckTokenKind::KwIf) {
                    this.parse_if_stmt().into_iter().collect()
                } else {
                    this.parse_block()
                }
            } else {
                Vec::new()
            };
            let end = this.prev_span();
            Some(this.module.arena.alloc_stmt(
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                },
                Span::new(start.start, end.end, start.line, start.col),
            ))
        })
    }

    fn parse_match_stmt(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `match`
        let Some(scrutinee) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        self.skip_newlines();
        if !self.expect(&BckTokenKind::LBrace, "`{` opening `match` body") {
            return None;
        }

        let mut arms = Vec::new();
        let mut pending_bindings: Vec<(usize, String, Vec<String>)> = Vec::new();

        while !matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
            self.skip_newlines();
            if self.eat(&BckTokenKind::Comma) {
                continue;
            }
            if matches!(self.peek(), BckTokenKind::RBrace | BckTokenKind::Eof) {
                break;
            }
            let arm_start = self.peek_span();
            let arm_idx = arms.len();

            let pattern = if self.eat(&BckTokenKind::Underscore) {
                SwitchPattern::Default
            } else if self.eat(&BckTokenKind::KwNone) {
                SwitchPattern::None
            } else if matches!(self.peek(), BckTokenKind::Ident(s) if s == "None")
                && !matches!(self.peek_at(1), BckTokenKind::LParen)
            {
                self.advance();
                SwitchPattern::None
            } else if self.eat(&BckTokenKind::KwSome)
                || (matches!(self.peek(), BckTokenKind::Ident(s) if s == "Some")
                    && matches!(self.peek_at(1), BckTokenKind::LParen))
            {
                if matches!(self.peek(), BckTokenKind::Ident(_)) {
                    self.advance(); // `Some`
                }
                let mut binding = None;
                if self.expect(&BckTokenKind::LParen, "`(` after `some` pattern") {
                    if self.eat(&BckTokenKind::Underscore) {
                        binding = None;
                    } else if let BckTokenKind::Ident(bname) = self.peek().clone() {
                        self.advance();
                        binding = Some(self.module.arena.text.intern(&bname));
                    }
                    self.expect(&BckTokenKind::RParen, "`)` closing `some(...)` pattern");
                }
                SwitchPattern::Some(binding)
            } else if let BckTokenKind::Ident(first_name) = self.peek().clone() {
                let ident_span = self.advance().span;
                let sym = self.module.arena.text.intern(&first_name);
                let mut pat_eid = self.module.arena.alloc_expr(Expr::Ident(sym), ident_span);
                let mut full_name = first_name;

                while self.eat(&BckTokenKind::Dot) {
                    let Some((seg, seg_span)) = self.expect_ident("qualified variant arm") else {
                        break;
                    };
                    full_name.push('.');
                    full_name.push_str(&seg);
                    let seg_sym = self.module.arena.text.intern(&seg);
                    let base_span = self.module.arena.expr_span(pat_eid);
                    pat_eid = self.module.arena.alloc_expr(
                        Expr::Field {
                            base: pat_eid,
                            field: seg_sym,
                        },
                        Span::new(base_span.start, seg_span.end, base_span.line, base_span.col),
                    );
                }

                if matches!(full_name.as_str(), "Option.None" | "Option.none")
                    && !matches!(self.peek(), BckTokenKind::LParen)
                {
                    SwitchPattern::None
                } else if matches!(full_name.as_str(), "Option.Some" | "Option.some")
                    && matches!(self.peek(), BckTokenKind::LParen)
                {
                    self.advance(); // `(`
                    let mut binding = None;
                    if !self.eat(&BckTokenKind::Underscore) {
                        if let BckTokenKind::Ident(bname) = self.peek().clone() {
                            self.advance();
                            binding = Some(self.module.arena.text.intern(&bname));
                        }
                    }
                    self.expect(
                        &BckTokenKind::RParen,
                        "`)` closing `Option.Some(...)` pattern",
                    );
                    SwitchPattern::Some(binding)
                } else {
                    if self.eat(&BckTokenKind::LParen) {
                        let mut bindings = Vec::new();
                        while !matches!(self.peek(), BckTokenKind::RParen | BckTokenKind::Eof) {
                            if self.eat(&BckTokenKind::Underscore) {
                                bindings.push("_".to_string());
                            } else if let Some((bname, _)) = self.expect_ident("pattern binding") {
                                bindings.push(bname);
                            } else {
                                break;
                            }
                            if !self.eat(&BckTokenKind::Comma) {
                                break;
                            }
                        }
                        self.expect(&BckTokenKind::RParen, "`)` closing variant pattern");
                        pending_bindings.push((arm_idx, full_name, bindings));
                    }
                    SwitchPattern::Expr(pat_eid)
                }
            } else {
                let Some(pat_expr) = self.parse_expr() else {
                    self.sync_to_line_or_brace();
                    continue;
                };
                SwitchPattern::Expr(pat_expr)
            };

            if !self.expect(&BckTokenKind::FatArrow, "`=>` in `match` arm") {
                self.sync_to_line_or_brace();
                continue;
            }
            self.skip_newlines();
            let body = if matches!(self.peek(), BckTokenKind::LBrace) {
                self.parse_block()
            } else {
                self.parse_stmt().into_iter().collect()
            };
            let arm_end = self.prev_span();
            arms.push(SwitchArm {
                pattern,
                body,
                span: Span::new(arm_start.start, arm_end.end, arm_start.line, arm_start.col),
            });
        }

        let close_span = self.peek_span();
        self.expect(&BckTokenKind::RBrace, "`}` closing `match` body");
        let _ = self.eat(&BckTokenKind::Newline);

        let sid = self.module.arena.alloc_stmt(
            Stmt::Switch { scrutinee, arms },
            Span::new(start.start, close_span.end, start.line, start.col),
        );
        for (arm_idx, arm_name, bindings) in pending_bindings {
            self.module
                .arena
                .switch_variant_bindings
                .insert((sid, arm_idx), (arm_name, bindings));
        }
        Some(sid)
    }

    fn parse_for_stmt(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `for`
        let Some((var_name, _)) = self.expect_ident("loop variable") else {
            self.sync_to_line_or_brace();
            return None;
        };
        let var = self.module.arena.text.intern(&var_name);
        if !self.expect(&BckTokenKind::KwIn, "`in` in `for` loop") {
            self.sync_to_line_or_brace();
            return None;
        }
        let Some(iter_expr) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        self.skip_newlines();
        let body = self.parse_block();
        let end = self.prev_span();
        let span = Span::new(start.start, end.end, start.line, start.col);

        let unwrapped = self.unwrap_grouped(iter_expr);
        if let Some(&(range_start, range_end)) = self.range_exprs.get(&unwrapped) {
            Some(self.module.arena.alloc_stmt(
                Stmt::ForRange {
                    var,
                    start: range_start,
                    end: range_end,
                    body,
                },
                span,
            ))
        } else {
            Some(self.module.arena.alloc_stmt(
                Stmt::Foreach {
                    parallel: false,
                    var,
                    region_expr: iter_expr,
                    reductions: Vec::new(),
                    body,
                },
                span,
            ))
        }
    }

    fn parse_while_stmt(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `while`
        let Some(cond) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        self.skip_newlines();
        let body = self.parse_block();
        let end = self.prev_span();
        Some(self.module.arena.alloc_stmt(
            Stmt::While { cond, body },
            Span::new(start.start, end.end, start.line, start.col),
        ))
    }

    fn parse_return_no_term(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `return`
        if matches!(
            self.peek(),
            BckTokenKind::Newline | BckTokenKind::RBrace | BckTokenKind::Eof
        ) {
            Some(self.module.arena.alloc_stmt(Stmt::Return(None), start))
        } else {
            let val = self.parse_expr()?;
            let end = self.prev_span();
            Some(self.module.arena.alloc_stmt(
                Stmt::Return(Some(val)),
                Span::new(start.start, end.end, start.line, start.col),
            ))
        }
    }

    fn parse_fail_no_term(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `fail`
        let err_val = self.parse_expr()?;
        let end = self.prev_span();
        let span = Span::new(start.start, end.end, start.line, start.col);
        let wrapped = self.module.arena.alloc_expr(Expr::ErrVal(err_val), span);
        let sid = self
            .module
            .arena
            .alloc_stmt(Stmt::Return(Some(wrapped)), span);
        self.module.arena.fail_stmts.insert(sid);
        Some(sid)
    }

    fn parse_check_stmt(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `check`
        let Some(expr) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        let end = self.prev_span();
        self.eat_terminator();
        let span = Span::new(start.start, end.end, start.line, start.col);
        let assert_sym = self.module.arena.text.intern("Assert");
        let callee = self.module.arena.alloc_expr(Expr::Ident(assert_sym), start);
        let call = self.module.arena.alloc_expr(
            Expr::Call {
                callee,
                args: vec![expr],
            },
            span,
        );
        let sid = self.module.arena.alloc_stmt(Stmt::ExprStmt(call), span);
        self.module.arena.check_stmts.insert(sid);
        Some(sid)
    }

    fn parse_handle_stmt(&mut self) -> Option<StmtId> {
        let start = self.advance().span; // `handle`
        let Some(expr) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        if !self.expect(&BckTokenKind::KwWith, "`with` in `handle` statement") {
            self.sync_to_line_or_brace();
            return None;
        }
        let Some((handler_name, _)) = self.parse_dotted_path("effect handler") else {
            self.sync_to_line_or_brace();
            return None;
        };
        self.skip_newlines();
        let body = self.parse_block();
        let end = self.prev_span();
        let sid = self.module.arena.alloc_stmt(
            Stmt::Defer { body },
            Span::new(start.start, end.end, start.line, start.col),
        );
        self.module
            .arena
            .handle_stmts
            .insert(sid, (expr, handler_name));
        Some(sid)
    }

    fn parse_assign_or_expr_stmt(&mut self) -> Option<StmtId> {
        let start = self.peek_span();
        let Some(lhs) = self.parse_expr() else {
            self.sync_to_line_or_brace();
            return None;
        };
        let assign_op = match self.peek() {
            BckTokenKind::Mutate | BckTokenKind::BareEq => Some(AssignOp::Assign),
            BckTokenKind::PlusEq => Some(AssignOp::AddAssign),
            BckTokenKind::MinusEq => Some(AssignOp::SubAssign),
            BckTokenKind::StarEq => Some(AssignOp::MulAssign),
            _ => None,
        };
        if let Some(op) = assign_op {
            self.advance();
            let Some(value) = self.parse_expr() else {
                self.sync_to_line_or_brace();
                return None;
            };
            let end = self.prev_span();
            self.eat_terminator();
            Some(self.module.arena.alloc_stmt(
                Stmt::Assign {
                    target: lhs,
                    op,
                    value,
                },
                Span::new(start.start, end.end, start.line, start.col),
            ))
        } else {
            let end = self.prev_span();
            self.eat_terminator();
            Some(self.module.arena.alloc_stmt(
                Stmt::ExprStmt(lhs),
                Span::new(start.start, end.end, start.line, start.col),
            ))
        }
    }

    fn unwrap_grouped(&self, mut id: ExprId) -> ExprId {
        while let Expr::Grouped(inner) = self.module.arena.expr(id) {
            id = *inner;
        }
        id
    }

    // =========================================================================
    // Expressions
    // Precedence (lowest -> highest):
    //   `|> ?>` < `or` < `and` < `== != < > <= >=` < `..` < `+ -` < `* / %`
    //   < unary `not`/`-` < postfix `. ~> @ () [] ?`
    // =========================================================================

    fn parse_expr(&mut self) -> Option<ExprId> {
        self.with_depth(None, |this| this.parse_pipe())
    }

    fn parse_pipe(&mut self) -> Option<ExprId> {
        let mut lhs = self.parse_or()?;
        while matches!(self.peek(), BckTokenKind::PipeGt | BckTokenKind::QuestionGt) {
            let is_try = self.advance().kind == BckTokenKind::QuestionGt;
            let rhs = self.parse_or()?;
            let lhs_span = self.module.arena.expr_span(lhs);
            let rhs_span = self.module.arena.expr_span(rhs);
            let full_span = Span::new(lhs_span.start, rhs_span.end, lhs_span.line, lhs_span.col);

            let injected = if is_try {
                self.module.arena.alloc_expr(Expr::Try(lhs), lhs_span)
            } else {
                lhs
            };

            let eid = if let Expr::Call { callee, args } = self.module.arena.expr(rhs).clone() {
                let mut new_args = Vec::with_capacity(args.len() + 1);
                new_args.push(injected);
                new_args.extend(args);
                let call_id = self.module.arena.alloc_expr(
                    Expr::Call {
                        callee,
                        args: new_args,
                    },
                    full_span,
                );
                if let Some(mut labels) = self.module.arena.call_arg_labels.remove(&rhs) {
                    labels.insert(0, None);
                    self.module.arena.call_arg_labels.insert(call_id, labels);
                }
                call_id
            } else {
                self.module.arena.alloc_expr(
                    Expr::Call {
                        callee: rhs,
                        args: vec![injected],
                    },
                    full_span,
                )
            };

            if is_try {
                self.module.arena.pipe_try_exprs.insert(eid);
            } else {
                self.module.arena.pipe_exprs.insert(eid);
            }
            lhs = eid;
        }
        Some(lhs)
    }

    fn parse_or(&mut self) -> Option<ExprId> {
        let (mut lhs, mut saw_and) = self.parse_and()?;
        let mut reported_mixed = false;
        while matches!(self.peek(), BckTokenKind::KwOr) {
            let or_span = self.advance().span;
            let (rhs, rhs_saw_and) = self.parse_and()?;
            if (saw_and || rhs_saw_and) && !reported_mixed {
                self.diags.error(
                    "DK-E145",
                    "syntax",
                    "mixing `and` and `or` without parentheses is ambiguous; add explicit `(...)`",
                    or_span,
                );
                reported_mixed = true;
            }
            saw_and |= rhs_saw_and;
            let lhs_span = self.module.arena.expr_span(lhs);
            let rhs_span = self.module.arena.expr_span(rhs);
            lhs = self.module.arena.alloc_expr(
                Expr::Binary {
                    op: BinaryOp::Or,
                    lhs,
                    rhs,
                },
                Span::new(lhs_span.start, rhs_span.end, lhs_span.line, lhs_span.col),
            );
        }
        Some(lhs)
    }

    fn parse_and(&mut self) -> Option<(ExprId, bool)> {
        let mut lhs = self.parse_not_bool()?;
        let mut saw_and = false;
        while self.eat(&BckTokenKind::KwAnd) {
            saw_and = true;
            let rhs = self.parse_not_bool()?;
            let lhs_span = self.module.arena.expr_span(lhs);
            let rhs_span = self.module.arena.expr_span(rhs);
            lhs = self.module.arena.alloc_expr(
                Expr::Binary {
                    op: BinaryOp::And,
                    lhs,
                    rhs,
                },
                Span::new(lhs_span.start, rhs_span.end, lhs_span.line, lhs_span.col),
            );
        }
        Some((lhs, saw_and))
    }

    fn parse_not_bool(&mut self) -> Option<ExprId> {
        self.with_depth(None, |this| {
            if matches!(this.peek(), BckTokenKind::KwNot) {
                let start = this.advance().span;
                let rhs = this.parse_not_bool()?;
                let end = this.module.arena.expr_span(rhs);
                Some(this.module.arena.alloc_expr(
                    Expr::Unary {
                        op: UnaryOp::Not,
                        rhs,
                    },
                    Span::new(start.start, end.end, start.line, start.col),
                ))
            } else {
                this.parse_cmp()
            }
        })
    }

    fn parse_cmp(&mut self) -> Option<ExprId> {
        let mut lhs = self.parse_range()?;
        if let Some(op) = self.peek_cmp_op() {
            self.advance();
            let rhs = self.parse_range()?;
            let lhs_span = self.module.arena.expr_span(lhs);
            let rhs_span = self.module.arena.expr_span(rhs);
            lhs = self.module.arena.alloc_expr(
                Expr::Binary { op, lhs, rhs },
                Span::new(lhs_span.start, rhs_span.end, lhs_span.line, lhs_span.col),
            );

            // Chained comparison trap: `a < b < c` / `a == b == c` -> DK-E153 (E_CHAINED_CMP)
            if self.peek_cmp_op().is_some() {
                let bad_span = self.peek_span();
                self.diags.error(
                    "DK-E153",
                    "syntax",
                    "chained comparisons such as `a < b < c` are forbidden; write `(a < b) and (b < c)`",
                    bad_span,
                );
                while let Some(extra_op) = self.peek_cmp_op() {
                    self.advance();
                    let Some(extra_rhs) = self.parse_range() else {
                        break;
                    };
                    let lspan = self.module.arena.expr_span(lhs);
                    let rspan = self.module.arena.expr_span(extra_rhs);
                    lhs = self.module.arena.alloc_expr(
                        Expr::Binary {
                            op: extra_op,
                            lhs,
                            rhs: extra_rhs,
                        },
                        Span::new(lspan.start, rspan.end, lspan.line, lspan.col),
                    );
                }
            }
        }
        Some(lhs)
    }

    fn peek_cmp_op(&self) -> Option<BinaryOp> {
        match self.peek() {
            BckTokenKind::EqEq => Some(BinaryOp::Eq),
            BckTokenKind::BangEq => Some(BinaryOp::Ne),
            BckTokenKind::Lt => Some(BinaryOp::Lt),
            BckTokenKind::Gt => Some(BinaryOp::Gt),
            BckTokenKind::Le => Some(BinaryOp::Le),
            BckTokenKind::Ge => Some(BinaryOp::Ge),
            _ => None,
        }
    }

    fn parse_range(&mut self) -> Option<ExprId> {
        let start_expr = self.parse_add()?;
        if self.eat(&BckTokenKind::DotDot) {
            let end_expr = self.parse_add()?;
            let s_span = self.module.arena.expr_span(start_expr);
            let e_span = self.module.arena.expr_span(end_expr);
            let full_span = Span::new(s_span.start, e_span.end, s_span.line, s_span.col);
            let range_sym = self.module.arena.text.intern("__range");
            let callee = self.module.arena.alloc_expr(Expr::Ident(range_sym), s_span);
            let eid = self.module.arena.alloc_expr(
                Expr::Call {
                    callee,
                    args: vec![start_expr, end_expr],
                },
                full_span,
            );
            self.range_exprs.insert(eid, (start_expr, end_expr));
            Some(eid)
        } else {
            Some(start_expr)
        }
    }

    fn parse_add(&mut self) -> Option<ExprId> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                BckTokenKind::Plus => BinaryOp::Add,
                BckTokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_mul()?;
            let lspan = self.module.arena.expr_span(lhs);
            let rspan = self.module.arena.expr_span(rhs);
            lhs = self.module.arena.alloc_expr(
                Expr::Binary { op, lhs, rhs },
                Span::new(lspan.start, rspan.end, lspan.line, lspan.col),
            );
        }
        Some(lhs)
    }

    fn parse_mul(&mut self) -> Option<ExprId> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                BckTokenKind::Star => BinaryOp::Mul,
                BckTokenKind::Slash => BinaryOp::Div,
                BckTokenKind::Percent => BinaryOp::Rem,
                _ => break,
            };
            self.advance();
            let rhs = self.parse_unary()?;
            let lspan = self.module.arena.expr_span(lhs);
            let rspan = self.module.arena.expr_span(rhs);
            lhs = self.module.arena.alloc_expr(
                Expr::Binary { op, lhs, rhs },
                Span::new(lspan.start, rspan.end, lspan.line, lspan.col),
            );
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<ExprId> {
        self.with_depth(None, |this| match this.peek() {
            BckTokenKind::Minus => {
                let start = this.advance().span;
                let rhs = this.parse_unary()?;
                let end = this.module.arena.expr_span(rhs);
                Some(this.module.arena.alloc_expr(
                    Expr::Unary {
                        op: UnaryOp::Neg,
                        rhs,
                    },
                    Span::new(start.start, end.end, start.line, start.col),
                ))
            }
            BckTokenKind::KwNot => {
                let start = this.advance().span;
                let rhs = this.parse_unary()?;
                let end = this.module.arena.expr_span(rhs);
                Some(this.module.arena.alloc_expr(
                    Expr::Unary {
                        op: UnaryOp::Not,
                        rhs,
                    },
                    Span::new(start.start, end.end, start.line, start.col),
                ))
            }
            _ => this.parse_postfix(),
        })
    }

    fn parse_postfix(&mut self) -> Option<ExprId> {
        let mut base = self.parse_primary()?;
        let mut pending_method_type_args: Option<BckTypeMeta> = None;

        loop {
            let base_end = self.module.arena.expr_span(base).end;
            // Angle-bracket generic call trap in expression position: `foo<u8>()` -> DK-E152
            if matches!(self.peek(), BckTokenKind::Lt)
                && matches!(
                    self.module.arena.expr(base),
                    Expr::Ident(_) | Expr::Field { .. }
                )
                && self.looks_like_angle_generic_call(base_end)
            {
                let lt_span = self.advance().span;
                self.diags.error(
                    "DK-E152",
                    "syntax",
                    "angle-bracket generic calls `f<T>(...)` are forbidden in Clean C-Brace (`.bck`) syntax; use `f[T](...)`",
                    lt_span,
                );
                let (type_args, brand, close_span) = self.parse_type_args_until(
                    &BckTokenKind::Gt,
                    "`>` closing generic arguments",
                    false,
                );
                let bspan = self.module.arena.expr_span(base);
                let gspan = Span::new(bspan.start, close_span.end, bspan.line, bspan.col);
                let meta = BckTypeMeta {
                    type_args: type_args.clone(),
                    brand,
                    ..BckTypeMeta::default()
                };
                self.module
                    .arena
                    .bck_type_meta_by_span
                    .insert((gspan.start, gspan.end), meta.clone());
                if let Expr::Ident(sym) = *self.module.arena.expr(base) {
                    base = self.module.arena.alloc_expr(
                        Expr::GenericInst {
                            name: sym,
                            type_args,
                        },
                        gspan,
                    );
                } else {
                    pending_method_type_args = Some(meta);
                }
                continue;
            }

            match self.peek() {
                BckTokenKind::Dot => {
                    self.advance();
                    let (fname, fspan) = self.expect_ident("field or method")?;
                    let field = self.module.arena.text.intern(&fname);
                    let bspan = self.module.arena.expr_span(base);
                    base = self.module.arena.alloc_expr(
                        Expr::Field { base, field },
                        Span::new(bspan.start, fspan.end, bspan.line, bspan.col),
                    );
                }
                BckTokenKind::TildeGt => {
                    self.advance();
                    let (fname, fspan) = self.expect_ident("link target field")?;
                    let field = self.module.arena.text.intern(&fname);
                    let bspan = self.module.arena.expr_span(base);
                    let eid = self.module.arena.alloc_expr(
                        Expr::Field { base, field },
                        Span::new(bspan.start, fspan.end, bspan.line, bspan.col),
                    );
                    self.module.arena.link_deref_exprs.insert(eid);
                    base = eid;
                }
                BckTokenKind::At => {
                    self.advance();
                    let (state_name, state_span) = self.expect_ident("typestate")?;
                    let bspan = self.module.arena.expr_span(base);
                    let mut end_pos = state_span.end;
                    let mut fields = Vec::new();
                    if self.eat(&BckTokenKind::LParen) {
                        while !matches!(self.peek(), BckTokenKind::RParen | BckTokenKind::Eof) {
                            if self.eat(&BckTokenKind::At) {
                                let (fname, fspan) = self.expect_ident("morph field label")?;
                                let fsym = self.module.arena.text.intern(&fname);
                                let fval = if matches!(
                                    self.peek(),
                                    BckTokenKind::Comma | BckTokenKind::RParen
                                ) {
                                    // Punned `@fee` expands to `fee`
                                    self.module.arena.alloc_expr(Expr::Ident(fsym), fspan)
                                } else {
                                    self.parse_expr()?
                                };
                                fields.push((fsym, fval));
                            } else if matches!(self.peek(), BckTokenKind::Ident(_))
                                && matches!(
                                    self.peek_at(1),
                                    BckTokenKind::Bind | BckTokenKind::BareEq
                                )
                            {
                                let (fname, _) = self.expect_ident("morph field").unwrap();
                                self.advance();
                                let fsym = self.module.arena.text.intern(&fname);
                                let fval = self.parse_expr()?;
                                fields.push((fsym, fval));
                            } else {
                                let fval = self.parse_expr()?;
                                let fsym =
                                    self.module.arena.text.intern(&format!("_{}", fields.len()));
                                fields.push((fsym, fval));
                            }
                            if !self.eat(&BckTokenKind::Comma) {
                                break;
                            }
                        }
                        end_pos = self.peek_span().end;
                        self.expect(&BckTokenKind::RParen, "`)` closing typestate morph");
                    }
                    let eid = self.module.arena.alloc_expr(
                        Expr::StructLit {
                            ty_name: None,
                            type_args: Vec::new(),
                            fields,
                            has_default_rest: false,
                        },
                        Span::new(bspan.start, end_pos, bspan.line, bspan.col),
                    );
                    self.module
                        .arena
                        .morph_exprs
                        .insert(eid, (base, state_name));
                    base = eid;
                }
                BckTokenKind::LParen => {
                    let bspan = self.module.arena.expr_span(base);
                    let (args, labels, has_labels, close_span) = self.parse_call_args()?;
                    let full_span = Span::new(bspan.start, close_span.end, bspan.line, bspan.col);
                    let eid = self
                        .module
                        .arena
                        .alloc_expr(Expr::Call { callee: base, args }, full_span);
                    if has_labels {
                        self.module.arena.call_arg_labels.insert(eid, labels);
                    }
                    if let Some(meta) = pending_method_type_args.take() {
                        self.module
                            .arena
                            .bck_type_meta_by_span
                            .insert((full_span.start, full_span.end), meta);
                    }
                    base = eid;
                }
                BckTokenKind::LBracket => {
                    // 1. Numeric unit literal: `123[ms]`, `0.0[s]`
                    if matches!(
                        self.module.arena.expr(base),
                        Expr::IntLit(_) | Expr::FloatLit(_)
                    ) {
                        let (norm_unit, close_span) = self.parse_bracket_unit_expr();
                        let bspan = self.module.arena.expr_span(base);
                        self.module.arena.expr_spans[base.0 as usize] =
                            Span::new(bspan.start, close_span.end, bspan.line, bspan.col);
                        if !norm_unit.is_empty() {
                            self.module.arena.expr_unit_tags.insert(base, norm_unit);
                        }
                        continue;
                    }

                    // 2. Generic call / type instantiation: `columnar_new[u8]()` or `pool.alloc[Node](...)`
                    if matches!(
                        self.module.arena.expr(base),
                        Expr::Ident(_) | Expr::Field { .. }
                    ) && self.looks_like_bracket_type_args()
                    {
                        self.advance(); // `[`
                        let (type_args, brand, close_span) = self.parse_type_args_until(
                            &BckTokenKind::RBracket,
                            "`]` closing generic arguments",
                            false,
                        );
                        let bspan = self.module.arena.expr_span(base);
                        let gspan = Span::new(bspan.start, close_span.end, bspan.line, bspan.col);
                        let meta = BckTypeMeta {
                            type_args: type_args.clone(),
                            brand,
                            ..BckTypeMeta::default()
                        };
                        if meta != BckTypeMeta::default() {
                            self.module
                                .arena
                                .bck_type_meta_by_span
                                .insert((gspan.start, gspan.end), meta.clone());
                        }
                        if let Expr::Ident(sym) = *self.module.arena.expr(base) {
                            base = self.module.arena.alloc_expr(
                                Expr::GenericInst {
                                    name: sym,
                                    type_args,
                                },
                                gspan,
                            );
                        } else {
                            pending_method_type_args = Some(meta);
                        }
                        continue;
                    }

                    // 3. Indexing / slicing: `arr[idx]` or `word[hi..lo]`
                    self.advance(); // `[`
                    let idx_expr = self.parse_expr()?;
                    let close_span = self.peek_span();
                    self.expect(&BckTokenKind::RBracket, "`]` closing index expression");
                    let bspan = self.module.arena.expr_span(base);
                    let full_span = Span::new(bspan.start, close_span.end, bspan.line, bspan.col);
                    let unwrapped = self.unwrap_grouped(idx_expr);
                    if let Some(&(hi, lo)) = self.range_exprs.get(&unwrapped) {
                        base = self
                            .module
                            .arena
                            .alloc_expr(Expr::BitSlice { base, hi, lo }, full_span);
                    } else {
                        base = self.module.arena.alloc_expr(
                            Expr::BitIndex {
                                base,
                                bit: idx_expr,
                            },
                            full_span,
                        );
                    }
                }
                BckTokenKind::Question => {
                    let qspan = self.advance().span;
                    let bspan = self.module.arena.expr_span(base);
                    base = self.module.arena.alloc_expr(
                        Expr::Try(base),
                        Span::new(bspan.start, qspan.end, bspan.line, bspan.col),
                    );
                }
                _ => break,
            }
        }
        Some(base)
    }

    #[allow(clippy::type_complexity)]
    fn parse_call_args(&mut self) -> Option<(Vec<ExprId>, Vec<Option<String>>, bool, Span)> {
        self.advance(); // `(`
        let mut args = Vec::new();
        let mut labels = Vec::new();
        let mut has_labels = false;

        while !matches!(self.peek(), BckTokenKind::RParen | BckTokenKind::Eof) {
            if self.eat(&BckTokenKind::At) {
                let (label, lspan) = self.expect_ident("argument label")?;
                has_labels = true;
                let arg_eid = if matches!(self.peek(), BckTokenKind::Comma | BckTokenKind::RParen) {
                    // Punned `@fee` expands to `fee`
                    let sym = self.module.arena.text.intern(&label);
                    self.module.arena.alloc_expr(Expr::Ident(sym), lspan)
                } else {
                    self.parse_expr()?
                };
                args.push(arg_eid);
                labels.push(Some(label));
            } else {
                let arg_eid = self.parse_expr()?;
                args.push(arg_eid);
                labels.push(None);
            }
            if !self.eat(&BckTokenKind::Comma) {
                break;
            }
        }

        let close_span = self.peek_span();
        self.expect(&BckTokenKind::RParen, "`)` closing call arguments");
        Some((args, labels, has_labels, close_span))
    }

    fn parse_primary(&mut self) -> Option<ExprId> {
        let tok = self.peek().clone();
        let span = self.peek_span();
        match tok {
            BckTokenKind::QuestionQuestion => {
                self.advance();
                let eid = self.module.arena.alloc_expr(Expr::NoneLit, span);
                self.module.arena.hole_exprs.insert(eid);
                Some(eid)
            }
            BckTokenKind::IntLit(raw) => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::IntLit(raw), span))
            }
            BckTokenKind::FloatLit(raw) => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::FloatLit(raw), span))
            }
            BckTokenKind::StrLit(s) => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::StrLit(s), span))
            }
            BckTokenKind::KwTrue => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::BoolLit(true), span))
            }
            BckTokenKind::KwFalse => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::BoolLit(false), span))
            }
            BckTokenKind::KwNone => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::NoneLit, span))
            }
            BckTokenKind::Ident(ref s) if s == "None" => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::NoneLit, span))
            }
            BckTokenKind::KwSome => {
                self.advance();
                self.expect(&BckTokenKind::LParen, "`(` after `some`");
                let inner = self.parse_expr()?;
                let close = self.peek_span();
                self.expect(&BckTokenKind::RParen, "`)` closing `some(...)`");
                let eid = self.module.arena.alloc_expr(
                    Expr::Grouped(inner),
                    Span::new(span.start, close.end, span.line, span.col),
                );
                self.module.arena.some_exprs.insert(eid);
                Some(eid)
            }
            BckTokenKind::Ident(ref s)
                if s == "Some" && matches!(self.peek_at(1), BckTokenKind::LParen) =>
            {
                self.advance();
                self.advance(); // `(`
                let inner = self.parse_expr()?;
                let close = self.peek_span();
                self.expect(&BckTokenKind::RParen, "`)` closing `Some(...)`");
                let eid = self.module.arena.alloc_expr(
                    Expr::Grouped(inner),
                    Span::new(span.start, close.end, span.line, span.col),
                );
                self.module.arena.some_exprs.insert(eid);
                Some(eid)
            }
            BckTokenKind::KwIso => {
                self.advance();
                let (name, nspan) = self.expect_ident("`iso` operand")?;
                let sym = self.module.arena.text.intern(&name);
                let inner = self.module.arena.alloc_expr(Expr::Ident(sym), nspan);
                Some(self.module.arena.alloc_expr(
                    Expr::Move(inner),
                    Span::new(span.start, nspan.end, span.line, span.col),
                ))
            }
            BckTokenKind::KwMut => {
                self.advance();
                let (name, nspan) = self.expect_ident("`mut` operand")?;
                let sym = self.module.arena.text.intern(&name);
                let inner = self.module.arena.alloc_expr(Expr::Ident(sym), nspan);
                Some(self.module.arena.alloc_expr(
                    Expr::Ref(inner),
                    Span::new(span.start, nspan.end, span.line, span.col),
                ))
            }
            BckTokenKind::KwVal | BckTokenKind::KwSecret => {
                self.advance();
                let (name, nspan) = self.expect_ident("capability operand")?;
                let sym = self.module.arena.text.intern(&name);
                Some(self.module.arena.alloc_expr(
                    Expr::Ident(sym),
                    Span::new(span.start, nspan.end, span.line, span.col),
                ))
            }
            BckTokenKind::LParen => {
                self.advance();
                let inner = self.parse_expr()?;
                let close = self.peek_span();
                self.expect(&BckTokenKind::RParen, "`)` closing grouped expression");
                Some(self.module.arena.alloc_expr(
                    Expr::Grouped(inner),
                    Span::new(span.start, close.end, span.line, span.col),
                ))
            }
            BckTokenKind::Ident(name) => {
                self.advance();
                let sym = self.module.arena.text.intern(&name);
                Some(self.module.arena.alloc_expr(Expr::Ident(sym), span))
            }
            BckTokenKind::Lt => {
                self.advance();
                self.diags.error(
                    "DK-E152",
                    "syntax",
                    "angle-bracket generics `<...>` are forbidden in Clean C-Brace (`.bck`) syntax; use `[...]`",
                    span,
                );
                None
            }
            other => {
                self.advance();
                self.diags.error(
                    "DK-E100",
                    "parse",
                    format!("unexpected token `{other:?}` in expression"),
                    span,
                );
                None
            }
        }
    }

    // =========================================================================
    // Lookahead Disambiguation & Traps (strictly bounded, zero mutation)
    // =========================================================================

    /// Detects C/Dekker-classic prefix type declarations such as `u32 x := 1`,
    /// `int main()`, `Slice[u8] buf`, or `mut u32 x`.
    fn looks_like_prefix_type_decl(&self) -> bool {
        let mut idx = self.pos;
        if matches!(
            self.tokens.get(idx).map(|t| &t.kind),
            Some(
                BckTokenKind::KwIso
                    | BckTokenKind::KwMut
                    | BckTokenKind::KwVal
                    | BckTokenKind::KwSecret
            )
        ) {
            idx += 1;
        }

        match self.tokens.get(idx).map(|t| &t.kind) {
            Some(BckTokenKind::Ident(_) | BckTokenKind::KwTopology) => idx += 1,
            _ => return false,
        }

        while matches!(
            self.tokens.get(idx).map(|t| &t.kind),
            Some(BckTokenKind::Dot)
        ) && matches!(
            self.tokens.get(idx + 1).map(|t| &t.kind),
            Some(BckTokenKind::Ident(_))
        ) {
            idx += 2;
        }

        if let Some(open @ (BckTokenKind::LBracket | BckTokenKind::Lt)) =
            self.tokens.get(idx).map(|t| &t.kind)
        {
            let close = if *open == BckTokenKind::LBracket {
                BckTokenKind::RBracket
            } else {
                BckTokenKind::Gt
            };
            let mut depth = 1u32;
            let mut j = idx + 1;
            while let Some(tok) = self.tokens.get(j) {
                if tok.kind == *open {
                    depth += 1;
                } else if tok.kind == close {
                    depth -= 1;
                    if depth == 0 {
                        idx = j + 1;
                        break;
                    }
                } else if matches!(
                    tok.kind,
                    BckTokenKind::Newline
                        | BckTokenKind::LBrace
                        | BckTokenKind::RBrace
                        | BckTokenKind::Eof
                ) {
                    return false;
                }
                j += 1;
            }
            if depth != 0 {
                return false;
            }
        }

        if matches!(
            self.tokens.get(idx).map(|t| &t.kind),
            Some(BckTokenKind::Question)
        ) {
            idx += 1;
        }

        matches!(
            self.tokens.get(idx).map(|t| &t.kind),
            Some(BckTokenKind::Ident(_))
        )
    }

    /// Distinguishes generic call brackets `columnar_new[u8]()` / `pool.alloc[Node](x)`
    /// from array/bit indexing `arr[i]` or `word[7..0]`.
    fn looks_like_bracket_type_args(&self) -> bool {
        if !matches!(self.peek(), BckTokenKind::LBracket) {
            return false;
        }
        let mut depth = 1u32;
        let mut idx = self.pos + 1;
        let mut inner_count = 0usize;
        let mut has_type_only_syntax = false;

        while let Some(tok) = self.tokens.get(idx) {
            match &tok.kind {
                BckTokenKind::LBracket => depth += 1,
                BckTokenKind::RBracket => {
                    depth -= 1;
                    if depth == 0 {
                        let next = self.tokens.get(idx + 1).map(|t| &t.kind);
                        // Followed immediately by `(` (generic call) is unambiguously `[TypeArgs]`.
                        if inner_count > 0 && matches!(next, Some(BckTokenKind::LParen)) {
                            return true;
                        }
                        return inner_count > 0 && has_type_only_syntax;
                    }
                }
                BckTokenKind::DotDot
                | BckTokenKind::Plus
                | BckTokenKind::Minus
                | BckTokenKind::LParen
                | BckTokenKind::RParen
                | BckTokenKind::Newline
                | BckTokenKind::Eof => return false,
                BckTokenKind::Comma
                | BckTokenKind::At
                | BckTokenKind::Question
                | BckTokenKind::KwIso
                | BckTokenKind::KwMut
                | BckTokenKind::KwVal
                | BckTokenKind::KwSecret
                | BckTokenKind::KwTopology => has_type_only_syntax = true,
                BckTokenKind::Ident(s) if is_primitive_type_name(s) => {
                    has_type_only_syntax = true;
                }
                BckTokenKind::Ident(_) | BckTokenKind::IntLit(_) | BckTokenKind::Dot => {}
                _ => return false,
            }
            inner_count += 1;
            idx += 1;
        }
        false
    }

    /// Distinguishes an angle-bracket generic call trap `foo<u8>(...)` from a comparison `a < b`
    /// (including multi-argument comparison calls such as `both(a < b, c > (d + 1))`).
    fn looks_like_angle_generic_call(&self, base_end: u32) -> bool {
        let Some(lt_tok) = self.tokens.get(self.pos) else {
            return false;
        };
        if !matches!(lt_tok.kind, BckTokenKind::Lt) {
            return false;
        }
        let lt_adjacent = lt_tok.span.start == base_end;

        let mut depth = 1u32;
        let mut bracket_depth = 0u32;
        let mut idx = self.pos + 1;
        let mut seg_tokens = 0usize;
        let mut seg_explicit_type = false;
        let mut seg_type_like = false;
        let mut num_segments = 0usize;
        let mut all_explicit_type = true;
        let mut all_type_like = true;

        while let Some(tok) = self.tokens.get(idx) {
            match &tok.kind {
                BckTokenKind::Lt => {
                    depth += 1;
                    seg_explicit_type = true;
                    seg_type_like = true;
                    seg_tokens += 1;
                }
                BckTokenKind::Gt => {
                    depth -= 1;
                    if depth == 0 {
                        if bracket_depth != 0 || seg_tokens == 0 {
                            return false;
                        }
                        num_segments += 1;
                        all_explicit_type &= seg_explicit_type;
                        all_type_like &= seg_type_like;

                        let Some(next_tok) = self.tokens.get(idx + 1) else {
                            return false;
                        };
                        if !matches!(next_tok.kind, BckTokenKind::LParen) {
                            return false;
                        }
                        let lparen_adjacent = next_tok.span.start == tok.span.end;
                        if lt_adjacent && lparen_adjacent {
                            return num_segments == 1 || all_type_like;
                        }
                        return all_explicit_type && (lt_adjacent || lparen_adjacent);
                    }
                    seg_tokens += 1;
                }
                BckTokenKind::LBracket => {
                    bracket_depth += 1;
                    seg_explicit_type = true;
                    seg_type_like = true;
                    seg_tokens += 1;
                }
                BckTokenKind::RBracket => {
                    if bracket_depth == 0 {
                        return false;
                    }
                    bracket_depth -= 1;
                    seg_tokens += 1;
                }
                BckTokenKind::Comma if depth == 1 && bracket_depth == 0 => {
                    if seg_tokens == 0 {
                        return false;
                    }
                    num_segments += 1;
                    all_explicit_type &= seg_explicit_type;
                    all_type_like &= seg_type_like;
                    seg_tokens = 0;
                    seg_explicit_type = false;
                    seg_type_like = false;
                }
                BckTokenKind::Comma => {
                    seg_tokens += 1;
                }
                BckTokenKind::At
                | BckTokenKind::Question
                | BckTokenKind::KwIso
                | BckTokenKind::KwMut
                | BckTokenKind::KwVal
                | BckTokenKind::KwSecret
                | BckTokenKind::KwTopology => {
                    seg_explicit_type = true;
                    seg_type_like = true;
                    seg_tokens += 1;
                }
                BckTokenKind::IntLit(_) => {
                    seg_type_like = true;
                    seg_tokens += 1;
                }
                BckTokenKind::Ident(s) => {
                    if is_bck_builtin_type_name(s) || is_primitive_type_name(s) {
                        seg_explicit_type = true;
                        seg_type_like = true;
                    } else if s.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
                        seg_type_like = true;
                    }
                    seg_tokens += 1;
                }
                BckTokenKind::Dot => {
                    seg_tokens += 1;
                }
                _ => return false,
            }
            idx += 1;
        }
        false
    }
}

fn is_numeric_primitive(name: &str) -> bool {
    matches!(
        name,
        "u8" | "u16"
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

fn is_primitive_type_name(name: &str) -> bool {
    is_numeric_primitive(name) || matches!(name, "bool" | "Text" | "unit")
}

fn is_brand_container_name(base_name: &str) -> bool {
    let short_base = base_name.rsplit('.').next().unwrap_or(base_name);
    matches!(short_base, "topology" | "Link" | "Pool" | "SealedPool")
}

fn is_brand_target(base_name: &str, tag: &str) -> bool {
    is_brand_container_name(base_name) || (tag.len() == 1 && tag.as_bytes()[0].is_ascii_uppercase())
}

fn format_bck_type_arg(ty: &TypeRef, meta: &BckTypeMeta, include_brand: bool) -> String {
    let mut out = String::new();
    if let Some(cap) = meta.cap {
        let kw = match cap {
            OwnershipCap::Iso => "iso ",
            OwnershipCap::Mut => "mut ",
            OwnershipCap::Val => "val ",
        };
        out.push_str(kw);
    }
    if meta.is_secret {
        out.push_str("secret ");
    }
    out.push_str(&ty.name);
    if let Some(st) = &meta.state_tag {
        out.push('@');
        out.push_str(st);
    }
    if let Some(u) = &ty.unit {
        out.push('[');
        out.push_str(u);
        out.push(']');
    } else if !meta.type_args.is_empty() {
        out.push('[');
        out.push_str(&meta.type_args.join(", "));
        out.push(']');
    }
    if include_brand {
        if let Some(b) = &meta.brand {
            out.push_str(" @");
            out.push_str(b);
        }
    }
    if ty.optional {
        out.push('?');
    }
    out
}

fn parse_u64_literal(raw: &str) -> Option<u64> {
    let clean = raw.replace('_', "");
    if let Some(hex) = clean
        .strip_prefix("0x")
        .or_else(|| clean.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else if let Some(bin) = clean
        .strip_prefix("0b")
        .or_else(|| clean.strip_prefix("0B"))
    {
        u64::from_str_radix(bin, 2).ok()
    } else {
        clean.parse::<u64>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROSETTA_01: &str =
        include_str!("../../../../tests/conformance/binchkn/rosetta/01_verlet_soa.bck");
    const ROSETTA_02: &str =
        include_str!("../../../../tests/conformance/binchkn/rosetta/02_ingest_pipeline.bck");
    const ROSETTA_03: &str =
        include_str!("../../../../tests/conformance/binchkn/rosetta/03_escrow_typestate.bck");
    const ROSETTA_04: &str =
        include_str!("../../../../tests/conformance/binchkn/rosetta/04_wire_parser.bck");
    const ROSETTA_05: &str =
        include_str!("../../../../tests/conformance/binchkn/rosetta/05_specs_and_mocks.bck");
    const ROSETTA_06: &str =
        include_str!("../../../../tests/conformance/binchkn/rosetta/06_baremetal_isr.bck");
    const ROSETTA_07: &str =
        include_str!("../../../../tests/conformance/binchkn/rosetta/07_scavenge_logs.bck");

    const POS_W0: &str =
        include_str!("../../../../tests/conformance/binchkn/positive/w0_runqueue.bck");
    const POS_W1: &str =
        include_str!("../../../../tests/conformance/binchkn/positive/w1_verlet.bck");
    const POS_W2: &str =
        include_str!("../../../../tests/conformance/binchkn/positive/w2_packet.bck");
    const POS_W3: &str =
        include_str!("../../../../tests/conformance/binchkn/positive/w3_escrow.bck");
    const POS_W4: &str = include_str!("../../../../tests/conformance/binchkn/positive/w4_cli.bck");

    const NEG_BARE_EQ: &str =
        include_str!("../../../../tests/conformance/binchkn/negative/e_bare_eq.bck");
    const NEG_SEMICOLON: &str =
        include_str!("../../../../tests/conformance/binchkn/negative/e_semicolon.bck");
    const NEG_ANGLE_GENERIC: &str =
        include_str!("../../../../tests/conformance/binchkn/negative/e_angle_generic.bck");
    const NEG_CHAINED_CMP: &str =
        include_str!("../../../../tests/conformance/binchkn/negative/e_chained_cmp.bck");
    const NEG_MIXED_BOOL: &str =
        include_str!("../../../../tests/conformance/binchkn/negative/e_mixed_bool.bck");
    const NEG_MUST_ELSE: &str =
        include_str!("../../../../tests/conformance/binchkn/negative/e_must_else.bck");

    fn parse_ok(src: &str) -> Module {
        let mut diags = DiagnosticBag::new();
        let m = parse_bck_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "expected clean parse, got diagnostics: {:?}",
            diags.items()
        );
        assert_eq!(m.syntax_style, SyntaxStyle::Clean);
        m
    }

    #[test]
    fn parses_all_seven_rosetta_files_and_populates_side_tables() {
        // 01: SoA Verlet + physical unit algebra normalization (`m / s * s` -> `m / (s * s)`)
        let m1 = parse_ok(ROSETTA_01);
        assert_eq!(m1.profile, Some(ExecProfile::Systems));
        assert_eq!(m1.namespace, "physics.verlet");
        assert_eq!(m1.structs.len(), 1);
        let particle = &m1.structs[0];
        assert!(particle.is_pub);
        assert_eq!(particle.fields.len(), 6);
        assert_eq!(particle.fields[0].ty.unit.as_deref(), Some("m"));
        assert_eq!(particle.fields[2].ty.unit.as_deref(), Some("m / s"));
        assert_eq!(particle.fields[4].ty.unit.as_deref(), Some("m / (s * s)"));
        let verlet_fn = &m1.functions[0];
        assert!(verlet_fn.is_pub);
        assert!(verlet_fn.attrs.iter().any(|a| a.name == "Hot"));
        assert_eq!(verlet_fn.contracts.len(), 1);
        assert_eq!(verlet_fn.contracts[0].kind, ContractKind::Requires);
        assert!(!m1.arena.expr_unit_tags.is_empty());

        // 02: Ingest pipeline + variant + using capabilities + must/fail + labeled calls
        let m2 = parse_ok(ROSETTA_02);
        assert_eq!(m2.variants.len(), 1);
        assert_eq!(m2.variants[0].arms.len(), 3);
        let ingest_fn = &m2.functions[0];
        assert_eq!(
            ingest_fn.ret_ty.error_ty.as_ref().map(|e| e.name.as_str()),
            Some("AppErr")
        );
        let fn_meta = m2.arena.bck_fn_meta.get("ingest_batch").expect("fn meta");
        assert_eq!(fn_meta.using_caps, vec!["Net", "Store", "Clock"]);
        assert_eq!(
            ingest_fn
                .attrs
                .iter()
                .filter(|a| a.name == "Capability")
                .count(),
            3
        );
        assert_eq!(m2.arena.must_stmts.len(), 1);
        assert_eq!(m2.arena.fail_stmts.len(), 1);
        assert_eq!(m2.arena.call_arg_labels.len(), 3);

        // 03: Escrow typestate + state set + schema pick + @since + morph with punned `@fee`
        let m3 = parse_ok(ROSETTA_03);
        assert_eq!(m3.profile, Some(ExecProfile::App));
        assert_eq!(m3.states.len(), 1);
        assert_eq!(
            m3.states[0].states,
            vec!["Created", "Funded", "Released", "Refunded"]
        );
        let escrow_meta = m3.arena.bck_schema_meta.get("Escrow").expect("Escrow meta");
        assert_eq!(escrow_meta.invariants.len(), 1);
        assert_eq!(
            escrow_meta
                .field_meta
                .get("tax_code")
                .and_then(|f| f.since_version),
            Some(2)
        );
        let card = m3
            .structs
            .iter()
            .find(|s| s.name == "EscrowCard")
            .expect("EscrowCard");
        assert_eq!(card.fields.len(), 3);
        let card_meta = m3
            .arena
            .bck_schema_meta
            .get("EscrowCard")
            .expect("EscrowCard meta");
        assert_eq!(
            card_meta.pick_source,
            Some((
                "Escrow".to_string(),
                vec!["id".to_string(), "balance".to_string(), "fee".to_string()]
            ))
        );
        assert_eq!(m3.arena.morph_exprs.len(), 2);
        let fund_ret = m3.arena.bck_ret_meta.get("fund").expect("fund ret meta");
        assert_eq!(fund_ret.cap, Some(OwnershipCap::Iso));
        assert_eq!(fund_ret.state_tag.as_deref(), Some("Funded"));

        // 04: Wire parser + hex/underscore consts + payload variants + `secret Slice[u8]`
        let m4 = parse_ok(ROSETTA_04);
        assert_eq!(m4.consts.len(), 2);
        assert_eq!(m4.variants[0].arms[0].fields.len(), 2);
        let mac_param = m4
            .arena
            .bck_param_meta
            .get(&("verify_mac_ct".to_string(), 0))
            .expect("mac_key meta");
        assert!(mac_param.type_meta.is_secret);
        assert_eq!(mac_param.type_meta.type_args, vec!["u8"]);

        // 05: Imports + `verify` + `check`
        let m5 = parse_ok(ROSETTA_05);
        assert_eq!(m5.usings.len(), 1);
        assert_eq!(m5.usings[0].0, "wire.packet");
        assert_eq!(m5.verifies.len(), 1);
        assert_eq!(m5.verifies[0].name, "codec_smoke");
        assert_eq!(m5.arena.check_stmts.len(), 1);

        // 06: Bare-metal freestanding + `@G` brands + `~>` link deref + `some(...)` + `@isr` + `when`
        let m6 = parse_ok(ROSETTA_06);
        assert_eq!(m6.profile, Some(ExecProfile::Freestanding));
        let splice_meta = m6
            .arena
            .bck_fn_meta
            .get("splice_after")
            .expect("splice_after meta");
        assert_eq!(splice_meta.brands, vec!["G"]);
        let pool_param = m6
            .arena
            .bck_param_meta
            .get(&("splice_after".to_string(), 0))
            .expect("pool meta");
        assert_eq!(pool_param.type_meta.cap, Some(OwnershipCap::Mut));
        assert_eq!(pool_param.type_meta.brand.as_deref(), Some("G"));
        assert_eq!(pool_param.type_meta.type_args, vec!["TaskNode"]);
        let anchor_param = m6
            .arena
            .bck_param_meta
            .get(&("splice_after".to_string(), 1))
            .expect("anchor meta");
        assert_eq!(anchor_param.type_meta.brand.as_deref(), Some("G"));
        assert_eq!(anchor_param.type_meta.type_args, vec!["TaskNode"]);
        assert_eq!(m6.arena.link_deref_exprs.len(), 4);
        assert_eq!(m6.arena.some_exprs.len(), 2);
        assert_eq!(m6.arena.when_stmts.len(), 1);
        let isr_meta = m6
            .arena
            .bck_fn_meta
            .get("uart_rx_isr")
            .expect("uart_rx_isr meta");
        assert_eq!(isr_meta.isr_vector, Some(36));
        assert_eq!(isr_meta.isr_max_stack, Some(256));

        // 07: Shebang + `@profile(script)` + `@min_bytes` flag param + `?>` try-pipe
        let m7 = parse_ok(ROSETTA_07);
        assert_eq!(m7.profile, Some(ExecProfile::Script));
        assert!(m7.namespace.is_empty());
        assert!(m7.functions[0].is_pub);
        let flag_param = m7
            .arena
            .bck_param_meta
            .get(&("main".to_string(), 2))
            .expect("flag param");
        assert!(flag_param.is_named_flag);
        assert!(flag_param.default_init.is_some());
        assert_eq!(m7.arena.pipe_try_exprs.len(), 1);
        let pipe_eid = *m7.arena.pipe_try_exprs.iter().next().expect("pipe_try eid");
        match m7.arena.expr(pipe_eid) {
            Expr::Call { args, .. } => {
                assert_eq!(args.len(), 2);
                assert!(matches!(m7.arena.expr(args[0]), Expr::Try(_)));
            }
            other => panic!("expected lowered pipe call, got {other:?}"),
        }
    }

    #[test]
    fn parses_all_five_positive_corpus_files() {
        for src in [POS_W0, POS_W1, POS_W2, POS_W3, POS_W4] {
            let _ = parse_ok(src);
        }
    }

    #[test]
    fn negative_syntax_and_lex_traps_emit_exact_dk_codes_without_cascades() {
        let cases: &[(&str, &str)] = &[
            (NEG_BARE_EQ, "DK-E150"),
            (NEG_SEMICOLON, "DK-E151"),
            (NEG_ANGLE_GENERIC, "DK-E152"),
            (NEG_CHAINED_CMP, "DK-E153"),
            (NEG_MIXED_BOOL, "DK-E145"),
            (NEG_MUST_ELSE, "DK-E155"),
        ];
        for (src, expected_code) in cases {
            let mut diags = DiagnosticBag::new();
            let _ = parse_bck_module(src, &mut diags);
            let codes: Vec<&str> = diags.items().iter().map(|d| d.code.as_str()).collect();
            assert_eq!(
                codes,
                vec![*expected_code],
                "expected exact single diagnostic {expected_code}, got {:?}",
                diags.items()
            );
        }
    }

    #[test]
    fn traps_prefix_types_unknown_attrs_and_both_mixed_bool_orders() {
        // DK-E154 prefix function / local declaration
        let mut d_prefix = DiagnosticBag::new();
        let _ = parse_bck_module("int main() {\n    return 0\n}\n", &mut d_prefix);
        assert!(d_prefix.items().iter().any(|d| d.code == "DK-E154"));

        let mut d_local_prefix = DiagnosticBag::new();
        let _ = parse_bck_module("fn f() {\n    u32 x := 1\n}\n", &mut d_local_prefix);
        assert!(d_local_prefix.items().iter().any(|d| d.code == "DK-E154"));

        // DK-E156 unknown attribute
        let mut d_attr = DiagnosticBag::new();
        let _ = parse_bck_module("@inline_always\nfn f() {\n    return\n}\n", &mut d_attr);
        assert_eq!(d_attr.items().len(), 1);
        assert_eq!(d_attr.items()[0].code, "DK-E156");

        // DK-E145 `a or b and c` (reverse order) vs valid parenthesized `(a or b) and c`
        let mut d_bool = DiagnosticBag::new();
        let _ = parse_bck_module(
            "fn f(a : bool, b : bool, c : bool) -> bool {\n    return a or b and c\n}\n",
            &mut d_bool,
        );
        assert_eq!(d_bool.items().len(), 1);
        assert_eq!(d_bool.items()[0].code, "DK-E145");

        let _ = parse_ok(
            "fn f(a : bool, b : bool, c : bool) -> bool {\n    return (a or b) and (b or c)\n}\n",
        );
    }

    #[test]
    fn lowers_effects_match_variants_holes_options_ranges_and_generic_calls() {
        let src = r#"@profile(systems)
module demo.extra exports [Log, MaybeNum, run] using [Console]

type MaybeNum := Option[u32]

effect Log[T] {
    @tail
    fn emit(item : T) -> unit ! IoErr
}

variant Shape {
    Circle(r : f32[m]),
    Box(u32, u32)
    Empty
}

@max_scratch 1024
fn run(opt : Option[u32], s : Shape) -> u32 {
    var acc : u32 := ??
    let xs := columnar_new[u8]()
    handle xs with MockLog {
        for i in 0..10 {
            if i == 5 {
                continue
            } else {
                acc += 1
            }
        }
    }
    let piped := acc
        |> add_one()
    match opt {
        some(v) => acc <- v
        none => acc <- 0
    }
    match s {
        Circle(r) => return piped
        Box(w, h) => return w + h
        _ => return 0
    }
}
"#;
        let m = parse_ok(src);
        assert_eq!(
            m.arena
                .bck_fn_meta
                .get("__module__")
                .map(|fm| fm.using_caps.clone()),
            Some(vec!["Console".to_string()])
        );
        assert_eq!(m.type_aliases.len(), 1);
        assert_eq!(m.type_aliases[0].base_ty.name, "u32");
        assert!(m.type_aliases[0].base_ty.optional);
        assert_eq!(m.effects.len(), 1);
        assert_eq!(m.effects[0].methods.len(), 1);
        assert!(m.effects[0].methods[0]
            .attrs
            .iter()
            .any(|a| a.name == "Tail"));
        assert_eq!(m.variants[0].arms[1].fields[0].0, "_0");
        assert_eq!(m.variants[0].arms[1].fields[1].0, "_1");

        let run_meta = m.arena.bck_fn_meta.get("run").expect("run meta");
        assert_eq!(run_meta.max_scratch, Some(1024));
        assert_eq!(m.arena.hole_exprs.len(), 1);
        assert_eq!(m.arena.explicit_mut_locals.len(), 1);
        assert_eq!(m.arena.handle_stmts.len(), 1);
        assert_eq!(m.arena.pipe_exprs.len(), 1);
        assert_eq!(m.arena.switch_variant_bindings.len(), 2);
        assert!(m
            .arena
            .stmts
            .iter()
            .any(|st| matches!(st, Stmt::ForRange { .. })));
        assert!(m
            .arena
            .exprs
            .iter()
            .any(|ex| matches!(ex, Expr::GenericInst { .. })));
    }

    #[test]
    fn classifies_multi_char_brands_vs_typestate_tags() {
        let src = r#"@profile(systems)
module graph.multi_brand exports [Node, Escrow, bridge]

state EscrowState { Created | Funded }

schema Node[@G1, @G2] {
    left : Link[Node @G1]?
    right : Link[Node @G2]?
}

schema Escrow {
    id : u64
}

fn bridge[@G1, @G2, @Alpha](
    a : Link[Node @G1],
    b : Link[Node @G2],
    c : Link[Node @Alpha],
    d : Link[Node@Alpha],
    pool : mut topology[Node] @G2,
    esc : iso Escrow@Created
) -> iso Escrow@Funded {
    return esc@Funded()
}
"#;
        let m = parse_ok(src);
        let fn_meta = m.arena.bck_fn_meta.get("bridge").expect("bridge meta");
        assert_eq!(fn_meta.brands, vec!["G1", "G2", "Alpha"]);

        for (idx, expected_brand) in [
            (0usize, "G1"),
            (1, "G2"),
            (2, "Alpha"),
            (3, "Alpha"),
            (4, "G2"),
        ] {
            let pmeta = m
                .arena
                .bck_param_meta
                .get(&("bridge".to_string(), idx))
                .expect("param meta");
            assert_eq!(
                pmeta.type_meta.brand.as_deref(),
                Some(expected_brand),
                "param {idx}"
            );
            assert_eq!(pmeta.type_meta.state_tag, None, "param {idx}");
            assert_eq!(pmeta.type_meta.type_args, vec!["Node"], "param {idx}");
        }

        let esc_param = m
            .arena
            .bck_param_meta
            .get(&("bridge".to_string(), 5))
            .expect("esc param");
        assert_eq!(esc_param.type_meta.brand, None);
        assert_eq!(esc_param.type_meta.state_tag.as_deref(), Some("Created"));
        assert_eq!(esc_param.type_meta.cap, Some(OwnershipCap::Iso));

        let node_meta = m.arena.bck_schema_meta.get("Node").expect("Node meta");
        assert_eq!(
            node_meta
                .field_meta
                .get("right")
                .and_then(|f| f.type_meta.brand.as_deref()),
            Some("G2")
        );
    }

    #[test]
    fn rejects_mid_file_and_conflicting_profile_declarations_with_dk_e338() {
        // Mid-file `@profile(app)` on non-`main` function must NOT overwrite `Freestanding`.
        let mut d_mid = DiagnosticBag::new();
        let m_mid = parse_bck_module(
            "@profile(freestanding)\nmodule kern.irq exports [evil]\n\n@profile(app)\nfn evil() {\n    return\n}\n",
            &mut d_mid,
        );
        assert_eq!(m_mid.profile, Some(ExecProfile::Freestanding));
        let codes_mid: Vec<&str> = d_mid.items().iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes_mid, vec!["DK-E338"]);

        // Conflicting `@profile(app)` on `fn main` after `@profile(script)` header -> DK-E338.
        let mut d_conflict = DiagnosticBag::new();
        let m_conflict = parse_bck_module(
            "@profile(script)\nmodule cli.tool\n\n@profile(app)\nfn main() {\n    return\n}\n",
            &mut d_conflict,
        );
        assert_eq!(m_conflict.profile, Some(ExecProfile::Script));
        let codes_conflict: Vec<&str> =
            d_conflict.items().iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes_conflict, vec!["DK-E338"]);

        // Matching `@profile(script)` on `fn main` is allowed.
        let m_same = parse_ok("@profile(script)\nfn main() {\n    return\n}\n");
        assert_eq!(m_same.profile, Some(ExecProfile::Script));
    }

    #[test]
    fn guards_deep_recursion_in_not_unary_else_if_and_unit_parens() {
        // Deep `not` chain
        let deep_not = format!(
            "fn f(x : bool) -> bool {{\n    return {}x\n}}\n",
            "not ".repeat(160)
        );
        let mut d1 = DiagnosticBag::new();
        let _ = parse_bck_module(&deep_not, &mut d1);
        assert!(d1.items().iter().any(|d| d.code == "DK-E140"));

        // Deep unary `-` chain
        let deep_neg = format!(
            "fn f(x : i64) -> i64 {{\n    return ({}x)\n}}\n",
            "-".repeat(160)
        );
        let mut d2 = DiagnosticBag::new();
        let _ = parse_bck_module(&deep_neg, &mut d2);
        assert!(d2.items().iter().any(|d| d.code == "DK-E140"));

        // Deep `else if` chain
        let mut deep_if = String::from("fn f(c : bool) {\n    if c {\n        return\n    }");
        for _ in 0..150 {
            deep_if.push_str(" else if c {\n        return\n    }");
        }
        deep_if.push_str("\n}\n");
        let mut d3 = DiagnosticBag::new();
        let _ = parse_bck_module(&deep_if, &mut d3);
        assert!(d3.items().iter().any(|d| d.code == "DK-E140"));

        // Deep unit algebra parentheses `f32[(((...m...)))]`
        let deep_unit = format!(
            "fn f(x : f32[{open}m{close}]) {{\n    return\n}}\n",
            open = "(".repeat(160),
            close = ")".repeat(160),
        );
        let mut d4 = DiagnosticBag::new();
        let _ = parse_bck_module(&deep_unit, &mut d4);
        assert!(d4.items().iter().any(|d| d.code == "DK-E140"));
    }

    #[test]
    fn distinguishes_multi_arg_comparisons_from_angle_generic_calls() {
        // Multi-argument comparison call (both spaced and spaceless) MUST NOT false-positive DK-E152!
        let src = r#"@profile(systems)
module demo.cmp exports [check_both]

fn both(x : bool, y : bool) -> bool {
    return x and y
}

fn check_both(a : i64, b : i64, c : i64, d : i64) -> bool {
    let ok1 := both(a < b, c > (d + 1))
    let ok2 := both(a<b,c>(d+1))
    return ok1 and ok2
}
"#;
        let _ = parse_ok(src);

        // Real angle-generic call mistake `foo<u8>(x)` MUST still emit DK-E152!
        let mut d_gen = DiagnosticBag::new();
        let _ = parse_bck_module("fn bad(x : u8) {\n    let y := foo<u8>(x)\n}\n", &mut d_gen);
        assert_eq!(
            d_gen
                .items()
                .iter()
                .map(|d| d.code.as_str())
                .collect::<Vec<_>>(),
            vec!["DK-E152"]
        );
    }

    #[test]
    fn rejects_unknown_param_attrs_and_parses_qualified_match_variant_arms() {
        // Unknown `@bogus` parameter attribute -> DK-E156
        let mut d_param = DiagnosticBag::new();
        let _ = parse_bck_module(
            "fn bad(@bogus x : u32) -> u32 {\n    return x\n}\n",
            &mut d_param,
        );
        assert_eq!(
            d_param
                .items()
                .iter()
                .map(|d| d.code.as_str())
                .collect::<Vec<_>>(),
            vec!["DK-E156"]
        );

        // Recognized param attrs (`@unused`, `@help(...)`, `@flag`) + qualified `ParseErr.Truncated(n, a)` match arm
        let src = r#"@profile(systems)
module demo.qualified_match exports [ParseErr, inspect]

variant ParseErr {
    Truncated(needed : usize, actual : usize)
    Expired
}

fn inspect(@unused tag : u32, @help("err") err : ParseErr) -> usize {
    match err {
        ParseErr.Truncated(n, a) => return n + a
        ParseErr.Expired => return 0
    }
}
"#;
        let m = parse_ok(src);
        let bindings: Vec<_> = m.arena.switch_variant_bindings.values().cloned().collect();
        assert_eq!(
            bindings,
            vec![(
                "ParseErr.Truncated".to_string(),
                vec!["n".to_string(), "a".to_string()]
            )]
        );
    }
}
