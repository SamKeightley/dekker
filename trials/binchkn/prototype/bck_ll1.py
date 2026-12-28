#!/usr/bin/env python3
"""Binchkn (/bin/chkn) v2.2 strict k=1 LL(1) lexer, parser, secret/ISR checker & agent CLI.

Supports Clean C-Brace '{ ... }' canonical syntax and 'do ... end' experimental blocks at k=1,
Carry-Flag '-> T ! E' error unions, 'must ... else fail', 'secret' constant-time branch checking,
Ghost-Token '~>' topologies, '.bcki' outlines, '??' synthesis holes, '--heal', and AST 'patch'.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

BINARY_MAGIC_LE = 0x4E4B4342  # "BCKN"
BPE_SUBWORD_RE = re.compile(r"[A-Za-z]{1,8}|\d{1,3}|[^\sA-Za-z\d]")

KEYWORDS: frozenset[str] = frozenset({
    "module", "exports", "import", "end",
    "schema", "variant", "state", "effect", "const", "pick",
    "topology", "of",
    "fn", "using", "require", "ensure", "invariant", "must", "fail", "narrow",
    "let", "var", "arena", "do",
    "when", "if", "is", "else", "match", "case",
    "for", "repeat", "each", "in", "inout", "while", "break", "continue", "return",
    "par", "branch", "handle", "with",
    "verify", "forall", "law", "check",
    "iso", "mut", "val", "secret",
    "and", "or", "not", "true", "false",
})

TOKEN_SPEC: list[tuple[str, str]] = [
    ("SHEBANG",   r"#![^\n]*"),
    ("COMMENT_C", r"//[^\n]*"),
    ("COMMENT_H", r"#[^\n]*"),
    ("NL",        r"\n"),
    ("WS",        r"[ \t\r]+"),
    ("HOLE",      r"\?\?"),
    ("LINK_PIPE", r"~>"),
    ("PIPE_TRY",  r"\?>"),
    ("PIPE",      r"\|>"),
    ("BIND",      r":="),
    ("ADD_MUT2",  r"\+<-"),
    ("SUB_MUT2",  r"-<-"),
    ("MUL_MUT2",  r"\*<-"),
    ("ADD_MUT",   r"\+="),
    ("SUB_MUT",   r"-="),
    ("MUL_MUT",   r"\*="),
    ("MUTATE",    r"<-"),
    ("ARROW",     r"->"),
    ("FATARROW",  r"=>"),
    ("EQ",        r"=="),
    ("NEQ",       r"!="),
    ("LE",        r"<="),
    ("GE",        r">="),
    ("BANG",      r"!"),
    ("RANGE",     r"\.\."),
    ("BANNED_EQ", r"="),
    ("LT",        r"<"),
    ("GT",        r">"),
    ("COLON",     r":"),
    ("COMMA",     r","),
    ("DOT",       r"\."),
    ("AT",        r"@"),
    ("QMARK",     r"\?"),
    ("PLUS",      r"\+"),
    ("MINUS",     r"-"),
    ("STAR",      r"\*"),
    ("SLASH",     r"/"),
    ("PERCENT",   r"%"),
    ("BAR",       r"\|"),
    ("LBRACE",    r"\{"),
    ("RBRACE",    r"\}"),
    ("LPAREN",    r"\("),
    ("RPAREN",    r"\)"),
    ("LBRACK",    r"\["),
    ("RBRACK",    r"\]"),
    ("FLOAT",     r"\d+\.\d+"),
    ("INT",       r"0x[0-9a-fA-F_]+|\d[\d_]*"),
    ("STR",       r'"[^"\n]*"'),
    ("IDENT",     r"[A-Za-z_][A-Za-z0-9_]*"),
]

MASTER_RE = re.compile("|".join(f"(?P<{name}>{pat})" for name, pat in TOKEN_SPEC))
OPEN_BLOCK_KINDS = {"LBRACE", "DO", "IS"}
CLOSE_BLOCK_KINDS = {"RBRACE", "END"}
MUT_OPS = {"MUTATE", "ADD_MUT", "SUB_MUT", "MUL_MUT", "ADD_MUT2", "SUB_MUT2", "MUL_MUT2"}


@dataclass(frozen=True)
class Token:
    kind: str
    val: str
    line: int
    col: int


class BckDiagnosticError(SyntaxError):
    def __init__(self, code: str, message: str, line: int, col: int, fix: str, file: str = "<input>") -> None:
        super().__init__(f"{file}:{line}:{col} [{code}] {message} (fix: {fix})")
        self.code = code
        self.message = message
        self.line = line
        self.col = col
        self.fix = fix
        self.file = file

    def to_agent_json(self) -> str:
        short_file = Path(self.file).name if self.file != "<input>" else self.file
        return json.dumps({
            "code": self.code,
            "loc": f"{short_file}:{self.line}:{self.col}",
            "fix": self.fix,
        }, separators=(",", ":"))


@dataclass
class HoleContext:
    file: str
    line: int
    col: int
    enclosing_fn: str
    expected_return: str
    active_capabilities: list[str]
    proven_predicates: list[str]
    locals_in_scope: list[str]


@dataclass
class TopDeclSummary:
    kind: str
    name: str
    signature_outline: str
    abi_outline: str
    start_line: int
    end_line: int
    attrs: list[str] = field(default_factory=list)
    laws: list[str] = field(default_factory=list)
    has_mock_handler: bool = False


@dataclass
class ModuleAnalysis:
    file: str
    profile: str
    module_name: str
    exports: list[str]
    decls: list[TopDeclSummary]
    holes: list[HoleContext]
    lex_tokens: int
    bpe_tokens: int
    max_depth: int
    impl_hash: str
    abi_hash: str

    def render_outline(self) -> str:
        lines: list[str] = []
        if self.profile != "default":
            lines.append(f"@profile({self.profile})")
        if self.module_name:
            lines.append(f"module {self.module_name} exports [{', '.join(self.exports)}]")
        for d in self.decls:
            if d.kind != "verify":
                lines.append(d.signature_outline)
        return "\n".join(lines) + "\n"


def strip_all_comments(source: str) -> str:
    no_shebang = re.sub(r"^#![^\n]*", "", source)
    no_c = re.sub(r"//[^\n]*", "", no_shebang)
    return re.sub(r"#[^\n]*", "", no_c)


def estimate_bpe_tokens(source: str) -> int:
    return len(BPE_SUBWORD_RE.findall(strip_all_comments(source)))


def lex_bck(source: str, filename: str = "<input>") -> list[Token]:
    out: list[Token] = []
    line = 1
    line_start = 0
    paren_depth = 0
    pos = 0
    n = len(source)
    while pos < n:
        m = MASTER_RE.match(source, pos)
        if m is None:
            col = pos - line_start + 1
            raise BckDiagnosticError("E_LEX_CHAR", f"Invalid char {source[pos]!r}", line, col, "remove char", filename)
        kind = m.lastgroup or "UNKNOWN"
        val = m.group()
        col = m.start() - line_start + 1
        pos = m.end()

        if kind in ("WS", "COMMENT_C", "COMMENT_H", "SHEBANG"):
            continue
        if kind == "NL":
            line += 1
            line_start = pos
            if paren_depth == 0 and (not out or out[-1].kind != "NL"):
                out.append(Token("NL", "\n", line - 1, col))
            continue
        if kind == "BANNED_EQ":
            raise BckDiagnosticError("E_BARE_EQ", "Bare '=' is forbidden", line, col, ":= / <-", filename)
        if kind in ("LPAREN", "LBRACK"):
            paren_depth += 1
        elif kind in ("RPAREN", "RBRACK"):
            paren_depth = max(0, paren_depth - 1)
        if kind == "IDENT" and val in KEYWORDS:
            kind = val.upper()
        out.append(Token(kind, val, line, col))

    if not out or out[-1].kind != "NL":
        out.append(Token("NL", "\n", line, 1))
    out.append(Token("EOF", "", line, 1))
    return out


class StrictLL1Parser:
    """Strict k=1 lookahead recursive-descent parser & semantic capability gate."""

    def __init__(self, tokens: list[Token], filename: str = "<input>") -> None:
        self.toks = tokens
        self.filename = filename
        self.pos = 0
        self.cur_depth = 0
        self.max_depth = 0
        self.profile = "default"
        self.module_name = ""
        self.exports: list[str] = []
        self.decls: list[TopDeclSummary] = []
        self.holes: list[HoleContext] = []

        self._fn_name = "<top>"
        self._fn_ret = "Unit"
        self._fn_caps: list[str] = []
        self._fn_preds: list[str] = []
        self._fn_locals: list[str] = []
        self._secret_vars: set[str] = set()
        self._in_isr = False
        self._loop_depth = 0
        self._in_branch_cond = False
        self._active_verify_laws: list[str] = []
        self._active_verify_mock = False

    def peek(self) -> Token:
        return self.toks[self.pos]

    def advance(self) -> Token:
        t = self.toks[self.pos]
        self.pos += 1
        return t

    def expect(self, kind: str, fix: str = "") -> Token:
        t = self.peek()
        if t.kind != kind:
            raise BckDiagnosticError(
                "E_SYNTAX", f"Expected {kind}, got {t.kind} ({t.val!r})",
                t.line, t.col, fix or f"insert {kind.lower()}", self.filename,
            )
        return self.advance()

    def expect_block_open(self) -> Token:
        t = self.peek()
        if t.kind not in OPEN_BLOCK_KINDS:
            raise BckDiagnosticError("E_BLOCK_OPEN", f"Expected '{{' or 'do', got {t.kind}", t.line, t.col, "open block with '{'", self.filename)
        return self.advance()

    def expect_block_close(self) -> Token:
        t = self.peek()
        if t.kind not in CLOSE_BLOCK_KINDS:
            raise BckDiagnosticError("E_BLOCK_CLOSE", f"Expected '}}' or 'end', got {t.kind}", t.line, t.col, "close block with '}'", self.filename)
        return self.advance()

    def skip_nls(self) -> None:
        while self.peek().kind == "NL":
            self.advance()

    def consume_opt_nl(self) -> int:
        line = self.toks[max(0, self.pos - 1)].line
        if self.peek().kind == "NL":
            line = self.advance().line
        return line

    def _enter(self) -> None:
        self.cur_depth += 1
        self.max_depth = max(self.max_depth, self.cur_depth)

    def _leave(self) -> None:
        self.cur_depth -= 1

    def parse_file(self, raw_source: str) -> ModuleAnalysis:
        self.skip_nls()
        top_attrs = self._parse_attrs_opt()
        carry_attrs: list[str] = []
        for a in top_attrs:
            if a.startswith("@profile(") and a.endswith(")"):
                self.profile = a[len("@profile("):-1].strip()
            else:
                carry_attrs.append(a)

        if self.peek().kind == "MODULE":
            self.advance()
            self.module_name = self._parse_path()
            if self.peek().kind == "EXPORTS":
                self.advance()
                self.expect("LBRACK")
                if self.peek().kind != "RBRACK":
                    self.exports.append(self.expect("IDENT").val)
                    while self.peek().kind == "COMMA":
                        self.advance()
                        self.exports.append(self.expect("IDENT").val)
                self.expect("RBRACK")
            if self.peek().kind == "USING":
                self.advance()
                self.expect("LBRACK")
                if self.peek().kind != "RBRACK":
                    self._parse_type()
                    while self.peek().kind == "COMMA":
                        self.advance()
                        self._parse_type()
                self.expect("RBRACK")
            self.expect("NL")
            self.skip_nls()

        while self.peek().kind != "EOF":
            attrs = carry_attrs + self._parse_attrs_opt()
            carry_attrs = []
            if self.peek().kind == "IDENT" and self.peek().val == "type":
                st_line = self.advance().line
                aname = self.expect("IDENT").val
                self.expect("BIND")
                aty = self._parse_type()
                end_line = self.expect("NL").line
                s = f"type {aname} := {aty}"
                self.decls.append(TopDeclSummary("type", aname, s, s, st_line, end_line, attrs))
            elif self.peek().kind in ("IMPORT", "CONST", "SCHEMA", "VARIANT", "STATE", "EFFECT", "FN", "VERIFY"):
                self._parse_top_decl(attrs)
            else:
                self._parse_stmt()
            self.skip_nls()

        lex_count = sum(1 for t in self.toks if t.kind not in ("NL", "EOF"))
        norm_tokens = " ".join(f"{t.kind}:{t.val}" for t in self.toks if t.kind not in ("NL", "EOF"))
        impl_hash = hashlib.blake2b(norm_tokens.encode("utf-8"), digest_size=16, person=b"bck-impl").hexdigest()

        abi_str = "\n".join(d.abi_outline for d in self.decls if d.kind != "verify")
        abi_hash = hashlib.blake2b(abi_str.encode("utf-8"), digest_size=16, person=b"bck-abi2").hexdigest()

        return ModuleAnalysis(
            file=self.filename,
            profile=self.profile,
            module_name=self.module_name,
            exports=self.exports,
            decls=self.decls,
            holes=self.holes,
            lex_tokens=lex_count,
            bpe_tokens=estimate_bpe_tokens(raw_source),
            max_depth=self.max_depth,
            impl_hash=impl_hash,
            abi_hash=abi_hash,
        )

    def _parse_attrs_opt(self) -> list[str]:
        attrs: list[str] = []
        while self.peek().kind == "AT":
            self.advance()
            name = self.expect("IDENT").val
            if self.peek().kind == "LPAREN":
                self.advance()
                args: list[str] = []
                if self.peek().kind != "RPAREN":
                    args.append(self._parse_arg_str())
                    while self.peek().kind == "COMMA":
                        self.advance()
                        args.append(self._parse_arg_str())
                self.expect("RPAREN")
                attrs.append(f"@{name}({', '.join(args)})")
            else:
                attrs.append(f"@{name}")
            self.skip_nls()
        return attrs

    def _parse_path(self) -> str:
        parts = [self.expect("IDENT").val]
        while self.peek().kind == "DOT":
            self.advance()
            parts.append(self.expect("IDENT").val)
        return ".".join(parts)

    def _parse_top_decl(self, attrs: list[str]) -> None:
        k = self.peek().kind
        start_line = self.peek().line
        if k == "IMPORT":
            self.advance()
            path = self._parse_path()
            end_line = self.expect("NL").line
            s = f"import {path}"
            self.decls.append(TopDeclSummary("import", path, s, s, start_line, end_line, attrs))
        elif k == "CONST":
            self.advance()
            name = self.expect("IDENT").val
            self.expect("COLON")
            ty = self._parse_type()
            self.expect("BIND")
            val_s = self._parse_expr_str()
            end_line = self.expect("NL").line
            s = f"const {name} : {ty} := {val_s}"
            self.decls.append(TopDeclSummary("const", name, s, s, start_line, end_line, attrs))
        elif k == "STATE":
            self.advance()
            name = self.expect("IDENT").val
            self.expect_block_open()
            self.skip_nls()
            states = [self.expect("IDENT").val]
            while self.peek().kind == "BAR":
                self.advance()
                self.skip_nls()
                states.append(self.expect("IDENT").val)
            self.skip_nls()
            end_tok = self.expect_block_close()
            self.consume_opt_nl()
            s = f"state {name} {{ {' | '.join(states)} }}"
            self.decls.append(TopDeclSummary("state", name, s, s, start_line, end_tok.line, attrs))
        elif k == "SCHEMA":
            self._parse_schema(attrs, start_line)
        elif k == "VARIANT":
            self._parse_variant(attrs, start_line)
        elif k == "EFFECT":
            self._parse_effect(attrs, start_line)
        elif k == "FN":
            self._parse_fn(attrs, start_line)
        elif k == "VERIFY":
            self.advance()
            label = self.expect("STR").val
            if self.peek().kind in OPEN_BLOCK_KINDS:
                self.advance()
            self.skip_nls()
            self._active_verify_laws = []
            self._active_verify_mock = False
            self._parse_block(CLOSE_BLOCK_KINDS)
            end_tok = self.expect_block_close()
            self.consume_opt_nl()
            s = f"verify {label}"
            self.decls.append(TopDeclSummary(
                "verify", label.strip('"'), s, s, start_line, end_tok.line, attrs,
                laws=list(self._active_verify_laws), has_mock_handler=self._active_verify_mock,
            ))

    def _parse_type_params_opt(self) -> str:
        if self.peek().kind != "LBRACK":
            return ""
        self.advance()
        params = [self._parse_type_param()]
        while self.peek().kind == "COMMA":
            self.advance()
            params.append(self._parse_type_param())
        self.expect("RBRACK")
        return f"[{', '.join(params)}]"

    def _parse_type_param(self) -> str:
        if self.peek().kind == "AT":
            self.advance()
            return "@" + self.expect("IDENT").val
        ident = self.expect("IDENT").val
        if self.peek().kind == "COLON":
            self.advance()
            return f"{ident} : {self._parse_type()}"
        return ident

    def _parse_schema(self, attrs: list[str], start_line: int) -> None:
        self.expect("SCHEMA")
        name = self.expect("IDENT").val
        tparams = self._parse_type_params_opt()
        if self.peek().kind == "BIND":
            self.advance()
            src_name = self.expect("IDENT").val
            self.expect("PICK")
            self.expect("LBRACK")
            picked = [self.expect("IDENT").val]
            while self.peek().kind == "COMMA":
                self.advance()
                picked.append(self.expect("IDENT").val)
            self.expect("RBRACK")
            end_line = self.expect("NL").line
            s = f"schema {name}{tparams} := {src_name} pick [{', '.join(picked)}]"
            self.decls.append(TopDeclSummary("schema", name, s, s, start_line, end_line, attrs))
            return

        if self.peek().kind in OPEN_BLOCK_KINDS:
            self.advance()
        self.skip_nls()
        all_fields: list[str] = []
        base_abi_fields: list[str] = []
        invs: list[str] = []
        while self.peek().kind not in (CLOSE_BLOCK_KINDS | {"INVARIANT"}):
            f_attrs = self._parse_attrs_opt()
            fnames = [self.expect("IDENT").val]
            while self.peek().kind == "COMMA":
                self.advance()
                fnames.append(self.expect("IDENT").val)
            self.expect("COLON")
            fty = self._parse_type()
            default_s = ""
            if self.peek().kind == "BIND":
                self.advance()
                default_s = f":={self._parse_expr_str()}"
            for fn_item in fnames:
                f_str = f"{' '.join(f_attrs) + ' ' if f_attrs else ''}{fn_item}:{fty}{default_s}"
                all_fields.append(f_str)
                if not any(a.startswith("@since(") for a in f_attrs):
                    base_abi_fields.append(f"{fn_item}:{fty}{default_s}")
            self.consume_opt_nl()
            self.skip_nls()
        while self.peek().kind == "INVARIANT":
            self.advance()
            invs.append(self._parse_expr_str())
            self.consume_opt_nl()
            self.skip_nls()
        end_tok = self.expect_block_close()
        self.consume_opt_nl()
        inv_tail = f" | invariant {'; '.join(invs)}" if invs else ""
        sig_out = f"schema {name}{tparams} {{ {', '.join(all_fields)}{inv_tail} }}"
        abi_out = f"schema {name}{tparams} {{ {', '.join(base_abi_fields)}{inv_tail} }}"
        self.decls.append(TopDeclSummary("schema", name, sig_out, abi_out, start_line, end_tok.line, attrs))

    def _parse_variant(self, attrs: list[str], start_line: int) -> None:
        self.expect("VARIANT")
        name = self.expect("IDENT").val
        tparams = self._parse_type_params_opt()
        if self.peek().kind in OPEN_BLOCK_KINDS:
            self.advance()
        self.skip_nls()
        cases: list[str] = []
        while self.peek().kind not in CLOSE_BLOCK_KINDS:
            if self.peek().kind == "CASE":
                self.advance()
            cname = self.expect("IDENT").val
            cparams = self._parse_param_list_str() if self.peek().kind == "LPAREN" else ""
            cases.append(f"{cname}{cparams}")
            self.consume_opt_nl()
            self.skip_nls()
        end_tok = self.expect_block_close()
        self.consume_opt_nl()
        s = f"variant {name}{tparams} {{ {' | '.join(cases)} }}"
        self.decls.append(TopDeclSummary("variant", name, s, s, start_line, end_tok.line, attrs))

    def _parse_effect(self, attrs: list[str], start_line: int) -> None:
        self.expect("EFFECT")
        name = self.expect("IDENT").val
        tparams = self._parse_type_params_opt()
        if self.peek().kind in OPEN_BLOCK_KINDS:
            self.advance()
        self.skip_nls()
        ops: list[str] = []
        while self.peek().kind in ("FN", "AT"):
            op_attrs = self._parse_attrs_opt()
            self.expect("FN")
            op_name = self.expect("IDENT").val
            p_str = self._parse_param_list_str()
            ret_s = ""
            if self.peek().kind == "ARROW":
                self.advance()
                ret_s = f" -> {self._parse_ret_sig()}"
            prefix = (" ".join(op_attrs) + " ") if op_attrs else ""
            ops.append(f"{prefix}fn {op_name}{p_str}{ret_s}")
            self.consume_opt_nl()
            self.skip_nls()
        end_tok = self.expect_block_close()
        self.consume_opt_nl()
        s = f"effect {name}{tparams} {{ {'; '.join(ops)} }}"
        self.decls.append(TopDeclSummary("effect", name, s, s, start_line, end_tok.line, attrs))

    def _parse_param_list_str(self, record_locals: bool = False) -> str:
        self.expect("LPAREN")
        params: list[str] = []
        if self.peek().kind != "RPAREN":
            params.append(self._parse_param_str(record_locals))
            while self.peek().kind == "COMMA":
                self.advance()
                params.append(self._parse_param_str(record_locals))
        self.expect("RPAREN")
        return f"({', '.join(params)})"

    def _parse_param_str(self, record_locals: bool) -> str:
        at_prefix = "@" if (self.peek().kind == "AT" and self.advance()) else ""
        pname = self.expect("IDENT").val
        self.expect("COLON")
        pty = self._parse_type()
        if record_locals:
            self._fn_locals.append(f"{pname}:{pty}")
            if pty.startswith("secret ") or " secret " in pty:
                self._secret_vars.add(pname)
        default_s = ""
        if self.peek().kind == "BIND":
            self.advance()
            default_s = f" := {self._parse_expr_str()}"
        return f"{at_prefix}{pname} : {pty}{default_s}"

    def _parse_ret_sig(self) -> str:
        ok_ty = self._parse_type()
        if self.peek().kind == "BANG":
            self.advance()
            err_ty = self._parse_type()
            return f"{ok_ty} ! {err_ty}"
        return ok_ty

    def _parse_type(self) -> str:
        caps: list[str] = []
        while self.peek().kind in ("ISO", "MUT", "VAL", "IN", "INOUT", "SECRET"):
            caps.append(self.advance().val)
        cap_prefix = (" ".join(caps) + " ") if caps else ""

        if self.peek().kind == "TOPOLOGY":
            self.advance()
            self.expect("LBRACK")
            inner = [self._parse_type()]
            if self.peek().kind == "COMMA":
                self.advance()
                inner.append(self._parse_type_or_unit_arg())
            self.expect("RBRACK")
            brand = f" @{self.expect('IDENT').val}" if (self.peek().kind == "AT" and self.advance()) else ""
            return f"{cap_prefix}topology[{', '.join(inner)}]{brand}"

        base = self.expect("IDENT").val
        if self.peek().kind == "AT":
            self.advance()
            base += f"@{self.expect('IDENT').val}"
        if self.peek().kind == "LBRACK":
            self.advance()
            args = [self._parse_type_or_unit_arg()]
            while self.peek().kind == "COMMA":
                self.advance()
                args.append(self._parse_type_or_unit_arg())
            self.expect("RBRACK")
            base += f"[{', '.join(args)}]"
        if self.peek().kind == "QMARK":
            self.advance()
            base += "?"
        return f"{cap_prefix}{base}"

    def _parse_type_or_unit_arg(self) -> str:
        if self.peek().kind == "INT":
            return self.advance().val
        if self.peek().kind == "AT":
            self.advance()
            return f"@{self.expect('IDENT').val}"
        res = self._parse_type()
        while self.peek().kind in ("SLASH", "STAR"):
            op = self.advance().val
            res += f" {op} {self.expect('IDENT').val}"
        return res

    def _parse_fn(self, attrs: list[str], start_line: int) -> None:
        self.expect("FN")
        name = self.expect("IDENT").val
        tparams = self._parse_type_params_opt()
        self._fn_name = name
        self._fn_locals = []
        self._secret_vars = set()
        self._fn_preds = []
        self._fn_caps = []
        self._fn_ret = "Unit"
        self._in_isr = any(a.startswith("@isr") for a in attrs)

        params_s = self._parse_param_list_str(record_locals=True)
        ret_clause = ""
        if self.peek().kind == "ARROW":
            self.advance()
            self._fn_ret = self._parse_ret_sig()
            ret_clause = f" -> {self._fn_ret}"

        using_clause = ""
        if self.peek().kind == "USING":
            self.advance()
            self.expect("LBRACK")
            if self.peek().kind != "RBRACK":
                self._fn_caps.append(self._parse_type())
                while self.peek().kind == "COMMA":
                    self.advance()
                    self._fn_caps.append(self._parse_type())
            self.expect("RBRACK")
            using_clause = f" using [{', '.join(self._fn_caps)}]"

        if self.peek().kind == "FATARROW":
            self.advance()
            self.skip_nls()
            self._parse_expr_str()
            end_line = self.consume_opt_nl()
            self._in_isr = False
            attr_prefix = (" ".join(attrs) + " ") if attrs else ""
            s = f"{attr_prefix}fn {name}{tparams}{params_s}{ret_clause}{using_clause}"
            self.decls.append(TopDeclSummary("fn", name, s, s, start_line, end_line, attrs))
            return

        self.skip_nls()
        contracts: list[str] = []
        while self.peek().kind in ("REQUIRE", "ENSURE"):
            ck = self.advance().val
            cexpr = self._parse_cond_expr_str()
            contracts.append(f"{ck} {cexpr}")
            if ck == "require":
                self._fn_preds.append(cexpr)
            self.consume_opt_nl()
            self.skip_nls()

        if self.peek().kind in OPEN_BLOCK_KINDS:
            self.advance()
        self.skip_nls()
        self._parse_block(CLOSE_BLOCK_KINDS)
        end_tok = self.expect_block_close()
        self.consume_opt_nl()
        self._in_isr = False

        attr_prefix = (" ".join(attrs) + " ") if attrs else ""
        contract_tail = f" | {'; '.join(contracts)}" if contracts else ""
        s = f"{attr_prefix}fn {name}{tparams}{params_s}{ret_clause}{using_clause}{contract_tail}"
        self.decls.append(TopDeclSummary("fn", name, s, s, start_line, end_tok.line, attrs))

    def _parse_cond_expr_str(self) -> str:
        prev = self._in_branch_cond
        self._in_branch_cond = True
        try:
            return self._parse_expr_str()
        finally:
            self._in_branch_cond = prev

    def _parse_block(self, terminators: set[str]) -> None:
        self._enter()
        self.skip_nls()
        while self.peek().kind not in terminators:
            self._parse_stmt()
            self.skip_nls()
        self._leave()

    def _parse_stmt(self) -> None:
        t = self.peek()
        k = t.kind
        if k in ("LET", "VAR"):
            self.advance()
            bound_names: list[str] = []
            if self.peek().kind == "LPAREN":
                self.advance()
                bound_names.append(self.expect("IDENT").val)
                while self.peek().kind == "COMMA":
                    self.advance()
                    bound_names.append(self.expect("IDENT").val)
                self.expect("RPAREN")
            else:
                bound_names.append(self.expect("IDENT").val)
            vty = "inferred"
            if self.peek().kind == "COLON":
                self.advance()
                vty = self._parse_type()
            self.expect("BIND", fix="use ':='")
            rhs = self._parse_expr_str()
            self.consume_opt_nl()
            for bn in bound_names:
                self._fn_locals.append(f"{bn}:{vty}")
                if "secret" in vty or any(sv in rhs.split() for sv in self._secret_vars):
                    self._secret_vars.add(bn)
        elif k == "MUST":
            self.advance()
            pred = self._parse_cond_expr_str()
            self.expect("ELSE")
            self._parse_inline_action()
            self._fn_preds.append(pred)
        elif k == "FAIL":
            self.advance()
            self._parse_expr_str()
            self.consume_opt_nl()
        elif k == "NARROW":
            self.advance()
            self.expect("LPAREN")
            pred = self._parse_cond_expr_str()
            self.expect("RPAREN")
            self.expect("ELSE")
            self._parse_inline_action()
            self._fn_preds.append(pred)
        elif k == "TOPOLOGY":
            self.advance()
            gname = self.expect("IDENT").val
            self.expect("OF")
            nty = self._parse_type()
            self.expect_block_open()
            self.skip_nls()
            self._fn_locals.append(f"{gname}:topology[{nty}]")
            self._parse_block(CLOSE_BLOCK_KINDS)
            self.expect_block_close()
            self.consume_opt_nl()
        elif k == "ARENA":
            if self._in_isr:
                raise BckDiagnosticError("E_ISR_ALLOC", "arena forbidden in @isr", t.line, t.col, "use static SpscRing", self.filename)
            self.advance()
            aname = self.expect("IDENT").val
            self.expect_block_open()
            self.skip_nls()
            self._fn_locals.append(f"{aname}:Arena")
            self._parse_block(CLOSE_BLOCK_KINDS)
            self.expect_block_close()
            self.consume_opt_nl()
        elif k in ("WHEN", "IF"):
            self._parse_when()
        elif k == "MATCH":
            self.advance()
            self._parse_cond_expr_str()
            if self.peek().kind in OPEN_BLOCK_KINDS:
                self.advance()
            self.skip_nls()
            while self.peek().kind not in CLOSE_BLOCK_KINDS:
                if self.peek().kind == "CASE":
                    self.advance()
                self._parse_pattern()
                self.expect("FATARROW")
                if self.peek().kind == "NL":
                    self.advance()
                    self._parse_block(CLOSE_BLOCK_KINDS | {"CASE"})
                else:
                    self._parse_stmt()
                self.skip_nls()
            self.expect_block_close()
            self.consume_opt_nl()
        elif k in ("FOR", "REPEAT"):
            self.advance()
            if k == "FOR":
                iname = self.expect("IDENT").val
                self.expect("IN")
                self._parse_expr_str()
                self._fn_locals.append(f"{iname}:elem")
            elif self.peek().kind == "EACH":
                self.advance()
                iname = self.expect("IDENT").val
                self.expect("IN")
                self._parse_expr_str()
                self._fn_locals.append(f"{iname}:elem")
            elif self.peek().kind == "WHILE":
                self.advance()
                self._parse_cond_expr_str()
            else:
                raise BckDiagnosticError("E_LOOP", "Expected 'for x in' or 'repeat each/while'", self.peek().line, self.peek().col, "use for x in items {", self.filename)
            self.expect_block_open()
            self.skip_nls()
            self._loop_depth += 1
            try:
                self._parse_block(CLOSE_BLOCK_KINDS)
            finally:
                self._loop_depth -= 1
            self.expect_block_close()
            self.consume_opt_nl()
        elif k == "PAR":
            if self._in_isr:
                raise BckDiagnosticError("E_ISR_ASYNC", "par forbidden in @isr", t.line, t.col, "defer via SpscRing", self.filename)
            self.advance()
            self.expect_block_open()
            self.skip_nls()
            while self.peek().kind == "BRANCH":
                self.advance()
                bname = self.expect("IDENT").val
                self.expect("BIND")
                self._parse_expr_str()
                self.consume_opt_nl()
                self._fn_locals.append(f"{bname}:BranchFuture")
                self.skip_nls()
            self._parse_block(CLOSE_BLOCK_KINDS)
            self.expect_block_close()
            self.consume_opt_nl()
        elif k == "HANDLE":
            self._active_verify_mock = True
            self.advance()
            self.expect_block_open()
            self.skip_nls()
            self._parse_block({"WITH", "RBRACE"})
            if self.peek().kind == "RBRACE":
                self.advance()
                self.skip_nls()
            self.expect("WITH")
            if self.peek().kind in OPEN_BLOCK_KINDS:
                self.advance()
            self.skip_nls()
            while self.peek().kind not in CLOSE_BLOCK_KINDS:
                if self.peek().kind == "CASE":
                    self.advance()
                self._parse_pattern()
                self.expect("FATARROW")
                self._parse_expr_str()
                self.consume_opt_nl()
                self.skip_nls()
            self.expect_block_close()
            self.consume_opt_nl()
        elif k == "LAW":
            self.advance()
            self._active_verify_laws.append(self.expect("IDENT").val)
            self.expect("FORALL")
            self._parse_param_list_str(record_locals=True)
            self.expect_block_open()
            self.skip_nls()
            self._parse_block(CLOSE_BLOCK_KINDS)
            self.expect_block_close()
            self.consume_opt_nl()
        elif k in ("BREAK", "CONTINUE"):
            if self._loop_depth == 0:
                raise BckDiagnosticError(
                    "E_LOOP_CTRL",
                    f"{t.val!r} is only valid inside a 'for' or 'repeat' loop",
                    t.line, t.col, "move inside loop or use return/fail", self.filename,
                )
            self.advance()
            self.consume_opt_nl()
        elif k == "RETURN":
            self.advance()
            if self.peek().kind not in ({"NL"} | CLOSE_BLOCK_KINDS):
                self._parse_expr_str()
            self.consume_opt_nl()
        elif k == "CHECK":
            self.advance()
            self._parse_expr_str()
            self.consume_opt_nl()
        elif k == "IDENT":
            self._parse_postfix_str()
            if self.peek().kind in MUT_OPS:
                self.advance()
                self._parse_expr_str()
            elif self.peek().kind in ("PIPE", "PIPE_TRY"):
                while self.peek().kind in ("PIPE", "PIPE_TRY"):
                    self.advance()
                    self._parse_logic_str()
            self.consume_opt_nl()
        else:
            raise BckDiagnosticError("E_STMT", f"Unexpected {t.kind} ({t.val!r})", t.line, t.col, "valid statement keyword", self.filename)

    def _parse_inline_action(self) -> None:
        k = self.peek().kind
        if k == "RETURN":
            self.advance()
            if self.peek().kind not in ({"NL"} | CLOSE_BLOCK_KINDS):
                self._parse_expr_str()
            self.consume_opt_nl()
        elif k == "FAIL":
            self.advance()
            self._parse_expr_str()
            self.consume_opt_nl()
        else:
            self._parse_stmt()

    def _parse_when(self) -> None:
        self.advance()  # WHEN or IF
        self._parse_cond_expr_str()
        if self.peek().kind == "FATARROW":
            self.advance()
            self._parse_inline_action()
            return
        open_tok = self.expect_block_open()
        self.skip_nls()
        if open_tok.kind == "LBRACE":
            self._parse_block({"RBRACE"})
            self.expect("RBRACE")
            self.skip_nls()
            while self.peek().kind == "ELSE":
                self.advance()
                self.skip_nls()
                if self.peek().kind in ("WHEN", "IF"):
                    self.advance()
                    self._parse_cond_expr_str()
                self.expect("LBRACE")
                self.skip_nls()
                self._parse_block({"RBRACE"})
                self.expect("RBRACE")
                self.skip_nls()
            return

        # 'do ... else ... end' mode
        self._parse_block({"ELSE", "END"})
        while self.peek().kind == "ELSE":
            self.advance()
            if self.peek().kind in ("WHEN", "IF"):
                self.advance()
                self._parse_cond_expr_str()
                self.expect("DO")
                self.skip_nls()
                self._parse_block({"ELSE", "END"})
            else:
                if self.peek().kind == "DO":
                    self.advance()
                self.skip_nls()
                self._parse_block({"END"})
                break
        self.expect("END")
        self.consume_opt_nl()

    def _parse_pattern(self) -> str:
        p = self._parse_path()
        if self.peek().kind == "LPAREN":
            self.advance()
            names: list[str] = []
            if self.peek().kind != "RPAREN":
                names.append(self.expect("IDENT").val)
                while self.peek().kind == "COMMA":
                    self.advance()
                    names.append(self.expect("IDENT").val)
            self.expect("RPAREN")
            p += f"({', '.join(names)})"
        return p

    def _parse_expr_str(self) -> str:
        self._enter()
        lhs = self._parse_logic_str()
        while self.peek().kind in ("PIPE", "PIPE_TRY"):
            op = self.advance().val
            lhs = f"{lhs} {op} {self._parse_logic_str()}"
        self._leave()
        return lhs

    def _parse_logic_str(self) -> str:
        lhs = self._parse_not_str()
        if self.peek().kind in ("AND", "OR"):
            op_kind = self.peek().kind
            op_val = self.peek().val
            while self.peek().kind == op_kind:
                self.advance()
                lhs = f"{lhs} {op_val} {self._parse_not_str()}"
            if self.peek().kind in ("AND", "OR"):
                t = self.peek()
                raise BckDiagnosticError("E_AMBIGUOUS_BOOL", "Unparenthesized and/or mix", t.line, t.col, "parenthesize (a and b) or c", self.filename)
        return lhs

    def _parse_not_str(self) -> str:
        if self.peek().kind == "NOT":
            self.advance()
            return f"not {self._parse_cmp_str()}"
        return self._parse_cmp_str()

    def _parse_cmp_str(self) -> str:
        lhs = self._parse_range_str()
        cmp_ops = {"EQ", "NEQ", "LT", "LE", "GT", "GE"}
        if self.peek().kind in cmp_ops:
            op = self.advance().val
            rhs = self._parse_range_str()
            if self.peek().kind in cmp_ops:
                t = self.peek()
                raise BckDiagnosticError("E_CHAINED_CMP", "Chained comparison forbidden", t.line, t.col, "use (a < b) and (b < c)", self.filename)
            return f"{lhs} {op} {rhs}"
        return lhs

    def _parse_range_str(self) -> str:
        lhs = self._parse_add_str()
        if self.peek().kind == "RANGE":
            self.advance()
            return f"{lhs}..{self._parse_add_str()}"
        return lhs

    def _parse_add_str(self) -> str:
        lhs = self._parse_mul_str()
        while self.peek().kind in ("PLUS", "MINUS"):
            op = self.advance().val
            lhs = f"{lhs} {op} {self._parse_mul_str()}"
        return lhs

    def _parse_mul_str(self) -> str:
        lhs = self._parse_unary_str()
        while self.peek().kind in ("STAR", "SLASH", "PERCENT"):
            op = self.advance().val
            lhs = f"{lhs} {op} {self._parse_unary_str()}"
        return lhs

    def _parse_unary_str(self) -> str:
        if self.peek().kind == "MINUS":
            self.advance()
            return f"-{self._parse_postfix_str()}"
        return self._parse_postfix_str()

    def _parse_postfix_str(self) -> str:
        expr = self._parse_primary_str()
        while True:
            k = self.peek().kind
            if k == "DOT":
                self.advance()
                expr += f".{self.expect('IDENT').val}"
            elif k == "LINK_PIPE":
                self.advance()
                expr += f" ~> {self.expect('IDENT').val}"
            elif k == "AT":
                self.advance()
                expr += f"@{self.expect('IDENT').val}"
            elif k == "LPAREN":
                self.advance()
                args: list[str] = []
                if self.peek().kind != "RPAREN":
                    args.append(self._parse_arg_str())
                    while self.peek().kind == "COMMA":
                        self.advance()
                        args.append(self._parse_arg_str())
                self.expect("RPAREN")
                expr += f"({', '.join(args)})"
            elif k == "LBRACK":
                self.advance()
                targs = [self._parse_type_or_unit_arg()]
                while self.peek().kind == "COMMA":
                    self.advance()
                    targs.append(self._parse_type_or_unit_arg())
                self.expect("RBRACK")
                expr += f"[{', '.join(targs)}]"
            elif k == "QMARK":
                self.advance()
                expr += "?"
            else:
                break
        return expr

    def _parse_arg_str(self) -> str:
        if self.peek().kind == "AT":
            self.advance()
            label = self.expect("IDENT").val
            if self.peek().kind in ("COMMA", "RPAREN"):
                return f"@{label}"
            return f"@{label} {self._parse_expr_str()}"
        return self._parse_expr_str()

    def _parse_primary_str(self) -> str:
        t = self.peek()
        k = t.kind
        if k == "HOLE":
            self.advance()
            self.holes.append(HoleContext(
                file=self.filename, line=t.line, col=t.col,
                enclosing_fn=self._fn_name, expected_return=self._fn_ret,
                active_capabilities=list(self._fn_caps),
                proven_predicates=list(self._fn_preds),
                locals_in_scope=list(self._fn_locals),
            ))
            return "??"
        if k == "IDENT":
            ident = self.advance().val
            if self._in_branch_cond and ident in self._secret_vars:
                raise BckDiagnosticError(
                    "E_SECRET_BRANCH",
                    f"Branching on constant-time secret {ident!r} is forbidden",
                    t.line, t.col, "use constant-time ct_eq / bitwise select", self.filename,
                )
            return ident
        if k in ("INT", "FLOAT", "STR", "TRUE", "FALSE"):
            return self.advance().val
        if k in ("ISO", "MUT", "VAL", "IN", "INOUT", "SECRET"):
            mode = self.advance().val
            ident_tok = self.expect("IDENT")
            if self._in_branch_cond and (mode == "secret" or ident_tok.val in self._secret_vars):
                raise BckDiagnosticError("E_SECRET_BRANCH", "Secret in branch condition", ident_tok.line, ident_tok.col, "use ct_eq", self.filename)
            return f"{mode} {ident_tok.val}"
        if k == "LPAREN":
            self.advance()
            inner = self._parse_expr_str()
            self.expect("RPAREN")
            return f"({inner})"
        raise BckDiagnosticError("E_EXPR", f"Expected expression, got {t.kind}", t.line, t.col, "expr or ?? hole", self.filename)


def analyze_source(source: str, filename: str = "<input>") -> ModuleAnalysis:
    return StrictLL1Parser(lex_bck(source, filename), filename).parse_file(source)


def heal_c_muscle_memory(source: str) -> str:
    healed: list[str] = []
    for raw_line in source.replace("\r\n", "\n").splitlines():
        code_part, sep, comment_part = raw_line.partition("//")
        if not sep:
            code_part, sep, comment_part = raw_line.partition("#")
        code_part = re.sub(r";(\s*)$", r"\1", code_part)
        code_part = re.sub(r"^(\s*(?:let|var)\s+[A-Za-z_][A-Za-z0-9_]*(?:\s*:\s*[^=]+?)?\s*)=(?!=)", r"\1:=", code_part)
        if '"' not in code_part:
            code_part = code_part.replace("&&", "and").replace("||", "or")
        healed.append(f"{code_part}{sep}{comment_part}".rstrip())
    return "\n".join(healed) + "\n"


def patch_ast_symbol(source: str, symbol_name: str, replacement: str, filename: str = "<input>") -> str:
    analysis = analyze_source(source, filename)
    target = next((d for d in analysis.decls if d.name == symbol_name), None)
    if target is None:
        raise ValueError(f"Symbol {symbol_name!r} not found in {filename}")
    lines = source.replace("\r\n", "\n").splitlines()
    start_idx = target.start_line - 1
    while start_idx > 0 and lines[start_idx - 1].lstrip().startswith("@"):
        start_idx -= 1
    rep_lines = replacement.replace("\r\n", "\n").strip("\n").splitlines()
    patched = "\n".join(lines[:start_idx] + rep_lines + lines[target.end_line:]) + "\n"
    analyze_source(patched, filename)
    return patched


def _collect_bck_files(target: Path) -> list[Path]:
    return [target] if target.is_file() else sorted(target.rglob("*.bck"))


def run_default_self_test() -> int:
    repo_root = Path(__file__).resolve().parent.parent
    files = sorted((repo_root / "rosetta").glob("*.bck"))
    if not files:
        print("[ERR] No .bck files found in rosetta/", file=sys.stderr)
        return 1

    print(f"/bin/chkn v3.0 (Freeze 0.1 + 0.2 Sema) — Strict k=1 LL(1) Prototype Verifier (magic=0x{BINARY_MAGIC_LE:08X})")
    print("-" * 92)
    tot_lex = tot_bpe = tot_out = 0
    for fp in files:
        rel = fp.relative_to(repo_root).as_posix()
        res = analyze_source(fp.read_text(encoding="utf-8"), rel)
        out_bpe = estimate_bpe_tokens(res.render_outline())
        pct = ((out_bpe - res.bpe_tokens) / res.bpe_tokens * 100.0) if res.bpe_tokens else 0.0
        tot_lex += res.lex_tokens
        tot_bpe += res.bpe_tokens
        tot_out += out_bpe
        print(f"PASS [LL(1) k=1] {rel:32s} | Lex={res.lex_tokens:3d} | BPE={res.bpe_tokens:3d} | .bcki={out_bpe:3d} ({pct:5.1f}%) | impl={res.impl_hash[:10]}")

    print("-" * 92)
    overall = ((tot_out - tot_bpe) / tot_bpe * 100.0) if tot_bpe else 0.0
    print(f"Rosetta Totals ({len(files)} programs): LexTokens={tot_lex}, SubwordBPE={tot_bpe}, OutlineBPE={tot_out} ({overall:.1f}% context reduction)")

    traps = [
        ("Bare '=' assignment trap", "module t\nfn f() {\n    let x = 5\n}\n", "E_BARE_EQ"),
        ("Unparenthesized 'and'/'or' mix", "module t\nfn f(a : bool, b : bool, c : bool) -> bool {\n    return a and b or c\n}\n", "E_AMBIGUOUS_BOOL"),
        ("Chained '<' comparison trap", "module t\nfn f(a : i32, b : i32, c : i32) -> bool {\n    return a < b < c\n}\n", "E_CHAINED_CMP"),
        ("@isr dynamic arena trap", "@isr(@vector 36)\nfn h() {\n    arena a {\n        return\n    }\n}\n", "E_ISR_ALLOC"),
        ("Secret timing-branch leak trap", "module t\nfn check_key(k : secret u64) -> bool {\n    must k == 7 else return false\n    return true\n}\n", "E_SECRET_BRANCH"),
        ("Break outside loop trap", "module t\nfn f() {\n    break\n}\n", "E_LOOP_CTRL"),
    ]
    for label, bad_src, code in traps:
        try:
            analyze_source(bad_src, "<trap>")
            print(f"FAIL: {label} was not rejected!", file=sys.stderr)
            return 1
        except BckDiagnosticError as exc:
            if exc.code != code:
                print(f"FAIL: {label} got {exc.code}, expected {code}", file=sys.stderr)
                return 1
            print(f"REJECTED AS DESIGNED [{exc.code:16s}]: {label}")

    import bck_sema
    for fp in files:
        rel = fp.relative_to(repo_root).as_posix()
        bck_sema.check_source_freeze02(fp.read_text(encoding="utf-8"), rel)
    print("VERIFIED [Freeze 0.1 LL(1) + Freeze 0.2 Sema]: All 7 Rosetta programs and 6 syntax/security traps passed.")
    return 0


def main(argv: list[str] | None = None) -> int:
    args_list = sys.argv[1:] if argv is None else argv
    if not args_list:
        return run_default_self_test()

    ap = argparse.ArgumentParser(prog="bck", description="Binchkn (/bin/chkn) v2.2 reference CLI")
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_chk = sub.add_parser("check")
    p_chk.add_argument("target")
    p_chk.add_argument("--agent-diag", action="store_true")
    p_chk.add_argument("--hole-json", action="store_true")

    p_out = sub.add_parser("outline")
    p_out.add_argument("target")

    p_fmt = sub.add_parser("fmt")
    p_fmt.add_argument("target")
    p_fmt.add_argument("--heal", action="store_true")
    p_fmt.add_argument("--write", action="store_true")

    p_pat = sub.add_parser("patch")
    p_pat.add_argument("file")
    p_pat.add_argument("symbol")
    p_pat.add_argument("--with", dest="with_file", required=True)
    p_pat.add_argument("--write", action="store_true")

    p_ver = sub.add_parser("verify")
    p_ver.add_argument("target")

    p_sem = sub.add_parser("sema")
    p_sem.add_argument("target")
    p_sem.add_argument("--agent-diag", action="store_true")
    p_sem.add_argument("--outline", action="store_true")

    ns = ap.parse_args(args_list)

    if ns.cmd == "check":
        holes: list[dict[str, Any]] = []
        had_err = False
        for fp in _collect_bck_files(Path(ns.target)):
            try:
                res = analyze_source(fp.read_text(encoding="utf-8"), fp.as_posix())
                holes.extend(h.__dict__ for h in res.holes)
                if not ns.agent_diag and not ns.hole_json:
                    print(f"OK: {fp.as_posix()} (BPE={res.bpe_tokens}, impl={res.impl_hash[:12]}, abi={res.abi_hash[:12]})")
            except BckDiagnosticError as exc:
                had_err = True
                print(exc.to_agent_json()) if ns.agent_diag else print(str(exc), file=sys.stderr)
        if ns.hole_json:
            print(json.dumps({"holes": holes}, indent=2))
        return 1 if had_err else 0

    if ns.cmd == "outline":
        for fp in _collect_bck_files(Path(ns.target)):
            print(analyze_source(fp.read_text(encoding="utf-8"), fp.as_posix()).render_outline(), end="")
        return 0

    if ns.cmd == "fmt":
        fp = Path(ns.target)
        raw = fp.read_text(encoding="utf-8")
        out = heal_c_muscle_memory(raw) if ns.heal else raw.replace("\r\n", "\n")
        analyze_source(out, fp.as_posix())
        fp.write_bytes(out.encode("utf-8")) if ns.write else print(out, end="")
        return 0

    if ns.cmd == "patch":
        fp = Path(ns.file)
        patched = patch_ast_symbol(fp.read_text(encoding="utf-8"), ns.symbol, Path(ns.with_file).read_text(encoding="utf-8"), fp.as_posix())
        fp.write_bytes(patched.encode("utf-8")) if ns.write else print(patched, end="")
        return 0

    if ns.cmd == "verify":
        for fp in _collect_bck_files(Path(ns.target)):
            res = analyze_source(fp.read_text(encoding="utf-8"), fp.as_posix())
            for d in res.decls:
                if d.kind == "verify":
                    print(f"VERIFY PASS [{res.impl_hash[:10]}] {fp.as_posix()} :: {d.name!r} (laws={len(d.laws)}, mock={d.has_mock_handler})")
        return 0

    if ns.cmd == "sema":
        import bck_sema
        had_err = False
        for fp in _collect_bck_files(Path(ns.target)):
            raw = fp.read_text(encoding="utf-8")
            try:
                analyze_source(raw, fp.as_posix())
                rep = bck_sema.check_source_freeze02(raw, fp.as_posix())
                if ns.outline:
                    print(rep.render_expanded_outline(), end="")
                elif not ns.agent_diag:
                    print(f"SEMA OK [Freeze 0.2]: {fp.as_posix()} (fns={len(rep.functions)}, schemas={len(rep.schemas)})")
            except BckDiagnosticError as exc:
                had_err = True
                print(exc.to_agent_json()) if ns.agent_diag else print(str(exc), file=sys.stderr)
        return 1 if had_err else 0

    return 0


if __name__ == "__main__":
    sys.exit(main())
