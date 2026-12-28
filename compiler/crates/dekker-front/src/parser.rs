#![forbid(unsafe_code)]

use crate::ast::{
    format_expr_canonical, AssignOp, AstArena, Attr, AttrArg, BinaryOp, ClaimDecl, ClaimVerify,
    ColumnDecl, ColumnsDecl, ConstDecl, ContractClause, ContractKind, EffectClause, EffectKind,
    EnumDecl, EnumVariant, Expr, ExprId, FieldDecl, FnBody, FnDecl, GenericParam, ImplementDecl,
    InterfaceDecl, InterfaceMethodSig, InterpPart, LambdaBody, LambdaParam, LatticeColSpec,
    MigrateClause, MigrateDecl, Module, ParamDecl, ParamMode, PatternKind, PhaseDecl, PipelineDecl,
    ProtocolDecl, ProtocolStateDecl, ProtocolTransition, QueryStage, ReduceClause, ReduceOp,
    RegionDecl, RegionMember, Stmt, StmtId, StructDecl, SwitchArm, SwitchExprArm, SwitchPattern,
    SymId, TypeAliasDecl, TypeRef, UnaryOp, UnitDecl, VariantCaseDecl, WherePred,
};
use crate::diag::{DiagnosticBag, Span};
use crate::lexer::{lex, Token, TokenKind};

const MAX_PARSE_DEPTH: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FileSection {
    Header = 0,
    Domain = 1,
    Exec = 2,
    Claim = 3,
}

/// Parses a `.dk` source file into an arena-backed `Module` AST.
pub fn parse_module(source: &str, diags: &mut DiagnosticBag) -> Module {
    let tokens = lex(source, diags);
    let mut parser = Parser {
        tokens,
        pos: 0,
        diags,
        module: Module::default(),
        section: FileSection::Header,
        depth: 0,
        in_contract_expr: false,
    };
    parser.parse_file();
    parser.module
}

/// Parses a standalone Dekker expression (such as a refinement predicate string)
/// into a fresh `AstArena` and root `ExprId`.
pub fn parse_standalone_expr(
    source: &str,
    diags: &mut DiagnosticBag,
) -> Option<(AstArena, ExprId)> {
    let tokens = lex(source, diags);
    let mut parser = Parser {
        tokens,
        pos: 0,
        diags,
        module: Module::default(),
        section: FileSection::Exec,
        depth: 0,
        in_contract_expr: false,
    };
    let expr = parser.parse_expr(0)?;
    if !parser.is_eof() {
        let span = parser.peek_span();
        parser.diags.error(
            "DK-E100",
            "parse",
            format!(
                "unexpected trailing token {:?} in expression",
                parser.peek()
            ),
            span,
        );
        return None;
    }
    Some((parser.module.arena, expr))
}

/// Parses a standalone Dekker type reference string (including `where <pred>`,
/// `fn(...) -> R`, `?`, and `! E`) using the real lexer and type parser.
pub fn parse_standalone_type(source: &str, span: Span) -> Option<TypeRef> {
    let mut diags = DiagnosticBag::new();
    let tokens = lex(source, &mut diags);
    if diags.has_errors() {
        return None;
    }
    let mut parser = Parser {
        tokens,
        pos: 0,
        diags: &mut diags,
        module: Module::default(),
        section: FileSection::Domain,
        depth: 0,
        in_contract_expr: false,
    };
    let mut ty = parser.parse_type()?;
    if !parser.is_eof() || parser.diags.has_errors() {
        return None;
    }
    fn set_span(t: &mut TypeRef, span: Span) {
        t.span = span;
        if let Some(err) = t.error_ty.as_deref_mut() {
            set_span(err, span);
        }
    }
    set_span(&mut ty, span);
    Some(ty)
}

struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    diags: &'a mut DiagnosticBag,
    module: Module,
    section: FileSection,
    depth: usize,
    in_contract_expr: bool,
}

