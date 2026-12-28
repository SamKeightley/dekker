//! Clean O(N) predictive LL(1) (`k = 1`) recursive-descent parser for Verid (`grammar/verid.ebnf`).

use crate::ast::{
    Arg, ArmBody, AttrItem, BinOp, Block, ConstDecl, ContractClause, EffectDecl, EffectOp,
    ElseBranch, Expr, ExprKind, FieldInit, FnDecl, ImportDecl, ImportTarget, LambdaParam,
    LawClause, LawDecl, MatchArm, Module, Param, Pattern, PatternKind, PipelineDecl, PipelineStep,
    PolicyDecl, ProtocolDecl, QuantParam, RangeKind, RecordField, SimArm, StateDecl, StateKind,
    Stmt, TableDecl, TableEntry, TableFlavor, TopDecl, TransitionItem, TypeArg, TypeBody,
    TypeDecl, TypeExpr, TypeModified, TypePrefixMod, TypePrimary, UnaryOp, UnitDecl, UnitExpr,
    UnitFactor, UnitOp, VariantItem, VerifyDecl, VerifyStmt,
};
use crate::diag::{Diagnostic, Span};
use crate::lexer::{lex_verid, Token, TokenKind};

pub fn parse_module_str(source: &str, file: &str) -> Result<Module, Diagnostic> {
    let tokens = lex_verid(source, file)?;
    let mut parser = Parser::new(tokens, file);
    parser.parse_module()
}

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    file: String,
}

impl Parser {
    #[must_use]
    pub fn new(tokens: Vec<Token>, file: &str) -> Self {
        Self {
            tokens,
            pos: 0,
            file: file.to_owned(),
        }
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn span(&self) -> Span {
        self.peek().span(&self.file)
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if &self.peek().kind == kind {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind) -> Result<Token, Diagnostic> {
        let tok = self.peek();
        if &tok.kind == expected {
            Ok(self.advance())
        } else {
            let fix = if expected == &TokenKind::ColonEq && tok.kind == TokenKind::Eq {
                "use ':=' for binding or 'set target <- expr' for mutation".to_owned()
            } else if expected == &TokenKind::LeftArrow && tok.kind == TokenKind::Eq {
                "use '<-' after 'set' for state mutation".to_owned()
            } else {
                format!("insert or replace with '{}'", expected.name())
            };
            Err(Diagnostic::new(
                "E_SYNTAX",
                tok.span(&self.file),
                format!(
                    "expected '{}', got '{}' ('{}')",
                    expected.name(),
                    tok.kind.name(),
                    tok.lexeme
                ),
                fix,
            ))
        }
    }

    fn expect_ident(&mut self) -> Result<(String, Span), Diagnostic> {
        let tok = self.expect(&TokenKind::Ident)?;
        let sp = tok.span(&self.file);
        Ok((tok.lexeme, sp))
    }

    fn err_unexpected(&self, context: &str, fix: &str) -> Diagnostic {
        let tok = self.peek();
        Diagnostic::new(
            "E_SYNTAX",
            tok.span(&self.file),
            format!(
                "unexpected '{}' ('{}') while parsing {context}",
                tok.kind.name(),
                tok.lexeme
            ),
            fix,
        )
    }

    pub fn parse_module(&mut self) -> Result<Module, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwModule)?;
        let name = self.parse_qual_ident()?;
        self.expect(&TokenKind::Nl)?;

        let policy = if self.peek().kind == TokenKind::KwPolicy {
            let p_span = self.span();
            self.advance();
            self.expect(&TokenKind::LBracket)?;
            let args = self.parse_arg_list_opt(&TokenKind::RBracket)?;
            self.expect(&TokenKind::RBracket)?;
            self.expect(&TokenKind::Nl)?;
            Some(PolicyDecl {
                args,
                span: p_span,
            })
        } else {
            None
        };

        let mut imports = Vec::new();
        while self.peek().kind == TokenKind::KwImport {
            imports.push(self.parse_import_decl()?);
        }

        let mut decls = Vec::new();
        while self.peek().kind != TokenKind::Eof {
            if self.eat(&TokenKind::Nl) {
                continue;
            }
            decls.push(self.parse_top_decl()?);
        }
        self.expect(&TokenKind::Eof)?;

        Ok(Module {
            name,
            policy,
            imports,
            decls,
            span,
        })
    }

