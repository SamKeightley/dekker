#!/usr/bin/env python3
"""
Binchkn & Dekker Unified Precision C-Brace LL(1) (k=1) Lexer, Parser,
Static Gate, Case-Folded @Field Pun Resolver, and .bcki Contract Outliner.

Implements the Unified Syntax Charter:
  - Strict k=1 LL(1) stateless lexing (zero symbol-table feedback)
  - Bracket partition: { ... } scopes | [ ... ] types/units/caps/exports | ( ... ) args
  - Canonical same-line `{` with optional NL before `{` (e.g. after multi-line require/ensure)
  - Zero `;` (E_SEMICOLON), zero bare `=` (E_BARE_EQ), zero `<T>` generics
  - Prefix `@Attr` annotations (`@profile`, `@isr`, `@StrictEpoch`, `@Vectorize`, `@since`, `@tail`)
  - `PascalCase` API / `camelCase` locals with first-letter ASCII case-folded `@Field` punning
  - Static safety gates: E_BARE_EQ, E_SEMICOLON, E_CHAINED_CMP, E_AMBIGUOUS_BOOL,
    E_ISR_ALLOC, E_ISR_ASYNC, E_SECRET_BRANCH, E_LOOP_CTRL
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import json
from pathlib import Path
import re
import sys
from typing import Dict, List, Optional, Set, Tuple


KEYWORDS: Set[str] = {
    "module", "exports", "import", "const", "schema", "region", "variant", "state",
    "effect", "fn", "verify", "law", "forall", "let", "mut", "return", "fail",
    "must", "narrow", "else", "when", "match", "for", "parallel", "repeat", "each",
    "while", "in", "inout", "iso", "val", "secret", "break", "continue", "arena",
    "topology", "as", "par", "branch", "handle", "with", "resume", "check", "prove",
    "require", "ensure", "invariant", "using", "pick", "and", "or", "not", "true",
    "false", "Some", "None", "Ok", "Err",
}

MULTI_OPS: List[Tuple[str, str]] = [
    (":=", "COLON_EQ"),
    ("<-", "LARROW"),
    ("->", "RARROW"),
    ("=>", "FAT_ARROW"),
    ("|>", "PIPE"),
    ("?>", "QPIPE"),
    ("~>", "TILDE_GT"),
    ("??", "HOLE"),
    ("..", "DOTDOT"),
    ("==", "EQEQ"),
    ("!=", "NEQ"),
    ("<=", "LTE"),
    (">=", "GTE"),
    ("+=", "PLUS_EQ"),
    ("-=", "MINUS_EQ"),
    ("*=", "STAR_EQ"),
    ("/=", "SLASH_EQ"),
]

SINGLE_OPS: Dict[str, str] = {
    "{": "LBRACE",
    "}": "RBRACE",
    "[": "LBRACK",
    "]": "RBRACK",
    "(": "LPAREN",
    ")": "RPAREN",
    ":": "COLON",
    ",": "COMMA",
    ".": "DOT",
    "@": "AT",
    "!": "BANG",
    "?": "QUESTION",
    "|": "BAR",
    "&": "AMP",
    "^": "CARET",
    "+": "PLUS",
    "-": "MINUS",
    "*": "STAR",
    "/": "SLASH",
    "%": "PERCENT",
    "<": "LT",
    ">": "GT",
    "=": "EQ",
    ";": "SEMI",
}

CMP_KINDS: Set[str] = {"EQEQ", "NEQ", "LT", "LTE", "GT", "GTE"}
ASSIGN_KINDS: Set[str] = {"LARROW", "PLUS_EQ", "MINUS_EQ", "STAR_EQ", "SLASH_EQ"}
CAP_MODES: Set[str] = {"IN", "INOUT", "ISO", "MUT", "VAL", "SECRET"}


@dataclass(frozen=True)
class Token:
    kind: str
    val: str
    line: int
    col: int


class BckDiagnosticError(Exception):
    def __init__(self, code: str, msg: str, line: int, col: int, fix: str, filename: str = "<mem>"):
        super().__init__(f"{filename}:{line}:{col}: {code}: {msg}")
        self.code = code
        self.msg = msg
        self.line = line
        self.col = col
        self.fix = fix
        self.filename = filename

    def to_agent_json(self) -> str:
        return json.dumps({
            "code": self.code,
            "loc": f"{self.filename}:{self.line}:{self.col}",
            "msg": self.msg,
            "fix": self.fix,
        })


def case_fold_field_to_local(field_name: str) -> str:
    """First-letter ASCII case-fold for canonical @Field punning (e.g. Version -> version)."""
    if not field_name:
        return field_name
    return field_name[0].lower() + field_name[1:]


def lex(src: str, filename: str = "<mem>") -> List[Token]:
    """Stateless O(N) lexer; suppresses NL inside (...) and [...]."""
    tokens: List[Token] = []
    i = 0
    n = len(src)
    line = 1
    col = 1
    paren_depth = 0
    brack_depth = 0

    # Allow Unix shebang on line 1 for @profile(script)
    if src.startswith("#!"):
        while i < n and src[i] != "\n":
            i += 1

    while i < n:
        ch = src[i]

        if ch in (" ", "\t", "\r"):
            i += 1
            col += 1
            continue

        if ch == "\n":
            if paren_depth == 0 and brack_depth == 0:
                if not tokens or tokens[-1].kind != "NL":
                    tokens.append(Token("NL", "\n", line, col))
            i += 1
            line += 1
            col = 1
            continue

        # Line comment //
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            while i < n and src[i] != "\n":
                i += 1
            continue

        # String literal
        if ch == '"':
            start_col = col
            i += 1
            col += 1
            buf = ['"']
            while i < n and src[i] != '"':
                if src[i] == "\\" and i + 1 < n:
                    buf.append(src[i])
                    buf.append(src[i + 1])
                    i += 2
                    col += 2
                elif src[i] == "\n":
                    raise BckDiagnosticError("E_UNTERM_STR", "Unterminated string literal", line, start_col, 'close with "', filename)
                else:
                    buf.append(src[i])
                    i += 1
                    col += 1
            if i >= n:
                raise BckDiagnosticError("E_UNTERM_STR", "Unterminated string literal", line, start_col, 'close with "', filename)
            buf.append('"')
            i += 1
            col += 1
            tokens.append(Token("STRING", "".join(buf), line, start_col))
            continue

        # Char literal
        if ch == "'":
            start_col = col
            i += 1
            col += 1
            buf = ["'"]
            if i < n and src[i] == "\\" and i + 1 < n:
                buf.append(src[i])
                buf.append(src[i + 1])
                i += 2
                col += 2
            elif i < n and src[i] != "'":
                buf.append(src[i])
                i += 1
                col += 1
            if i >= n or src[i] != "'":
                raise BckDiagnosticError("E_UNTERM_CHAR", "Unterminated character literal", line, start_col, "close with '", filename)
            buf.append("'")
            i += 1
            col += 1
            tokens.append(Token("CHAR", "".join(buf), line, start_col))
            continue

        # Number literal (hex / bin / dec / float with '_')
        if ch.isdigit():
            start_col = col
            j = i
            if src[j:j + 2] in ("0x", "0X", "0b", "0B"):
                j += 2
                while j < n and (src[j].isalnum() or src[j] == "_"):
                    j += 1
            else:
                while j < n and (src[j].isdigit() or src[j] == "_"):
                    j += 1
                if j + 1 < n and src[j] == "." and src[j + 1].isdigit():
                    j += 1
                    while j < n and (src[j].isdigit() or src[j] == "_"):
                        j += 1
            val = src[i:j]
            tokens.append(Token("NUMBER", val, line, start_col))
            col += (j - i)
            i = j
            continue

        # Identifier or keyword
        if ch.isalpha() or ch == "_":
            start_col = col
            j = i
            while j < n and (src[j].isalnum() or src[j] == "_"):
                j += 1
            val = src[i:j]
            kind = val.upper() if val in KEYWORDS else "IDENT"
            tokens.append(Token(kind, val, line, start_col))
            col += (j - i)
            i = j
            continue

        # Multi-character operators
        matched = False
        for sym, kind in MULTI_OPS:
            if src.startswith(sym, i):
                tokens.append(Token(kind, sym, line, col))
                i += len(sym)
                col += len(sym)
                matched = True
                break
        if matched:
            continue

        # Single-character operators & hard lexical rejections
        if ch == ";":
            raise BckDiagnosticError(
                "E_SEMICOLON",
                "Semicolons are forbidden in Precision C-Brace syntax",
                line, col, "remove ';' (statements are newline-terminated)", filename,
            )

        if ch in SINGLE_OPS:
            kind = SINGLE_OPS[ch]
            if kind == "EQ":
                raise BckDiagnosticError(
                    "E_BARE_EQ",
                    "Standalone '=' is forbidden in Precision C-Brace syntax",
                    line, col, "use ':=' for binding, '<-' for mutation, or '==' for equality", filename,
                )
            if kind == "LPAREN":
                paren_depth += 1
            elif kind == "RPAREN":
                paren_depth = max(0, paren_depth - 1)
            elif kind == "LBRACK":
                brack_depth += 1
            elif kind == "RBRACK":
                brack_depth = max(0, brack_depth - 1)
            tokens.append(Token(kind, ch, line, col))
            i += 1
            col += 1
            continue

        raise BckDiagnosticError("E_LEX", f"Unexpected character {ch!r}", line, col, "remove or replace character", filename)

    tokens.append(Token("EOF", "", line, col))
    return tokens


@dataclass
class HoleInfo:
    fn_name: str
    line: int
    col: int
    return_type: str
    capabilities: List[str]
    locals_in_scope: List[str]
    proven_facts: List[str]


@dataclass
class ParseReport:
    filename: str
    profile: Optional[str] = None
    module_name: Optional[str] = None
    exports: List[str] = field(default_factory=list)
    outline_lines: List[str] = field(default_factory=list)
    holes: List[HoleInfo] = field(default_factory=list)
    case_folded_puns: List[Tuple[str, str]] = field(default_factory=list)
    token_count: int = 0


class Parser:
    """Strict k=1 LL(1) recursive-descent parser for Precision C-Brace."""

    def __init__(self, tokens: List[Token], filename: str = "<mem>"):
        self.tokens = tokens
        self.filename = filename
        self.pos = 0
        self.report = ParseReport(filename=filename, token_count=max(0, len(tokens) - 1))

        # Per-function static gate state
        self._fn_name = "<top>"
        self._fn_ret = "Unit"
        self._fn_caps: List[str] = []
        self._fn_locals: List[str] = []
        self._fn_facts: List[str] = []
        self._secret_vars: Set[str] = set()
        self._in_isr = False
        self._loop_depth = 0
        self._in_cond = False

    def peek(self) -> Token:
        return self.tokens[self.pos]

    def advance(self) -> Token:
        t = self.tokens[self.pos]
        if self.pos < len(self.tokens) - 1:
            self.pos += 1
        return t

    def skip_nls(self) -> None:
        while self.peek().kind == "NL":
            self.advance()

    def consume_opt_nl(self) -> None:
        if self.peek().kind == "NL":
            self.advance()

    def expect(self, kind: str, fix: str = "") -> Token:
        t = self.peek()
        if t.kind != kind:
            raise BckDiagnosticError(
                "E_PARSE",
                f"Expected {kind}, found {t.kind} ({t.val!r})",
                t.line, t.col, fix or f"insert {kind}", self.filename,
            )
        return self.advance()

    def expect_label_name(self) -> Token:
        """Accept IDENT or contextual keyword right after '@' (strictly k=1)."""
        t = self.peek()
        if t.kind == "IDENT" or t.val in KEYWORDS:
            return self.advance()
        raise BckDiagnosticError(
            "E_PARSE",
            f"Expected label name after '@', found {t.kind} ({t.val!r})",
            t.line, t.col, "provide identifier after '@'", self.filename,
        )

    def expect_block_open(self) -> None:
        """Canonical same-line `{`, while allowing optional NL before `{` (k=1 LL(1))."""
        self.skip_nls()
        self.expect("LBRACE", "open block with '{'")
        self.skip_nls()

    def parse_file(self) -> ParseReport:
        self.skip_nls()
        while self.peek().kind != "EOF":
            attrs = self._parse_attrs()
            self.skip_nls()
            k = self.peek().kind
            if k == "EOF":
                break
            if k == "MODULE":
                self._parse_module(attrs)
            elif k == "IMPORT":
                self._parse_import()
            elif k == "CONST":
                self._parse_const(attrs)
            elif k == "STATE":
                self._parse_state(attrs)
            elif k in ("SCHEMA", "REGION"):
                self._parse_schema_or_region(attrs)
            elif k == "VARIANT":
                self._parse_variant(attrs)
            elif k == "EFFECT":
                self._parse_effect(attrs)
            elif k == "FN":
                self._parse_fn(attrs, in_effect=False)
            elif k == "VERIFY":
                self._parse_verify()
            elif k == "LBRACK":
                t = self.peek()
                raise BckDiagnosticError(
                    "E_LEGACY_ATTR",
                    "Prefix '[Attr]' annotations are deprecated in Precision C-Brace",
                    t.line, t.col, "rewrite '[Attr]' as '@Attr'", self.filename,
                )
            else:
                t = self.peek()
                raise BckDiagnosticError(
                    "E_TOP_DECL",
                    f"Unexpected token {t.val!r} at top level",
                    t.line, t.col, "expected module/import/const/state/schema/region/variant/effect/fn/verify", self.filename,
                )
            self.skip_nls()
        return self.report

    # ── Annotations ──────────────────────────────────────────────────────────

    def _parse_attrs(self) -> List[str]:
        attrs: List[str] = []
        while self.peek().kind == "AT":
            self.advance()
            name = self.expect("IDENT").val
            text = f"@{name}"
            if self.peek().kind == "LPAREN":
                raw = self._parse_balanced_group("LPAREN", "RPAREN")
                text += raw
                if name == "profile":
                    self.report.profile = raw.strip("()")
                    self.report.outline_lines.append(text)
            attrs.append(text)
            self.skip_nls()
        return attrs

    def _parse_balanced_group(self, open_k: str, close_k: str) -> str:
        t0 = self.expect(open_k)
        parts = [t0.val]
        depth = 1
        while depth > 0 and self.peek().kind != "EOF":
            t = self.advance()
            if t.kind == open_k:
                depth += 1
            elif t.kind == close_k:
                depth -= 1
            if t.kind != "NL":
                parts.append(t.val)
        return " ".join(parts).replace("( ", "(").replace(" )", ")").replace("[ ", "[").replace(" ]", "]")

    # ── Top-level declarations ───────────────────────────────────────────────

    def _parse_module(self, attrs: List[str]) -> None:
        self.expect("MODULE")
        mod_parts = [self.expect("IDENT").val]
        while self.peek().kind == "DOT":
            self.advance()
            mod_parts.append(self.expect("IDENT").val)
        self.report.module_name = ".".join(mod_parts)
        exports: List[str] = []
        if self.peek().kind == "EXPORTS":
            self.advance()
            self.expect("LBRACK")
            while self.peek().kind not in ("RBRACK", "EOF"):
                exports.append(self.expect("IDENT").val)
                if self.peek().kind == "COMMA":
                    self.advance()
            self.expect("RBRACK")
        self.report.exports = exports
        self.report.outline_lines.append(f"module {self.report.module_name} exports [{', '.join(exports)}]")
        self.consume_opt_nl()

    def _parse_import(self) -> None:
        self.expect("IMPORT")
        parts = [self.expect("IDENT").val]
        while self.peek().kind == "DOT":
            self.advance()
            parts.append(self.expect("IDENT").val)
        self.consume_opt_nl()

    def _parse_const(self, attrs: List[str]) -> None:
        self.expect("CONST")
        name = self.expect("IDENT").val
        self.expect("COLON")
        ty = self._parse_type()
        self.expect("COLON_EQ")
        self._parse_expr()
        self.report.outline_lines.append(f"const {name} : {ty}")
        self.consume_opt_nl()

    def _parse_state(self, attrs: List[str]) -> None:
        self.expect("STATE")
        name = self.expect("IDENT").val
        self.expect_block_open()
        tags = [self.expect("IDENT").val]
        while self.peek().kind == "BAR":
            self.advance()
            self.skip_nls()
            tags.append(self.expect("IDENT").val)
        self.skip_nls()
        self.expect("RBRACE")
        self.report.outline_lines.append(f"state {name} {{ {' | '.join(tags)} }}")
        self.consume_opt_nl()

    def _parse_schema_or_region(self, attrs: List[str]) -> None:
        kw = self.advance().val
        name = self.expect("IDENT").val
        tparams = self._parse_opt_type_params()
        if self.peek().kind == "COLON_EQ":
            self.advance()
            base_ty = self._parse_type()
            self.expect("PICK")
            picked = self._parse_balanced_group("LBRACK", "RBRACK")
            self.report.outline_lines.append(f"{kw} {name}{tparams} := {base_ty} pick {picked}")
            self.consume_opt_nl()
            return

        self.expect_block_open()
        fields_out: List[str] = []
        while self.peek().kind not in ("RBRACE", "EOF"):
            f_attrs = self._parse_attrs()
            if self.peek().kind == "INVARIANT":
                self.advance()
                self._parse_cond_expr()
                self.skip_nls()
                continue
            fnames = [self.expect("IDENT").val]
            while self.peek().kind == "COMMA":
                self.advance()
                fnames.append(self.expect("IDENT").val)
            self.expect("COLON")
            fty = self._parse_type()
            if self.peek().kind == "COLON_EQ":
                self.advance()
                self._parse_expr()
            prefix = (" ".join(f_attrs) + " ") if f_attrs else ""
            fields_out.append(f"{prefix}{', '.join(fnames)} : {fty}")
            self.skip_nls()
        self.expect("RBRACE")
        attr_prefix = (" ".join(attrs) + " ") if attrs else ""
        self.report.outline_lines.append(f"{attr_prefix}{kw} {name}{tparams} {{ {'; '.join(fields_out)} }}")
        self.consume_opt_nl()

    def _parse_variant(self, attrs: List[str]) -> None:
        self.expect("VARIANT")
        name = self.expect("IDENT").val
        tparams = self._parse_opt_type_params()
        self.expect_block_open()
        cases: List[str] = []
        while self.peek().kind not in ("RBRACE", "EOF"):
            cname = self.expect("IDENT").val
            if self.peek().kind == "LPAREN":
                payload = self._parse_balanced_group("LPAREN", "RPAREN")
                cases.append(f"{cname}{payload}")
            else:
                cases.append(cname)
            self.skip_nls()
        self.expect("RBRACE")
        self.report.outline_lines.append(f"variant {name}{tparams} {{ {' | '.join(cases)} }}")
        self.consume_opt_nl()

    def _parse_effect(self, attrs: List[str]) -> None:
        self.expect("EFFECT")
        name = self.expect("IDENT").val
        self.expect_block_open()
        ops: List[str] = []
        while self.peek().kind not in ("RBRACE", "EOF"):
            op_attrs = self._parse_attrs()
            sig = self._parse_fn(op_attrs, in_effect=True)
            ops.append(sig)
            self.skip_nls()
        self.expect("RBRACE")
        self.report.outline_lines.append(f"effect {name} {{ {' ; '.join(ops)} }}")
        self.consume_opt_nl()

    def _parse_fn(self, attrs: List[str], in_effect: bool) -> str:
        self.expect("FN")
        name = self.expect("IDENT").val
        tparams = self._parse_opt_type_params()
        self.expect("LPAREN")

        prev_state = (
            self._fn_name, self._fn_ret, self._fn_caps,
            self._fn_locals, self._fn_facts, self._secret_vars,
            self._in_isr, self._loop_depth,
        )
        self._fn_name = name
        self._fn_ret = "Unit"
        self._fn_caps = []
        self._fn_locals = []
        self._fn_facts = []
        self._secret_vars = set()
        self._in_isr = any(a.startswith("@isr") for a in attrs)
        self._loop_depth = 0

        params_out: List[str] = []
        while self.peek().kind not in ("RPAREN", "EOF"):
            is_flag = False
            if self.peek().kind == "AT":
                self.advance()
                is_flag = True
            pname = self.expect("IDENT").val
            self.expect("COLON")
            pty = self._parse_type()
            if "secret " in pty:
                self._secret_vars.add(pname)
            self._fn_locals.append(f"{pname}:{pty}")
            default_part = ""
            if self.peek().kind == "COLON_EQ":
                self.advance()
                self._parse_expr()
                default_part = " := ..."
            params_out.append(f"{'@' if is_flag else ''}{pname} : {pty}{default_part}")
            if self.peek().kind == "COMMA":
                self.advance()
        self.expect("RPAREN")

        ret_part = ""
        if self.peek().kind == "RARROW":
            self.advance()
            ret_ty = self._parse_type()
            self._fn_ret = ret_ty
            ret_part = f" -> {ret_ty}"

        using_part = ""
        if self.peek().kind == "USING":
            self.advance()
            self.expect("LBRACK")
            caps: List[str] = []
            while self.peek().kind not in ("RBRACK", "EOF"):
                caps.append(self.expect("IDENT").val)
                if self.peek().kind == "COMMA":
                    self.advance()
            self.expect("RBRACK")
            self._fn_caps = caps
            using_part = f" using [{', '.join(caps)}]"

        contracts: List[str] = []
        while True:
            self.skip_nls()
            if self.peek().kind in ("REQUIRE", "ENSURE"):
                ck = self.advance().val
                expr_txt = self._parse_cond_expr()
                self._fn_facts.append(f"{ck} {expr_txt}")
                contracts.append(f"{ck} {expr_txt}")
            else:
                break

        attr_str = (" ".join(attrs) + " ") if attrs else ""
        contract_str = (" | " + " | ".join(contracts)) if contracts else ""
        sig = f"{attr_str}fn {name}{tparams}({', '.join(params_out)}){ret_part}{using_part}{contract_str}"

        if not in_effect:
            self.report.outline_lines.append(sig)
            if self.peek().kind == "FAT_ARROW":
                self.advance()
                self.skip_nls()
                self._parse_expr()
                self.consume_opt_nl()
            else:
                self.expect_block_open()
                self._parse_block()
                self.expect("RBRACE")
                self.consume_opt_nl()

        (
            self._fn_name, self._fn_ret, self._fn_caps,
            self._fn_locals, self._fn_facts, self._secret_vars,
            self._in_isr, self._loop_depth,
        ) = prev_state
        return sig

    def _parse_verify(self) -> None:
        self.expect("VERIFY")
        self.expect("STRING")
        self.expect_block_open()
        self._parse_block()
        self.expect("RBRACE")
        self.consume_opt_nl()

    # ── Types ────────────────────────────────────────────────────────────────

    def _parse_opt_type_params(self) -> str:
        if self.peek().kind != "LBRACK":
            return ""
        return self._parse_balanced_group("LBRACK", "RBRACK")

    def _parse_type(self) -> str:
        parts: List[str] = []
        while self.peek().kind in CAP_MODES:
            parts.append(self.advance().val)
        if self.peek().kind == "TOPOLOGY":
            parts.append(self.advance().val)
        else:
            parts.append(self.expect("IDENT").val)
        while self.peek().kind == "DOT":
            self.advance()
            parts.append("." + self.expect("IDENT").val)
        if self.peek().kind == "LBRACK":
            parts.append(self._parse_balanced_group("LBRACK", "RBRACK"))
        while self.peek().kind == "AT":
            self.advance()
            parts.append("@" + self.expect("IDENT").val)
        if self.peek().kind == "BANG":
            self.advance()
            err_ty = self._parse_type()
            parts.append(f" ! {err_ty}")
        return " ".join(parts).replace(" .", ".").replace(" [", "[").replace(" @", "@").replace("  !", " !")

    # ── Statements & Blocks ──────────────────────────────────────────────────

    def _parse_block(self) -> None:
        self.skip_nls()
        while self.peek().kind not in ("RBRACE", "EOF"):
            self._parse_stmt()
            self.skip_nls()

    def _parse_stmt(self) -> None:
        t = self.peek()
        k = t.kind

        if k == "LET":
            self.advance()
            if self.peek().kind == "MUT":
                self.advance()
            if self.peek().kind == "LPAREN":
                # Tuple destructuring: let (a, b) := expr
                self.advance()
                while self.peek().kind not in ("RPAREN", "EOF"):
                    vname = self.expect("IDENT").val
                    self._fn_locals.append(f"{vname}:inferred")
                    if self.peek().kind == "COMMA":
                        self.advance()
                self.expect("RPAREN")
                self.expect("COLON_EQ")
                self._parse_expr()
            else:
                vname = self.expect("IDENT").val
                vty = "inferred"
                if self.peek().kind == "COLON":
                    self.advance()
                    vty = self._parse_type()
                    if "secret " in vty:
                        self._secret_vars.add(vname)
                self._fn_locals.append(f"{vname}:{vty}")
                self.expect("COLON_EQ")
                self._parse_expr()
            self.consume_opt_nl()
            return

        if k in ("BREAK", "CONTINUE"):
            if self._loop_depth == 0:
                raise BckDiagnosticError(
                    "E_LOOP_CTRL",
                    f"{t.val!r} is only valid inside a 'for' or 'repeat' loop",
                    t.line, t.col, "move inside a loop or use return/fail", self.filename,
                )
            self.advance()
            self.consume_opt_nl()
            return

        if k == "RETURN":
            self.advance()
            if self.peek().kind not in ("NL", "RBRACE", "EOF"):
                self._parse_expr()
            self.consume_opt_nl()
            return

        if k == "FAIL":
            self.advance()
            self._parse_expr()
            self.consume_opt_nl()
            return

        if k in ("MUST", "NARROW"):
            kw = self.advance().val
            cond_txt = self._parse_cond_expr()
            self._fn_facts.append(f"{kw} {cond_txt}")
            self.expect("ELSE")
            self._parse_inline_action()
            self.consume_opt_nl()
            return

        if k == "WHEN":
            self.advance()
            self._parse_cond_expr()
            if self.peek().kind == "FAT_ARROW":
                self.advance()
                self._parse_inline_action()
            else:
                self.expect_block_open()
                self._parse_block()
                self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k in ("FOR", "PARALLEL", "REPEAT"):
            if k == "PARALLEL":
                if self._in_isr:
                    raise BckDiagnosticError("E_ISR_ASYNC", "'parallel' is forbidden inside @isr", t.line, t.col, "use sequential loop in @isr", self.filename)
                self.advance()
                self.expect("FOR")
                iname = self.expect("IDENT").val
                self.expect("IN")
                self._parse_expr()
                self._fn_locals.append(f"{iname}:elem")
            elif k == "FOR":
                self.advance()
                iname = self.expect("IDENT").val
                self.expect("IN")
                self._parse_expr()
                self._fn_locals.append(f"{iname}:elem")
            else:
                self.advance()
                if self.peek().kind == "EACH":
                    self.advance()
                    iname = self.expect("IDENT").val
                    self.expect("IN")
                    self._parse_expr()
                    self._fn_locals.append(f"{iname}:elem")
                else:
                    self.expect("WHILE")
                    self._parse_cond_expr()
            self.expect_block_open()
            self._loop_depth += 1
            try:
                self._parse_block()
            finally:
                self._loop_depth -= 1
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "MATCH":
            self.advance()
            self._parse_cond_expr()
            self.expect_block_open()
            while self.peek().kind not in ("RBRACE", "EOF"):
                self._parse_pattern()
                self.expect("FAT_ARROW")
                if self.peek().kind == "LBRACE":
                    self.expect_block_open()
                    self._parse_block()
                    self.expect("RBRACE")
                else:
                    self._parse_inline_action()
                self.skip_nls()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "ARENA":
            if self._in_isr:
                raise BckDiagnosticError("E_ISR_ALLOC", "'arena' allocation is forbidden inside @isr", t.line, t.col, "use static ring/slab passed by caller", self.filename)
            self.advance()
            if self.peek().kind == "IDENT":
                self.advance()
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "TOPOLOGY":
            self.advance()
            self._parse_balanced_group("LBRACK", "RBRACK")
            self.expect("AT")
            self.expect("IDENT")
            self.expect("AS")
            pname = self.expect("IDENT").val
            self._fn_locals.append(f"{pname}:topology")
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "PAR":
            if self._in_isr:
                raise BckDiagnosticError("E_ISR_ASYNC", "'par' concurrency is forbidden inside @isr", t.line, t.col, "remove 'par' inside @isr", self.filename)
            self.advance()
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "BRANCH":
            self.advance()
            bname = self.expect("IDENT").val
            self._fn_locals.append(f"{bname}:branch")
            self.expect("COLON_EQ")
            self._parse_expr()
            self.consume_opt_nl()
            return

        if k == "HANDLE":
            self.advance()
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.skip_nls()
            self.expect("WITH")
            self.expect_block_open()
            while self.peek().kind not in ("RBRACE", "EOF"):
                self._parse_expr()
                self.expect("FAT_ARROW")
                self._parse_inline_action()
                self.skip_nls()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k in ("CHECK", "PROVE"):
            self.advance()
            self._parse_cond_expr()
            self.consume_opt_nl()
            return

        if k == "LAW":
            self.advance()
            self.expect("IDENT")
            self.expect("FORALL")
            self._parse_balanced_group("LPAREN", "RPAREN")
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        # Expression or assignment statement
        self._parse_expr()
        if self.peek().kind in ASSIGN_KINDS:
            self.advance()
            self._parse_expr()
        self.consume_opt_nl()

    def _parse_inline_action(self) -> None:
        k = self.peek().kind
        if k == "RETURN":
            self.advance()
            if self.peek().kind not in ("NL", "RBRACE", "EOF"):
                self._parse_expr()
        elif k == "FAIL":
            self.advance()
            self._parse_expr()
        elif k in ("BREAK", "CONTINUE"):
            if self._loop_depth == 0:
                t = self.peek()
                raise BckDiagnosticError("E_LOOP_CTRL", f"{t.val!r} outside loop", t.line, t.col, "move inside loop", self.filename)
            self.advance()
        else:
            self._parse_expr()
            if self.peek().kind in ASSIGN_KINDS:
                self.advance()
                self._parse_expr()

    def _parse_pattern(self) -> None:
        if self.peek().kind in ("IDENT", "SOME", "NONE", "OK", "ERR"):
            self.advance()
            if self.peek().kind == "LPAREN":
                self._parse_balanced_group("LPAREN", "RPAREN")
        else:
            self._parse_expr()

    # ── Expressions (Strict Precedence & Safety Gates) ───────────────────────

    def _parse_cond_expr(self) -> str:
        prev = self._in_cond
        self._in_cond = True
        try:
            return self._parse_expr()
        finally:
            self._in_cond = prev

    def _parse_expr(self) -> str:
        return self._parse_pipe()

    def _parse_pipe(self) -> str:
        left = self._parse_logic()
        while self.peek().kind in ("PIPE", "QPIPE"):
            op = self.advance().val
            right = self._parse_logic()
            left = f"{left} {op} {right}"
        return left

    def _parse_logic(self) -> str:
        left = self._parse_cmp()
        seen_op: Optional[str] = None
        while self.peek().kind in ("AND", "OR"):
            op_tok = self.advance()
            if seen_op is not None and seen_op != op_tok.kind:
                raise BckDiagnosticError(
                    "E_AMBIGUOUS_BOOL",
                    "Mixing 'and' and 'or' without explicit parentheses is forbidden",
                    op_tok.line, op_tok.col, "wrap sub-expressions in (...)", self.filename,
                )
            seen_op = op_tok.kind
            right = self._parse_cmp()
            left = f"{left} {op_tok.val} {right}"
        return left

    def _parse_cmp(self) -> str:
        left = self._parse_bit_or()
        if self.peek().kind in CMP_KINDS:
            op = self.advance()
            right = self._parse_bit_or()
            if self.peek().kind in CMP_KINDS:
                t2 = self.peek()
                raise BckDiagnosticError(
                    "E_CHAINED_CMP",
                    "Chained comparisons are forbidden (non-associative)",
                    t2.line, t2.col, "split using explicit 'and'", self.filename,
                )
            return f"{left} {op.val} {right}"
        return left

    def _parse_bit_or(self) -> str:
        left = self._parse_bit_xor()
        while self.peek().kind == "BAR":
            op = self.advance().val
            left = f"{left} {op} {self._parse_bit_xor()}"
        return left

    def _parse_bit_xor(self) -> str:
        left = self._parse_bit_and()
        while self.peek().kind == "CARET":
            op = self.advance().val
            left = f"{left} {op} {self._parse_bit_and()}"
        return left

    def _parse_bit_and(self) -> str:
        left = self._parse_range()
        while self.peek().kind == "AMP":
            op = self.advance().val
            left = f"{left} {op} {self._parse_range()}"
        return left

    def _parse_range(self) -> str:
        left = self._parse_add()
        if self.peek().kind == "DOTDOT":
            self.advance()
            right = self._parse_add()
            return f"{left}..{right}"
        return left

    def _parse_add(self) -> str:
        left = self._parse_mul()
        while self.peek().kind in ("PLUS", "MINUS"):
            op = self.advance().val
            left = f"{left} {op} {self._parse_mul()}"
        return left

    def _parse_mul(self) -> str:
        left = self._parse_unary()
        while self.peek().kind in ("STAR", "SLASH", "PERCENT"):
            op = self.advance().val
            left = f"{left} {op} {self._parse_unary()}"
        return left

    def _parse_unary(self) -> str:
        k = self.peek().kind
        if k in ("MINUS", "NOT") or k in CAP_MODES:
            op = self.advance().val
            return f"{op} {self._parse_unary()}"
        return self._parse_postfix()

    def _parse_postfix(self) -> str:
        val = self._parse_primary()
        while True:
            k = self.peek().kind
            if k == "DOT":
                self.advance()
                fld = self.expect("IDENT").val
                val = f"{val}.{fld}"
            elif k == "TILDE_GT":
                self.advance()
                fld = self.expect("IDENT").val
                val = f"{val} ~> {fld}"
            elif k == "LBRACK":
                grp = self._parse_balanced_group("LBRACK", "RBRACK")
                val = f"{val}{grp}"
            elif k == "AT":
                self.advance()
                st = self.expect("IDENT").val
                val = f"{val}@{st}"
            elif k == "LPAREN":
                val = f"{val}({self._parse_arg_list()})"
            elif k == "QUESTION":
                self.advance()
                val = f"{val}?"
            elif k == "AS":
                self.advance()
                ty = self._parse_type()
                val = f"{val} as {ty}"
            else:
                break
        return val

    def _parse_arg_list(self) -> str:
        self.expect("LPAREN")
        args: List[str] = []
        while self.peek().kind not in ("RPAREN", "EOF"):
            if self.peek().kind == "AT":
                self.advance()
                label = self.expect_label_name().val
                # k=1 dispatch: if next token is ',' or ')', this is a case-folded @Field pun!
                if self.peek().kind in ("COMMA", "RPAREN"):
                    folded = case_fold_field_to_local(label)
                    self.report.case_folded_puns.append((label, folded))
                    args.append(f"@{label} /* -> {folded} */")
                else:
                    expr = self._parse_expr()
                    args.append(f"@{label} {expr}")
            else:
                args.append(self._parse_expr())
            if self.peek().kind == "COMMA":
                self.advance()
        self.expect("RPAREN")
        return ", ".join(args)

    def _parse_primary(self) -> str:
        t = self.peek()
        k = t.kind
        if k == "HOLE":
            self.advance()
            self.report.holes.append(HoleInfo(
                fn_name=self._fn_name,
                line=t.line,
                col=t.col,
                return_type=self._fn_ret,
                capabilities=list(self._fn_caps),
                locals_in_scope=list(self._fn_locals),
                proven_facts=list(self._fn_facts),
            ))
            return "??"
        if k in ("NUMBER", "STRING", "CHAR", "TRUE", "FALSE"):
            self.advance()
            return t.val
        if k in ("IDENT", "SOME", "NONE", "OK", "ERR", "RESUME"):
            self.advance()
            if self._in_cond and t.val in self._secret_vars:
                raise BckDiagnosticError(
                    "E_SECRET_BRANCH",
                    f"Branching on secret variable {t.val!r} leaks timing",
                    t.line, t.col, "use branchless Select(cond, a, b)", self.filename,
                )
            return t.val
        if k == "LPAREN":
            self.advance()
            inner = self._parse_expr()
            self.expect("RPAREN")
            return f"({inner})"
        raise BckDiagnosticError(
            "E_EXPR",
            f"Unexpected token {t.val!r} in expression",
            t.line, t.col, "provide valid expression", self.filename,
        )


def parse_source(src: str, filename: str = "<mem>") -> ParseReport:
    toks = lex(src, filename)
    return Parser(toks, filename).parse_file()


def main(argv: Optional[List[str]] = None) -> int:
    ap = argparse.ArgumentParser(description="Binchkn & Dekker Precision C-Brace LL(1) Verifier & Outliner")
    ap.add_argument("files", nargs="*", type=Path)
    ap.add_argument("--outline", action="store_true", help="Emit .bcki contract outline")
    ap.add_argument("--hole-json", action="store_true", help="Emit JSON context for ?? synthesis holes")
    ap.add_argument("--agent-diag", action="store_true", help="Emit compact single-line JSONL diagnostics")
    args = ap.parse_args(argv)

    if not args.files:
        root = Path(__file__).resolve().parent.parent / "rosetta"
        args.files = sorted(list(root.glob("*.bck")) + list(root.glob("*.dk")))

    exit_code = 0
    for fp in args.files:
        try:
            rep = parse_source(fp.read_text(encoding="utf-8"), fp.as_posix())
            if args.outline:
                print(f"// === {fp.name} (.bcki outline) ===")
                for ln in rep.outline_lines:
                    print(ln)
            elif args.hole_json:
                for h in rep.holes:
                    print(json.dumps(h.__dict__))
            else:
                pun_note = f" | puns={len(rep.case_folded_puns)}" if rep.case_folded_puns else ""
                print(f"PASS [LL(1) k=1] {fp.name:28s} | tokens={rep.token_count:4d}{pun_note}")
        except BckDiagnosticError as err:
            exit_code = 1
            if args.agent_diag:
                print(err.to_agent_json(), file=sys.stderr)
            else:
                print(f"FAIL {err}", file=sys.stderr)
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