impl<'a> Parser<'a> {
    fn with_depth<T>(&mut self, fallback: T, f: impl FnOnce(&mut Self) -> T) -> T {
        if self.depth >= MAX_PARSE_DEPTH {
            let span = self.peek_span();
            self.diags
                .error("DK-E140", "parse", "maximum nesting depth exceeded", span);
            if !matches!(
                self.peek(),
                TokenKind::RBrace | TokenKind::Semi | TokenKind::RParen | TokenKind::Eof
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

    fn skip_balanced_braces(&mut self) {
        if !self.eat(&TokenKind::LBrace) {
            if !matches!(
                self.peek(),
                TokenKind::RBrace | TokenKind::Semi | TokenKind::Eof
            ) {
                self.advance();
            }
            return;
        }
        let mut brace_depth: usize = 1;
        while !self.is_eof() && brace_depth > 0 {
            match self.advance().kind {
                TokenKind::LBrace => brace_depth += 1,
                TokenKind::RBrace => brace_depth -= 1,
                _ => {}
            }
        }
    }
    fn peek(&self) -> &TokenKind {
        self.tokens
            .get(self.pos)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn peek_at(&self, offset: usize) -> &TokenKind {
        self.tokens
            .get(self.pos + offset)
            .map(|t| &t.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn peek_span(&self) -> Span {
        self.tokens
            .get(self.pos)
            .map(|t| t.span)
            .unwrap_or_default()
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek(), TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        if self.pos < self.tokens.len() {
            let tok = self.tokens[self.pos].clone();
            if !matches!(tok.kind, TokenKind::Eof) {
                self.pos += 1;
            }
            tok
        } else {
            Token {
                kind: TokenKind::Eof,
                span: Span::default(),
            }
        }
    }

    fn eat(&mut self, expected: &TokenKind) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, label: &str) -> bool {
        if self.peek() == expected {
            self.advance();
            true
        } else {
            let span = self.peek_span();
            self.diags.error(
                "DK-E100",
                "parse",
                format!("expected {}, found {:?}", label, self.peek()),
                span,
            );
            false
        }
    }

    fn expect_ident(&mut self, label: &str) -> Option<(String, Span)> {
        let tok = self.advance();
        match tok.kind {
            TokenKind::Ident(name) => Some((name, tok.span)),
            other => {
                self.diags.error(
                    "DK-E101",
                    "parse",
                    format!("expected {} identifier, found {:?}", label, other),
                    tok.span,
                );
                None
            }
        }
    }

    fn check_section(&mut self, target: FileSection, label: &str, span: Span) {
        if target < self.section {
            self.diags.error(
                "DK-E010",
                "anatomy",
                format!(
                    "{} violates Dekker canonical file anatomy (Policy -> Namespace/Usings -> Domain -> Executables -> Claims)",
                    label
                ),
                span,
            );
        } else {
            self.section = target;
        }
    }

    fn parse_file(&mut self) {
        // 1. Optional leading [ModulePolicy(...)]
        let mut missing_ns_span: Option<Span> = None;
        if matches!(self.peek(), TokenKind::LBracket) {
            let attrs = self.parse_attr_lists();
            let mut leftover = Vec::new();
            for attr in attrs {
                if attr.name == "ModulePolicy" {
                    self.module.policy = attr.args;
                    self.module.policy_span = Some(attr.span);
                } else {
                    leftover.push(attr);
                }
            }
            if !leftover.is_empty() && !matches!(self.peek(), TokenKind::KwNamespace) {
                missing_ns_span = Some(leftover[0].span);
                self.parse_top_decl_with_attrs(leftover);
            } else if !leftover.is_empty() {
                self.diags.error(
                    "DK-E102",
                    "parse",
                    "only [ModulePolicy(...)] may precede `namespace`",
                    leftover[0].span,
                );
            }
        }

        // 2. `namespace Qual.Ident;` (optional for script/app entry files defining `Main`)
        if matches!(self.peek(), TokenKind::KwNamespace) {
            let ns_span = self.advance().span;
            self.module.namespace_span = Some(ns_span);
            if let Some(ns) = self.parse_qual_ident() {
                self.module.namespace = ns;
            }
            self.expect(&TokenKind::Semi, "`;` after namespace");
        } else if missing_ns_span.is_none() && !self.is_eof() {
            missing_ns_span = Some(self.peek_span());
        }

        // 3. Top-level declarations
        while !self.is_eof() {
            let attrs = if matches!(self.peek(), TokenKind::LBracket) {
                self.parse_attr_lists()
            } else {
                Vec::new()
            };
            if self.is_eof() {
                break;
            }
            self.parse_top_decl_with_attrs(attrs);
        }

        if self.module.namespace_span.is_none() {
            if self.module.functions.iter().any(|f| f.name == "Main") {
                self.module.namespace = "App".to_string();
            } else if let Some(span) = missing_ns_span {
                self.diags.error(
                    "DK-E103",
                    "anatomy",
                    "Dekker modules must declare `namespace Qual.Name;` before top-level items",
                    span,
                );
            }
        }
    }

    fn parse_top_decl_with_attrs(&mut self, attrs: Vec<Attr>) {
        let span = self.peek_span();
        let is_pub = self.eat(&TokenKind::KwPub);
        let item_span = self.peek_span();
        match self.peek() {
            TokenKind::KwUsing => {
                if is_pub {
                    self.diags.error(
                        "DK-E104",
                        "parse",
                        "`pub` cannot modify `using` imports",
                        span,
                    );
                }
                self.check_section(FileSection::Header, "`using` import", item_span);
                self.parse_using();
            }
            TokenKind::KwUnit => {
                self.check_section(FileSection::Domain, "`unit` declaration", span);
                self.parse_unit(is_pub);
            }
            TokenKind::KwType => {
                self.check_section(FileSection::Domain, "`type` declaration", span);
                self.parse_type_alias(attrs, is_pub);
            }
            TokenKind::KwConst => {
                self.check_section(FileSection::Domain, "`const` declaration", span);
                self.parse_module_const(is_pub);
            }
            TokenKind::KwEnum => {
                self.check_section(FileSection::Domain, "`enum` declaration", span);
                self.parse_enum(attrs, is_pub);
            }
            TokenKind::KwWire => {
                self.check_section(FileSection::Domain, "`wire struct` declaration", span);
                self.advance();
                self.parse_struct(attrs, is_pub, true);
            }
            TokenKind::KwStruct => {
                self.check_section(FileSection::Domain, "`struct` declaration", span);
                self.parse_struct(attrs, is_pub, false);
            }
            TokenKind::KwColumns => {
                self.check_section(FileSection::Domain, "`columns` declaration", span);
                self.parse_columns(attrs, is_pub);
            }
            TokenKind::KwInterface => {
                self.check_section(FileSection::Domain, "`interface` declaration", span);
                self.parse_interface(attrs, is_pub);
            }
            TokenKind::KwProtocol => {
                self.check_section(FileSection::Domain, "`protocol` declaration", span);
                self.parse_protocol(attrs, is_pub);
            }
            TokenKind::KwVariant => {
                self.check_section(FileSection::Domain, "`variant region` declaration", span);
                self.advance(); // `variant`
                if self.peek() == &TokenKind::KwRegion {
                    self.parse_region(attrs, is_pub, true, span);
                } else {
                    self.diags.error(
                        "DK-E105",
                        "parse",
                        format!("expected `region` after `variant`, found {:?}", self.peek()),
                        self.peek_span(),
                    );
                }
            }
            TokenKind::KwRegion => {
                self.check_section(FileSection::Domain, "`region` declaration", span);
                self.parse_region(attrs, is_pub, false, span);
            }
            TokenKind::KwImplement => {
                if is_pub {
                    self.diags.error(
                        "DK-E104",
                        "parse",
                        "`pub` cannot modify `implement` blocks",
                        span,
                    );
                }
                self.check_section(FileSection::Exec, "`implement` block", item_span);
                self.parse_implement(attrs);
            }
            TokenKind::KwPipeline => {
                self.check_section(FileSection::Exec, "`pipeline` declaration", span);
                self.parse_pipeline(attrs, is_pub);
            }
            TokenKind::KwLattice => {
                let target_sec = if self.section == FileSection::Exec {
                    FileSection::Exec
                } else {
                    FileSection::Domain
                };
                self.check_section(target_sec, "`lattice` declaration", span);
                let kw_span = self.advance().span; // `lattice`
                if let Some(mut f) = self.parse_fn_decl(attrs, is_pub) {
                    f.span = Span::new(kw_span.start, f.span.end, kw_span.line, kw_span.col);
                    self.module.lattices.push(f);
                }
            }
            TokenKind::KwClaim => {
                if is_pub {
                    self.diags.error(
                        "DK-E104",
                        "parse",
                        "`pub` cannot modify `claim` blocks",
                        span,
                    );
                }
                self.check_section(FileSection::Claim, "`claim` block", item_span);
                self.parse_claim();
            }
            TokenKind::Ident(ref s)
                if s == "phase"
                    && matches!(self.peek_at(1), TokenKind::Ident(_))
                    && matches!(self.peek_at(2), TokenKind::LBrace) =>
            {
                self.check_section(FileSection::Domain, "`phase` declaration", span);
                self.parse_phase(attrs, is_pub, span);
            }
            TokenKind::Ident(ref s)
                if s == "migrate" && matches!(self.peek_at(1), TokenKind::KwRegion) =>
            {
                self.check_section(FileSection::Exec, "`migrate region` declaration", span);
                self.parse_migrate(attrs, is_pub, span);
            }
            TokenKind::Ident(_)
            | TokenKind::KwGhost
            | TokenKind::KwComptime
            | TokenKind::KwAsync => {
                self.check_section(FileSection::Exec, "function declaration", span);
                self.parse_fn(attrs, is_pub);
            }
            _ => {
                let bad = self.advance();
                self.diags.error(
                    "DK-E104",
                    "parse",
                    format!("unexpected token `{:?}` at top level", bad.kind),
                    bad.span,
                );
            }
        }
    }

    fn parse_qual_ident(&mut self) -> Option<String> {
        let (mut full, _) = self.expect_ident("qualified")?;
        while self.eat(&TokenKind::Dot) {
            if matches!(self.peek(), TokenKind::Star) {
                let star_span = self.advance().span;
                self.diags.foreign_idiom(
                    "DK-T011",
                    "wildcard `using *` imports are forbidden in Dekker",
                    star_span,
                    "Explicit imports keep symbol resolution deterministic for humans and agents (Law 10).",
                    format!("Import explicit namespaces or symbols under `{}`.", full),
                    Some("UsingDecl ::= \"using\" QualIdent (\"as\" Ident)? \";\" ;"),
                );
                full.push_str(".*");
                break;
            }
            if let Some((seg, _)) = self.expect_ident("namespace segment") {
                full.push('.');
                full.push_str(&seg);
            } else {
                break;
            }
        }
        Some(full)
    }

    fn parse_using(&mut self) {
        let span = self.advance().span; // `using`
        if let Some(path) = self.parse_qual_ident() {
            let alias = if self.eat(&TokenKind::KwAs) {
                self.expect_ident("using alias").map(|(n, _)| n)
            } else {
                None
            };
            self.expect(&TokenKind::Semi, "`;` after using");
            self.module.usings.push((path, alias, span));
        }
    }

    fn parse_unit(&mut self, is_pub: bool) {
        let span = self.advance().span; // `unit`
        let Some((name, _)) = self.expect_ident("unit") else {
            return;
        };
        let expr = if self.eat(&TokenKind::Eq) {
            Some(self.collect_tokens_until(&[TokenKind::Semi]))
        } else {
            None
        };
        self.expect(&TokenKind::Semi, "`;` after unit declaration");
        self.module.units.push(UnitDecl {
            is_pub,
            name,
            expr,
            span,
        });
    }

    fn parse_type_alias(&mut self, attrs: Vec<Attr>, is_pub: bool) {
        let span = self.advance().span; // `type`
        let Some((name, _)) = self.expect_ident("type alias") else {
            self.sync_to_semi_or_brace();
            return;
        };
        if !self.expect(&TokenKind::Eq, "`=` in type declaration") {
            self.sync_to_semi_or_brace();
            return;
        }
        let Some(base_ty) = self.parse_type() else {
            self.sync_to_semi_or_brace();
            return;
        };
        self.expect(&TokenKind::Semi, "`;` after type declaration");
        self.module.type_aliases.push(TypeAliasDecl {
            attrs,
            is_pub,
            name,
            base_ty,
            span,
        });
    }

    fn parse_module_const(&mut self, is_pub: bool) {
        let span = self.advance().span;
        let Some(ty) = self.parse_type() else {
            self.sync_to_semi_or_brace();
            return;
        };
        let Some((name, _)) = self.expect_ident("constant") else {
            self.sync_to_semi_or_brace();
            return;
        };
        self.expect(&TokenKind::Eq, "`=` in constant declaration");
        let Some(init) = self.parse_expr(0) else {
            self.sync_to_semi_or_brace();
            return;
        };
        self.expect(&TokenKind::Semi, "`;` after constant declaration");
        self.module.consts.push(ConstDecl {
            is_pub,
            ty,
            name,
            init,
            span,
        });
    }

    fn parse_enum(&mut self, attrs: Vec<Attr>, is_pub: bool) {
        let span = self.advance().span; // `enum`
        let Some((name, _)) = self.expect_ident("enum") else {
            return;
        };
        let backing_ty = if self.eat(&TokenKind::Colon) {
            self.expect_ident("enum backing type").map(|(t, _)| t)
        } else {
            None
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening enum body") {
            return;
        }
        let mut variants = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let Some((v_name, v_span)) = self.expect_ident("enum variant") else {
                self.sync_to_semi_or_brace();
                break;
            };
            let value = if self.eat(&TokenKind::Eq) {
                let neg = self.eat(&TokenKind::Minus);
                let tok = self.advance();
                match tok.kind {
                    TokenKind::IntLit(raw) => {
                        let clean = raw.replace('_', "");
                        let parsed = if let Some(hex) = clean
                            .strip_prefix("0x")
                            .or_else(|| clean.strip_prefix("0X"))
                        {
                            i64::from_str_radix(hex, 16).ok()
                        } else if let Some(bin) = clean
                            .strip_prefix("0b")
                            .or_else(|| clean.strip_prefix("0B"))
                        {
                            i64::from_str_radix(bin, 2).ok()
                        } else {
                            clean.parse::<i64>().ok()
                        };
                        match parsed {
                            Some(n) => Some(if neg { -n } else { n }),
                            None => {
                                self.diags.error(
                                    "DK-E108",
                                    "parse",
                                    format!("invalid enum discriminant `{}`", raw),
                                    tok.span,
                                );
                                None
                            }
                        }
                    }
                    other => {
                        self.diags.error(
                            "DK-E108",
                            "parse",
                            format!("expected integer discriminant, found {:?}", other),
                            tok.span,
                        );
                        None
                    }
                }
            } else {
                None
            };
            variants.push(EnumVariant {
                name: v_name,
                value,
                span: v_span,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace, "`}` closing enum body");
        self.module.enums.push(EnumDecl {
            attrs,
            is_pub,
            name,
            backing_ty,
            variants,
            span,
        });
    }

    fn parse_struct(&mut self, attrs: Vec<Attr>, is_pub: bool, is_wire: bool) {
        let span = self.peek_span();
        if !self.expect(&TokenKind::KwStruct, "`struct`") {
            return;
        }
        let Some((name, _)) = self.expect_ident("struct") else {
            return;
        };
        let generic_params = self.parse_generic_params();
        if !self.expect(&TokenKind::LBrace, "`{` opening struct body") {
            return;
        }
        let mut fields = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let f_attrs = if matches!(self.peek(), TokenKind::LBracket) {
                self.parse_attr_lists()
            } else {
                Vec::new()
            };
            let Some(ty) = self.parse_type() else {
                self.sync_to_semi_or_brace();
                continue;
            };
            let Some((f_name, f_span)) = self.expect_ident("struct field") else {
                self.sync_to_semi_or_brace();
                continue;
            };
            self.expect(&TokenKind::Semi, "`;` after struct field");
            fields.push(FieldDecl {
                attrs: f_attrs,
                ty,
                name: f_name,
                span: f_span,
            });
        }
        self.expect(&TokenKind::RBrace, "`}` closing struct body");
        self.module.structs.push(StructDecl {
            attrs,
            is_pub,
            is_wire,
            name,
            generic_params,
            fields,
            span,
        });
    }

    fn parse_attr_lists(&mut self) -> Vec<Attr> {
        let mut attrs = Vec::new();
        while self.eat(&TokenKind::LBracket) {
            while !matches!(self.peek(), TokenKind::RBracket | TokenKind::Eof) {
                let Some((name, span)) = self.expect_ident("attribute") else {
                    break;
                };
                let mut args = Vec::new();
                if self.eat(&TokenKind::LParen) {
                    while !matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                        if matches!(self.peek(), TokenKind::Ident(_))
                            && matches!(self.peek_at(1), TokenKind::Eq)
                        {
                            let (key, _) = self.expect_ident("attribute key").unwrap();
                            self.advance(); // `=`
                            let val = self.collect_attr_value();
                            args.push(AttrArg {
                                key: Some(key),
                                value: val,
                            });
                        } else {
                            let val = self.collect_attr_value();
                            args.push(AttrArg {
                                key: None,
                                value: val,
                            });
                        }
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen, "`)` after attribute arguments");
                }
                attrs.push(Attr { name, args, span });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RBracket, "`]` closing attribute list");
        }
        attrs
    }

    fn collect_attr_value(&mut self) -> String {
        let mut parts = Vec::new();
        let mut paren_depth: u32 = 0;
        let mut bracket_depth: u32 = 0;
        while !self.is_eof() {
            if paren_depth == 0
                && bracket_depth == 0
                && matches!(self.peek(), TokenKind::Comma | TokenKind::RParen)
            {
                break;
            }
            let tok = self.advance();
            match &tok.kind {
                TokenKind::LParen => paren_depth += 1,
                TokenKind::RParen => paren_depth = paren_depth.saturating_sub(1),
                TokenKind::LBracket => bracket_depth += 1,
                TokenKind::RBracket => bracket_depth = bracket_depth.saturating_sub(1),
                _ => {}
            }
            parts.push(token_to_source(&tok.kind));
        }
        join_token_fragments(&parts)
    }

    fn collect_tokens_until(&mut self, stop: &[TokenKind]) -> String {
        let mut parts = Vec::new();
        let mut paren_depth: u32 = 0;
        while !self.is_eof() {
            if paren_depth == 0 && stop.iter().any(|s| s == self.peek()) {
                break;
            }
            let tok = self.advance();
            match &tok.kind {
                TokenKind::LParen => paren_depth += 1,
                TokenKind::RParen => paren_depth = paren_depth.saturating_sub(1),
                _ => {}
            }
            parts.push(token_to_source(&tok.kind));
        }
        join_token_fragments(&parts)
    }

    fn parse_type(&mut self) -> Option<TypeRef> {
        self.with_depth(None, |this| {
            let (mut name, span) = this.expect_ident("type")?;
            if name == "fn" && matches!(this.peek(), TokenKind::LParen) {
                this.advance(); // `(`
                let mut param_strs = Vec::new();
                while !matches!(this.peek(), TokenKind::RParen | TokenKind::Eof) {
                    if let Some(pty) = this.parse_type() {
                        param_strs.push(pty.format_dekker());
                    } else {
                        break;
                    }
                    if !this.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                this.expect(&TokenKind::RParen, "`)` closing `fn(...)` parameter types");
                this.expect(&TokenKind::ThinArrow, "`->` in `fn(...) -> Ret` type");
                let ret_ty = this.parse_type()?;
                let sig = format!("({}) -> {}", param_strs.join(", "), ret_ty.format_dekker());
                return Some(TypeRef {
                    name,
                    unit: Some(sig),
                    optional: false,
                    refinement: None,
                    error_ty: None,
                    span,
                });
            }
            while this.eat(&TokenKind::Dot) {
                if let Some((seg, _)) = this.expect_ident("type segment") {
                    name.push('.');
                    name.push_str(&seg);
                }
            }
            let unit = if this.eat(&TokenKind::LAngle) {
                let mut parts = Vec::new();
                let mut depth: u32 = 1;
                while !this.is_eof() && depth > 0 {
                    let tok = this.advance();
                    match &tok.kind {
                        TokenKind::LAngle => {
                            depth += 1;
                            parts.push("<".to_string());
                        }
                        TokenKind::RAngle => {
                            depth -= 1;
                            if depth > 0 {
                                parts.push(">".to_string());
                            }
                        }
                        other => parts.push(token_to_source(other)),
                    }
                }
                Some(join_token_fragments(&parts))
            } else {
                None
            };
            let optional = this.eat(&TokenKind::Question);
            let refinement = if this.eat(&TokenKind::KwWhere) {
                this.parse_expr(0)
                    .map(|expr_id| format_expr_canonical(&this.module.arena, expr_id))
            } else {
                None
            };
            let error_ty = if this.eat(&TokenKind::Bang) {
                this.parse_type().map(Box::new)
            } else {
                None
            };
            Some(TypeRef {
                name,
                unit,
                optional,
                refinement,
                error_ty,
                span,
            })
        })
    }

    /// Skip a `TypeRef` spelling (`Ident`, `Ident.Seg`, `T<...>`, `T?`, `T ! E`) and
    /// return the offset of the first token after that type, if the lookahead is a type.
    fn skip_type_tokens_at(&self, mut off: usize, depth: u32) -> Option<usize> {
        if depth > 8 {
            return None;
        }
        let first_ident = match self.peek_at(off) {
            TokenKind::Ident(s) => s.as_str(),
            _ => return None,
        };
        if first_ident == "fn" && matches!(self.peek_at(off + 1), TokenKind::LParen) {
            off += 2;
            let mut paren_depth: u32 = 1;
            let limit = off.saturating_add(128);
            while paren_depth > 0 {
                if off >= limit {
                    return None;
                }
                match self.peek_at(off) {
                    TokenKind::LParen => paren_depth += 1,
                    TokenKind::RParen => paren_depth -= 1,
                    TokenKind::Eof | TokenKind::Semi | TokenKind::LBrace => return None,
                    _ => {}
                }
                off += 1;
            }
            if !matches!(self.peek_at(off), TokenKind::ThinArrow) {
                return None;
            }
            off += 1;
            return self.skip_type_tokens_at(off, depth + 1);
        }
        off += 1;
        while matches!(self.peek_at(off), TokenKind::Dot) {
            off += 1;
            if !matches!(self.peek_at(off), TokenKind::Ident(_)) {
                return None;
            }
            off += 1;
        }
        if matches!(self.peek_at(off), TokenKind::LAngle) {
            let mut angle_depth: u32 = 1;
            off += 1;
            let limit = off.saturating_add(64);
            while angle_depth > 0 {
                if off >= limit {
                    return None;
                }
                match self.peek_at(off) {
                    TokenKind::LAngle => angle_depth += 1,
                    TokenKind::RAngle => angle_depth -= 1,
                    TokenKind::Eof | TokenKind::Semi | TokenKind::LBrace => return None,
                    _ => {}
                }
                off += 1;
            }
        }
        if matches!(self.peek_at(off), TokenKind::Question) {
            off += 1;
        }
        if matches!(self.peek_at(off), TokenKind::KwWhere) {
            off += 1;
            let mut paren_depth: u32 = 0;
            let mut bracket_depth: u32 = 0;
            let mut prev_ended_expr = false;
            let limit = off.saturating_add(128);
            while off < limit {
                let tok = self.peek_at(off);
                if paren_depth == 0 && bracket_depth == 0 {
                    match tok {
                        TokenKind::Eof
                        | TokenKind::Semi
                        | TokenKind::Comma
                        | TokenKind::RParen
                        | TokenKind::RBrace
                        | TokenKind::LBrace => break,
                        TokenKind::Bang if prev_ended_expr => break,
                        TokenKind::Ident(_) if prev_ended_expr => break,
                        _ => {}
                    }
                }
                match tok {
                    TokenKind::LParen => {
                        paren_depth += 1;
                        prev_ended_expr = false;
                    }
                    TokenKind::RParen => {
                        paren_depth = paren_depth.saturating_sub(1);
                        prev_ended_expr = true;
                    }
                    TokenKind::LBracket => {
                        bracket_depth += 1;
                        prev_ended_expr = false;
                    }
                    TokenKind::RBracket => {
                        bracket_depth = bracket_depth.saturating_sub(1);
                        prev_ended_expr = true;
                    }
                    TokenKind::Ident(_)
                    | TokenKind::IntLit(_)
                    | TokenKind::FloatLit(_)
                    | TokenKind::StrLit(_)
                    | TokenKind::CharLit(_, _)
                    | TokenKind::KwTrue
                    | TokenKind::KwFalse
                    | TokenKind::KwNone => {
                        prev_ended_expr = true;
                    }
                    _ => {
                        prev_ended_expr = false;
                    }
                }
                off += 1;
            }
            if !prev_ended_expr {
                return None;
            }
        }
        if matches!(self.peek_at(off), TokenKind::Bang) {
            off += 1;
            off = self.skip_type_tokens_at(off, depth + 1)?;
        }
        Some(off)
    }

    fn looks_like_typed_local(&self) -> bool {
        let Some(after_ty) = self.skip_type_tokens_at(0, 0) else {
            return false;
        };
        matches!(self.peek_at(after_ty), TokenKind::Ident(_))
    }

    fn parse_columns(&mut self, attrs: Vec<Attr>, is_pub: bool) {
        let span = self.advance().span; // `columns`
        let Some((name, _)) = self.expect_ident("columns schema") else {
            return;
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening columns block") {
            return;
        }
        let mut columns = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let col_attrs = if matches!(self.peek(), TokenKind::LBracket) {
                self.parse_attr_lists()
            } else {
                Vec::new()
            };
            if let Some(col) = self.parse_column_decl(col_attrs) {
                columns.push(col);
            } else {
                self.sync_to_semi_or_brace();
            }
        }
        self.expect(&TokenKind::RBrace, "`}` closing columns block");
        self.module.columns.push(ColumnsDecl {
            attrs,
            is_pub,
            name,
            columns,
            span,
        });
    }

    fn parse_column_decl(&mut self, attrs: Vec<Attr>) -> Option<ColumnDecl> {
        let lattice_spec = if matches!(self.peek(), TokenKind::KwLattice) {
            let lat_span = self.advance().span; // `lattice`
            let mut kind = String::new();
            let mut args = Vec::new();
            if self.expect(
                &TokenKind::LParen,
                "`(` after `lattice` in column declaration",
            ) {
                if let Some(k) = self.parse_qual_ident() {
                    kind = k;
                }
                while self.eat(&TokenKind::Comma) {
                    if matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                        break;
                    }
                    if matches!(self.peek(), TokenKind::Ident(_))
                        && matches!(self.peek_at(1), TokenKind::Eq)
                    {
                        let (key, _) = self.expect_ident("lattice argument key").unwrap();
                        self.advance(); // `=`
                        let value = self.collect_attr_value();
                        args.push(AttrArg {
                            key: Some(key),
                            value,
                        });
                    } else {
                        let value = self.collect_attr_value();
                        args.push(AttrArg { key: None, value });
                    }
                }
                self.expect(
                    &TokenKind::RParen,
                    "`)` closing `lattice(...)` column specifier",
                );
            }
            Some(LatticeColSpec {
                kind,
                args,
                span: lat_span,
            })
        } else {
            None
        };
        let is_ghost = lattice_spec.is_none() && self.eat(&TokenKind::KwGhost);
        let is_derived = lattice_spec.is_none()
            && !is_ghost
            && matches!(self.peek(), TokenKind::Ident(s) if s == "derived")
            && !matches!(self.peek_at(1), TokenKind::Semi | TokenKind::Eq);
        if is_derived {
            self.advance(); // contextual `derived`
        }
        let ty = self.parse_type()?;
        let (name, span) = self.expect_ident("column")?;
        let derived_expr = if is_derived {
            self.expect(&TokenKind::Eq, "`=` in `derived` column declaration");
            let expr = self.parse_expr(0)?;
            Some(expr)
        } else {
            None
        };
        self.expect(&TokenKind::Semi, "`;` after column declaration");
        Some(ColumnDecl {
            attrs,
            lattice_spec,
            is_ghost,
            ty,
            name,
            derived_expr,
            span,
        })
    }

    fn parse_interface(&mut self, attrs: Vec<Attr>, is_pub: bool) {
        let span = self.advance().span; // `interface`
        let Some((name, _)) = self.expect_ident("interface") else {
            return;
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening interface block") {
            return;
        }
        let mut methods = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let m_attrs = if matches!(self.peek(), TokenKind::LBracket) {
                self.parse_attr_lists()
            } else {
                Vec::new()
            };
            let Some(ret_ty) = self.parse_type() else {
                self.sync_to_semi_or_brace();
                continue;
            };
            let Some((m_name, m_span)) = self.expect_ident("interface method") else {
                self.sync_to_semi_or_brace();
                continue;
            };
            let params = self.parse_param_list();
            let effects = self.parse_effect_clauses();
            let contracts = self.parse_contract_clauses();
            self.expect(&TokenKind::Semi, "`;` after interface method signature");
            methods.push(InterfaceMethodSig {
                attrs: m_attrs,
                ret_ty,
                name: m_name,
                params,
                effects,
                contracts,
                span: m_span,
            });
        }
        self.expect(&TokenKind::RBrace, "`}` closing interface block");
        self.module.interfaces.push(InterfaceDecl {
            attrs,
            is_pub,
            name,
            methods,
            span,
        });
    }

    fn parse_protocol(&mut self, attrs: Vec<Attr>, is_pub: bool) {
        let span = self.advance().span; // `protocol`
        let Some((name, _)) = self.expect_ident("protocol") else {
            return;
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening protocol body") {
            return;
        }
        let mut states = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let s_attrs = if matches!(self.peek(), TokenKind::LBracket) {
                self.parse_attr_lists()
            } else {
                Vec::new()
            };
            let s_span = self.peek_span();
            if !self.expect(&TokenKind::KwState, "`state` inside protocol") {
                self.sync_to_semi_or_brace();
                continue;
            }
            let Some((state_name, _)) = self.expect_ident("protocol state") else {
                self.sync_to_semi_or_brace();
                continue;
            };
            let mut transitions = Vec::new();
            if self.eat(&TokenKind::Semi) {
                // Shorthand terminal/empty state: `state Closed;`
            } else if self.expect(&TokenKind::LBrace, "`{` or `;` after protocol state name") {
                while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
                    let t_span = self.peek_span();
                    if !self.expect(&TokenKind::KwOn, "`on` transition inside protocol state") {
                        self.sync_to_semi_or_brace();
                        continue;
                    }
                    let Some((event, _)) = self.expect_ident("transition event") else {
                        self.sync_to_semi_or_brace();
                        continue;
                    };
                    if !self.expect(&TokenKind::ThinArrow, "`->` in protocol transition") {
                        self.sync_to_semi_or_brace();
                        continue;
                    }
                    let Some((target, _)) = self.expect_ident("target state") else {
                        self.sync_to_semi_or_brace();
                        continue;
                    };
                    self.expect(&TokenKind::Semi, "`;` after protocol transition");
                    transitions.push(ProtocolTransition {
                        event,
                        target,
                        span: t_span,
                    });
                }
                self.expect(&TokenKind::RBrace, "`}` closing protocol state");
            }
            states.push(ProtocolStateDecl {
                attrs: s_attrs,
                name: state_name,
                transitions,
                span: s_span,
            });
        }
        self.expect(&TokenKind::RBrace, "`}` closing protocol body");
        self.module.protocols.push(ProtocolDecl {
            attrs,
            is_pub,
            name,
            states,
            span,
        });
    }