    fn parse_import_decl(&mut self) -> Result<ImportDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwImport)?;
        let (first, _) = self.expect_ident()?;
        let mut path = vec![first];
        let target = loop {
            if self.eat(&TokenKind::Dot) {
                if self.eat(&TokenKind::LBrace) {
                    let group = self.parse_ident_list()?;
                    self.expect(&TokenKind::RBrace)?;
                    break ImportTarget::Group(group);
                }
                let (seg, _) = self.expect_ident()?;
                path.push(seg);
            } else if self.eat(&TokenKind::KwAs) {
                let (alias, _) = self.expect_ident()?;
                break ImportTarget::Alias(alias);
            } else {
                break ImportTarget::Module;
            }
        };
        self.expect(&TokenKind::Nl)?;
        Ok(ImportDecl { path, target, span })
    }

    fn parse_top_decl(&mut self) -> Result<TopDecl, Diagnostic> {
        match self.peek().kind {
            TokenKind::KwPub => {
                self.advance();
                self.parse_item_decl(true)
            }
            TokenKind::KwLaw => Ok(TopDecl::Law(self.parse_law_decl()?)),
            TokenKind::KwVerify => Ok(TopDecl::Verify(self.parse_verify_decl()?)),
            _ => self.parse_item_decl(false),
        }
    }

    fn parse_item_decl(&mut self, is_pub: bool) -> Result<TopDecl, Diagnostic> {
        match self.peek().kind {
            TokenKind::KwUnit => Ok(TopDecl::Unit(self.parse_unit_decl(is_pub)?)),
            TokenKind::KwConst => Ok(TopDecl::Const(self.parse_const_decl(is_pub)?)),
            TokenKind::KwType => Ok(TopDecl::Type(self.parse_type_decl(is_pub)?)),
            TokenKind::KwTable => Ok(TopDecl::Table(self.parse_table_decl(is_pub)?)),
            TokenKind::KwEffect => Ok(TopDecl::Effect(self.parse_effect_decl(is_pub)?)),
            TokenKind::KwProtocol => Ok(TopDecl::Protocol(self.parse_protocol_decl(is_pub)?)),
            TokenKind::KwFn => Ok(TopDecl::Fn(self.parse_fn_decl(is_pub)?)),
            TokenKind::KwPipeline => Ok(TopDecl::Pipeline(self.parse_pipeline_decl(is_pub)?)),
            _ => Err(self.err_unexpected(
                "top-level declaration",
                "start declaration with 'unit', 'const', 'type', 'table', 'effect', 'protocol', 'fn', 'pipeline', 'law', or 'verify'",
            )),
        }
    }

    fn parse_unit_decl(&mut self, is_pub: bool) -> Result<UnitDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwUnit)?;
        let (name, _) = self.expect_ident()?;
        let def = if self.eat(&TokenKind::ColonEq) {
            Some(self.parse_unit_expr()?)
        } else {
            None
        };
        self.expect(&TokenKind::Nl)?;
        Ok(UnitDecl {
            is_pub,
            name,
            def,
            span,
        })
    }

    fn parse_unit_expr(&mut self) -> Result<UnitExpr, Diagnostic> {
        let first = self.parse_unit_factor()?;
        let chain = self.parse_unit_chain_opt()?;
        Ok(UnitExpr { first, chain })
    }

    fn parse_unit_chain_opt(&mut self) -> Result<Vec<(UnitOp, UnitFactor)>, Diagnostic> {
        let mut chain = Vec::new();
        loop {
            let op = match self.peek().kind {
                TokenKind::Star => UnitOp::Mul,
                TokenKind::Slash => UnitOp::Div,
                _ => break,
            };
            self.advance();
            let factor = self.parse_unit_factor()?;
            chain.push((op, factor));
        }
        Ok(chain)
    }

    fn parse_unit_factor(&mut self) -> Result<UnitFactor, Diagnostic> {
        if self.peek().kind == TokenKind::IntLit {
            let tok = self.advance();
            let val = parse_i64_lexeme(&tok.lexeme);
            Ok(UnitFactor::One(val))
        } else {
            let path = self.parse_qual_ident()?;
            let exp = self.parse_unit_exp_opt()?.unwrap_or(1);
            Ok(UnitFactor::Named { path, exp })
        }
    }

    fn parse_unit_exp_opt(&mut self) -> Result<Option<i32>, Diagnostic> {
        if self.eat(&TokenKind::Caret) {
            let tok = self.expect(&TokenKind::IntLit)?;
            Ok(Some(parse_i64_lexeme(&tok.lexeme) as i32))
        } else {
            Ok(None)
        }
    }

    fn parse_const_decl(&mut self, is_pub: bool) -> Result<ConstDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwConst)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type_expr()?;
        self.expect(&TokenKind::ColonEq)?;
        let value = self.parse_expr()?;
        self.expect(&TokenKind::Nl)?;
        Ok(ConstDecl {
            is_pub,
            name,
            ty,
            value,
            span,
        })
    }

    fn parse_type_decl(&mut self, is_pub: bool) -> Result<TypeDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwType)?;
        let (name, _) = self.expect_ident()?;
        let type_params = self.parse_type_params_opt()?;
        let body = match self.peek().kind {
            TokenKind::ColonEq => {
                self.advance();
                let target = self.parse_type_expr()?;
                self.expect(&TokenKind::Nl)?;
                TypeBody::Alias(target)
            }
            TokenKind::KwRecord => {
                self.advance();
                self.expect(&TokenKind::LBrace)?;
                let fields = self.parse_record_field_list_opt()?;
                self.expect(&TokenKind::RBrace)?;
                self.expect(&TokenKind::Nl)?;
                TypeBody::Record(fields)
            }
            TokenKind::KwWire => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let attrs = self.parse_ident_list()?;
                self.expect(&TokenKind::RParen)?;
                self.expect(&TokenKind::LBrace)?;
                let fields = self.parse_record_field_list_opt()?;
                self.expect(&TokenKind::RBrace)?;
                self.expect(&TokenKind::Nl)?;
                TypeBody::Wire { attrs, fields }
            }
            TokenKind::KwSum => {
                self.advance();
                self.expect(&TokenKind::LBrace)?;
                let variants = self.parse_variant_list_opt()?;
                self.expect(&TokenKind::RBrace)?;
                self.expect(&TokenKind::Nl)?;
                TypeBody::Sum(variants)
            }
            _ => {
                return Err(self.err_unexpected(
                    "type body",
                    "expected ':=', 'record', 'wire', or 'sum' after type name",
                ))
            }
        };
        Ok(TypeDecl {
            is_pub,
            name,
            type_params,
            body,
            span,
        })
    }

    fn parse_type_params_opt(&mut self) -> Result<Vec<String>, Diagnostic> {
        if self.eat(&TokenKind::LBracket) {
            let params = self.parse_ident_list()?;
            self.expect(&TokenKind::RBracket)?;
            Ok(params)
        } else {
            Ok(Vec::new())
        }
    }

    fn parse_record_field_list_opt(&mut self) -> Result<Vec<RecordField>, Diagnostic> {
        let mut fields = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            fields.push(self.parse_record_field()?);
            if self.eat(&TokenKind::Comma) || self.eat(&TokenKind::Nl) {
                continue;
            } else {
                break;
            }
        }
        Ok(fields)
    }

    fn parse_record_field(&mut self) -> Result<RecordField, Diagnostic> {
        let (name, span) = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type_expr()?;
        let props = self.parse_field_props_opt()?;
        Ok(RecordField {
            name,
            ty,
            props,
            span,
        })
    }

    fn parse_field_props_opt(&mut self) -> Result<Vec<AttrItem>, Diagnostic> {
        if self.eat(&TokenKind::KwWith) {
            self.expect(&TokenKind::LBracket)?;
            let attrs = self.parse_attr_list()?;
            self.expect(&TokenKind::RBracket)?;
            Ok(attrs)
        } else {
            Ok(Vec::new())
        }
    }

    fn parse_variant_list_opt(&mut self) -> Result<Vec<VariantItem>, Diagnostic> {
        let mut items = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            let (name, span) = self.expect_ident()?;
            let mut payload = Vec::new();
            if self.eat(&TokenKind::LParen) {
                while self.peek().kind != TokenKind::RParen {
                    payload.push(self.parse_type_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
            }
            items.push(VariantItem {
                name,
                payload,
                span,
            });
            if self.eat(&TokenKind::Comma) || self.eat(&TokenKind::Nl) {
                continue;
            } else {
                break;
            }
        }
        Ok(items)
    }

    fn parse_table_decl(&mut self, is_pub: bool) -> Result<TableDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwTable)?;
        let (name, _) = self.expect_ident()?;
        let flavor = match self.peek().kind {
            TokenKind::KwColumns => {
                self.advance();
                TableFlavor::Columns
            }
            TokenKind::LBracket => {
                self.advance();
                let capacity = self.parse_expr()?;
                self.expect(&TokenKind::RBracket)?;
                let props = self.parse_field_props_opt()?;
                TableFlavor::Sized { capacity, props }
            }
            _ => {
                return Err(self.err_unexpected(
                    "table declaration",
                    "expected 'columns' or '[capacity]' after table name",
                ))
            }
        };
        self.expect(&TokenKind::LBrace)?;
        let mut entries = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            let entry = match self.peek().kind {
                TokenKind::KwInclude => {
                    let e_span = self.span();
                    self.advance();
                    let qid = self.parse_qual_ident()?;
                    TableEntry::Include(qid, e_span)
                }
                TokenKind::KwCase => {
                    let e_span = self.span();
                    self.advance();
                    let (cname, _) = self.expect_ident()?;
                    self.expect(&TokenKind::LBrace)?;
                    let cfields = self.parse_record_field_list_opt()?;
                    self.expect(&TokenKind::RBrace)?;
                    TableEntry::Case {
                        name: cname,
                        fields: cfields,
                        span: e_span,
                    }
                }
                _ => TableEntry::Field(Box::new(self.parse_record_field()?)),
            };
            entries.push(entry);
            if self.eat(&TokenKind::Comma) || self.eat(&TokenKind::Nl) {
                continue;
            } else {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.expect(&TokenKind::Nl)?;
        Ok(TableDecl {
            is_pub,
            name,
            flavor,
            entries,
            span,
        })
    }

    fn parse_effect_decl(&mut self, is_pub: bool) -> Result<EffectDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwEffect)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut ops = Vec::new();
        while self.peek().kind == TokenKind::KwFn {
            let op_span = self.span();
            self.advance();
            let (op_name, _) = self.expect_ident()?;
            self.expect(&TokenKind::LParen)?;
            let params = self.parse_param_list_opt()?;
            self.expect(&TokenKind::RParen)?;
            let ret = self.parse_return_annot_opt()?;
            self.expect(&TokenKind::Nl)?;
            ops.push(EffectOp {
                name: op_name,
                params,
                ret,
                span: op_span,
            });
        }
        self.expect(&TokenKind::RBrace)?;
        self.expect(&TokenKind::Nl)?;
        Ok(EffectDecl {
            is_pub,
            name,
            ops,
            span,
        })
    }

    fn parse_protocol_decl(&mut self, is_pub: bool) -> Result<ProtocolDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwProtocol)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut states = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            let s_span = self.span();
            let kind = match self.peek().kind {
                TokenKind::KwInitial => {
                    self.advance();
                    self.expect(&TokenKind::KwState)?;
                    StateKind::Initial
                }
                TokenKind::KwTerminal => {
                    self.advance();
                    self.expect(&TokenKind::KwState)?;
                    StateKind::Terminal
                }
                TokenKind::KwState => {
                    self.advance();
                    StateKind::Normal
                }
                _ => {
                    return Err(self.err_unexpected(
                        "protocol state declaration",
                        "expected 'initial state', 'state', or 'terminal state'",
                    ))
                }
            };
            let (sname, _) = self.expect_ident()?;
            self.expect(&TokenKind::LBrace)?;
            let mut transitions = Vec::new();
            while self.peek().kind == TokenKind::KwOn {
                let t_span = self.span();
                self.advance();
                let (event, _) = self.expect_ident()?;
                self.expect(&TokenKind::RightArrow)?;
                let (target, _) = self.expect_ident()?;
                transitions.push(TransitionItem {
                    event,
                    target,
                    span: t_span,
                });
                if self.eat(&TokenKind::Comma) || self.eat(&TokenKind::Nl) {
                    continue;
                } else {
                    break;
                }
            }
            self.expect(&TokenKind::RBrace)?;
            self.expect(&TokenKind::Nl)?;
            states.push(StateDecl {
                kind,
                name: sname,
                transitions,
                span: s_span,
            });
        }
        self.expect(&TokenKind::RBrace)?;
        self.expect(&TokenKind::Nl)?;
        Ok(ProtocolDecl {
            is_pub,
            name,
            states,
            span,
        })
    }

    fn parse_fn_decl(&mut self, is_pub: bool) -> Result<FnDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwFn)?;
        let (name, _) = self.expect_ident()?;
        let type_params = self.parse_type_params_opt()?;
        self.expect(&TokenKind::LParen)?;
        let params = self.parse_param_list_opt()?;
        self.expect(&TokenKind::RParen)?;
        let ret = self.parse_return_annot_opt()?;
        let effects = self.parse_effect_clause_opt()?;
        let mut contracts = Vec::new();
        loop {
            match self.peek().kind {
                TokenKind::KwRequires => {
                    let c_span = self.span();
                    self.advance();
                    contracts.push(ContractClause::Requires(self.parse_expr()?, c_span));
                }
                TokenKind::KwEnsures => {
                    let c_span = self.span();
                    self.advance();
                    contracts.push(ContractClause::Ensures(self.parse_expr()?, c_span));
                }
                _ => break,
            }
        }
        let body = self.parse_block()?;
        self.expect(&TokenKind::Nl)?;
        Ok(FnDecl {
            is_pub,
            name,
            type_params,
            params,
            ret,
            effects,
            contracts,
            body,
            span,
        })
    }

    fn parse_param_list_opt(&mut self) -> Result<Vec<Param>, Diagnostic> {
        let mut params = Vec::new();
        while self.peek().kind != TokenKind::RParen {
            let (name, span) = self.expect_ident()?;
            self.expect(&TokenKind::Colon)?;
            let ty = self.parse_type_expr()?;
            params.push(Param { name, ty, span });
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(params)
    }

    fn parse_return_annot_opt(&mut self) -> Result<Option<TypeExpr>, Diagnostic> {
        if self.eat(&TokenKind::RightArrow) {
            Ok(Some(self.parse_type_expr()?))
        } else {
            Ok(None)
        }
    }

    fn parse_effect_clause_opt(&mut self) -> Result<Option<Vec<AttrItem>>, Diagnostic> {
        if self.eat(&TokenKind::KwWith) {
            self.expect(&TokenKind::LBracket)?;
            let attrs = if self.peek().kind == TokenKind::RBracket {
                Vec::new()
            } else {
                self.parse_attr_list()?
            };
            self.expect(&TokenKind::RBracket)?;
            Ok(Some(attrs))
        } else {
            Ok(None)
        }
    }

    fn parse_pipeline_decl(&mut self, is_pub: bool) -> Result<PipelineDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwPipeline)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LParen)?;
        let params = self.parse_param_list_opt()?;
        self.expect(&TokenKind::RParen)?;
        let effects = self.parse_effect_clause_opt()?;
        self.expect(&TokenKind::LBrace)?;
        let mut steps = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            match self.peek().kind {
                TokenKind::KwStep => {
                    let s_span = self.span();
                    self.advance();
                    let (callee, _) = self.expect_ident()?;
                    self.expect(&TokenKind::LParen)?;
                    let args = self.parse_arg_list_opt(&TokenKind::RParen)?;
                    self.expect(&TokenKind::RParen)?;
                    self.expect(&TokenKind::Nl)?;
                    steps.push(PipelineStep::Step {
                        callee,
                        args,
                        span: s_span,
                    });
                }
                TokenKind::KwBarrier => {
                    let s_span = self.span();
                    self.advance();
                    self.expect(&TokenKind::Nl)?;
                    steps.push(PipelineStep::Barrier(s_span));
                }
                _ => {
                    return Err(self.err_unexpected(
                        "pipeline body",
                        "expected 'step name(...)' or 'barrier'",
                    ))
                }
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.expect(&TokenKind::Nl)?;
        Ok(PipelineDecl {
            is_pub,
            name,
            params,
            effects,
            steps,
            span,
        })
    }

    fn parse_law_decl(&mut self) -> Result<LawDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwLaw)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut clauses = Vec::new();
        while self.peek().kind == TokenKind::KwForall {
            let c_span = self.span();
            self.advance();
            let mut params = vec![self.parse_quant_param()?];
            while self.eat(&TokenKind::Comma) {
                params.push(self.parse_quant_param()?);
            }
            let where_clause = if self.eat(&TokenKind::KwWhere) {
                Some(self.parse_expr()?)
            } else {
                None
            };
            let body = self.parse_block()?;
            self.expect(&TokenKind::Nl)?;
            clauses.push(LawClause {
                params,
                where_clause,
                body,
                span: c_span,
            });
        }
        self.expect(&TokenKind::RBrace)?;
        self.expect(&TokenKind::Nl)?;
        Ok(LawDecl {
            name,
            clauses,
            span,
        })
    }

    fn parse_quant_param(&mut self) -> Result<QuantParam, Diagnostic> {
        let (name, span) = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type_modified()?;
        Ok(QuantParam { name, ty, span })
    }

    fn parse_verify_decl(&mut self) -> Result<VerifyDecl, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwVerify)?;
        let (name, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            if self.peek().kind == TokenKind::KwPolicy {
                let p_span = self.span();
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let args = self.parse_arg_list_opt(&TokenKind::RParen)?;
                self.expect(&TokenKind::RParen)?;
                self.expect(&TokenKind::Nl)?;
                stmts.push(VerifyStmt::Policy(args, p_span));
            } else {
                stmts.push(VerifyStmt::Stmt(Box::new(self.parse_stmt()?)));
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.expect(&TokenKind::Nl)?;
        Ok(VerifyDecl { name, stmts, span })
    }

    // --- Type parsing ---

    fn parse_type_expr(&mut self) -> Result<TypeExpr, Diagnostic> {
        let span = self.span();
        let ok = self.parse_type_modified()?;
        let err = if self.eat(&TokenKind::Bang) {
            Some(self.parse_type_modified()?)
        } else {
            None
        };
        let refinement = if self.eat(&TokenKind::KwWhere) {
            Some(Box::new(self.parse_expr()?))
        } else {
            None
        };
        Ok(TypeExpr {
            ok,
            err,
            refinement,
            span,
        })
    }

    fn parse_type_prefix_mod_opt(&mut self) -> Option<TypePrefixMod> {
        match self.peek().kind {
            TokenKind::KwMut => {
                self.advance();
                Some(TypePrefixMod::Mut)
            }
            TokenKind::KwUntrusted => {
                self.advance();
                Some(TypePrefixMod::Untrusted)
            }
            TokenKind::KwLinear => {
                self.advance();
                Some(TypePrefixMod::Linear)
            }
            _ => None,
        }
    }

    fn parse_type_modified(&mut self) -> Result<TypeModified, Diagnostic> {
        let span = self.span();
        let mut prefix = self.parse_type_prefix_mod_opt();
        if prefix.is_none() && self.peek().kind == TokenKind::Ident && self.peek().lexeme == "secret" {
            // Contextual k=1 `secret T` modifier when immediately followed by a TypePrimary starter.
            let saved = self.advance();
            if matches!(
                self.peek().kind,
                TokenKind::Ident | TokenKind::LParen | TokenKind::KwFn
            ) {
                prefix = Some(TypePrefixMod::Secret);
            } else {
                // Reconstruct `secret` as a Named type (e.g. `secret` type alias or `secret[...]`).
                let mut path = vec![saved.lexeme];
                while self.eat(&TokenKind::Dot) {
                    let (seg, _) = self.expect_ident()?;
                    path.push(seg);
                }
                let args = self.parse_type_bracket_opt()?;
                let optional = self.eat(&TokenKind::Quest);
                return Ok(TypeModified {
                    prefix: None,
                    primary: TypePrimary::Named {
                        path,
                        args,
                        optional,
                    },
                    span,
                });
            }
        }
        let primary = self.parse_type_primary()?;
        Ok(TypeModified {
            prefix,
            primary,
            span,
        })
    }

    fn parse_type_primary(&mut self) -> Result<TypePrimary, Diagnostic> {
        match self.peek().kind {
            TokenKind::KwFn => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let mut params = Vec::new();
                while self.peek().kind != TokenKind::RParen {
                    params.push(self.parse_type_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RParen)?;
                self.expect(&TokenKind::RightArrow)?;
                let ret = Box::new(self.parse_type_modified()?);
                Ok(TypePrimary::Fn { params, ret })
            }
            TokenKind::LParen => {
                self.advance();
                if self.eat(&TokenKind::RParen) {
                    Ok(TypePrimary::Unit)
                } else {
                    let mut elems = vec![self.parse_type_expr()?];
                    while self.eat(&TokenKind::Comma) {
                        if self.peek().kind == TokenKind::RParen {
                            break;
                        }
                        elems.push(self.parse_type_expr()?);
                    }
                    self.expect(&TokenKind::RParen)?;
                    let optional = self.eat(&TokenKind::Quest);
                    Ok(TypePrimary::Tuple { elems, optional })
                }
            }
            _ => {
                let path = self.parse_qual_ident()?;
                let args = self.parse_type_bracket_opt()?;
                let optional = self.eat(&TokenKind::Quest);
                Ok(TypePrimary::Named {
                    path,
                    args,
                    optional,
                })
            }
        }
    }

    fn parse_type_bracket_opt(&mut self) -> Result<Vec<TypeArg>, Diagnostic> {
        if self.eat(&TokenKind::LBracket) {
            let args = self.parse_type_arg_list()?;
            self.expect(&TokenKind::RBracket)?;
            Ok(args)
        } else {
            Ok(Vec::new())
        }
    }

    fn parse_type_arg_list(&mut self) -> Result<Vec<TypeArg>, Diagnostic> {
        let mut args = vec![self.parse_type_arg()?];
        while self.eat(&TokenKind::Comma) {
            if self.peek().kind == TokenKind::RBracket {
                break;
            }
            args.push(self.parse_type_arg()?);
        }
        Ok(args)
    }

    fn parse_type_arg(&mut self) -> Result<TypeArg, Diagnostic> {
        if self.peek().kind == TokenKind::IntLit {
            let tok = self.advance();
            let lit = parse_i64_lexeme(&tok.lexeme);
            let chain = self.parse_unit_chain_opt()?;
            return Ok(TypeArg::IntUnit { lit, chain });
        }
        if let Some(prefix) = self.parse_type_prefix_mod_opt() {
            let path = self.parse_qual_ident()?;
            let args = self.parse_type_bracket_opt()?;
            let optional = self.eat(&TokenKind::Quest);
            return Ok(TypeArg::Modified {
                prefix,
                path,
                args,
                optional,
            });
        }
        let path = self.parse_qual_ident()?;
        match self.peek().kind {
            TokenKind::LBracket => {
                self.advance();
                let args = self.parse_type_arg_list()?;
                self.expect(&TokenKind::RBracket)?;
                let optional = self.eat(&TokenKind::Quest);
                Ok(TypeArg::Nested {
                    path,
                    args,
                    optional,
                })
            }
            TokenKind::Quest => {
                self.advance();
                Ok(TypeArg::OptionalNamed(path))
            }
            TokenKind::At => {
                self.advance();
                let tag = self.parse_qual_ident()?;
                Ok(TypeArg::AtTag { base: path, tag })
            }
            _ => {
                let exp = self.parse_unit_exp_opt()?;
                let chain = self.parse_unit_chain_opt()?;
                Ok(TypeArg::UnitOrNamed { path, exp, chain })
            }
        }
    }

    // --- Blocks & Statements ---

    fn parse_block(&mut self) -> Result<Block, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::LBrace)?;
        let mut stmts = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            if self.eat(&TokenKind::Nl) {
                continue;
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(Block { stmts, span })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.span();
        match self.peek().kind {
            TokenKind::KwLet => {
                self.advance();
                let pat = self.parse_pattern()?;
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                self.expect(&TokenKind::ColonEq)?;
                let init = self.parse_expr()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Let {
                    pat,
                    ty,
                    init,
                    span,
                })
            }
            TokenKind::KwMut => {
                self.advance();
                let (name, _) = self.expect_ident()?;
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                self.expect(&TokenKind::ColonEq)?;
                let init = self.parse_expr()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Mut {
                    name,
                    ty,
                    init,
                    span,
                })
            }
            TokenKind::KwSet => {
                self.advance();
                let target = self.parse_postfix_expr()?;
                self.expect(&TokenKind::LeftArrow)?;
                let value = self.parse_expr()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Set {
                    target,
                    value,
                    span,
                })
            }
            TokenKind::KwIf => {
                let s = self.parse_if_stmt()?;
                self.expect(&TokenKind::Nl)?;
                Ok(s)
            }
            TokenKind::KwWhile => {
                self.advance();
                let cond = self.parse_expr()?;
                let mut invariants = Vec::new();
                while self.eat(&TokenKind::KwInvariant) {
                    invariants.push(self.parse_expr()?);
                }
                let body = self.parse_block()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::While {
                    cond,
                    invariants,
                    body,
                    span,
                })
            }
            TokenKind::KwFor => self.parse_for_stmt(),
            TokenKind::KwParallel => {
                self.advance();
                if self.peek().kind == TokenKind::KwFor {
                    let for_stmt = self.parse_for_stmt()?;
                    Ok(Stmt::ParallelFor(Box::new(for_stmt), span))
                } else {
                    let blk = self.parse_block()?;
                    self.expect(&TokenKind::Nl)?;
                    Ok(Stmt::ParallelBlock(blk, span))
                }
            }
            TokenKind::KwNursery => {
                self.advance();
                let args = if self.eat(&TokenKind::LParen) {
                    let a = self.parse_arg_list_opt(&TokenKind::RParen)?;
                    self.expect(&TokenKind::RParen)?;
                    a
                } else {
                    Vec::new()
                };
                let body = self.parse_block()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Nursery { args, body, span })
            }
            TokenKind::KwSpawn => {
                self.advance();
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Spawn { expr, span })
            }
            TokenKind::KwSimulate => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let args = self.parse_arg_list_opt(&TokenKind::RParen)?;
                self.expect(&TokenKind::RParen)?;
                let mut arms = Vec::new();
                if self.eat(&TokenKind::KwWith) {
                    self.expect(&TokenKind::LBrace)?;
                    while self.peek().kind == TokenKind::KwOn {
                        let a_span = self.span();
                        self.advance();
                        let effect_op = self.parse_qual_ident()?;
                        self.expect(&TokenKind::LParen)?;
                        let params = if self.peek().kind == TokenKind::RParen {
                            Vec::new()
                        } else {
                            self.parse_ident_list()?
                        };
                        self.expect(&TokenKind::RParen)?;
                        self.expect(&TokenKind::RightArrow)?;
                        let body = self.parse_arm_body()?;
                        self.expect(&TokenKind::Nl)?;
                        arms.push(SimArm {
                            effect_op,
                            params,
                            body,
                            span: a_span,
                        });
                    }
                    self.expect(&TokenKind::RBrace)?;
                }
                let body = self.parse_block()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Simulate {
                    args,
                    arms,
                    body,
                    span,
                })
            }
            TokenKind::KwDefer => {
                self.advance();
                let body = self.parse_block()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Defer { body, span })
            }
            TokenKind::KwReturn => {
                self.advance();
                let value = if self.peek().kind == TokenKind::Nl {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Return { value, span })
            }
            TokenKind::KwBreak => {
                self.advance();
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Break(span))
            }
            TokenKind::KwContinue => {
                self.advance();
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Continue(span))
            }
            TokenKind::KwAssert => {
                self.advance();
                let cond = self.parse_expr()?;
                let msg = if self.eat(&TokenKind::Comma) {
                    let s = self.expect(&TokenKind::StrLit)?;
                    Some(unquote_str(&s.lexeme))
                } else {
                    None
                };
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Assert { cond, msg, span })
            }
            _ => {
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::Nl)?;
                Ok(Stmt::Expr(expr))
            }
        }
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwIf)?;
        let cond = self.parse_expr()?;
        let then_block = self.parse_block()?;
        let else_branch = if self.eat(&TokenKind::KwElse) {
            if self.peek().kind == TokenKind::KwIf {
                Some(ElseBranch::ElseIf(Box::new(self.parse_if_stmt()?)))
            } else {
                Some(ElseBranch::Block(self.parse_block()?))
            }
        } else {
            None
        };
        Ok(Stmt::If {
            cond,
            then_block,
            else_branch,
            span,
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwFor)?;
        let pat = self.parse_pattern()?;
        self.expect(&TokenKind::KwIn)?;
        let iter = self.parse_expr()?;
        let range = self.parse_range_tail_opt()?;
        let effects = self.parse_effect_clause_opt()?;
        let body = self.parse_block()?;
        self.expect(&TokenKind::Nl)?;
        Ok(Stmt::For {
            pat,
            iter,
            range,
            effects,
            body,
            span,
        })
    }

    fn parse_range_tail_opt(&mut self) -> Result<Option<(RangeKind, Expr)>, Diagnostic> {
        if self.eat(&TokenKind::DotDot) {
            Ok(Some((RangeKind::Exclusive, self.parse_expr()?)))
        } else if self.eat(&TokenKind::DotDotEq) {
            Ok(Some((RangeKind::Inclusive, self.parse_expr()?)))
        } else {
            Ok(None)
        }
    }

    // --- Expressions ---

    pub fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        let span = self.span();
        if self.eat(&TokenKind::KwFn) {
            self.expect(&TokenKind::LParen)?;
            let mut params = Vec::new();
            while self.peek().kind != TokenKind::RParen {
                let (pname, pspan) = self.expect_ident()?;
                let ty = if self.eat(&TokenKind::Colon) {
                    Some(self.parse_type_expr()?)
                } else {
                    None
                };
                params.push(LambdaParam {
                    name: pname,
                    ty,
                    span: pspan,
                });
                if !self.eat(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(&TokenKind::RParen)?;
            self.expect(&TokenKind::RightArrow)?;
            let body = Box::new(self.parse_arm_body()?);
            return Ok(Expr {
                kind: ExprKind::Lambda { params, body },
                span,
            });
        }
        self.parse_coalesce_expr()
    }

    fn parse_coalesce_expr(&mut self) -> Result<Expr, Diagnostic> {
        let lhs = self.parse_pipe_expr()?;
        if self.eat(&TokenKind::QuestQuest) {
            let rhs = self.parse_coalesce_expr()?;
            let span = lhs.span.clone();
            Ok(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Coalesce,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            })
        } else {
            Ok(lhs)
        }
    }

    fn parse_pipe_expr(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_logic_expr()?;
        while self.eat(&TokenKind::PipeGt) {
            let rhs = self.parse_logic_expr()?;
            let span = expr.span.clone();
            expr = Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Pipe,
                    lhs: Box::new(expr),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        Ok(expr)
    }

    fn parse_logic_expr(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_logic_atom()?;
        match self.peek().kind {
            TokenKind::KwAnd => {
                while self.eat(&TokenKind::KwAnd) {
                    let rhs = self.parse_logic_atom()?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Binary {
                            op: BinOp::And,
                            lhs: Box::new(expr),
                            rhs: Box::new(rhs),
                        },
                        span,
                    };
                }
                if self.peek().kind == TokenKind::KwOr {
                    return Err(Diagnostic::new(
                        "E_AMBIGUOUS_PRECEDENCE",
                        self.span(),
                        "unparenthesized mixing of 'and' and 'or' is forbidden in Verid",
                        "add explicit parentheses around '(a and b)' or '(b or c)'",
                    ));
                }
            }
            TokenKind::KwOr => {
                while self.eat(&TokenKind::KwOr) {
                    let rhs = self.parse_logic_atom()?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Binary {
                            op: BinOp::Or,
                            lhs: Box::new(expr),
                            rhs: Box::new(rhs),
                        },
                        span,
                    };
                }
                if self.peek().kind == TokenKind::KwAnd {
                    return Err(Diagnostic::new(
                        "E_AMBIGUOUS_PRECEDENCE",
                        self.span(),
                        "unparenthesized mixing of 'or' and 'and' is forbidden in Verid",
                        "add explicit parentheses around '(a or b)' or '(b and c)'",
                    ));
                }
            }
            _ => {}
        }
        Ok(expr)
    }

    fn parse_logic_atom(&mut self) -> Result<Expr, Diagnostic> {
        if self.peek().kind == TokenKind::KwNot {
            let span = self.span();
            self.advance();
            let inner = self.parse_logic_atom()?;
            Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(inner),
                },
                span,
            })
        } else {
            self.parse_rel_or_bit_expr()
        }
    }

    fn parse_rel_or_bit_expr(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_unary_expr()?;
        match self.peek().kind {
            TokenKind::KwBitAnd => {
                while self.eat(&TokenKind::KwBitAnd) {
                    let rhs = self.parse_unary_expr()?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Binary {
                            op: BinOp::BitAnd,
                            lhs: Box::new(expr),
                            rhs: Box::new(rhs),
                        },
                        span,
                    };
                }
            }
            TokenKind::KwBitOr => {
                while self.eat(&TokenKind::KwBitOr) {
                    let rhs = self.parse_unary_expr()?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Binary {
                            op: BinOp::BitOr,
                            lhs: Box::new(expr),
                            rhs: Box::new(rhs),
                        },
                        span,
                    };
                }
            }
            TokenKind::KwBitXor => {
                while self.eat(&TokenKind::KwBitXor) {
                    let rhs = self.parse_unary_expr()?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Binary {
                            op: BinOp::BitXor,
                            lhs: Box::new(expr),
                            rhs: Box::new(rhs),
                        },
                        span,
                    };
                }
            }
            TokenKind::KwShl => {
                self.advance();
                let rhs = self.parse_unary_expr()?;
                let span = expr.span.clone();
                expr = Expr {
                    kind: ExprKind::Binary {
                        op: BinOp::Shl,
                        lhs: Box::new(expr),
                        rhs: Box::new(rhs),
                    },
                    span,
                };
            }
            TokenKind::KwShr => {
                self.advance();
                let rhs = self.parse_unary_expr()?;
                let span = expr.span.clone();
                expr = Expr {
                    kind: ExprKind::Binary {
                        op: BinOp::Shr,
                        lhs: Box::new(expr),
                        rhs: Box::new(rhs),
                    },
                    span,
                };
            }
            _ => {
                expr = self.parse_mul_tail(expr)?;
                expr = self.parse_add_tail(expr)?;
                if let Some(cmp_op) = self.match_cmp_op() {
                    let mut rhs = self.parse_unary_expr()?;
                    rhs = self.parse_mul_tail(rhs)?;
                    rhs = self.parse_add_tail(rhs)?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Binary {
                            op: cmp_op,
                            lhs: Box::new(expr),
                            rhs: Box::new(rhs),
                        },
                        span,
                    };
                }
            }
        }
        Ok(expr)
    }

    fn parse_mul_tail(&mut self, mut expr: Expr) -> Result<Expr, Diagnostic> {
        while let Some(op) = self.match_mul_op() {
            let rhs = self.parse_unary_expr()?;
            let span = expr.span.clone();
            expr = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(expr),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        Ok(expr)
    }

    fn parse_add_tail(&mut self, mut expr: Expr) -> Result<Expr, Diagnostic> {
        while let Some(op) = self.match_add_op() {
            let mut rhs = self.parse_unary_expr()?;
            rhs = self.parse_mul_tail(rhs)?;
            let span = expr.span.clone();
            expr = Expr {
                kind: ExprKind::Binary {
                    op,
                    lhs: Box::new(expr),
                    rhs: Box::new(rhs),
                },
                span,
            };
        }
        Ok(expr)
    }

    fn match_mul_op(&mut self) -> Option<BinOp> {
        let op = match self.peek().kind {
            TokenKind::Star => BinOp::Mul,
            TokenKind::Slash => BinOp::Div,
            TokenKind::Percent => BinOp::Rem,
            TokenKind::StarPercent => BinOp::MulWrap,
            TokenKind::StarPipe => BinOp::MulSat,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn match_add_op(&mut self) -> Option<BinOp> {
        let op = match self.peek().kind {
            TokenKind::Plus => BinOp::Add,
            TokenKind::Minus => BinOp::Sub,
            TokenKind::PlusPercent => BinOp::AddWrap,
            TokenKind::MinusPercent => BinOp::SubWrap,
            TokenKind::PlusPipe => BinOp::AddSat,
            TokenKind::MinusPipe => BinOp::SubSat,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn match_cmp_op(&mut self) -> Option<BinOp> {
        let op = match self.peek().kind {
            TokenKind::Eq => BinOp::Eq,
            TokenKind::BangEq => BinOp::Ne,
            TokenKind::Lt => BinOp::Lt,
            TokenKind::LtEq => BinOp::Le,
            TokenKind::Gt => BinOp::Gt,
            TokenKind::GtEq => BinOp::Ge,
            _ => return None,
        };
        self.advance();
        Some(op)
    }

    fn parse_unary_expr(&mut self) -> Result<Expr, Diagnostic> {
        if self.peek().kind == TokenKind::Minus {
            let span = self.span();
            self.advance();
            let inner = self.parse_unary_expr()?;
            Ok(Expr {
                kind: ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(inner),
                },
                span,
            })
        } else {
            self.parse_pow_expr()
        }
    }

    fn parse_pow_expr(&mut self) -> Result<Expr, Diagnostic> {
        let base = self.parse_postfix_expr()?;
        if self.eat(&TokenKind::Caret) {
            let exp = self.parse_unary_expr()?;
            let span = base.span.clone();
            Ok(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Pow,
                    lhs: Box::new(base),
                    rhs: Box::new(exp),
                },
                span,
            })
        } else {
            Ok(base)
        }
    }

    fn parse_postfix_expr(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_primary_expr()?;
        loop {
            match self.peek().kind {
                TokenKind::Dot => {
                    self.advance();
                    if self.eat(&TokenKind::LBrace) {
                        let fields = self.parse_field_init_list_opt()?;
                        self.expect(&TokenKind::RBrace)?;
                        let span = expr.span.clone();
                        expr = Expr {
                            kind: ExprKind::TypedRecord {
                                target: Box::new(expr),
                                fields,
                            },
                            span,
                        };
                    } else {
                        let (field, _) = self.expect_ident()?;
                        let span = expr.span.clone();
                        expr = Expr {
                            kind: ExprKind::Field {
                                base: Box::new(expr),
                                field,
                            },
                            span,
                        };
                    }
                }
                TokenKind::QuestDot => {
                    self.advance();
                    let (field, _) = self.expect_ident()?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::OptChain {
                            base: Box::new(expr),
                            field,
                        },
                        span,
                    };
                }
                TokenKind::LBracket => {
                    self.advance();
                    let index = self.parse_expr()?;
                    let range = self
                        .parse_range_tail_opt()?
                        .map(|(rk, hi)| (rk, Box::new(hi)));
                    self.expect(&TokenKind::RBracket)?;
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Index {
                            base: Box::new(expr),
                            index: Box::new(index),
                            range,
                        },
                        span,
                    };
                }
                TokenKind::LParen => {
                    self.advance();
                    let args = self.parse_arg_list_opt(&TokenKind::RParen)?;
                    self.expect(&TokenKind::RParen)?;
                    let span = expr.span.clone();
                    // Recognize `todo()` / `todo("label")` as a structured synthesis hole.
                    if let ExprKind::Hole { kind, label: None } = &expr.kind {
                        if kind == "todo" {
                            let extracted = match args.first() {
                                Some(Arg::Positional(Expr {
                                    kind: ExprKind::StrLit(s),
                                    ..
                                })) => Some(unquote_str(s)),
                                _ => None,
                            };
                            expr = Expr {
                                kind: ExprKind::Hole {
                                    kind: "todo".to_owned(),
                                    label: extracted,
                                },
                                span,
                            };
                            continue;
                        }
                    }
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args,
                        },
                        span,
                    };
                }
                TokenKind::Quest => {
                    self.advance();
                    let span = expr.span.clone();
                    expr = Expr {
                        kind: ExprKind::Try(Box::new(expr)),
                        span,
                    };
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    fn parse_primary_expr(&mut self) -> Result<Expr, Diagnostic> {
        let span = self.span();
        match self.peek().kind {
            TokenKind::Quest => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Hole {
                        kind: "?".to_owned(),
                        label: None,
                    },
                    span,
                })
            }
            TokenKind::Ident => {
                let tok = self.advance();
                if tok.lexeme == "todo" {
                    Ok(Expr {
                        kind: ExprKind::Hole {
                            kind: "todo".to_owned(),
                            label: None,
                        },
                        span,
                    })
                } else {
                    Ok(Expr {
                        kind: ExprKind::Ident(tok.lexeme),
                        span,
                    })
                }
            }
            TokenKind::IntLit => {
                let tok = self.advance();
                Ok(Expr {
                    kind: ExprKind::IntLit(tok.lexeme),
                    span,
                })
            }
            TokenKind::FloatLit => {
                let tok = self.advance();
                Ok(Expr {
                    kind: ExprKind::FloatLit(tok.lexeme),
                    span,
                })
            }
            TokenKind::StrLit => {
                let tok = self.advance();
                Ok(Expr {
                    kind: ExprKind::StrLit(tok.lexeme),
                    span,
                })
            }
            TokenKind::CharLit => {
                let tok = self.advance();
                Ok(Expr {
                    kind: ExprKind::CharLit(tok.lexeme),
                    span,
                })
            }
            TokenKind::KwTrue => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(true),
                    span,
                })
            }
            TokenKind::KwFalse => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(false),
                    span,
                })
            }
            TokenKind::KwNone => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::NoneLit,
                    span,
                })
            }
            TokenKind::KwOk => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(Expr {
                    kind: ExprKind::Ok(Box::new(inner)),
                    span,
                })
            }
            TokenKind::KwErr => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(Expr {
                    kind: ExprKind::Err(Box::new(inner)),
                    span,
                })
            }
            TokenKind::KwSome => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let inner = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(Expr {
                    kind: ExprKind::Some(Box::new(inner)),
                    span,
                })
            }
            TokenKind::KwRec => {
                self.advance();
                self.expect(&TokenKind::LBrace)?;
                let fields = self.parse_field_init_list_opt()?;
                self.expect(&TokenKind::RBrace)?;
                Ok(Expr {
                    kind: ExprKind::AnonRecord(fields),
                    span,
                })
            }
            TokenKind::LParen => {
                self.advance();
                if self.eat(&TokenKind::RParen) {
                    Ok(Expr {
                        kind: ExprKind::UnitLit,
                        span,
                    })
                } else {
                    let first = self.parse_expr()?;
                    if self.eat(&TokenKind::Comma) {
                        let mut elems = vec![first];
                        while self.peek().kind != TokenKind::RParen {
                            elems.push(self.parse_expr()?);
                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                        }
                        self.expect(&TokenKind::RParen)?;
                        Ok(Expr {
                            kind: ExprKind::Tuple(elems),
                            span,
                        })
                    } else {
                        self.expect(&TokenKind::RParen)?;
                        Ok(first)
                    }
                }
            }
            TokenKind::LBracket => {
                self.advance();
                let mut elems = Vec::new();
                while self.peek().kind != TokenKind::RBracket {
                    elems.push(self.parse_expr()?);
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                Ok(Expr {
                    kind: ExprKind::List(elems),
                    span,
                })
            }
            TokenKind::KwMatch => {
                self.advance();
                let scrutinee = Box::new(self.parse_expr()?);
                self.expect(&TokenKind::LBrace)?;
                let mut arms = vec![self.parse_match_arm()?];
                loop {
                    if self.eat(&TokenKind::Comma) || self.eat(&TokenKind::Nl) {
                        if self.peek().kind == TokenKind::RBrace {
                            break;
                        }
                        arms.push(self.parse_match_arm()?);
                    } else {
                        break;
                    }
                }
                self.expect(&TokenKind::RBrace)?;
                Ok(Expr {
                    kind: ExprKind::Match { scrutinee, arms },
                    span,
                })
            }
            _ => Err(self.err_unexpected(
                "expression",
                "expected identifier, literal, '(', '[', 'match', 'fn', or '?' hole",
            )),
        }
    }

    fn parse_match_arm(&mut self) -> Result<MatchArm, Diagnostic> {
        let span = self.span();
        self.expect(&TokenKind::KwCase)?;
        let pat = self.parse_pattern()?;
        let guard = if self.eat(&TokenKind::KwIf) {
            Some(self.parse_expr()?)
        } else {
            None
        };
        self.expect(&TokenKind::RightArrow)?;
        let body = self.parse_arm_body()?;
        Ok(MatchArm {
            pat,
            guard,
            body,
            span,
        })
    }

    fn parse_arm_body(&mut self) -> Result<ArmBody, Diagnostic> {
        let span = self.span();
        match self.peek().kind {
            TokenKind::LBrace => Ok(ArmBody::Block(self.parse_block()?)),
            TokenKind::KwReturn => {
                self.advance();
                let val = if matches!(
                    self.peek().kind,
                    TokenKind::Nl | TokenKind::Comma | TokenKind::RBrace
                ) {
                    None
                } else {
                    Some(Box::new(self.parse_expr()?))
                };
                Ok(ArmBody::Return(val, span))
            }
            TokenKind::KwBreak => {
                self.advance();
                Ok(ArmBody::Break(span))
            }
            TokenKind::KwContinue => {
                self.advance();
                Ok(ArmBody::Continue(span))
            }
            TokenKind::KwSet => {
                self.advance();
                let target = Box::new(self.parse_postfix_expr()?);
                self.expect(&TokenKind::LeftArrow)?;
                let value = Box::new(self.parse_expr()?);
                Ok(ArmBody::Set {
                    target,
                    value,
                    span,
                })
            }
            _ => Ok(ArmBody::Expr(Box::new(self.parse_expr()?))),
        }
    }

    // --- Patterns & Helpers ---

    fn parse_pattern(&mut self) -> Result<Pattern, Diagnostic> {
        let span = self.span();
        match self.peek().kind {
            TokenKind::Underscore => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::Wildcard,
                    span,
                })
            }
            TokenKind::IntLit => {
                let tok = self.advance();
                Ok(Pattern {
                    kind: PatternKind::IntLit(tok.lexeme),
                    span,
                })
            }
            TokenKind::CharLit => {
                let tok = self.advance();
                Ok(Pattern {
                    kind: PatternKind::CharLit(tok.lexeme),
                    span,
                })
            }
            TokenKind::StrLit => {
                let tok = self.advance();
                Ok(Pattern {
                    kind: PatternKind::StrLit(tok.lexeme),
                    span,
                })
            }
            TokenKind::KwTrue => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::BoolLit(true),
                    span,
                })
            }
            TokenKind::KwFalse => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::BoolLit(false),
                    span,
                })
            }
            TokenKind::KwNone => {
                self.advance();
                Ok(Pattern {
                    kind: PatternKind::NoneLit,
                    span,
                })
            }
            TokenKind::KwOk => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let p = self.parse_pattern()?;
                self.expect(&TokenKind::RParen)?;
                Ok(Pattern {
                    kind: PatternKind::Ok(Box::new(p)),
                    span,
                })
            }
            TokenKind::KwErr => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let p = self.parse_pattern()?;
                self.expect(&TokenKind::RParen)?;
                Ok(Pattern {
                    kind: PatternKind::Err(Box::new(p)),
                    span,
                })
            }
            TokenKind::KwSome => {
                self.advance();
                self.expect(&TokenKind::LParen)?;
                let p = self.parse_pattern()?;
                self.expect(&TokenKind::RParen)?;
                Ok(Pattern {
                    kind: PatternKind::Some(Box::new(p)),
                    span,
                })
            }
            TokenKind::LParen => {
                self.advance();
                let first = self.parse_pattern()?;
                if self.eat(&TokenKind::Comma) {
                    let mut elems = vec![first];
                    while self.peek().kind != TokenKind::RParen {
                        elems.push(self.parse_pattern()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen)?;
                    Ok(Pattern {
                        kind: PatternKind::Tuple(elems),
                        span,
                    })
                } else {
                    self.expect(&TokenKind::RParen)?;
                    Ok(first)
                }
            }
            TokenKind::Ident => {
                let (first, _) = self.expect_ident()?;
                let mut path = vec![first];
                while self.eat(&TokenKind::Dot) {
                    let (seg, _) = self.expect_ident()?;
                    path.push(seg);
                }
                if self.eat(&TokenKind::LParen) {
                    let mut args = Vec::new();
                    while self.peek().kind != TokenKind::RParen {
                        args.push(self.parse_pattern()?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(&TokenKind::RParen)?;
                    Ok(Pattern {
                        kind: PatternKind::Variant { path, args },
                        span,
                    })
                } else if path.len() > 1 {
                    Ok(Pattern {
                        kind: PatternKind::Variant {
                            path,
                            args: Vec::new(),
                        },
                        span,
                    })
                } else {
                    let name = path.into_iter().next().unwrap_or_default();
                    Ok(Pattern {
                        kind: PatternKind::Bind(name),
                        span,
                    })
                }
            }
            _ => Err(self.err_unexpected(
                "pattern",
                "expected '_', identifier, literal, tuple, or constructor pattern",
            )),
        }
    }

    fn parse_arg_list_opt(&mut self, terminator: &TokenKind) -> Result<Vec<Arg>, Diagnostic> {
        let mut args = Vec::new();
        while &self.peek().kind != terminator {
            if self.peek().kind == TokenKind::Dot {
                let a_span = self.span();
                self.advance();
                let (name, _) = self.expect_ident()?;
                self.expect(&TokenKind::ColonEq)?;
                let value = self.parse_expr()?;
                args.push(Arg::Named {
                    name,
                    value,
                    span: a_span,
                });
            } else {
                args.push(Arg::Positional(self.parse_expr()?));
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        Ok(args)
    }

    fn parse_field_init_list_opt(&mut self) -> Result<Vec<FieldInit>, Diagnostic> {
        let mut fields = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            let (name, span) = self.expect_ident()?;
            self.expect(&TokenKind::ColonEq)?;
            let value = self.parse_expr()?;
            fields.push(FieldInit { name, value, span });
            if self.eat(&TokenKind::Comma) || self.eat(&TokenKind::Nl) {
                continue;
            } else {
                break;
            }
        }
        Ok(fields)
    }

    fn parse_attr_list(&mut self) -> Result<Vec<AttrItem>, Diagnostic> {
        let mut attrs = Vec::new();
        loop {
            let (name, span) = self.expect_ident()?;
            let args = if self.eat(&TokenKind::LParen) {
                let a = self.parse_arg_list_opt(&TokenKind::RParen)?;
                self.expect(&TokenKind::RParen)?;
                a
            } else {
                Vec::new()
            };
            attrs.push(AttrItem { name, args, span });
            if self.eat(&TokenKind::Comma) {
                if self.peek().kind == TokenKind::RBracket {
                    break;
                }
            } else {
                break;
            }
        }
        Ok(attrs)
    }

    fn parse_qual_ident(&mut self) -> Result<Vec<String>, Diagnostic> {
        let (first, _) = self.expect_ident()?;
        let mut segs = vec![first];
        while self.eat(&TokenKind::Dot) {
            let (seg, _) = self.expect_ident()?;
            segs.push(seg);
        }
        Ok(segs)
    }

    fn parse_ident_list(&mut self) -> Result<Vec<String>, Diagnostic> {
        let (first, _) = self.expect_ident()?;
        let mut items = vec![first];
        while self.eat(&TokenKind::Comma) {
            if matches!(
                self.peek().kind,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace
            ) {
                break;
            }
            let (next, _) = self.expect_ident()?;
            items.push(next);
        }
        Ok(items)
    }
}

fn parse_i64_lexeme(lexeme: &str) -> i64 {
    let clean: String = lexeme.chars().filter(|&c| c != '_').collect();
    if let Some(hex) = clean.strip_prefix("0x").or_else(|| clean.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).unwrap_or(0)
    } else {
        clean.parse::<i64>().unwrap_or(0)
    }
}

fn unquote_str(lexeme: &str) -> String {
    if lexeme.len() >= 2 && lexeme.starts_with('"') && lexeme.ends_with('"') {
        lexeme[1..lexeme.len() - 1].to_owned()
    } else {
        lexeme.to_owned()
    }
}