    fn parse_implement(&mut self, attrs: Vec<Attr>) {
        let span = self.advance().span; // `implement`
        let Some(interface_name) = self.parse_qual_ident() else {
            return;
        };
        self.expect(&TokenKind::KwFor, "`for` in implement block");
        let Some(target_ty) = self.parse_qual_ident() else {
            return;
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening implement block") {
            return;
        }
        let mut methods = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let m_attrs = if matches!(self.peek(), TokenKind::LBracket) {
                self.parse_attr_lists()
            } else {
                Vec::new()
            };
            if let Some(m) = self.parse_fn_decl(m_attrs, false) {
                methods.push(m);
            }
        }
        self.expect(&TokenKind::RBrace, "`}` closing implement block");
        self.module.implements.push(ImplementDecl {
            attrs,
            interface_name,
            target_ty,
            methods,
            span,
        });
    }

    fn parse_pipeline(&mut self, attrs: Vec<Attr>, is_pub: bool) {
        let span = self.advance().span; // `pipeline`
        let Some((name, _)) = self.expect_ident("pipeline") else {
            return;
        };
        let params = self.parse_param_list();
        let steps = self.parse_block();
        self.module.pipelines.push(PipelineDecl {
            attrs,
            is_pub,
            name,
            params,
            steps,
            span,
        });
    }

    fn parse_region_member(&mut self) -> Option<RegionMember> {
        if self.eat(&TokenKind::KwInclude) {
            let inc_span = self.peek_span();
            if let Some(schema) = self.parse_qual_ident() {
                self.expect(&TokenKind::Semi, "`;` after include");
                return Some(RegionMember::Include {
                    schema,
                    span: inc_span,
                });
            }
            None
        } else {
            let col_attrs = if matches!(self.peek(), TokenKind::LBracket) {
                self.parse_attr_lists()
            } else {
                Vec::new()
            };
            self.parse_column_decl(col_attrs).map(RegionMember::Column)
        }
    }

    fn parse_generic_params(&mut self) -> Vec<GenericParam> {
        let mut params = Vec::new();
        if !self.eat(&TokenKind::LAngle) {
            return params;
        }
        while !matches!(self.peek(), TokenKind::RAngle | TokenKind::Eof) {
            if self.eat(&TokenKind::KwConst) {
                if matches!(self.peek(), TokenKind::Ident(_))
                    && matches!(self.peek_at(1), TokenKind::Comma | TokenKind::RAngle)
                {
                    if let Some((name, span)) = self.expect_ident("const generic parameter") {
                        params.push(GenericParam::Const {
                            name,
                            ty: None,
                            span,
                        });
                    }
                } else {
                    let ty = self.parse_type();
                    if let Some((name, span)) = self.expect_ident("const generic parameter") {
                        params.push(GenericParam::Const { name, ty, span });
                    }
                }
            } else if let Some((name, span)) = self.expect_ident("type parameter") {
                params.push(GenericParam::Type { name, span });
            } else {
                break;
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RAngle, "`>` closing generic parameters");
        params
    }

    fn scan_generic_args_end(&self, start_off: usize) -> Option<usize> {
        if !matches!(self.peek_at(start_off), TokenKind::LAngle) {
            return None;
        }
        let mut depth: u32 = 1;
        let mut off = start_off + 1;
        let limit = off.saturating_add(128);
        while depth > 0 {
            if off >= limit {
                return None;
            }
            match self.peek_at(off) {
                TokenKind::LAngle => depth += 1,
                TokenKind::RAngle => depth -= 1,
                TokenKind::Ident(_)
                | TokenKind::IntLit(_)
                | TokenKind::Dot
                | TokenKind::Comma
                | TokenKind::Question
                | TokenKind::Bang
                | TokenKind::Minus => {}
                _ => return None,
            }
            off += 1;
        }
        if off <= start_off + 2 {
            return None;
        }
        Some(off)
    }

    fn parse_generic_arg_list(&mut self) -> Vec<String> {
        let mut args = Vec::new();
        if !self.eat(&TokenKind::LAngle) {
            return args;
        }
        let mut current: Vec<String> = Vec::new();
        let mut depth: u32 = 1;
        while !self.is_eof() && depth > 0 {
            let tok = self.advance();
            match &tok.kind {
                TokenKind::LAngle => {
                    depth += 1;
                    current.push("<".to_string());
                }
                TokenKind::RAngle => {
                    depth -= 1;
                    if depth > 0 {
                        current.push(">".to_string());
                    }
                }
                TokenKind::Comma if depth == 1 => {
                    args.push(join_token_fragments(&current));
                    current.clear();
                }
                other => current.push(token_to_source(other)),
            }
        }
        if !current.is_empty() {
            args.push(join_token_fragments(&current));
        }
        args
    }

    fn parse_region(&mut self, attrs: Vec<Attr>, is_pub: bool, is_variant: bool, decl_span: Span) {
        self.advance(); // `region`
        let Some((name, _)) = self.expect_ident("region") else {
            return;
        };
        let generic_params = self.parse_generic_params();
        let mut capacity: u32 = 64;
        let mut capacity_const = None;
        if self.eat(&TokenKind::LBracket) {
            let tok = self.advance();
            match tok.kind {
                TokenKind::IntLit(raw) => {
                    let clean = raw.replace('_', "");
                    match clean.parse::<u32>() {
                        Ok(n) if n > 0 => capacity = n,
                        _ => self.diags.error(
                            "DK-E110",
                            "parse",
                            format!("invalid region capacity `{}`", raw),
                            tok.span,
                        ),
                    }
                }
                TokenKind::Ident(mut name) => {
                    while self.eat(&TokenKind::Dot) {
                        if let Some((seg, _)) = self.expect_ident("qualified capacity constant") {
                            name.push('.');
                            name.push_str(&seg);
                        } else {
                            break;
                        }
                    }
                    capacity_const = Some(name);
                }
                other => {
                    self.diags.error(
                        "DK-E110",
                        "parse",
                        format!(
                            "expected integer or constant region capacity, found {:?}",
                            other
                        ),
                        tok.span,
                    );
                }
            }
            self.expect(&TokenKind::RBracket, "`]` after region capacity");
        } else if let Some(const_name) = generic_params.iter().find_map(|p| match p {
            GenericParam::Const { name, .. } => Some(name.clone()),
            GenericParam::Type { .. } => None,
        }) {
            capacity_const = Some(const_name);
        }
        let phase = if self.eat(&TokenKind::KwIn) {
            let Some((phase_name, _)) = self.expect_ident("phase name after `in`") else {
                return;
            };
            if !self.expect(&TokenKind::Dot, "`.` between phase and stage name") {
                return;
            }
            let Some((stage_name, _)) = self.expect_ident("phase stage name") else {
                return;
            };
            Some((phase_name, stage_name))
        } else {
            None
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening region body") {
            return;
        }
        let mut members = Vec::new();
        let mut cases = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            if matches!(self.peek(), TokenKind::KwCase) {
                let c_span = self.advance().span;
                if !is_variant {
                    self.diags.error(
                        "DK-E112",
                        "parse",
                        "`case` blocks are only allowed inside `variant region` declarations",
                        c_span,
                    );
                }
                let Some((case_name, _)) = self.expect_ident("variant case") else {
                    self.sync_to_semi_or_brace();
                    continue;
                };
                if !self.expect(&TokenKind::LBrace, "`{` opening variant case body") {
                    continue;
                }
                let mut case_members = Vec::new();
                while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
                    if let Some(m) = self.parse_region_member() {
                        case_members.push(m);
                    } else {
                        self.sync_to_semi_or_brace();
                    }
                }
                self.expect(&TokenKind::RBrace, "`}` closing variant case body");
                cases.push(VariantCaseDecl {
                    name: case_name,
                    members: case_members,
                    span: c_span,
                });
            } else if let Some(m) = self.parse_region_member() {
                members.push(m);
            } else {
                self.sync_to_semi_or_brace();
            }
        }
        self.expect(&TokenKind::RBrace, "`}` closing region body");
        self.module.regions.push(RegionDecl {
            attrs,
            is_pub,
            is_variant,
            name,
            generic_params,
            capacity,
            capacity_const,
            phase,
            members,
            cases,
            span: decl_span,
        });
    }

    fn parse_phase(&mut self, attrs: Vec<Attr>, is_pub: bool, decl_span: Span) {
        self.advance(); // contextual `phase`
        let Some((name, _)) = self.expect_ident("phase") else {
            return;
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening phase declaration") {
            return;
        }
        let mut stages = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            if let Some((stage, _)) = self.expect_ident("phase stage") {
                stages.push(stage);
            } else {
                self.sync_to_semi_or_brace();
                break;
            }
            if self.eat(&TokenKind::ThinArrow) || self.eat(&TokenKind::Comma) {
                continue;
            }
            let _ = self.eat(&TokenKind::Semi);
            break;
        }
        self.expect(&TokenKind::RBrace, "`}` closing phase declaration");
        self.module.phases.push(PhaseDecl {
            attrs,
            is_pub,
            name,
            stages,
            span: decl_span,
        });
    }

    fn parse_migrate(&mut self, attrs: Vec<Attr>, is_pub: bool, decl_span: Span) {
        self.advance(); // contextual `migrate`
        self.expect(&TokenKind::KwRegion, "`region` after `migrate`");
        let Some((from_region, _)) = self.expect_ident("source region in `migrate region`") else {
            return;
        };
        if !self.expect(&TokenKind::ThinArrow, "`->` in `migrate region Old -> New`") {
            return;
        }
        let Some((to_region, _)) = self.expect_ident("target region in `migrate region`") else {
            return;
        };
        let mut contracts = self.parse_contract_clauses();
        if !self.expect(&TokenKind::LBrace, "`{` opening `migrate region` body") {
            return;
        }
        let mut clauses = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let c_span = self.peek_span();
            match self.peek().clone() {
                TokenKind::KwRequires | TokenKind::KwEnsures => {
                    contracts.extend(self.parse_contract_clauses());
                    let _ = self.eat(&TokenKind::Semi);
                }
                TokenKind::Ident(ref kw) if kw == "keep" => {
                    self.advance();
                    if let Some((col, _)) = self.expect_ident("column name after `keep`") {
                        self.expect(&TokenKind::Semi, "`;` after `keep` clause");
                        clauses.push(MigrateClause::Keep { col, span: c_span });
                    } else {
                        self.sync_to_semi_or_brace();
                    }
                }
                TokenKind::Ident(ref kw) if kw == "drop" => {
                    self.advance();
                    if let Some((col, _)) = self.expect_ident("column name after `drop`") {
                        self.expect(&TokenKind::Semi, "`;` after `drop` clause");
                        clauses.push(MigrateClause::Drop { col, span: c_span });
                    } else {
                        self.sync_to_semi_or_brace();
                    }
                }
                TokenKind::Ident(ref kw) if kw == "rename" => {
                    self.advance();
                    let Some((from, _)) = self.expect_ident("source column after `rename`") else {
                        self.sync_to_semi_or_brace();
                        continue;
                    };
                    if !self.expect(&TokenKind::ThinArrow, "`->` in `rename Old -> New`") {
                        self.sync_to_semi_or_brace();
                        continue;
                    }
                    let Some((to, _)) = self.expect_ident("target column after `->`") else {
                        self.sync_to_semi_or_brace();
                        continue;
                    };
                    self.expect(&TokenKind::Semi, "`;` after `rename` clause");
                    clauses.push(MigrateClause::Rename {
                        from,
                        to,
                        span: c_span,
                    });
                }
                TokenKind::Ident(ref kw) if kw == "add" => {
                    self.advance();
                    let Some((col, _)) = self.expect_ident("new column name after `add`") else {
                        self.sync_to_semi_or_brace();
                        continue;
                    };
                    if !self.expect(&TokenKind::Eq, "`=` in `add Col = expr;`") {
                        self.sync_to_semi_or_brace();
                        continue;
                    }
                    if let Some(expr) = self.parse_expr(0) {
                        self.expect(&TokenKind::Semi, "`;` after `add` clause");
                        clauses.push(MigrateClause::Add {
                            col,
                            expr,
                            span: c_span,
                        });
                    } else {
                        self.sync_to_semi_or_brace();
                    }
                }
                TokenKind::Ident(ref kw) if kw == "transform" => {
                    self.advance();
                    let Some((from, _)) = self.expect_ident("source column after `transform`")
                    else {
                        self.sync_to_semi_or_brace();
                        continue;
                    };
                    if !self.expect(
                        &TokenKind::ThinArrow,
                        "`->` in `transform Old -> New = expr;`",
                    ) {
                        self.sync_to_semi_or_brace();
                        continue;
                    }
                    let Some((to, _)) = self.expect_ident("target column after `->`") else {
                        self.sync_to_semi_or_brace();
                        continue;
                    };
                    if !self.expect(&TokenKind::Eq, "`=` in `transform Old -> New = expr;`") {
                        self.sync_to_semi_or_brace();
                        continue;
                    }
                    if let Some(expr) = self.parse_expr(0) {
                        self.expect(&TokenKind::Semi, "`;` after `transform` clause");
                        clauses.push(MigrateClause::Transform {
                            from,
                            to,
                            expr,
                            span: c_span,
                        });
                    } else {
                        self.sync_to_semi_or_brace();
                    }
                }
                other => {
                    self.diags.error(
                        "DK-E104",
                        "parse",
                        format!(
                            "unexpected token `{:?}` in `migrate region` body (expected `keep`, `rename`, `drop`, `add`, `transform`, `requires`, or `ensures`)",
                            other
                        ),
                        c_span,
                    );
                    self.sync_to_semi_or_brace();
                }
            }
        }
        self.expect(&TokenKind::RBrace, "`}` closing `migrate region` body");
        self.module.migrations.push(MigrateDecl {
            attrs,
            is_pub,
            from_region,
            to_region,
            clauses,
            contracts,
            span: decl_span,
        });
    }

    fn parse_fn(&mut self, attrs: Vec<Attr>, is_pub: bool) {
        if let Some(f) = self.parse_fn_decl(attrs, is_pub) {
            self.module.functions.push(f);
        }
    }

    fn parse_fn_decl(&mut self, attrs: Vec<Attr>, is_pub: bool) -> Option<FnDecl> {
        let mut is_ghost = false;
        while matches!(
            self.peek(),
            TokenKind::KwGhost | TokenKind::KwComptime | TokenKind::KwAsync
        ) {
            if matches!(self.peek(), TokenKind::KwGhost) {
                is_ghost = true;
            }
            self.advance();
        }
        let Some(ret_ty) = self.parse_type() else {
            self.sync_to_semi_or_brace();
            return None;
        };
        let Some((name, span)) = self.expect_ident("function") else {
            self.sync_to_semi_or_brace();
            return None;
        };

        // Optional generic parameters `<P, T, const N>`
        let generic_params = self.parse_generic_params();
        let type_params: Vec<String> = generic_params
            .iter()
            .filter_map(|p| match p {
                GenericParam::Type { name, .. } => Some(name.clone()),
                GenericParam::Const { .. } => None,
            })
            .collect();

        let params = self.parse_param_list();

        // Optional `where P : has Schema, T : Interface`
        let mut where_preds = Vec::new();
        if self.eat(&TokenKind::KwWhere) {
            while let Some((param, p_span)) = self.expect_ident("where parameter") {
                self.expect(&TokenKind::Colon, "`:` in where clause");
                let is_has = self.eat(&TokenKind::KwHas);
                if let Some(target) = self.parse_qual_ident() {
                    where_preds.push(WherePred {
                        param,
                        is_has,
                        target,
                        span: p_span,
                    });
                }
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
        }

        let effects = self.parse_effect_clauses();
        let contracts = self.parse_contract_clauses();

        let body = if self.eat(&TokenKind::KwTodo) {
            self.expect(&TokenKind::Semi, "`;` after `todo`");
            FnBody::Todo
        } else {
            FnBody::Block(self.parse_block())
        };

        Some(FnDecl {
            attrs,
            is_pub,
            is_ghost,
            ret_ty,
            name,
            type_params,
            generic_params,
            params,
            where_preds,
            effects,
            contracts,
            body,
            span,
        })
    }

    fn parse_param_list(&mut self) -> Vec<ParamDecl> {
        let mut params = Vec::new();
        if !self.expect(&TokenKind::LParen, "`(` starting parameter list") {
            return params;
        }
        while !matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
            let mode = match self.peek() {
                TokenKind::KwIn => {
                    self.advance();
                    ParamMode::In
                }
                TokenKind::KwRef => {
                    self.advance();
                    ParamMode::Ref
                }
                TokenKind::KwOut => {
                    self.advance();
                    ParamMode::Out
                }
                TokenKind::KwMove => {
                    self.advance();
                    ParamMode::Move
                }
                _ => ParamMode::Default,
            };
            let Some(ty) = self.parse_type() else {
                break;
            };
            let Some((name, span)) = self.expect_ident("parameter") else {
                break;
            };
            params.push(ParamDecl {
                mode,
                ty,
                name,
                span,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)` closing parameter list");
        params
    }

    fn parse_effect_clauses(&mut self) -> Vec<EffectClause> {
        let mut effects = Vec::new();
        loop {
            let kind = match self.peek() {
                TokenKind::KwReads => EffectKind::Reads,
                TokenKind::KwWrites => EffectKind::Writes,
                TokenKind::KwMutatesLayout => EffectKind::MutatesLayout,
                _ => break,
            };
            let span = self.advance().span;
            let mut targets = Vec::new();
            if self.expect(&TokenKind::LParen, "`(` after effect clause") {
                while !matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                    if let Some(col_ref) = self.parse_qual_ident() {
                        targets.push(col_ref);
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)` after effect targets");
            }
            effects.push(EffectClause {
                kind,
                targets,
                span,
            });
        }
        effects
    }

    fn parse_contract_clauses_filtered(&mut self, loop_only: bool) -> Vec<ContractClause> {
        let mut contracts = Vec::new();
        loop {
            let kind = match self.peek() {
                TokenKind::KwRequires if !loop_only => ContractKind::Requires,
                TokenKind::KwEnsures if !loop_only => ContractKind::Ensures,
                TokenKind::KwInvariant => ContractKind::Invariant,
                TokenKind::Ident(s)
                    if s == "decreases" && matches!(self.peek_at(1), TokenKind::LParen) =>
                {
                    ContractKind::Decreases
                }
                _ => break,
            };
            let span = self.advance().span;
            let mut expr = None;
            let mut extra_exprs = Vec::new();
            let mut expr_text = String::new();
            if self.expect(&TokenKind::LParen, "`(` after contract clause") {
                let prev_mode = self.in_contract_expr;
                self.in_contract_expr = true;
                let parsed = self.parse_expr(0);
                if let Some(first_id) = parsed {
                    expr = Some(first_id);
                    if kind == ContractKind::Decreases {
                        while self.eat(&TokenKind::Comma) {
                            if matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                                break;
                            }
                            if let Some(next_id) = self.parse_expr(0) {
                                extra_exprs.push(next_id);
                            } else {
                                break;
                            }
                        }
                    }
                    let mut parts = vec![format_expr_canonical(&self.module.arena, first_id)];
                    for &extra_id in &extra_exprs {
                        parts.push(format_expr_canonical(&self.module.arena, extra_id));
                    }
                    expr_text = parts.join(", ");
                }
                self.in_contract_expr = prev_mode;
                if !matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                    let bad_span = self.peek_span();
                    let bad_tok = self.peek().clone();
                    self.diags.error(
                        "DK-E140",
                        "parse",
                        format!(
                            "unexpected trailing token {:?} inside contract clause; expected `)`",
                            bad_tok
                        ),
                        bad_span,
                    );
                    let tail = self.collect_tokens_until(&[TokenKind::RParen]);
                    if expr.is_none() {
                        expr_text = tail;
                    } else {
                        expr = None;
                        extra_exprs.clear();
                    }
                }
                self.expect(&TokenKind::RParen, "`)` closing contract expression");
            }
            contracts.push(ContractClause {
                kind,
                expr,
                extra_exprs,
                expr_text,
                span,
            });
        }
        contracts
    }

    fn parse_contract_clauses(&mut self) -> Vec<ContractClause> {
        self.parse_contract_clauses_filtered(false)
    }

    fn parse_loop_contracts(&mut self) -> Vec<ContractClause> {
        self.parse_contract_clauses_filtered(true)
    }

    fn parse_claim(&mut self) {
        let span = self.advance().span; // `claim`
        let description = match self.advance().kind {
            TokenKind::StrLit(s) => s,
            other => {
                self.diags.error(
                    "DK-E120",
                    "parse",
                    format!(
                        "expected string description after `claim`, found {:?}",
                        other
                    ),
                    span,
                );
                String::new()
            }
        };
        if !self.expect(&TokenKind::LBrace, "`{` opening claim block") {
            return;
        }
        let mut verifies = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            if self.eat(&TokenKind::KwVerify) {
                let Some((kind, v_span)) = self.expect_ident("verify predicate") else {
                    self.sync_to_semi_or_brace();
                    continue;
                };
                let mut args = String::new();
                if self.expect(&TokenKind::LParen, "`(` after verify predicate") {
                    args = self.collect_tokens_until(&[TokenKind::RParen]);
                    self.expect(&TokenKind::RParen, "`)` closing verify arguments");
                }
                self.expect(&TokenKind::Semi, "`;` after verify statement");
                verifies.push(ClaimVerify {
                    kind,
                    args,
                    span: v_span,
                });
            } else {
                let bad = self.advance();
                self.diags.error(
                    "DK-E121",
                    "parse",
                    format!("expected `verify` inside claim block, found {:?}", bad.kind),
                    bad.span,
                );
            }
        }
        self.expect(&TokenKind::RBrace, "`}` closing claim block");
        self.module.claims.push(ClaimDecl {
            description,
            verifies,
            span,
        });
    }

    fn parse_block(&mut self) -> Vec<StmtId> {
        if self.depth >= MAX_PARSE_DEPTH {
            let span = self.peek_span();
            self.diags
                .error("DK-E140", "parse", "maximum nesting depth exceeded", span);
            self.skip_balanced_braces();
            return Vec::new();
        }
        self.depth += 1;
        let stmts = self.parse_block_inner();
        self.depth -= 1;
        stmts
    }

    fn parse_block_inner(&mut self) -> Vec<StmtId> {
        let mut stmts = Vec::new();
        if !self.expect(&TokenKind::LBrace, "`{` opening block") {
            return stmts;
        }
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            if let Some(stmt_id) = self.parse_stmt() {
                stmts.push(stmt_id);
            } else {
                self.sync_to_semi_or_brace();
            }
        }
        self.expect(&TokenKind::RBrace, "`}` closing block");
        stmts
    }

    fn parse_stmt(&mut self) -> Option<StmtId> {
        self.with_depth(None, |this| {
            let span = this.peek_span();
            match this.peek() {
                TokenKind::KwParallel => {
                    this.advance();
                    if matches!(this.peek(), TokenKind::KwForeach) {
                        this.parse_foreach(true, span)
                    } else if matches!(this.peek(), TokenKind::LBrace) {
                        let body = this.parse_block();
                        Some(this.module.arena.alloc_stmt(Stmt::Parallel(body), span))
                    } else {
                        this.diags.error(
                            "DK-E130",
                            "parse",
                            "expected `foreach` or `{` block after `parallel`",
                            this.peek_span(),
                        );
                        None
                    }
                }
                TokenKind::KwForeach => this.parse_foreach(false, span),
                TokenKind::KwIf => this.parse_if(span),
                TokenKind::Ident(s)
                    if s == "with" && matches!(this.peek_at(1), TokenKind::LParen) =>
                {
                    this.parse_with(span)
                }
                TokenKind::Ident(s) if s == "snapshot" && this.looks_like_snapshot_stmt() => {
                    this.parse_snapshot(span)
                }
                TokenKind::KwComptime => this.parse_comptime_if(span),
                TokenKind::KwSwitch => this.parse_switch(span),
                TokenKind::KwWhile => this.parse_while(span),
                TokenKind::KwDefer => {
                    this.advance();
                    let body = this.parse_control_body("defer");
                    Some(this.module.arena.alloc_stmt(Stmt::Defer { body }, span))
                }
                TokenKind::KwFor => this.parse_for(span),
                TokenKind::KwBreak => {
                    this.advance();
                    this.expect(&TokenKind::Semi, "`;` after break");
                    Some(this.module.arena.alloc_stmt(Stmt::Break, span))
                }
                TokenKind::KwContinue => {
                    this.advance();
                    this.expect(&TokenKind::Semi, "`;` after continue");
                    Some(this.module.arena.alloc_stmt(Stmt::Continue, span))
                }
                TokenKind::KwReturn => {
                    this.advance();
                    let val = if matches!(this.peek(), TokenKind::Semi) {
                        None
                    } else {
                        this.parse_expr(0)
                    };
                    this.expect(&TokenKind::Semi, "`;` after return statement");
                    Some(this.module.arena.alloc_stmt(Stmt::Return(val), span))
                }
                TokenKind::KwUsing => {
                    this.advance();
                    let stmt = this.parse_simple_stmt(true, span)?;
                    this.expect(&TokenKind::Semi, "`;` after `using` declaration");
                    Some(stmt)
                }
                TokenKind::KwGhost => {
                    this.advance();
                    if matches!(this.peek(), TokenKind::LBrace) {
                        let body = this.parse_block();
                        Some(this.module.arena.alloc_stmt(Stmt::GhostBlock(body), span))
                    } else {
                        let stmt = this.parse_simple_stmt(false, span)?;
                        this.expect(&TokenKind::Semi, "`;` after `ghost` statement");
                        this.module.arena.ghost_stmts.insert(stmt);
                        Some(stmt)
                    }
                }
                _ => {
                    let stmt = this.parse_simple_stmt(false, span)?;
                    this.expect(&TokenKind::Semi, "`;` after statement");
                    Some(stmt)
                }
            }
        })
    }

    fn parse_with(&mut self, span: Span) -> Option<StmtId> {
        self.advance(); // contextual `with`
        self.expect(&TokenKind::LParen, "`(` after with");
        self.expect(&TokenKind::KwVar, "`var` in `with (var e = ...)`");
        let (vname, _) = self.expect_ident("binding name in `with`")?;
        let var = self.module.arena.text.intern(&vname);
        self.expect(&TokenKind::Eq, "`=` in `with (var e = ...)`");
        let init = self.parse_expr(0)?;
        self.expect(&TokenKind::RParen, "`)` after `with` initializer");
        let body = self.parse_control_body("with");
        let else_body = if self.eat(&TokenKind::KwElse) {
            self.parse_control_body("else")
        } else {
            Vec::new()
        };
        Some(self.module.arena.alloc_stmt(
            Stmt::With {
                var,
                init,
                body,
                else_body,
            },
            span,
        ))
    }

    fn looks_like_snapshot_stmt(&self) -> bool {
        if !matches!(self.peek_at(1), TokenKind::LParen) {
            return false;
        }
        let mut depth: u32 = 0;
        let mut offset: usize = 1;
        loop {
            match self.peek_at(offset) {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return matches!(self.peek_at(offset + 1), TokenKind::LBrace);
                    }
                }
                TokenKind::Eof | TokenKind::Semi => return false,
                _ => {}
            }
            offset += 1;
        }
    }

    fn parse_snapshot(&mut self, span: Span) -> Option<StmtId> {
        self.advance(); // contextual `snapshot`
        self.expect(&TokenKind::LParen, "`(` after snapshot");
        let region_expr = self.parse_expr(0)?;
        self.expect(&TokenKind::RParen, "`)` after snapshot target region");
        let body = self.parse_control_body("snapshot");
        Some(
            self.module
                .arena
                .alloc_stmt(Stmt::Snapshot { region_expr, body }, span),
        )
    }

    fn parse_switch_pattern(&mut self) -> Option<SwitchPattern> {
        match self.peek() {
            TokenKind::KwOk => {
                self.advance();
                let binding = if self.eat(&TokenKind::KwVar) {
                    Some(
                        self.expect_ident("`ok` pattern binding")
                            .map(|(n, _)| self.module.arena.text.intern(&n))?,
                    )
                } else {
                    None
                };
                Some(SwitchPattern::Ok(binding))
            }
            TokenKind::KwErr => {
                self.advance();
                let binding = if self.eat(&TokenKind::KwVar) {
                    Some(
                        self.expect_ident("`err` pattern binding")
                            .map(|(n, _)| self.module.arena.text.intern(&n))?,
                    )
                } else {
                    None
                };
                Some(SwitchPattern::Err(binding))
            }
            TokenKind::KwSome => {
                self.advance();
                let binding = if self.eat(&TokenKind::KwVar) {
                    Some(
                        self.expect_ident("`some` pattern binding")
                            .map(|(n, _)| self.module.arena.text.intern(&n))?,
                    )
                } else {
                    None
                };
                Some(SwitchPattern::Some(binding))
            }
            TokenKind::KwNone => {
                self.advance();
                Some(SwitchPattern::None)
            }
            _ => Some(SwitchPattern::Expr(self.parse_expr(0)?)),
        }
    }

    fn parse_switch(&mut self, span: Span) -> Option<StmtId> {
        self.advance(); // `switch`
        self.expect(&TokenKind::LParen, "`(` after switch");
        let scrutinee = self.parse_expr(0)?;
        self.expect(&TokenKind::RParen, "`)` after switch scrutinee");
        if !self.expect(&TokenKind::LBrace, "`{` opening switch body") {
            return None;
        }
        let mut arms = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let arm_span = self.peek_span();
            let pattern = if self.eat(&TokenKind::KwCase) {
                let pat = self.parse_switch_pattern()?;
                self.expect(&TokenKind::Colon, "`:` after switch case pattern");
                pat
            } else if self.eat(&TokenKind::KwDefault) {
                self.expect(&TokenKind::Colon, "`:` after `default`");
                SwitchPattern::Default
            } else {
                let bad = self.advance();
                self.diags.error(
                    "DK-E132",
                    "parse",
                    format!(
                        "expected `case` or `default` inside `switch`, found {:?}",
                        bad.kind
                    ),
                    bad.span,
                );
                continue;
            };
            let body = if matches!(self.peek(), TokenKind::LBrace) {
                self.parse_block()
            } else {
                let bad_span = self.peek_span();
                self.diags.error(
                    "DK-E131",
                    "syntax",
                    "`switch` arm body requires explicit `{ ... }` braces (zero implicit fallthrough)",
                    bad_span,
                );
                if let Some(s) = self.parse_stmt() {
                    vec![s]
                } else {
                    Vec::new()
                }
            };
            arms.push(SwitchArm {
                pattern,
                body,
                span: arm_span,
            });
        }
        self.expect(&TokenKind::RBrace, "`}` closing switch body");
        Some(
            self.module
                .arena
                .alloc_stmt(Stmt::Switch { scrutinee, arms }, span),
        )
    }

    fn parse_switch_expr(&mut self, span: Span) -> Option<ExprId> {
        self.advance(); // `switch`
        self.expect(&TokenKind::LParen, "`(` after switch");
        let scrutinee = self.parse_expr(0)?;
        self.expect(&TokenKind::RParen, "`)` after switch scrutinee");
        if !self.expect(&TokenKind::LBrace, "`{` opening switch expression") {
            return None;
        }
        let mut arms = Vec::new();
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            let arm_span = self.peek_span();
            let pattern = if self.eat(&TokenKind::KwCase) {
                let pat = self.parse_switch_pattern()?;
                self.expect(&TokenKind::Colon, "`:` after switch case pattern");
                pat
            } else if self.eat(&TokenKind::KwDefault) {
                self.expect(&TokenKind::Colon, "`:` after `default`");
                SwitchPattern::Default
            } else {
                let bad = self.advance();
                self.diags.error(
                    "DK-E132",
                    "parse",
                    format!(
                        "expected `case` or `default` inside `switch`, found {:?}",
                        bad.kind
                    ),
                    bad.span,
                );
                continue;
            };
            let Some(value) = self.parse_expr(0) else {
                self.sync_to_semi_or_brace();
                continue;
            };
            self.expect(&TokenKind::Semi, "`;` after switch expression arm");
            arms.push(SwitchExprArm {
                pattern,
                value,
                span: arm_span,
            });
        }
        let close_span = self.peek_span();
        self.expect(&TokenKind::RBrace, "`}` closing switch expression");
        Some(self.module.arena.alloc_expr(
            Expr::Switch { scrutinee, arms },
            Span::new(span.start, close_span.end, span.line, span.col),
        ))
    }

    fn parse_struct_lit_body(
        &mut self,
        ty_name: Option<SymId>,
        type_args: Vec<String>,
        span: Span,
    ) -> Option<ExprId> {
        self.advance(); // `{`
        let mut fields = Vec::new();
        let mut has_default_rest = false;
        while !matches!(self.peek(), TokenKind::RBrace | TokenKind::Eof) {
            if self.eat(&TokenKind::DotDot) {
                has_default_rest = true;
                self.eat(&TokenKind::Comma);
                break;
            }
            let (fname, _) = self.expect_ident("struct field")?;
            let fsym = self.module.arena.text.intern(&fname);
            self.expect(&TokenKind::Eq, "`=` in struct literal");
            let val = self.parse_expr(0)?;
            fields.push((fsym, val));
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let close_span = self.peek_span();
        self.expect(&TokenKind::RBrace, "`}` closing struct literal");
        Some(self.module.arena.alloc_expr(
            Expr::StructLit {
                ty_name,
                type_args,
                fields,
                has_default_rest,
            },
            Span::new(span.start, close_span.end, span.line, span.col),
        ))
    }

    /// Parses a semicolon-free simple statement (var/typed decl, assignment, or expression).
    fn parse_simple_stmt(&mut self, is_using: bool, span: Span) -> Option<StmtId> {
        if self.eat(&TokenKind::KwConst) {
            let ty = self.parse_type()?;
            let (name, _) = self.expect_ident("constant")?;
            let name = self.module.arena.text.intern(&name);
            self.expect(&TokenKind::Eq, "`=` in constant declaration");
            let init = self.parse_expr(0)?;
            let id = self.module.arena.alloc_stmt(
                Stmt::VarDecl {
                    is_using: false,
                    ty: Some(ty),
                    name,
                    init,
                },
                span,
            );
            self.module.arena.const_stmts.insert(id);
            return Some(id);
        }

        if self.eat(&TokenKind::KwVar) {
            let (name, _) = self.expect_ident("variable")?;
            let sym = self.module.arena.text.intern(&name);
            self.expect(&TokenKind::Eq, "`=` in variable declaration");
            let init = self.parse_expr(0)?;
            return Some(self.module.arena.alloc_stmt(
                Stmt::VarDecl {
                    is_using,
                    ty: None,
                    name: sym,
                    init,
                },
                span,
            ));
        }

        if self.looks_like_typed_local() {
            let ty = self.parse_type()?;
            let (name, _) = self.expect_ident("local variable")?;
            let sym = self.module.arena.text.intern(&name);
            self.expect(&TokenKind::Eq, "`=` in local declaration");
            let init = self.parse_expr(0)?;
            return Some(self.module.arena.alloc_stmt(
                Stmt::VarDecl {
                    is_using,
                    ty: Some(ty),
                    name: sym,
                    init,
                },
                span,
            ));
        }

        let lhs = self.parse_expr(0)?;
        let assign_op = match self.peek() {
            TokenKind::Eq => Some(AssignOp::Assign),
            TokenKind::PlusEq => Some(AssignOp::AddAssign),
            TokenKind::MinusEq => Some(AssignOp::SubAssign),
            TokenKind::StarEq => Some(AssignOp::MulAssign),
            TokenKind::SlashEq => Some(AssignOp::DivAssign),
            _ => None,
        };
        if let Some(op) = assign_op {
            self.advance();
            let value = self.parse_expr(0)?;
            Some(self.module.arena.alloc_stmt(
                Stmt::Assign {
                    target: lhs,
                    op,
                    value,
                },
                span,
            ))
        } else {
            Some(self.module.arena.alloc_stmt(Stmt::ExprStmt(lhs), span))
        }
    }

    fn parse_control_body(&mut self, construct: &str) -> Vec<StmtId> {
        if matches!(self.peek(), TokenKind::LBrace) {
            self.parse_block()
        } else {
            let bad_span = self.peek_span();
            self.diags.error(
                "DK-E131",
                "syntax",
                format!(
                    "control-flow `{}` body requires explicit `{{ ... }}` braces (One Canonical Form)",
                    construct
                ),
                bad_span,
            );
            if let Some(s) = self.parse_stmt() {
                vec![s]
            } else {
                Vec::new()
            }
        }
    }

    fn parse_while(&mut self, span: Span) -> Option<StmtId> {
        self.advance(); // `while`
        self.expect(&TokenKind::LParen, "`(` after while");
        let cond = self.parse_expr(0)?;
        self.expect(&TokenKind::RParen, "`)` after while condition");
        let loop_contracts = self.parse_loop_contracts();
        let body = self.parse_control_body("while");
        let sid = self
            .module
            .arena
            .alloc_stmt(Stmt::While { cond, body }, span);
        if !loop_contracts.is_empty() {
            self.module.arena.loop_contracts.insert(sid, loop_contracts);
        }
        Some(sid)
    }

    fn parse_for(&mut self, span: Span) -> Option<StmtId> {
        self.advance(); // `for`
        self.expect(&TokenKind::LParen, "`(` after for");
        if matches!(self.peek(), TokenKind::KwVar)
            && matches!(self.peek_at(1), TokenKind::Ident(_))
            && matches!(self.peek_at(2), TokenKind::KwIn)
        {
            self.advance(); // `var`
            let (var_name, _) = self.expect_ident("range-for loop variable")?;
            let var = self.module.arena.text.intern(&var_name);
            self.advance(); // `in`
            let start = self.parse_expr(0)?;
            self.expect(&TokenKind::DotDot, "`..` in range-for header");
            let end = self.parse_expr(0)?;
            self.expect(&TokenKind::RParen, "`)` closing range-for header");
            let loop_contracts = self.parse_loop_contracts();
            let body = self.parse_control_body("for");
            let sid = self.module.arena.alloc_stmt(
                Stmt::ForRange {
                    var,
                    start,
                    end,
                    body,
                },
                span,
            );
            if !loop_contracts.is_empty() {
                self.module.arena.loop_contracts.insert(sid, loop_contracts);
            }
            return Some(sid);
        }
        let init = if matches!(self.peek(), TokenKind::Semi) {
            None
        } else {
            let s = self.peek_span();
            self.parse_simple_stmt(false, s)
        };
        self.expect(&TokenKind::Semi, "`;` after for-init");
        let cond = if matches!(self.peek(), TokenKind::Semi) {
            None
        } else {
            self.parse_expr(0)
        };
        self.expect(&TokenKind::Semi, "`;` after for-condition");
        let step = if matches!(self.peek(), TokenKind::RParen) {
            None
        } else {
            let s = self.peek_span();
            self.parse_simple_stmt(false, s)
        };
        self.expect(&TokenKind::RParen, "`)` closing for header");
        let loop_contracts = self.parse_loop_contracts();
        let body = self.parse_control_body("for");
        let sid = self.module.arena.alloc_stmt(
            Stmt::For {
                init,
                cond,
                step,
                body,
            },
            span,
        );
        if !loop_contracts.is_empty() {
            self.module.arena.loop_contracts.insert(sid, loop_contracts);
        }
        Some(sid)
    }

    fn parse_foreach(&mut self, parallel: bool, span: Span) -> Option<StmtId> {
        self.expect(&TokenKind::KwForeach, "`foreach`");
        self.expect(&TokenKind::LParen, "`(` after foreach");
        self.expect(&TokenKind::KwVar, "`var` in foreach header");
        let (var_name, _) = self.expect_ident("loop variable")?;
        let var = self.module.arena.text.intern(&var_name);
        self.expect(&TokenKind::KwIn, "`in` in foreach header");
        let region_expr = self.parse_expr(0)?;
        self.expect(&TokenKind::RParen, "`)` closing foreach header");
        let mut reductions = Vec::new();
        while matches!(self.peek(), TokenKind::Ident(s) if s == "reduce") {
            self.advance(); // contextual `reduce`
            if self.expect(&TokenKind::LParen, "`(` after `reduce`") {
                while !matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                    let Some((acc_name, acc_span)) = self.expect_ident("reduction accumulator")
                    else {
                        break;
                    };
                    let acc = self.module.arena.text.intern(&acc_name);
                    if !self.expect(&TokenKind::Colon, "`:` in `reduce(acc : op)`") {
                        break;
                    }
                    let op_tok = self.advance();
                    let op = match &op_tok.kind {
                        TokenKind::Plus => Some(ReduceOp::Add),
                        TokenKind::Star => Some(ReduceOp::Mul),
                        TokenKind::Amp => Some(ReduceOp::BitAnd),
                        TokenKind::Pipe => Some(ReduceOp::BitOr),
                        TokenKind::Ident(s) if s == "min" => Some(ReduceOp::Min),
                        TokenKind::Ident(s) if s == "max" => Some(ReduceOp::Max),
                        other => {
                            self.diags.error(
                                "DK-E140",
                                "parse",
                                format!(
                                    "unknown reduction operator `{:?}` in `reduce` clause (expected `+`, `*`, `min`, `max`, `&`, or `|`)",
                                    other
                                ),
                                op_tok.span,
                            );
                            None
                        }
                    };
                    if let Some(op) = op {
                        reductions.push(ReduceClause {
                            acc,
                            op,
                            span: Span::new(
                                acc_span.start,
                                op_tok.span.end,
                                acc_span.line,
                                acc_span.col,
                            ),
                        });
                    }
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen, "`)` closing `reduce(...)` clause");
            }
        }
        let loop_contracts = self.parse_loop_contracts();
        let body = self.parse_control_body("foreach");
        let sid = self.module.arena.alloc_stmt(
            Stmt::Foreach {
                parallel,
                var,
                region_expr,
                reductions,
                body,
            },
            span,
        );
        if !loop_contracts.is_empty() {
            self.module.arena.loop_contracts.insert(sid, loop_contracts);
        }
        Some(sid)
    }

    fn parse_if(&mut self, span: Span) -> Option<StmtId> {
        self.parse_if_statement(span, false)
    }

    fn parse_comptime_if(&mut self, span: Span) -> Option<StmtId> {
        self.advance(); // `comptime`
        if !matches!(self.peek(), TokenKind::KwIf) {
            self.diags.error(
                "DK-E130",
                "parse",
                "expected `if` after `comptime`",
                self.peek_span(),
            );
            return None;
        }
        self.parse_if_statement(span, true)
    }

    fn parse_if_statement(&mut self, span: Span, comptime: bool) -> Option<StmtId> {
        self.with_depth(None, |this| {
            this.advance(); // `if`
            this.expect(&TokenKind::LParen, "`(` after if");
            let cond = this.parse_expr(0)?;
            this.expect(&TokenKind::RParen, "`)` after if condition");
            let then_body = if matches!(this.peek(), TokenKind::LBrace) {
                this.parse_block()
            } else {
                let bad_span = this.peek_span();
                this.diags.error(
                    "DK-E131",
                    "syntax",
                    "control-flow `if` body requires explicit `{ ... }` braces (One Canonical Form)",
                    bad_span,
                );
                if let Some(s) = this.parse_stmt() {
                    vec![s]
                } else {
                    Vec::new()
                }
            };
            let else_body = if this.eat(&TokenKind::KwElse) {
                if matches!(this.peek(), TokenKind::LBrace) {
                    this.parse_block()
                } else if matches!(this.peek(), TokenKind::KwIf) {
                    let elif_span = this.peek_span();
                    if let Some(s) = this.parse_if(elif_span) {
                        vec![s]
                    } else {
                        Vec::new()
                    }
                } else {
                    let bad_span = this.peek_span();
                    this.diags.error(
                        "DK-E131",
                        "syntax",
                        "control-flow `else` body requires explicit `{ ... }` braces (One Canonical Form)",
                        bad_span,
                    );
                    if let Some(s) = this.parse_stmt() {
                        vec![s]
                    } else {
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            let id = this.module.arena.alloc_stmt(
                Stmt::If {
                    cond,
                    then_body,
                    else_body,
                },
                span,
            );
            if comptime {
                this.module.arena.comptime_if_stmts.insert(id);
            }
            Some(id)
        })
    }

    fn parse_expr(&mut self, min_prec: u8) -> Option<ExprId> {
        self.with_depth(None, |this| this.parse_expr_inner(min_prec))
    }

    fn parse_expr_inner(&mut self, min_prec: u8) -> Option<ExprId> {
        let mut lhs = self.parse_prefix()?;

        loop {
            // Postfix operations: `.field`, `[bit]`, `[hi..lo]`, `(args)`, `?`
            loop {
                match self.peek() {
                    TokenKind::Dot => {
                        let span = self.advance().span;
                        let (field_name, _) = self.expect_ident("field")?;
                        let field = self.module.arena.text.intern(&field_name);
                        if is_numeric_conversion(&field_name)
                            && matches!(self.peek_at(0), TokenKind::LAngle)
                            && matches!(self.peek_at(1), TokenKind::Ident(_))
                            && matches!(self.peek_at(2), TokenKind::RAngle)
                            && matches!(self.peek_at(3), TokenKind::LParen)
                            && matches!(self.peek_at(4), TokenKind::RParen)
                        {
                            let receiver_span = self.module.arena.expr_span(lhs);
                            self.advance(); // `<`
                            let (target_name, _) =
                                self.expect_ident("numeric conversion target type")?;
                            self.advance(); // `>`
                            self.advance(); // `(`
                            let close_span = self.advance().span; // `)`
                            let target = self.module.arena.text.intern(&target_name);
                            lhs = self.module.arena.alloc_expr(
                                Expr::NumericConversion {
                                    receiver: lhs,
                                    method: field,
                                    target,
                                },
                                Span::new(
                                    receiver_span.start,
                                    close_span.end,
                                    receiver_span.line,
                                    receiver_span.col,
                                ),
                            );
                        } else {
                            lhs = self
                                .module
                                .arena
                                .alloc_expr(Expr::Field { base: lhs, field }, span);
                        }
                    }
                    TokenKind::LBracket => {
                        let span = self.advance().span;
                        let first = self.parse_expr(0)?;
                        if self.eat(&TokenKind::DotDot) {
                            let lo = self.parse_expr(0)?;
                            self.expect(&TokenKind::RBracket, "`]` closing bit-slice");
                            lhs = self.module.arena.alloc_expr(
                                Expr::BitSlice {
                                    base: lhs,
                                    hi: first,
                                    lo,
                                },
                                span,
                            );
                        } else {
                            self.expect(&TokenKind::RBracket, "`]` closing bit index");
                            lhs = self.module.arena.alloc_expr(
                                Expr::BitIndex {
                                    base: lhs,
                                    bit: first,
                                },
                                span,
                            );
                        }
                    }
                    TokenKind::LParen => {
                        let span = self.advance().span;
                        let mut args = Vec::new();
                        while !matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
                            if matches!(self.peek(), TokenKind::KwRef) {
                                let ref_span = self.advance().span;
                                if let Some(inner) = self.parse_expr(0) {
                                    let inner_span = self.module.arena.expr_span(inner);
                                    let combined = Span::new(
                                        ref_span.start,
                                        inner_span.end,
                                        ref_span.line,
                                        ref_span.col,
                                    );
                                    args.push(
                                        self.module.arena.alloc_expr(Expr::Ref(inner), combined),
                                    );
                                }
                            } else if let Some(arg) = self.parse_expr(0) {
                                args.push(arg);
                            }
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        self.expect(&TokenKind::RParen, "`)` closing call arguments");
                        lhs = self
                            .module
                            .arena
                            .alloc_expr(Expr::Call { callee: lhs, args }, span);
                    }
                    TokenKind::QuestionDot => {
                        let span = self.advance().span;
                        let (fname, _) = self.expect_ident("field name after `?.`")?;
                        let field = self.module.arena.text.intern(&fname);
                        lhs = self
                            .module
                            .arena
                            .alloc_expr(Expr::OptionalField { base: lhs, field }, span);
                    }
                    TokenKind::Question => {
                        let span = self.advance().span;
                        lhs = self.module.arena.alloc_expr(Expr::Try(lhs), span);
                    }
                    _ => break,
                }
            }

            // Pattern check: `expr is ok [var v]` / `expr is err [var e]` / `expr is some [var x]`
            if min_prec <= 8 && matches!(self.peek(), TokenKind::KwIs) {
                let is_span = self.advance().span;
                let kind = match self.peek() {
                    TokenKind::KwOk => {
                        self.advance();
                        PatternKind::Ok
                    }
                    TokenKind::KwErr => {
                        self.advance();
                        PatternKind::Err
                    }
                    TokenKind::KwSome => {
                        self.advance();
                        PatternKind::Some
                    }
                    other => {
                        self.diags.error(
                            "DK-E142",
                            "parse",
                            format!(
                                "expected `ok`, `err`, or `some` after `is`, found {:?}",
                                other
                            ),
                            self.peek_span(),
                        );
                        PatternKind::Ok
                    }
                };
                let binding = if self.eat(&TokenKind::KwVar) {
                    self.expect_ident("pattern binding")
                        .map(|(n, _)| self.module.arena.text.intern(&n))
                } else {
                    None
                };
                lhs = self.module.arena.alloc_expr(
                    Expr::IsPattern {
                        scrutinee: lhs,
                        kind,
                        binding,
                    },
                    is_span,
                );
                continue;
            }

            // Binary operator Pratt climbing
            let Some((op, prec)) = self.peek_binary_op() else {
                break;
            };
            if prec < min_prec {
                break;
            }
            let op_span = self.advance().span;
            if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
                self.advance();
            }
            let rhs_prec = if op == BinaryOp::Implies {
                prec
            } else {
                prec + 1
            };
            let rhs = self.parse_expr(rhs_prec)?;
            self.check_partial_precedence(op, lhs, rhs, op_span);
            lhs = self
                .module
                .arena
                .alloc_expr(Expr::Binary { op, lhs, rhs }, op_span);
        }

        Some(lhs)
    }

    fn parse_prefix(&mut self) -> Option<ExprId> {
        let span = self.peek_span();
        match self.peek().clone() {
            TokenKind::IntLit(raw) => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::IntLit(raw), span))
            }
            TokenKind::FloatLit(mut raw) => {
                self.advance();
                // Preserve zero-cost physical unit suffix like `0.0f<m>` or `9.8f<m/s^2>`
                if matches!(self.peek(), TokenKind::LAngle) {
                    let mut off = 1usize;
                    let mut paren_depth: u32 = 0;
                    let mut valid = false;
                    let mut saw_atom = false;
                    loop {
                        match self.peek_at(off) {
                            TokenKind::RAngle if paren_depth == 0 && saw_atom => {
                                valid = true;
                                break;
                            }
                            TokenKind::Ident(_) | TokenKind::IntLit(_) => {
                                saw_atom = true;
                                off += 1;
                            }
                            TokenKind::Star
                            | TokenKind::Slash
                            | TokenKind::Caret
                            | TokenKind::Minus
                            | TokenKind::Dot => {
                                off += 1;
                            }
                            TokenKind::LParen => {
                                paren_depth += 1;
                                off += 1;
                            }
                            TokenKind::RParen if paren_depth > 0 => {
                                paren_depth -= 1;
                                off += 1;
                            }
                            _ => break,
                        }
                    }
                    if valid {
                        self.advance(); // `<`
                        let mut parts = Vec::new();
                        for _ in 1..off {
                            parts.push(token_to_source(&self.advance().kind));
                        }
                        self.advance(); // `>`
                        raw.push('<');
                        raw.push_str(&join_token_fragments(&parts));
                        raw.push('>');
                    }
                }
                Some(self.module.arena.alloc_expr(Expr::FloatLit(raw), span))
            }
            TokenKind::StrLit(s) => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::StrLit(s), span))
            }
            TokenKind::InterpStart => self.parse_interp_str(span),
            TokenKind::CharLit(value, raw) => {
                self.advance();
                Some(
                    self.module
                        .arena
                        .alloc_expr(Expr::CharLit(value, raw), span),
                )
            }
            TokenKind::KwTrue => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::BoolLit(true), span))
            }
            TokenKind::KwFalse => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::BoolLit(false), span))
            }
            TokenKind::KwNone => {
                self.advance();
                Some(self.module.arena.alloc_expr(Expr::NoneLit, span))
            }
            TokenKind::KwOut => {
                self.advance();
                self.expect(&TokenKind::KwVar, "`var` after `out`");
                let (name, _) = self.expect_ident("out variable")?;
                let sym = self.module.arena.text.intern(&name);
                Some(self.module.arena.alloc_expr(Expr::OutVar(sym), span))
            }
            TokenKind::KwMove => {
                self.advance();
                let inner = self.parse_expr(13)?;
                let inner_span = self.module.arena.expr_span(inner);
                let combined = Span::new(span.start, inner_span.end, span.line, span.col);
                Some(self.module.arena.alloc_expr(Expr::Move(inner), combined))
            }
            TokenKind::KwOk => {
                self.advance();
                let bare_ok = matches!(
                    self.peek(),
                    TokenKind::Semi | TokenKind::RParen | TokenKind::Comma
                ) || (self.in_contract_expr
                    && matches!(
                        self.peek(),
                        TokenKind::FatArrow
                            | TokenKind::AmpAmp
                            | TokenKind::PipePipe
                            | TokenKind::EqEq
                            | TokenKind::BangEq
                    ));
                let val = if bare_ok { None } else { self.parse_expr(0) };
                Some(self.module.arena.alloc_expr(Expr::OkVal(val), span))
            }
            TokenKind::KwErr => {
                self.advance();
                let val = self.parse_expr(0)?;
                Some(self.module.arena.alloc_expr(Expr::ErrVal(val), span))
            }
            TokenKind::KwSwitch => self.parse_switch_expr(span),
            TokenKind::KwQuery => self.parse_query_expr(span),
            TokenKind::LBrace
                if matches!(self.peek_at(1), TokenKind::RBrace | TokenKind::DotDot)
                    || (matches!(self.peek_at(1), TokenKind::Ident(_))
                        && matches!(self.peek_at(2), TokenKind::Eq)) =>
            {
                self.parse_struct_lit_body(None, Vec::new(), span)
            }
            TokenKind::Ident(name) => {
                self.advance();
                let sym = self.module.arena.text.intern(&name);
                // Single-parameter lambda shorthand: `x => expr` or `x => { ... }`
                if !self.in_contract_expr && self.eat(&TokenKind::FatArrow) {
                    let body = self.parse_lambda_body()?;
                    return Some(self.module.arena.alloc_expr(
                        Expr::Lambda {
                            params: vec![LambdaParam {
                                ty: None,
                                name: sym,
                                span,
                            }],
                            body,
                        },
                        span,
                    ));
                }
                // Check for qualified struct literal or qualified generic instantiation:
                // `Mod.Vec2 { X = 1, Y = 2 }`, `Mod.Pair<u32, i32> { ... }`,
                // `Mod.Ring<u32, 16>.Init()`, or `Mod.Swap<u32, i32>(p)`
                if matches!(self.peek(), TokenKind::Dot) {
                    let mut off = 0usize;
                    let mut last_seg = "";
                    while matches!(self.peek_at(off), TokenKind::Dot) {
                        if let TokenKind::Ident(seg) = self.peek_at(off + 1) {
                            last_seg = seg.as_str();
                            off += 2;
                        } else {
                            break;
                        }
                    }
                    let is_num_conv = matches!(
                        last_seg,
                        "ClampTo" | "TryTo" | "ProvenTo" | "WrapTo" | "SaturateTo"
                    );
                    if off > 0 {
                        let qual_struct_lit = matches!(self.peek_at(off), TokenKind::LBrace)
                            && (matches!(
                                self.peek_at(off + 1),
                                TokenKind::RBrace | TokenKind::DotDot
                            ) || (matches!(self.peek_at(off + 1), TokenKind::Ident(_))
                                && matches!(self.peek_at(off + 2), TokenKind::Eq)));
                        let qual_generic = if is_num_conv {
                            None
                        } else {
                            self.scan_generic_args_end(off).and_then(|after_args| {
                                let is_sl = matches!(self.peek_at(after_args), TokenKind::LBrace)
                                    && (matches!(
                                        self.peek_at(after_args + 1),
                                        TokenKind::RBrace | TokenKind::DotDot
                                    ) || (matches!(
                                        self.peek_at(after_args + 1),
                                        TokenKind::Ident(_)
                                    ) && matches!(
                                        self.peek_at(after_args + 2),
                                        TokenKind::Eq
                                    )));
                                let is_cm = matches!(self.peek_at(after_args), TokenKind::LParen)
                                    || (matches!(self.peek_at(after_args), TokenKind::Dot)
                                        && matches!(
                                            self.peek_at(after_args + 1),
                                            TokenKind::Ident(_)
                                        ));
                                if is_sl {
                                    Some(true)
                                } else if is_cm {
                                    Some(false)
                                } else {
                                    None
                                }
                            })
                        };
                        if qual_struct_lit || qual_generic.is_some() {
                            let mut qual = name.clone();
                            for _ in 0..(off / 2) {
                                self.advance(); // `.`
                                if let TokenKind::Ident(seg) = self.advance().kind {
                                    qual.push('.');
                                    qual.push_str(&seg);
                                }
                            }
                            let qsym = self.module.arena.text.intern(&qual);
                            if let Some(is_sl) = qual_generic {
                                let type_args = self.parse_generic_arg_list();
                                if is_sl {
                                    return self.parse_struct_lit_body(Some(qsym), type_args, span);
                                }
                                return Some(self.module.arena.alloc_expr(
                                    Expr::GenericInst {
                                        name: qsym,
                                        type_args,
                                    },
                                    span,
                                ));
                            }
                            return self.parse_struct_lit_body(Some(qsym), Vec::new(), span);
                        }
                    }
                }
                // Check for explicit generic instantiation:
                // `Pair<u32, i32> { ... }`, `Ring<u32, 16>.Init()`, or `Swap<u32, i32>(p)`
                if let Some(after_args) = self.scan_generic_args_end(0) {
                    let is_struct_lit = matches!(self.peek_at(after_args), TokenKind::LBrace)
                        && (matches!(
                            self.peek_at(after_args + 1),
                            TokenKind::RBrace | TokenKind::DotDot
                        ) || (matches!(self.peek_at(after_args + 1), TokenKind::Ident(_))
                            && matches!(self.peek_at(after_args + 2), TokenKind::Eq)));
                    let is_call_or_member = matches!(self.peek_at(after_args), TokenKind::LParen)
                        || (matches!(self.peek_at(after_args), TokenKind::Dot)
                            && matches!(self.peek_at(after_args + 1), TokenKind::Ident(_)));
                    if is_struct_lit {
                        let type_args = self.parse_generic_arg_list();
                        return self.parse_struct_lit_body(Some(sym), type_args, span);
                    }
                    if is_call_or_member {
                        let type_args = self.parse_generic_arg_list();
                        return Some(self.module.arena.alloc_expr(
                            Expr::GenericInst {
                                name: sym,
                                type_args,
                            },
                            span,
                        ));
                    }
                }
                // LL(3) check for struct literal: `TypeName { Field = expr, ... }` or `TypeName { .. }`
                if matches!(self.peek(), TokenKind::LBrace)
                    && (matches!(self.peek_at(1), TokenKind::RBrace | TokenKind::DotDot)
                        || (matches!(self.peek_at(1), TokenKind::Ident(_))
                            && matches!(self.peek_at(2), TokenKind::Eq)))
                {
                    return self.parse_struct_lit_body(Some(sym), Vec::new(), span);
                }
                Some(self.module.arena.alloc_expr(Expr::Ident(sym), span))
            }
            TokenKind::Minus => {
                self.advance();
                let rhs = self.parse_expr(13)?;
                Some(self.module.arena.alloc_expr(
                    Expr::Unary {
                        op: UnaryOp::Neg,
                        rhs,
                    },
                    span,
                ))
            }
            TokenKind::Bang => {
                self.advance();
                let rhs = self.parse_expr(13)?;
                Some(self.module.arena.alloc_expr(
                    Expr::Unary {
                        op: UnaryOp::Not,
                        rhs,
                    },
                    span,
                ))
            }
            TokenKind::LParen => {
                if !self.in_contract_expr && self.looks_like_lambda_params() {
                    return self.parse_lambda_expr(span);
                }
                self.advance();
                let inner = self.parse_expr(0)?;
                self.expect(&TokenKind::RParen, "`)` closing grouped expression");
                Some(self.module.arena.alloc_expr(Expr::Grouped(inner), span))
            }
            other => {
                self.diags.error(
                    "DK-E140",
                    "parse",
                    format!("expected expression, found {:?}", other),
                    span,
                );
                None
            }
        }
    }

    fn looks_like_lambda_params(&self) -> bool {
        if !matches!(self.peek(), TokenKind::LParen) {
            return false;
        }
        let mut depth: u32 = 1;
        let mut off = 1usize;
        let limit = 128usize;
        while depth > 0 {
            if off >= limit {
                return false;
            }
            match self.peek_at(off) {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => depth -= 1,
                TokenKind::Eof | TokenKind::Semi | TokenKind::LBrace => return false,
                _ => {}
            }
            off += 1;
        }
        matches!(self.peek_at(off), TokenKind::FatArrow)
    }

    fn parse_lambda_body(&mut self) -> Option<LambdaBody> {
        if matches!(self.peek(), TokenKind::LBrace) {
            Some(LambdaBody::Block(self.parse_block()))
        } else {
            Some(LambdaBody::Expr(self.parse_expr(0)?))
        }
    }

    fn parse_lambda_expr(&mut self, span: Span) -> Option<ExprId> {
        self.advance(); // `(`
        let mut params = Vec::new();
        while !matches!(self.peek(), TokenKind::RParen | TokenKind::Eof) {
            let p_span = self.peek_span();
            let (ty, name) = if matches!(self.peek(), TokenKind::Ident(_))
                && matches!(self.peek_at(1), TokenKind::Comma | TokenKind::RParen)
            {
                let (n, _) = self.expect_ident("lambda parameter")?;
                (None, n)
            } else {
                let pty = self.parse_type()?;
                let (n, _) = self.expect_ident("lambda parameter")?;
                (Some(pty), n)
            };
            let sym = self.module.arena.text.intern(&name);
            params.push(LambdaParam {
                ty,
                name: sym,
                span: p_span,
            });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)` closing lambda parameters");
        self.expect(&TokenKind::FatArrow, "`=>` in lambda expression");
        let body = self.parse_lambda_body()?;
        Some(
            self.module
                .arena
                .alloc_expr(Expr::Lambda { params, body }, span),
        )
    }

    fn parse_interp_str(&mut self, span: Span) -> Option<ExprId> {
        self.advance(); // `InterpStart`
        let mut parts = Vec::new();
        while !matches!(self.peek(), TokenKind::InterpEnd | TokenKind::Eof) {
            match self.peek().clone() {
                TokenKind::InterpText(s) => {
                    self.advance();
                    parts.push(InterpPart::Literal(s));
                }
                TokenKind::InterpExprStart => {
                    self.advance();
                    if let Some(expr) = self.parse_expr(0) {
                        parts.push(InterpPart::Expr(expr));
                    }
                    self.expect(
                        &TokenKind::InterpExprEnd,
                        "`}` closing interpolation expression",
                    );
                }
                _ => {
                    let bad = self.advance();
                    self.diags.error(
                        "DK-E140",
                        "parse",
                        format!(
                            "unexpected token {:?} inside interpolated string literal",
                            bad.kind
                        ),
                        bad.span,
                    );
                    break;
                }
            }
        }
        let end_span = self.peek_span();
        self.expect(&TokenKind::InterpEnd, "closing `\"` of interpolated string");
        Some(self.module.arena.alloc_expr(
            Expr::InterpStr(parts),
            Span::new(span.start, end_span.end, span.line, span.col),
        ))
    }

    fn parse_query_expr(&mut self, span: Span) -> Option<ExprId> {
        self.advance(); // `query`
        self.expect(&TokenKind::LParen, "`(` after query");
        let source = self.parse_expr(0)?;
        self.expect(&TokenKind::RParen, "`)` after query source");
        let mut stages = Vec::new();
        while self.eat(&TokenKind::PipeGt) {
            let stage_span = self.peek_span();
            let op = match self.advance().kind {
                TokenKind::KwWhere => "where".to_string(),
                TokenKind::Ident(s) => s,
                other => {
                    self.diags.error(
                        "DK-E141",
                        "parse",
                        format!("expected query stage name after `|>`, found {:?}", other),
                        stage_span,
                    );
                    break;
                }
            };
            self.expect(&TokenKind::LParen, "`(` after query stage");
            if self.eat(&TokenKind::RParen) {
                if !matches!(op.as_str(), "count" | "any") {
                    self.diags.error(
                        "DK-E141",
                        "parse",
                        format!(
                            "query stage `{}` requires a predicate or projection argument",
                            op
                        ),
                        stage_span,
                    );
                }
                let lambda_param = self.module.arena.text.intern("_");
                let lambda_body = self
                    .module
                    .arena
                    .alloc_expr(Expr::BoolLit(true), stage_span);
                stages.push(QueryStage {
                    op,
                    rhs_region: None,
                    lambda_param,
                    second_param: None,
                    lambda_body,
                    is_zero_arg: true,
                    span: stage_span,
                });
                continue;
            }
            let rhs_region = if matches!(op.as_str(), "join" | "semi_join") {
                let rhs = self.parse_expr(0)?;
                self.expect(
                    &TokenKind::Comma,
                    "`,` after join target region in query stage",
                );
                Some(rhs)
            } else {
                None
            };
            let (lambda_param, second_param) = if matches!(self.peek(), TokenKind::LParen)
                && matches!(self.peek_at(1), TokenKind::Ident(_))
                && matches!(self.peek_at(2), TokenKind::Comma)
            {
                self.advance(); // `(`
                let (p1_name, _) = self.expect_ident("first query lambda parameter")?;
                self.expect(
                    &TokenKind::Comma,
                    "`,` between query tuple lambda parameters",
                );
                let (p2_name, _) = self.expect_ident("second query lambda parameter")?;
                self.expect(
                    &TokenKind::RParen,
                    "`)` closing query tuple lambda parameters",
                );
                (
                    self.module.arena.text.intern(&p1_name),
                    Some(self.module.arena.text.intern(&p2_name)),
                )
            } else {
                let (param_name, _) = self.expect_ident("query lambda parameter")?;
                (self.module.arena.text.intern(&param_name), None)
            };
            self.expect(&TokenKind::FatArrow, "`=>` in query lambda");
            let lambda_body = self.parse_expr(0)?;
            self.expect(&TokenKind::RParen, "`)` closing query stage");
            stages.push(QueryStage {
                op,
                rhs_region,
                lambda_param,
                second_param,
                lambda_body,
                is_zero_arg: false,
                span: stage_span,
            });
        }
        Some(
            self.module
                .arena
                .alloc_expr(Expr::Query { source, stages }, span),
        )
    }

    fn peek_binary_op(&self) -> Option<(BinaryOp, u8)> {
        match self.peek() {
            TokenKind::FatArrow if self.in_contract_expr => Some((BinaryOp::Implies, 1)),
            TokenKind::QuestionQuestion => Some((BinaryOp::Coalesce, 2)),
            TokenKind::PipePipe => Some((BinaryOp::Or, 3)),
            TokenKind::AmpAmp => Some((BinaryOp::And, 4)),
            TokenKind::Pipe => Some((BinaryOp::BitOr, 5)),
            TokenKind::Caret => Some((BinaryOp::BitXor, 6)),
            TokenKind::Amp => Some((BinaryOp::BitAnd, 7)),
            TokenKind::EqEq => Some((BinaryOp::Eq, 8)),
            TokenKind::BangEq => Some((BinaryOp::Ne, 8)),
            TokenKind::LAngle if matches!(self.peek_at(1), TokenKind::LAngle) => {
                Some((BinaryOp::Shl, 10))
            }
            TokenKind::RAngle if matches!(self.peek_at(1), TokenKind::RAngle) => {
                Some((BinaryOp::Shr, 10))
            }
            TokenKind::LAngle => Some((BinaryOp::Lt, 9)),
            TokenKind::Le => Some((BinaryOp::Le, 9)),
            TokenKind::RAngle => Some((BinaryOp::Gt, 9)),
            TokenKind::Ge => Some((BinaryOp::Ge, 9)),
            TokenKind::Plus => Some((BinaryOp::Add, 11)),
            TokenKind::Minus => Some((BinaryOp::Sub, 11)),
            TokenKind::PlusWrap => Some((BinaryOp::AddWrap, 11)),
            TokenKind::MinusWrap => Some((BinaryOp::SubWrap, 11)),
            TokenKind::PlusSat => Some((BinaryOp::AddSat, 11)),
            TokenKind::MinusSat => Some((BinaryOp::SubSat, 11)),
            TokenKind::Star => Some((BinaryOp::Mul, 12)),
            TokenKind::Slash => Some((BinaryOp::Div, 12)),
            TokenKind::Percent => Some((BinaryOp::Rem, 12)),
            TokenKind::StarWrap => Some((BinaryOp::MulWrap, 12)),
            TokenKind::StarSat => Some((BinaryOp::MulSat, 12)),
            _ => None,
        }
    }

    fn check_partial_precedence(
        &mut self,
        parent_op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        span: Span,
    ) {
        let parent_fam = op_family(parent_op);
        for child_id in [lhs, rhs] {
            if let Expr::Binary { op: child_op, .. } = *self.module.arena.expr(child_id) {
                let child_fam = op_family(child_op);
                let ambiguous = matches!(
                    (parent_fam, child_fam),
                    (OpFamily::Bitwise, OpFamily::Compare | OpFamily::Arith)
                        | (OpFamily::Compare | OpFamily::Arith, OpFamily::Bitwise)
                        | (OpFamily::LogAnd, OpFamily::LogOr)
                        | (OpFamily::LogOr, OpFamily::LogAnd)
                );
                if ambiguous {
                    self.diags.error(
                        "DK-E145",
                        "precedence",
                        "explicit parentheses `(...)` are required when mixing bitwise/arithmetic/comparison operators or `&&`/`||` (BODMAS + partial precedence)",
                        span,
                    );
                }
            }
        }
    }

    fn sync_to_semi_or_brace(&mut self) {
        while !self.is_eof() {
            match self.peek() {
                TokenKind::Semi => {
                    self.advance();
                    break;
                }
                TokenKind::RBrace => break,
                _ => {
                    self.advance();
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpFamily {
    Arith,
    Bitwise,
    Compare,
    LogAnd,
    LogOr,
    Coalesce,
    Implies,
}

fn op_family(op: BinaryOp) -> OpFamily {
    match op {
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Div
        | BinaryOp::Rem
        | BinaryOp::AddWrap
        | BinaryOp::SubWrap
        | BinaryOp::MulWrap
        | BinaryOp::AddSat
        | BinaryOp::SubSat
        | BinaryOp::MulSat
        | BinaryOp::Shl
        | BinaryOp::Shr => OpFamily::Arith,
        BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor => OpFamily::Bitwise,
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            OpFamily::Compare
        }
        BinaryOp::And => OpFamily::LogAnd,
        BinaryOp::Or => OpFamily::LogOr,
        BinaryOp::Coalesce => OpFamily::Coalesce,
        BinaryOp::Implies => OpFamily::Implies,
    }
}

fn is_numeric_conversion(method: &str) -> bool {
    matches!(method, "ClampTo" | "TryTo" | "ProvenTo")
}

fn token_to_source(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Ident(s) | TokenKind::IntLit(s) | TokenKind::FloatLit(s) => s.clone(),
        TokenKind::StrLit(s) => format!("\"{}\"", s),
        TokenKind::InterpStart => "$\"".to_string(),
        TokenKind::InterpText(s) => s.clone(),
        TokenKind::InterpExprStart => "{".to_string(),
        TokenKind::InterpExprEnd => "}".to_string(),
        TokenKind::InterpEnd => "\"".to_string(),
        TokenKind::CharLit(_, raw) => raw.clone(),
        TokenKind::KwNamespace => "namespace".to_string(),
        TokenKind::KwUsing => "using".to_string(),
        TokenKind::KwAs => "as".to_string(),
        TokenKind::KwPub => "pub".to_string(),
        TokenKind::KwType => "type".to_string(),
        TokenKind::KwUnit => "unit".to_string(),
        TokenKind::KwSpace => "space".to_string(),
        TokenKind::KwLattice => "lattice".to_string(),
        TokenKind::KwEnvironment => "environment".to_string(),
        TokenKind::KwEnum => "enum".to_string(),
        TokenKind::KwStruct => "struct".to_string(),
        TokenKind::KwWire => "wire".to_string(),
        TokenKind::KwMmio => "mmio".to_string(),
        TokenKind::KwAt => "at".to_string(),
        TokenKind::KwColumns => "columns".to_string(),
        TokenKind::KwInterface => "interface".to_string(),
        TokenKind::KwImplement => "implement".to_string(),
        TokenKind::KwFor => "for".to_string(),
        TokenKind::KwRegion => "region".to_string(),
        TokenKind::KwVariant => "variant".to_string(),
        TokenKind::KwCase => "case".to_string(),
        TokenKind::KwInclude => "include".to_string(),
        TokenKind::KwWhere => "where".to_string(),
        TokenKind::KwHas => "has".to_string(),
        TokenKind::KwReads => "reads".to_string(),
        TokenKind::KwWrites => "writes".to_string(),
        TokenKind::KwMutatesLayout => "mutates_layout".to_string(),
        TokenKind::KwRequires => "requires".to_string(),
        TokenKind::KwEnsures => "ensures".to_string(),
        TokenKind::KwInvariant => "invariant".to_string(),
        TokenKind::KwPipeline => "pipeline".to_string(),
        TokenKind::KwSchedule => "schedule".to_string(),
        TokenKind::KwSlot => "slot".to_string(),
        TokenKind::KwProtocol => "protocol".to_string(),
        TokenKind::KwState => "state".to_string(),
        TokenKind::KwOn => "on".to_string(),
        TokenKind::KwParallel => "parallel".to_string(),
        TokenKind::KwForeach => "foreach".to_string(),
        TokenKind::KwIn => "in".to_string(),
        TokenKind::KwRef => "ref".to_string(),
        TokenKind::KwOut => "out".to_string(),
        TokenKind::KwMove => "move".to_string(),
        TokenKind::KwVar => "var".to_string(),
        TokenKind::KwIf => "if".to_string(),
        TokenKind::KwElse => "else".to_string(),
        TokenKind::KwSwitch => "switch".to_string(),
        TokenKind::KwDefault => "default".to_string(),
        TokenKind::KwWhile => "while".to_string(),
        TokenKind::KwDefer => "defer".to_string(),
        TokenKind::KwBreak => "break".to_string(),
        TokenKind::KwContinue => "continue".to_string(),
        TokenKind::KwIs => "is".to_string(),
        TokenKind::KwSome => "some".to_string(),
        TokenKind::KwReturn => "return".to_string(),
        TokenKind::KwOk => "ok".to_string(),
        TokenKind::KwErr => "err".to_string(),
        TokenKind::KwTodo => "todo".to_string(),
        TokenKind::KwQuery => "query".to_string(),
        TokenKind::KwClaim => "claim".to_string(),
        TokenKind::KwVerify => "verify".to_string(),
        TokenKind::KwTrue => "true".to_string(),
        TokenKind::KwFalse => "false".to_string(),
        TokenKind::KwNone => "none".to_string(),
        TokenKind::KwConst => "const".to_string(),
        TokenKind::KwGhost => "ghost".to_string(),
        TokenKind::KwComptime => "comptime".to_string(),
        TokenKind::KwAsync => "async".to_string(),
        TokenKind::KwExtern => "extern".to_string(),
        TokenKind::LParen => "(".to_string(),
        TokenKind::RParen => ")".to_string(),
        TokenKind::LBrace => "{".to_string(),
        TokenKind::RBrace => "}".to_string(),
        TokenKind::LBracket => "[".to_string(),
        TokenKind::RBracket => "]".to_string(),
        TokenKind::LAngle => "<".to_string(),
        TokenKind::RAngle => ">".to_string(),
        TokenKind::Semi => ";".to_string(),
        TokenKind::Colon => ":".to_string(),
        TokenKind::ColonColon => "::".to_string(),
        TokenKind::Comma => ",".to_string(),
        TokenKind::Dot => ".".to_string(),
        TokenKind::DotDot => "..".to_string(),
        TokenKind::Eq => "=".to_string(),
        TokenKind::EqEq => "==".to_string(),
        TokenKind::BangEq => "!=".to_string(),
        TokenKind::Le => "<=".to_string(),
        TokenKind::Ge => ">=".to_string(),
        TokenKind::Plus => "+".to_string(),
        TokenKind::Minus => "-".to_string(),
        TokenKind::Star => "*".to_string(),
        TokenKind::Slash => "/".to_string(),
        TokenKind::Percent => "%".to_string(),
        TokenKind::PlusWrap => "+%".to_string(),
        TokenKind::MinusWrap => "-%".to_string(),
        TokenKind::StarWrap => "*%".to_string(),
        TokenKind::PlusSat => "+|".to_string(),
        TokenKind::MinusSat => "-|".to_string(),
        TokenKind::StarSat => "*|".to_string(),
        TokenKind::PlusEq => "+=".to_string(),
        TokenKind::MinusEq => "-=".to_string(),
        TokenKind::StarEq => "*=".to_string(),
        TokenKind::SlashEq => "/=".to_string(),
        TokenKind::PipeGt => "|>".to_string(),
        TokenKind::FatArrow => "=>".to_string(),
        TokenKind::ThinArrow => "->".to_string(),
        TokenKind::Question => "?".to_string(),
        TokenKind::QuestionDot => "?.".to_string(),
        TokenKind::QuestionQuestion => "??".to_string(),
        TokenKind::Bang => "!".to_string(),
        TokenKind::Amp => "&".to_string(),
        TokenKind::AmpAmp => "&&".to_string(),
        TokenKind::Pipe => "|".to_string(),
        TokenKind::PipePipe => "||".to_string(),
        TokenKind::Caret => "^".to_string(),
        TokenKind::Tilde => "~".to_string(),
        TokenKind::Eof => String::new(),
    }
}

fn join_token_fragments(parts: &[String]) -> String {
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            let prev = parts[i - 1].as_str();
            let curr = part.as_str();
            let prev_is_ident = prev
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            let tight = prev == "."
                || curr == "."
                || prev == "("
                || curr == ")"
                || (curr == "(" && prev_is_ident)
                || prev == "["
                || curr == "]"
                || curr == ","
                || prev == "<"
                || curr == "?"
                || prev == "!"
                || prev == "~"
                || prev == "::"
                || curr == "::";
            if !tight {
                out.push(' ');
            }
        }
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_telemetry_module_cleanly() {
        let src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true, MaxStackBytes = 2048)]
namespace Aerospace.Telemetry;

unit m;
unit s;
unit mps = m / s;

columns VerticalKinematics
{
    [Align(64)] f32<m> Altitude;
    [Align(64)] f32<mps> ClimbRate;
}

[Static, Tmr, Scrub(50.ms)]
region Drones[4_096]
{
    include VerticalKinematics;
    u32 StatusWord;
}

[Vectorize]
void StepKinematics<P>(P craft, f32<s> dt) where P : has VerticalKinematics
{
    parallel foreach (var e in craft)
    {
        e.Altitude += e.ClimbRate * dt;
    }
}

f32<m> MaxArmedAltitude(in Drones d)
{
    return query(d)
        |> where(e => e.StatusWord[12])
        |> max(e => e.Altitude)
        ?? 0.0f<m>;
}

claim "TEL-01: Telemetry step meets strict determinism"
{
    verify policy(Aerospace.Telemetry, Deterministic && NoDynamicGrowth);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics: {}",
            diags.to_human("telemetry.dk")
        );
        assert_eq!(module.namespace, "Aerospace.Telemetry");
        assert_eq!(module.units.len(), 3);
        assert_eq!(module.columns.len(), 1);
        assert_eq!(module.regions.len(), 1);
        assert_eq!(module.regions[0].capacity, 4096);
        assert_eq!(module.functions.len(), 2);
        assert_eq!(module.claims.len(), 1);
    }

    #[test]
    fn parses_enum_struct_results_and_loops() {
        let src = r#"
namespace Ledger.Core;

enum TxErr : u8 { InvalidAccount = 1, InsufficientFunds, Overflow }
struct TxReceipt { u64 Amount; u64 NewBalance; }
region Accounts[128] { u64 Balance; }

TxReceipt ! TxErr Transfer(Accounts a, Id<Accounts> from, Id<Accounts> to, u64 amt)
{
    if (!a.TryGet(from, out var src)) { return err TxErr.InvalidAccount; }
    if (!a.TryGet(to, out var dst)) { return err TxErr.InvalidAccount; }
    if (src.Balance < amt) { return err TxErr.InsufficientFunds; }
    src.Balance -= amt;
    dst.Balance += amt;
    return ok TxReceipt { Amount = amt, NewBalance = dst.Balance };
}

i32 Main()
{
    using var a = Accounts.Init();
    var x = a.Spawn();
    var y = a.Spawn();
    for (u32 i = 0; i < 3; i += 1)
    {
        if (Transfer(a, x, y, 10) is err var e) { break; }
    }
    a.Destroy(x);
    return 0;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics: {}",
            diags.to_human("ledger.dk")
        );
        assert_eq!(module.enums.len(), 1);
        assert_eq!(module.enums[0].variants.len(), 3);
        assert_eq!(module.structs.len(), 1);
        assert_eq!(module.functions.len(), 2);
    }

    #[test]
    fn intercepts_foreign_idioms() {
        let src = r#"
namespace Test.Traps;
class Bad {}
void Run() { var p = malloc(64); var q = new Foo(); }
"#;
        let mut diags = DiagnosticBag::new();
        let _ = parse_module(src, &mut diags);
        assert!(diags.items().iter().any(|d| d.code == "DK-T003"));
        assert!(diags.items().iter().any(|d| d.code == "DK-T001"));
        assert!(diags
            .items()
            .iter()
            .any(|d| d.code == "DK-T001" && d.message.contains("`new`")));
        let json = diags.to_json("traps.dk");
        assert!(json.contains("\"DK-T003\""));
        assert!(json.contains("\"FAILED\""));
    }

    #[test]
    fn parses_interface_implement_parallel_and_pipeline_and_intercepts_rust_trait() {
        let src = r#"
namespace Sim.Test;

interface Resettable { u32 Reset() ensures(result >= 0); }
region Drones[64] { f32 PosX; f32 TempC; }

implement Resettable for Drones
{
    u32 Reset() { return 0; }
}

void StepA(Drones d) { foreach (var e in d) { e.PosX += 1.0f; } }
void StepB(Drones d) { foreach (var e in d) { e.TempC -= 1.0f; } }

void RunPar(Drones d)
{
    parallel
    {
        StepA(d);
        StepB(d);
    }
}

pipeline Tick(Drones d)
{
    StepA(d);
    StepB(d);
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics: {}",
            diags.to_human("sim.dk")
        );
        assert_eq!(module.interfaces.len(), 1);
        assert_eq!(module.implements.len(), 1);
        assert_eq!(module.pipelines.len(), 1);

        let mut rust_diags = DiagnosticBag::new();
        let _ = parse_module(
            "namespace Bad.Rust; trait Foo {} impl Foo for Bar {}",
            &mut rust_diags,
        );
        assert!(rust_diags.items().iter().any(|d| d.code == "DK-T009"));
        assert!(rust_diags.items().iter().any(|d| d.code == "DK-T010"));
    }

    #[test]
    fn enforces_mandatory_braces_and_partial_precedence() {
        let braceless = "namespace Test.Fmt; void F(bool x) { if (x) return; }";
        let mut d1 = DiagnosticBag::new();
        let _ = parse_module(braceless, &mut d1);
        assert!(d1.items().iter().any(|d| d.code == "DK-E131"));

        let bad_bit = "namespace Test.Prec; bool F(u32 flags) { return flags & 1 == 0; }";
        let mut d2 = DiagnosticBag::new();
        let _ = parse_module(bad_bit, &mut d2);
        assert!(d2.items().iter().any(|d| d.code == "DK-E145"));

        let bad_logic =
            "namespace Test.Prec; bool F(bool a, bool b, bool c) { return a && b || c; }";
        let mut d3 = DiagnosticBag::new();
        let _ = parse_module(bad_logic, &mut d3);
        assert!(d3.items().iter().any(|d| d.code == "DK-E145"));

        let good_grouped = r#"
namespace Test.Prec;
bool F(u32 flags, bool a, bool b, bool c) {
    if ((flags & 1) == 0) {
        return (a && b) || c;
    }
    return false;
}
"#;
        let mut d4 = DiagnosticBag::new();
        let _ = parse_module(good_grouped, &mut d4);
        assert!(!d4.has_errors(), "{}", d4.to_human("good.dk"));
    }

    #[test]
    fn parses_numeric_conversions_without_stealing_comparisons() {
        let src = r#"
namespace Test.Conversions;
bool IsBelow(u64 value, u64 limit) { return value < limit; }
u16 Clamp(u64 value) { return value.ClampTo<u16>(); }
u16? Try(u64 value) { return value.TryTo<u16>(); }
u64 Proven(u32 value) { return value.ProvenTo<u64>(); }
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("conversions.dk"));

        let clamp = module.functions.iter().find(|f| f.name == "Clamp").unwrap();
        let FnBody::Block(stmts) = &clamp.body else {
            panic!("expected Clamp body");
        };
        let Stmt::Return(Some(expr)) = module.arena.stmt(stmts[0]) else {
            panic!("expected returned conversion");
        };
        let Expr::NumericConversion {
            receiver,
            method,
            target,
        } = module.arena.expr(*expr)
        else {
            panic!("expected NumericConversion");
        };
        assert_eq!(module.arena.text.resolve(*method), "ClampTo");
        assert_eq!(module.arena.text.resolve(*target), "u16");
        assert!(matches!(module.arena.expr(*receiver), Expr::Ident(_)));
        assert!(module.arena.expr_span(*expr).end > module.arena.expr_span(*receiver).end);

        for (fn_name, method_name, target_name) in
            [("Try", "TryTo", "u16"), ("Proven", "ProvenTo", "u64")]
        {
            let function = module.functions.iter().find(|f| f.name == fn_name).unwrap();
            let FnBody::Block(stmts) = &function.body else {
                panic!("expected {fn_name} body");
            };
            let Stmt::Return(Some(expr)) = module.arena.stmt(stmts[0]) else {
                panic!("expected returned conversion");
            };
            let Expr::NumericConversion { method, target, .. } = module.arena.expr(*expr) else {
                panic!("expected NumericConversion");
            };
            assert_eq!(module.arena.text.resolve(*method), method_name);
            assert_eq!(module.arena.text.resolve(*target), target_name);
        }

        let comparison = module
            .functions
            .iter()
            .find(|f| f.name == "IsBelow")
            .unwrap();
        let FnBody::Block(stmts) = &comparison.body else {
            panic!("expected IsBelow body");
        };
        let Stmt::Return(Some(expr)) = module.arena.stmt(stmts[0]) else {
            panic!("expected comparison return");
        };
        assert!(matches!(
            module.arena.expr(*expr),
            Expr::Binary {
                op: BinaryOp::Lt,
                ..
            }
        ));
    }

    #[test]
    fn parses_variant_region_and_switch_statement() {
        let src = r#"
namespace Ast.Variant;

[Static]
variant region Exprs[1_024] {
    u32 Line;
    case Literal {
        u64 Value;
    }
    case Add {
        Id<Exprs> Left;
        Id<Exprs> Right;
    }
}

u64 Eval(in Exprs exprs, Id<Exprs> id) {
    if (!exprs.TryGet(id, out var node)) {
        return 0;
    }
    switch (node.Tag) {
        case ExprsTag.Literal: {
            return node.Value;
        }
        case ExprsTag.Add: {
            return 1;
        }
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("variant.dk"));
        assert_eq!(module.regions.len(), 1);
        assert!(module.regions[0].is_variant);
        assert_eq!(module.regions[0].members.len(), 1);
        assert_eq!(module.regions[0].cases.len(), 2);
        assert_eq!(module.regions[0].cases[0].name, "Literal");
        assert_eq!(module.regions[0].cases[1].name, "Add");
    }

    #[test]
    fn reprints_contract_keywords_as_dekker_source() {
        let src = r#"
namespace Test.Contracts;
i32 Clamp(i32 x)
    requires(x is ok)
    ensures(result is some)
{
    return x;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("contracts.dk"));
        assert_eq!(module.functions.len(), 1);
        let requires = &module.functions[0].contracts[0].expr_text;
        let ensures = &module.functions[0].contracts[1].expr_text;
        assert_eq!(requires, "x is ok");
        assert_eq!(ensures, "result is some");
        assert!(!requires.contains("KwIs"));
        assert!(!ensures.contains("Kw"));
    }

    #[test]
    fn parses_optional_and_error_typed_locals_and_none() {
        let src = r#"
namespace Test.Locals;
i32 ! Err F() { return ok 1; }
void Run()
{
    i32? maybe = 1;
    i32 ! Err got = F();
    var missing = none;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("locals.dk"));
        let run = module
            .functions
            .iter()
            .find(|f| f.name == "Run")
            .expect("Run");
        let FnBody::Block(stmts) = &run.body else {
            panic!("expected block body");
        };
        assert_eq!(stmts.len(), 3);
        match module.arena.stmt(stmts[0]) {
            Stmt::VarDecl {
                ty: Some(ty), name, ..
            } => {
                assert!(ty.optional);
                assert_eq!(ty.name, "i32");
                assert_eq!(module.arena.text.resolve(*name), "maybe");
            }
            other => panic!("expected optional typed local, got {:?}", other),
        }
        match module.arena.stmt(stmts[1]) {
            Stmt::VarDecl {
                ty: Some(ty), name, ..
            } => {
                assert_eq!(ty.name, "i32");
                let err = ty.error_ty.as_ref().expect("error type");
                assert_eq!(err.name, "Err");
                assert_eq!(module.arena.text.resolve(*name), "got");
            }
            other => panic!("expected error typed local, got {:?}", other),
        }
        match module.arena.stmt(stmts[2]) {
            Stmt::VarDecl { init, .. } => match module.arena.expr(*init) {
                Expr::NoneLit => {}
                other => panic!("expected none literal, got {:?}", other),
            },
            other => panic!("expected var missing = none, got {:?}", other),
        }
    }

    #[test]
    fn unbraced_loops_emit_dk_e131() {
        for src in [
            "namespace Test.Fmt; void F(bool x) { while (x) return; }",
            "namespace Test.Fmt; void F() { for (u32 i = 0; i < 1; i += 1) return; }",
            "namespace Test.Fmt; void F(Drones d) { foreach (var e in d) return; }",
        ] {
            let mut diags = DiagnosticBag::new();
            let _ = parse_module(src, &mut diags);
            assert!(
                diags.items().iter().any(|d| d.code == "DK-E131"),
                "expected DK-E131 for `{}`, got {}",
                src,
                diags.to_human("loop.dk")
            );
            assert!(
                !diags.items().iter().any(|d| d.code == "DK-E100"),
                "unbraced loop should not fall through to DK-E100: {}",
                diags.to_human("loop.dk")
            );
        }
    }

    #[test]
    fn parses_constants_comptime_branches_characters_and_shift_operators() {
        let src = r#"
namespace Test.Comptime;
const u32 CAPACITY = 1 << 4;
region Items[CAPACITY] { u32 Value; }

u32 Compute()
{
    const u32 Local = 1 + 2 << 3;
    var ch = 'x';
    comptime if (true)
    {
        return Local >> 1;
    }
    else
    {
        return ch;
    }
}
u32 Nested(Outer<Inner<u32>> item) { return 1 << 2; }
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(!diags.has_errors(), "{}", diags.to_human("comptime.dk"));
        assert_eq!(module.consts.len(), 1);
        assert_eq!(module.consts[0].name, "CAPACITY");
        assert_eq!(
            module.regions[0].capacity_const.as_deref(),
            Some("CAPACITY")
        );
        let Expr::Binary {
            op: BinaryOp::Shl,
            lhs,
            rhs,
        } = module.arena.expr(module.consts[0].init)
        else {
            panic!("expected module constant shift");
        };
        assert!(matches!(module.arena.expr(*lhs), Expr::IntLit(_)));
        assert!(matches!(module.arena.expr(*rhs), Expr::IntLit(_)));

        let function = &module.functions[0];
        let FnBody::Block(stmts) = &function.body else {
            panic!("expected block body");
        };
        assert!(matches!(
            module.arena.stmt(stmts[0]),
            Stmt::VarDecl { ty: Some(_), .. }
        ));
        assert!(module.arena.const_stmts.contains(&stmts[0]));
        let Stmt::VarDecl { init, .. } = module.arena.stmt(stmts[1]) else {
            panic!("expected inferred character local");
        };
        assert!(matches!(
            module.arena.expr(*init),
            Expr::CharLit(b'x', raw) if raw == "'x'"
        ));
        let Stmt::If { then_body, .. } = module.arena.stmt(stmts[2]) else {
            panic!("expected comptime if using existing If node");
        };
        assert!(module.arena.comptime_if_stmts.contains(&stmts[2]));
        let Stmt::Return(Some(ret)) = module.arena.stmt(then_body[0]) else {
            panic!("expected shift expression return");
        };
        assert!(matches!(
            module.arena.expr(*ret),
            Expr::Binary {
                op: BinaryOp::Shr,
                ..
            }
        ));
        let nested = module
            .functions
            .iter()
            .find(|f| f.name == "Nested")
            .unwrap();
        assert_eq!(nested.params[0].ty.name, "Outer");
        assert!(nested.params[0]
            .ty
            .unit
            .as_deref()
            .is_some_and(|s| s.contains("Inner")));
        let FnBody::Block(nested_body) = &nested.body else {
            panic!("expected nested-generic body");
        };
        let Stmt::Return(Some(shift)) = module.arena.stmt(nested_body[0]) else {
            panic!("expected nested generic shift return");
        };
        assert!(matches!(
            module.arena.expr(*shift),
            Expr::Binary {
                op: BinaryOp::Shl,
                ..
            }
        ));
    }

    #[test]
    fn rejects_deeply_nested_expressions_types_and_blocks_without_stack_overflow() {
        // 1. Deeply nested parentheses: ((((...0...)))) (depth 512)
        let parens_src = format!(
            "namespace Test.Depth;\ni32 F() {{ return {}0{}; }}\n",
            "(".repeat(512),
            ")".repeat(512)
        );
        let mut parens_diags = DiagnosticBag::new();
        let _ = parse_module(&parens_src, &mut parens_diags);
        assert!(
            parens_diags.items().iter().any(
                |d| d.code == "DK-E140" && d.message.contains("maximum nesting depth exceeded")
            ),
            "expected DK-E140 depth error for nested parens, got:\n{}",
            parens_diags.to_human("parens.dk")
        );

        // 2. Deeply nested Result types: u32 ! u32 ! ... (depth 512)
        let mut result_ty = String::from("u32");
        for _ in 0..512 {
            result_ty.push_str(" ! u32");
        }
        let types_src = format!(
            "namespace Test.Depth;\n{} F() {{ return ok 0; }}\n",
            result_ty
        );
        let mut types_diags = DiagnosticBag::new();
        let _ = parse_module(&types_src, &mut types_diags);
        assert!(
            types_diags.items().iter().any(
                |d| d.code == "DK-E140" && d.message.contains("maximum nesting depth exceeded")
            ),
            "expected DK-E140 depth error for nested Result types, got:\n{}",
            types_diags.to_human("types.dk")
        );

        // 3. Deeply nested raw blocks: { { ... } } (depth 512)
        let raw_blocks_src = format!(
            "namespace Test.Depth;\nvoid F() {} {} \n",
            "{ ".repeat(512),
            "} ".repeat(512)
        );
        let mut raw_block_diags = DiagnosticBag::new();
        let _ = parse_module(&raw_blocks_src, &mut raw_block_diags);
        assert!(
            raw_block_diags.has_errors(),
            "expected parse error for deeply nested raw blocks"
        );

        // 4. Deeply nested valid control-flow blocks: if (true) { ... } (depth 512)
        let nested_if_src = format!(
            "namespace Test.Depth;\nvoid F() {{ {}return;{} }}\n",
            "if (true) { ".repeat(512),
            " }".repeat(512)
        );
        let mut if_diags = DiagnosticBag::new();
        let _ = parse_module(&nested_if_src, &mut if_diags);
        assert!(
            if_diags.items().iter().any(
                |d| d.code == "DK-E140" && d.message.contains("maximum nesting depth exceeded")
            ),
            "expected DK-E140 depth error for nested if blocks, got:\n{}",
            if_diags.to_human("nested_if.dk")
        );

        // 5. Deeply nested parallel blocks: parallel { parallel { ... } } (depth 512)
        let nested_par_src = format!(
            "namespace Test.Depth;\nvoid F() {{ {}return;{} }}\n",
            "parallel { ".repeat(512),
            " }".repeat(512)
        );
        let mut par_diags = DiagnosticBag::new();
        let _ = parse_module(&nested_par_src, &mut par_diags);
        assert!(
            par_diags.items().iter().any(
                |d| d.code == "DK-E140" && d.message.contains("maximum nesting depth exceeded")
            ),
            "expected DK-E140 depth error for nested parallel blocks, got:\n{}",
            par_diags.to_human("nested_par.dk")
        );

        // 6. Deeply nested else-if chain (depth 512)
        let mut elif_src =
            String::from("namespace Test.Depth;\nvoid F(bool x) { if (x) { return; }");
        for _ in 0..512 {
            elif_src.push_str(" else if (x) { return; }");
        }
        elif_src.push_str(" }\n");
        let mut elif_diags = DiagnosticBag::new();
        let _ = parse_module(&elif_src, &mut elif_diags);
        assert!(
            elif_diags.items().iter().any(
                |d| d.code == "DK-E140" && d.message.contains("maximum nesting depth exceeded")
            ),
            "expected DK-E140 depth error for nested else-if chain, got:\n{}",
            elif_diags.to_human("nested_elif.dk")
        );
    }

    #[test]
    fn script_entry_allows_optional_namespace_while_library_requires_it() {
        let mut script_diags = DiagnosticBag::new();
        let script = parse_module("void Main() { Print(\"hi\"); }\n", &mut script_diags);
        assert!(
            !script_diags.has_errors(),
            "script with Main should not require namespace:\n{}",
            script_diags.to_human("script.dk")
        );
        assert_eq!(script.namespace, "App");
        assert!(script.namespace_span.is_none());

        let mut lib_diags = DiagnosticBag::new();
        let _ = parse_module("void Helper() { return; }\n", &mut lib_diags);
        assert!(
            lib_diags.items().iter().any(|d| d.code == "DK-E103"),
            "library without Main must still require namespace:\n{}",
            lib_diags.to_human("lib.dk")
        );
    }

    #[test]
    fn parses_refinement_type_aliases_and_inline_refinements() {
        let src = r#"
namespace Math.Refined;

pub type NonZeroU64 = u64 where self != 0;
type Percent = u32 where self <= 100;

u32 where self < cap BoundedAdd(u32 cap, u32 where self < cap idx) {
    u32 where self > 0 step = 1;
    return idx;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics:\n{}",
            diags.to_human("refined.dk")
        );
        assert_eq!(module.type_aliases.len(), 2);
        assert!(module.type_aliases[0].is_pub);
        assert_eq!(module.type_aliases[0].name, "NonZeroU64");
        assert_eq!(module.type_aliases[0].base_ty.name, "u64");
        assert_eq!(
            module.type_aliases[0].base_ty.refinement.as_deref(),
            Some("self != 0")
        );
        assert_eq!(module.type_aliases[1].name, "Percent");
        assert_eq!(
            module.type_aliases[1].base_ty.refinement.as_deref(),
            Some("self <= 100")
        );

        assert_eq!(module.functions.len(), 1);
        let f = &module.functions[0];
        assert_eq!(f.ret_ty.name, "u32");
        assert_eq!(f.ret_ty.refinement.as_deref(), Some("self < cap"));
        assert_eq!(f.params.len(), 2);
        assert_eq!(f.params[1].name, "idx");
        assert_eq!(f.params[1].ty.refinement.as_deref(), Some("self < cap"));
        let FnBody::Block(stmts) = &f.body else {
            panic!("expected block body");
        };
        let Stmt::VarDecl { ty: Some(lty), .. } = module.arena.stmt(stmts[0]) else {
            panic!("expected typed local");
        };
        assert_eq!(lty.name, "u32");
        assert_eq!(lty.refinement.as_deref(), Some("self > 0"));
    }

    #[test]
    fn parses_protocol_declarations_and_owned_protocol_handles() {
        let src = r#"
namespace Net.Proto;

pub protocol SocketProto {
    [Initial]
    state Unbound {
        on Bind -> Bound;
        on Close -> Closed;
    }
    state Bound {
        on Connect -> Connected;
        on Close -> Closed;
    }
    state Connected {
        on Send -> Connected;
        on Close -> Closed;
    }
    [Terminal]
    state Closed;
}

region Sockets[64] {
    u16 Port;
}

[Transition(SocketProto.Bind)]
OwnedId<Sockets, SocketProto.Bound> Bind(
    Sockets s,
    move OwnedId<Sockets, SocketProto.Unbound> h,
    u16 port
) {
    return h;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics:\n{}",
            diags.to_human("proto.dk")
        );
        assert_eq!(module.protocols.len(), 1);
        let proto = &module.protocols[0];
        assert!(proto.is_pub);
        assert_eq!(proto.name, "SocketProto");
        assert_eq!(proto.states.len(), 4);
        assert_eq!(proto.states[0].transitions.len(), 2);
        assert_eq!(proto.states[3].name, "Closed");
        assert!(proto.states[3].transitions.is_empty());
        assert_eq!(
            module.functions[0].ret_ty.split_owned_protocol(),
            Some(("Sockets", "SocketProto", "Bound"))
        );
        assert_eq!(
            module.functions[0].params[1].ty.split_owned_protocol(),
            Some(("Sockets", "SocketProto", "Unbound"))
        );
    }

    #[test]
    fn parses_proven_id_region_index_optional_field_and_with_stmt() {
        let src = r#"
namespace Demo.P21;

[Monotonic]
region Nodes[16] {
    u64 Val;
}

u64 ReadFast(in Nodes n, ProvenId<Nodes> id) {
    return n[id].Val;
}

u64 ReadFallible(in Nodes n, Id<Nodes> id) {
    with (var e = n.Get(id)) {
        return e.Val;
    } else {
        return n.Get(id)?.Val ?? 0;
    }
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics:\n{}",
            diags.to_human("p21.dk")
        );
        assert_eq!(module.functions.len(), 2);
        assert_eq!(module.functions[0].params[1].ty.name, "ProvenId");
        assert_eq!(
            module.functions[0].params[1].ty.unit.as_deref(),
            Some("Nodes")
        );
    }

    #[test]
    fn parses_p29_reduce_channel_interface_effects_multiquery_and_lattice() {
        let src = r#"
namespace Demo.P29;

pub lattice u64 MaxJoin(u64 a, u64 b) {
    if (a >= b) {
        return a;
    }
    return b;
}

interface Stepper {
    void Step(Nodes n) reads(n.Key) writes(n.Score) requires(true);
}

[Replicated]
region Nodes[64] {
    u32 Key;
    lattice(MaxJoin) u64 Score;
    lattice(Lww, clock = UpdatedAt) u64 Payload;
    u64 UpdatedAt;
}

region Orders[64] {
    u32 NodeKey;
    u64 Amount;
}

u64 ReduceAndQuery(in Nodes n, in Orders o, Channel<OwnedId<Nodes>, 16> ch) {
    u64 total = 0;
    u64 peak = 0;
    parallel foreach (var e in n) reduce(total : +, peak : max) {
        total += e.Score;
        peak = e.Score;
    }
    u32 cnt = query(n) |> where(x => x.Score > 0) |> count();
    u64 joined = query(n)
        |> join(o, (a, b) => a.Key == b.NodeKey)
        |> where((a, b) => b.Amount > 0)
        |> sum((a, b) => b.Amount)
        ?? 0;
    return total + peak + joined;
}

lattice u64 ExecSectionJoin(u64 a, u64 b) {
    return a | b;
}
"#;
        let mut diags = DiagnosticBag::new();
        let module = parse_module(src, &mut diags);
        assert!(
            !diags.has_errors(),
            "unexpected diagnostics:\n{}",
            diags.to_human("p29.dk")
        );
        assert_eq!(module.lattices.len(), 2);
        assert!(module.lattices[0].is_pub);
        assert_eq!(module.lattices[0].name, "MaxJoin");
        assert_eq!(module.lattices[1].name, "ExecSectionJoin");
        assert_eq!(module.interfaces[0].methods[0].effects.len(), 2);
        assert_eq!(
            module.functions[0].params[2].ty.split_channel(),
            Some(("Nodes", "16"))
        );
        let proto_ch =
            parse_standalone_type("Channel<OwnedId<Nodes, Proto.Open>, 16>", Span::default())
                .unwrap();
        assert_eq!(proto_ch.split_channel(), None);

        let RegionMember::Column(score_col) = &module.regions[0].members[1] else {
            panic!("expected Score column");
        };
        assert_eq!(
            score_col.lattice_spec.as_ref().map(|s| s.kind.as_str()),
            Some("MaxJoin")
        );
        let RegionMember::Column(payload_col) = &module.regions[0].members[2] else {
            panic!("expected Payload column");
        };
        let lww = payload_col.lattice_spec.as_ref().unwrap();
        assert_eq!(lww.kind, "Lww");
        assert_eq!(lww.args.len(), 1);
        assert_eq!(lww.args[0].key.as_deref(), Some("clock"));
        assert_eq!(lww.args[0].value, "UpdatedAt");

        let mut bad_diags = DiagnosticBag::new();
        let _ = parse_module(
            "namespace Bad.P29; region R[8] { u64 V; } void F(in R r) { u64 s = 0; foreach (var e in r) reduce(s : ^) { s = e.V; } }",
            &mut bad_diags,
        );
        assert!(bad_diags.items().iter().any(|d| d.code == "DK-E140"));
    }

    #[test]
    fn rejects_trailing_tokens_inside_contract_clauses_with_dk_e140() {
        for src in [
            "namespace T; u64 Bad(u64 x) ensures(result >= 0, result == 999) { return 0; }",
            "namespace T; u64 Bad(u64 x) ensures(result >= 0 and result == 999) { return 0; }",
        ] {
            let mut diags = DiagnosticBag::new();
            let module = parse_module(src, &mut diags);
            assert!(
                diags.items().iter().any(|d| d.code == "DK-E140"),
                "expected DK-E140 for trailing contract tokens in `{src}`:\n{}",
                diags.to_human("bad_contract.dk")
            );
            assert!(
                module.functions[0].contracts[0].expr.is_none(),
                "malformed contract must clear expr to fail closed"
            );
        }
    }
}
