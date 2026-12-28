#!/usr/bin/env python3
"""Binchkn (/bin/chkn) Freeze 0.2 Modular Semantic Checker Pass.

Enforces the core Freeze 0.2 static safety & capability laws over Clean C-Brace `.bck` modules:
  1. E_LINK_FORGERY        : `Link[T @G]` / `Link32[T @G]` is unforgeable (no integer literals,
                             numeric coercions, `.as_link()` casts, or raw `Link(...)` calls).
  2. E_BRAND_ESCAPE        : Rank-2 existential `@G` brands minted by `topology pool of T { ... }`
                             cannot escape `pool`'s lexical scope via `return` or outer mutation.
  3. E_BRAND_MISMATCH      : Handles from `@G1` cannot be passed to, dereferenced against, or
                             linked into `@G2` (`@G1 != @G2`).
  4. E_DEAD_POOL_DEREF     : `h ~> field` requires a live matching `topology[...] @G` in scope.
  5. E_SECOND_CLASS_ESCAPE : Second-class borrows (`in`, `inout`, `mut`) cannot appear in `schema`
                             fields, `variant` payloads, type arguments, or standalone return types.
  6. E_ALIAS_OVERLAP       : Pairwise Disjoint Syntactic Access-Path Borrow Checker across all
                             `in`, `inout`/`mut`, and `iso` call arguments (and method receivers).
  7. E_IMMUT_MUTATION      : Rejects mutating `let`/`val`/`in` bindings or passing them as `inout`.
  8. E_USE_AFTER_MOVE      : Affine `iso` consumption tracking across straight-line code, branches
                             (conservative union join), and loops (outer `iso` cannot move in loop).
  9. E_UNIT_MISMATCH       : Abelian integer-exponent dimensional & currency `[unit]` unification.
 10. E_CAP_ESCALATION      : Call-graph `using [...]` capability verification + module-level
                             `module ... using [...]` ceiling inference & `.bcki` outline expansion.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Optional

from bck_ll1 import (
    BckDiagnosticError,
    CLOSE_BLOCK_KINDS,
    MUT_OPS,
    OPEN_BLOCK_KINDS,
    Token,
    lex_bck,
)

NUMERIC_SCALARS: frozenset[str] = frozenset({
    "u8", "u16", "u32", "u64", "u128", "usize",
    "i8", "i16", "i32", "i64", "i128", "isize",
    "f16", "f32", "f64",
})
INT_SCALARS: frozenset[str] = frozenset({
    "u8", "u16", "u32", "u64", "u128", "usize",
    "i8", "i16", "i32", "i64", "i128", "isize",
})
LINK_TYPES: frozenset[str] = frozenset({"Link", "Link32"})


def _clean_units(u: dict[str, int]) -> dict[str, int]:
    return {k: v for k, v in u.items() if v != 0}


def add_units(u1: dict[str, int], u2: dict[str, int], sign: int = 1) -> dict[str, int]:
    out = dict(u1)
    for k, v in u2.items():
        out[k] = out.get(k, 0) + sign * v
    return _clean_units(out)


def format_units(u: dict[str, int]) -> str:
    if not u:
        return "1"
    pos = sorted(k for k, v in u.items() if v > 0)
    neg = sorted(k for k, v in u.items() if v < 0)
    num = " * ".join(" * ".join([k] * u[k]) for k in pos) or "1"
    if not neg:
        return num
    den = " * ".join(" * ".join([k] * (-u[k])) for k in neg)
    return f"{num} / {den}"


@dataclass(frozen=True)
class SemaType:
    """Normalized static type with capability mode, typestate, brand, and Abelian unit vector."""
    base: str
    mode: str = "val"
    state: Optional[str] = None
    brand: Optional[str] = None
    args: tuple["SemaType", ...] = ()
    units: tuple[tuple[str, int], ...] = ()
    optional: bool = False
    is_numeric_lit: bool = False

    @property
    def unit_map(self) -> dict[str, int]:
        return dict(self.units)

    def with_units(self, u: dict[str, int]) -> "SemaType":
        cleaned = tuple(sorted(_clean_units(u).items()))
        return SemaType(
            base=self.base, mode=self.mode, state=self.state, brand=self.brand,
            args=self.args, units=cleaned, optional=self.optional,
            is_numeric_lit=self.is_numeric_lit,
        )

    def with_mode(self, mode: str) -> "SemaType":
        return SemaType(
            base=self.base, mode=mode, state=self.state, brand=self.brand,
            args=self.args, units=self.units, optional=self.optional,
            is_numeric_lit=self.is_numeric_lit,
        )

    def with_optional(self, opt: bool = True) -> "SemaType":
        return SemaType(
            base=self.base, mode=self.mode, state=self.state, brand=self.brand,
            args=self.args, units=self.units, optional=opt,
            is_numeric_lit=self.is_numeric_lit,
        )

    def with_brand(self, brand: Optional[str]) -> "SemaType":
        return SemaType(
            base=self.base, mode=self.mode, state=self.state, brand=brand,
            args=self.args, units=self.units, optional=self.optional,
            is_numeric_lit=self.is_numeric_lit,
        )

    def is_link(self) -> bool:
        if self.base in LINK_TYPES:
            return True
        if self.base == "Option" and len(self.args) == 1:
            return self.args[0].is_link()
        return False

    def link_target_and_brand(self) -> tuple[Optional[str], Optional[str]]:
        if self.base in LINK_TYPES and self.args:
            inner = self.args[0]
            return inner.base, (inner.brand or self.brand)
        if self.base == "Option" and len(self.args) == 1:
            return self.args[0].link_target_and_brand()
        return None, None

    def is_numeric(self) -> bool:
        return self.base in NUMERIC_SCALARS or self.is_numeric_lit

    def collect_brands(self) -> set[str]:
        out: set[str] = set()
        if self.brand:
            out.add(self.brand)
        for a in self.args:
            out |= a.collect_brands()
        return out

    def substitute_brand(self, src_brand: str, dst_brand: str) -> "SemaType":
        nb = dst_brand if self.brand == src_brand else self.brand
        nargs = tuple(a.substitute_brand(src_brand, dst_brand) for a in self.args)
        return SemaType(
            base=self.base, mode=self.mode, state=self.state, brand=nb,
            args=nargs, units=self.units, optional=self.optional,
        )

    def display(self, include_mode: bool = True) -> str:
        mp = f"{self.mode} " if (include_mode and self.mode not in ("val", "")) else ""
        st = f"@{self.state}" if self.state else ""
        opt = "?" if self.optional else ""
        if self.base == "topology":
            t_arg = self.args[0].display(include_mode=False) if self.args else "Unknown"
            b_sfx = f" {self.brand}" if self.brand else ""
            return f"{mp}topology[{t_arg}]{b_sfx}{opt}"
        inner_parts: list[str] = []
        if self.brand and self.base not in LINK_TYPES:
            inner_parts.append(self.brand)
        if self.args:
            for a in self.args:
                if self.base in LINK_TYPES and a.brand:
                    inner_parts.append(f"{a.base} {a.brand}")
                else:
                    inner_parts.append(a.display(include_mode=a.mode in ("iso", "secret", "in", "inout", "mut")))
        if self.units:
            inner_parts.append(format_units(self.unit_map))
        br_in_args = f"[{', '.join(inner_parts)}]" if inner_parts else ""
        return f"{mp}{self.base}{st}{br_in_args}{opt}"


UNKNOWN_TYPE = SemaType("Unknown")
UNIT_TYPE = SemaType("Unit")
BOOL_TYPE = SemaType("bool")
STR_TYPE = SemaType("Str")


@dataclass(frozen=True)
class AccessPath:
    """Canonical syntactic place path for Second-Class Borrow Disjointness checking."""
    root: str
    steps: tuple[str, ...] = ()

    def display(self) -> str:
        out = self.root
        for s in self.steps:
            out += "[*]" if s == "*" else f".{s}"
        return out

    def overlaps(self, other: "AccessPath") -> bool:
        if self.root != other.root:
            return False
        for s1, s2 in zip(self.steps, other.steps):
            if s1 == "*" or s2 == "*":
                continue
            if s1 != s2:
                return False
        return True


@dataclass
class VarBinding:
    name: str
    ty: SemaType
    mutable: bool
    scope_depth: int
    is_iso: bool = False
    is_secret: bool = False


@dataclass
class ParamSig:
    name: str
    ty: SemaType
    mode: str
    has_label: bool = False


@dataclass
class FnSig:
    name: str
    attrs: list[str]
    type_params: list[str]
    brand_params: list[str]
    params: list[ParamSig]
    ret_ok: SemaType
    ret_err: Optional[SemaType]
    explicit_caps: Optional[list[str]]
    inferred_caps: set[str] = field(default_factory=set)
    callees: set[str] = field(default_factory=set)
    contracts: list[str] = field(default_factory=list)
    start_line: int = 1

    def render_expanded_signature(self) -> str:
        attr_p = (" ".join(self.attrs) + " ") if self.attrs else ""
        all_tparams = list(dict.fromkeys(self.brand_params + self.type_params))
        tp_s = f"[{', '.join(all_tparams)}]" if all_tparams else ""
        ps = ", ".join(
            f"{'@' if p.has_label else ''}{p.name} : {p.ty.with_mode(p.mode).display(include_mode=True)}"
            for p in self.params
        )
        ret_s = ""
        if self.ret_ok.base != "Unit" or self.ret_err is not None:
            err_s = f" ! {self.ret_err.display(include_mode=False)}" if self.ret_err else ""
            ret_s = f" -> {self.ret_ok.display(include_mode=self.ret_ok.mode in ('iso', 'secret'))}{err_s}"
        caps_list = sorted(self.inferred_caps) if self.explicit_caps is None else self.explicit_caps
        cap_s = f" using [{', '.join(caps_list)}]" if caps_list else ""
        con_s = f" | {'; '.join(self.contracts)}" if self.contracts else ""
        return f"{attr_p}fn {self.name}{tp_s}({ps}){ret_s}{cap_s}{con_s}"


@dataclass
class SchemaDef:
    name: str
    brand_params: list[str]
    type_params: list[str]
    fields: dict[str, SemaType]
    outline: str


@dataclass
class SemaModuleReport:
    file: str
    profile: str
    module_name: str
    exports: list[str]
    module_ceiling_caps: Optional[list[str]]
    schemas: dict[str, SchemaDef]
    effects: dict[str, dict[str, FnSig]]
    functions: dict[str, FnSig]
    outline_lines: list[str]

    def render_expanded_outline(self) -> str:
        lines: list[str] = []
        if self.profile != "default":
            lines.append(f"@profile({self.profile})")
        if self.module_name:
            ceil = f" using [{', '.join(self.module_ceiling_caps)}]" if self.module_ceiling_caps is not None else ""
            lines.append(f"module {self.module_name} exports [{', '.join(self.exports)}]{ceil}")
        lines.extend(self.outline_lines)
        return "\n".join(lines) + "\n"


@dataclass
class ExprResult:
    ty: SemaType
    path: Optional[AccessPath] = None
    explicit_mode: Optional[str] = None
    line: int = 1
    col: int = 1


class Freeze02SemanticChecker:
    """Three-pass modular Freeze 0.2 semantic verifier over Clean C-Brace `.bck` token streams."""

    def __init__(self, tokens: list[Token], filename: str = "<input>") -> None:
        self.toks = tokens
        self.filename = filename
        self.pos = 0

        self.profile = "default"
        self.module_name = ""
        self.exports: list[str] = []
        self.module_ceiling: Optional[list[str]] = None

        self.type_aliases: dict[str, SemaType] = {}
        self.known_units: set[str] = {
            "m", "s", "ms", "us", "ns", "cyc", "Hz", "J", "nJ", "N", "B", "KiB", "MiB", "aud_cents", "usd_cents",
        }
        self.states: dict[str, set[str]] = {}
        self.all_state_tags: set[str] = set()
        self.schemas: dict[str, SchemaDef] = {}
        self.variants: dict[str, dict[str, list[SemaType]]] = {}
        self.variant_ctors: dict[str, tuple[str, list[SemaType]]] = {}
        self.effects: dict[str, dict[str, FnSig]] = {
            "Console": {
                "println": FnSig("println", [], [], [], [ParamSig("msg", STR_TYPE, "in")], UNIT_TYPE, None, ["Console"]),
            },
            "UnsafeHw": {},
        }
        self.consts: dict[str, SemaType] = {}
        self.functions: dict[str, FnSig] = {}
        self._fn_body_ranges: list[tuple[FnSig, int]] = []
        self._verify_ranges: list[int] = []
        self._outline_order: list[tuple[str, str]] = []

        self._cur_fn: Optional[FnSig] = None
        self._scope_depth: int = 0
        self._locals: dict[str, VarBinding] = {}
        self._consumed_iso: set[str] = set()
        self._outer_iso_floor: int = -1
        self._live_pools: dict[str, tuple[str, bool, int]] = {}
        self._existential_brands: dict[str, int] = {}
        self._handled_effects: set[str] = set()
        self._in_isr: bool = False
        self._in_branch_cond: bool = False

    def peek(self, offset: int = 0) -> Token:
        idx = min(len(self.toks) - 1, self.pos + offset)
        return self.toks[idx]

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

    def skip_nls(self) -> None:
        while self.peek().kind == "NL":
            self.advance()

    def consume_opt_nl(self) -> None:
        if self.peek().kind == "NL":
            self.advance()

    def err(self, code: str, msg: str, tok: Token, fix: str) -> BckDiagnosticError:
        return BckDiagnosticError(code, msg, tok.line, tok.col, fix, self.filename)

    def check_module(self) -> SemaModuleReport:
        self._pass1_collect_declarations()
        self._pass2_check_bodies()
        self._pass3_propagate_and_verify_capabilities()

        outline_lines: list[str] = []
        for kind, key in self._outline_order:
            if kind == "raw":
                outline_lines.append(key)
            elif kind == "fn":
                outline_lines.append(self.functions[key].render_expanded_signature())

        return SemaModuleReport(
            file=self.filename,
            profile=self.profile,
            module_name=self.module_name,
            exports=self.exports,
            module_ceiling_caps=self.module_ceiling,
            schemas=self.schemas,
            effects=self.effects,
            functions=self.functions,
            outline_lines=outline_lines,
        )

    def _pass1_collect_declarations(self) -> None:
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
                ceil: list[str] = []
                if self.peek().kind != "RBRACK":
                    ceil.append(self._parse_type(context="cap").base)
                    while self.peek().kind == "COMMA":
                        self.advance()
                        ceil.append(self._parse_type(context="cap").base)
                self.expect("RBRACK")
                self.module_ceiling = ceil
            self.consume_opt_nl()
            self.skip_nls()

        while self.peek().kind != "EOF":
            attrs = carry_attrs + self._parse_attrs_opt()
            carry_attrs = []
            t = self.peek()
            k = t.kind
            if k == "IMPORT":
                self.advance()
                p = self._parse_path()
                self.consume_opt_nl()
                self._outline_order.append(("raw", f"import {p}"))
            elif k == "IDENT" and t.val == "type":
                self.advance()
                aname = self.expect("IDENT").val
                self.expect("BIND")
                aty = self._parse_type(context="alias")
                self._forbid_second_class(aty, t, f"type alias {aname!r}")
                self.type_aliases[aname] = aty
                self.consume_opt_nl()
                self._outline_order.append(("raw", f"type {aname} := {aty.display()}"))
            elif k == "CONST":
                self.advance()
                cname = self.expect("IDENT").val
                self.expect("COLON")
                cty = self._parse_type(context="const")
                self._forbid_second_class(cty, t, f"const {cname!r}")
                self.expect("BIND")
                expr_start = self.pos
                self._skip_to_nl()
                saved = self.pos
                self.pos = expr_start
                rhs = self._check_expr(expected=cty)
                self._verify_assignable(cty, rhs, t, f"const {cname!r}")
                self.pos = saved
                self.consts[cname] = cty
                self.consume_opt_nl()
                self._outline_order.append(("raw", f"const {cname} : {cty.display(include_mode=False)}"))
            elif k == "STATE":
                self.advance()
                sname = self.expect("IDENT").val
                self._expect_open()
                self.skip_nls()
                tags = [self.expect("IDENT").val]
                while self.peek().kind == "BAR":
                    self.advance()
                    self.skip_nls()
                    tags.append(self.expect("IDENT").val)
                self.skip_nls()
                self._expect_close()
                self.consume_opt_nl()
                self.states[sname] = set(tags)
                self.all_state_tags.update(tags)
                self._outline_order.append(("raw", f"state {sname} {{ {' | '.join(tags)} }}"))
            elif k == "SCHEMA":
                self._collect_schema()
            elif k == "VARIANT":
                self._collect_variant()
            elif k == "EFFECT":
                self._collect_effect()
            elif k == "FN":
                self._collect_fn(attrs)
            elif k == "VERIFY":
                self._verify_ranges.append(self.pos)
                self.advance()
                self.expect("STR")
                self._skip_balanced_block()
                self.consume_opt_nl()
            else:
                self._skip_to_nl()
                self.consume_opt_nl()
            self.skip_nls()

    def _expect_open(self) -> Token:
        t = self.peek()
        if t.kind not in OPEN_BLOCK_KINDS:
            raise self.err("E_BLOCK_OPEN", f"Expected '{{', got {t.kind}", t, "open block with '{'")
        return self.advance()

    def _expect_close(self) -> Token:
        t = self.peek()
        if t.kind not in CLOSE_BLOCK_KINDS:
            raise self.err("E_BLOCK_CLOSE", f"Expected '}}', got {t.kind}", t, "close block with '}'")
        return self.advance()

    def _skip_to_nl(self) -> None:
        depth = 0
        while self.peek().kind != "EOF":
            k = self.peek().kind
            if k in ("LPAREN", "LBRACK", "LBRACE", "DO"):
                depth += 1
            elif k in ("RPAREN", "RBRACK", "RBRACE", "END"):
                if depth == 0:
                    return
                depth -= 1
            elif k == "NL" and depth == 0:
                return
            self.advance()

    def _skip_balanced_block(self) -> None:
        self.skip_nls()
        if self.peek().kind not in OPEN_BLOCK_KINDS:
            return
        self.advance()
        depth = 1
        while self.peek().kind != "EOF" and depth > 0:
            k = self.peek().kind
            if k in OPEN_BLOCK_KINDS:
                depth += 1
            elif k in CLOSE_BLOCK_KINDS:
                depth -= 1
                if depth == 0:
                    self.advance()
                    return
            self.advance()

    def _parse_attrs_opt(self) -> list[str]:
        attrs: list[str] = []
        while self.peek().kind == "AT":
            self.advance()
            name = self.expect("IDENT").val
            if self.peek().kind == "LPAREN":
                self.advance()
                inner: list[str] = []
                depth = 1
                while self.peek().kind != "EOF" and depth > 0:
                    tk = self.advance()
                    if tk.kind == "LPAREN":
                        depth += 1
                    elif tk.kind == "RPAREN":
                        depth -= 1
                        if depth == 0:
                            break
                    inner.append(tk.val)
                attrs.append(f"@{name}({' '.join(inner)})")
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

    def _parse_type_params_decl(self) -> tuple[list[str], list[str]]:
        tparams: list[str] = []
        brands: list[str] = []
        if self.peek().kind != "LBRACK":
            return tparams, brands
        self.advance()
        while self.peek().kind != "RBRACK":
            if self.peek().kind == "AT":
                self.advance()
                brands.append("@" + self.expect("IDENT").val)
            else:
                ident = self.expect("IDENT").val
                if self.peek().kind == "COLON":
                    self.advance()
                    bound = self._parse_type(context="tparam_bound")
                    tparams.append(f"{ident} : {bound.display(include_mode=False)}")
                else:
                    tparams.append(ident)
            if self.peek().kind == "COMMA":
                self.advance()
        self.expect("RBRACK")
        return tparams, brands

    def _forbid_second_class(self, ty: SemaType, tok: Token, where: str) -> None:
        if ty.mode in ("in", "inout", "mut"):
            raise self.err(
                "E_SECOND_CLASS_ESCAPE",
                f"Second-class borrow '{ty.mode}' cannot appear in {where} ({ty.display()})",
                tok,
                "store an owned value or generational Link[T @G] instead",
            )
        for arg in ty.args:
            self._forbid_second_class(arg, tok, f"type argument of {where}")

    def _parse_type(self, context: str = "general") -> SemaType:
        tok = self.peek()
        modes: list[str] = []
        while self.peek().kind in ("IN", "INOUT", "ISO", "MUT", "VAL", "SECRET"):
            modes.append(self.advance().val)
        mode = modes[-1] if modes else ("in" if context == "param" else "val")
        is_secret = "secret" in modes
        if is_secret and mode == "val":
            mode = "secret"

        if self.peek().kind == "TOPOLOGY":
            self.advance()
            self.expect("LBRACK")
            elem_ty = self._parse_type(context="type_arg")
            if self.peek().kind == "COMMA":
                self.advance()
                self._skip_unit_or_int_arg()
            self.expect("RBRACK")
            brand: Optional[str] = None
            if self.peek().kind == "AT":
                self.advance()
                brand = "@" + self.expect("IDENT").val
            return SemaType(base="topology", mode=mode, brand=brand, args=(elem_ty,))

        base = self.expect("IDENT").val
        if base in self.type_aliases and self.peek().kind not in ("AT", "LBRACK", "QMARK"):
            aliased = self.type_aliases[base]
            eff_mode = mode if modes else (aliased.mode if context != "param" else "in")
            return aliased.with_mode(eff_mode)

        state: Optional[str] = None
        brand = None
        if self.peek().kind == "AT":
            self.advance()
            tag = self.expect("IDENT").val
            if context == "link_target":
                brand = "@" + tag
            elif tag in self.all_state_tags:
                state = tag
            elif base in self.schemas and self.schemas[base].brand_params and ("@" + tag) in self.schemas[base].brand_params:
                brand = "@" + tag
            else:
                state = tag

        type_args: list[SemaType] = []
        units: dict[str, int] = {}

        if self.peek().kind == "LBRACK":
            self.advance()
            if base in NUMERIC_SCALARS:
                units = self._parse_unit_expr()
            else:
                while self.peek().kind != "RBRACK":
                    if self.peek().kind == "INT":
                        n_val = self.advance().val
                        type_args.append(SemaType(base=n_val))
                    elif self.peek().kind == "AT":
                        self.advance()
                        b_tag = "@" + self.expect("IDENT").val
                        if brand is None:
                            brand = b_tag
                    else:
                        arg_ctx = "link_target" if base in LINK_TYPES else "type_arg"
                        arg_ty = self._parse_type(context=arg_ctx)
                        if context != "cap":
                            self._forbid_second_class(arg_ty, tok, f"type argument of {base}")
                        type_args.append(arg_ty)
                    if self.peek().kind == "COMMA":
                        self.advance()
                    else:
                        break
            self.expect("RBRACK")

        opt = False
        if self.peek().kind == "QMARK":
            self.advance()
            opt = True

        return SemaType(
            base=base,
            mode="secret" if is_secret else mode,
            state=state,
            brand=brand,
            args=tuple(type_args),
            units=tuple(sorted(_clean_units(units).items())),
            optional=opt,
        )

    def _skip_unit_or_int_arg(self) -> None:
        while self.peek().kind not in ("RBRACK", "COMMA", "EOF"):
            self.advance()

    def _parse_unit_expr(self) -> dict[str, int]:
        units: dict[str, int] = {}
        sign = 1
        while self.peek().kind not in ("RBRACK", "COMMA", "EOF"):
            tk = self.peek()
            if tk.kind == "SLASH":
                self.advance()
                sign = -1
            elif tk.kind == "STAR":
                self.advance()
            elif tk.kind in ("LPAREN", "RPAREN"):
                self.advance()
            elif tk.kind == "IDENT":
                uname = self.advance().val
                self.known_units.add(uname)
                units[uname] = units.get(uname, 0) + sign
            elif tk.kind == "INT":
                self.advance()
            else:
                break
        return _clean_units(units)

    def _collect_schema(self) -> None:
        self.expect("SCHEMA")
        name = self.expect("IDENT").val
        tparams, brands = self._parse_type_params_decl()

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
            self.consume_opt_nl()
            fields: dict[str, SemaType] = {}
            if src_name in self.schemas:
                for pf in picked:
                    if pf in self.schemas[src_name].fields:
                        fields[pf] = self.schemas[src_name].fields[pf]
            outline = f"schema {name} := {src_name} pick [{', '.join(picked)}]"
            self.schemas[name] = SchemaDef(name, brands, tparams, fields, outline)
            self._outline_order.append(("raw", outline))
            return

        if self.peek().kind in OPEN_BLOCK_KINDS:
            self.advance()
        self.skip_nls()
        fields = {}
        field_out: list[str] = []
        while self.peek().kind not in (CLOSE_BLOCK_KINDS | {"INVARIANT", "EOF"}):
            self._parse_attrs_opt()
            f_tok = self.peek()
            fnames = [self.expect("IDENT").val]
            while self.peek().kind == "COMMA":
                self.advance()
                fnames.append(self.expect("IDENT").val)
            self.expect("COLON")
            fty = self._parse_type(context="field")
            self._forbid_second_class(fty, f_tok, f"schema field '{name}.{fnames[0]}'")
            if self.peek().kind == "BIND":
                self.advance()
                self._skip_to_nl()
            for fn_i in fnames:
                fields[fn_i] = fty
                field_out.append(f"{fn_i}:{fty.display(include_mode=fty.mode in ('iso', 'secret'))}")
            self.consume_opt_nl()
            self.skip_nls()

        while self.peek().kind == "INVARIANT":
            self.advance()
            self._skip_to_nl()
            self.consume_opt_nl()
            self.skip_nls()

        self._expect_close()
        self.consume_opt_nl()
        tp_all = brands + tparams
        tp_s = f"[{', '.join(tp_all)}]" if tp_all else ""
        outline = f"schema {name}{tp_s} {{ {', '.join(field_out)} }}"
        self.schemas[name] = SchemaDef(name, brands, tparams, fields, outline)
        self._outline_order.append(("raw", outline))

    def _collect_variant(self) -> None:
        self.expect("VARIANT")
        name = self.expect("IDENT").val
        tparams, brands = self._parse_type_params_decl()
        if self.peek().kind in OPEN_BLOCK_KINDS:
            self.advance()
        self.skip_nls()
        cases: dict[str, list[SemaType]] = {}
        case_out: list[str] = []
        while self.peek().kind not in (CLOSE_BLOCK_KINDS | {"EOF"}):
            if self.peek().kind == "CASE":
                self.advance()
            ctok = self.peek()
            cname = self.expect("IDENT").val
            c_tys: list[SemaType] = []
            if self.peek().kind == "LPAREN":
                ps = self._parse_param_list(for_variant=True, owner_tok=ctok)
                c_tys = [p.ty for p in ps]
                case_out.append(f"{cname}({', '.join(p.name + ':' + p.ty.display(include_mode=False) for p in ps)})")
            else:
                case_out.append(cname)
            cases[cname] = c_tys
            self.variant_ctors[cname] = (name, c_tys)
            self.consume_opt_nl()
            self.skip_nls()
        self._expect_close()
        self.consume_opt_nl()
        self.variants[name] = cases
        tp_all = brands + tparams
        tp_s = f"[{', '.join(tp_all)}]" if tp_all else ""
        outline = f"variant {name}{tp_s} {{ {' | '.join(case_out)} }}"
        self._outline_order.append(("raw", outline))

    def _collect_effect(self) -> None:
        self.expect("EFFECT")
        ename = self.expect("IDENT").val
        self._parse_type_params_decl()
        if self.peek().kind in OPEN_BLOCK_KINDS:
            self.advance()
        self.skip_nls()
        ops: dict[str, FnSig] = {}
        op_out: list[str] = []
        while self.peek().kind in ("FN", "AT"):
            op_attrs = self._parse_attrs_opt()
            ftok = self.expect("FN")
            op_name = self.expect("IDENT").val
            tparams, brands = self._parse_type_params_decl()
            params = self._parse_param_list(for_variant=False, owner_tok=ftok)
            ret_ok = UNIT_TYPE
            ret_err = None
            if self.peek().kind == "ARROW":
                self.advance()
                ret_ok, ret_err = self._parse_ret_sig(ftok, op_name)
            sig = FnSig(op_name, op_attrs, tparams, brands, params, ret_ok, ret_err, [ename], {ename})
            ops[op_name] = sig
            op_out.append(sig.render_expanded_signature().replace(f" using [{ename}]", ""))
            self.consume_opt_nl()
            self.skip_nls()
        self._expect_close()
        self.consume_opt_nl()
        self.effects[ename] = ops
        self._outline_order.append(("raw", f"effect {ename} {{ {'; '.join(op_out)} }}"))

    def _parse_param_list(self, for_variant: bool, owner_tok: Token) -> list[ParamSig]:
        self.expect("LPAREN")
        params: list[ParamSig] = []
        while self.peek().kind not in ("RPAREN", "EOF"):
            ptok = self.peek()
            has_label = False
            if self.peek().kind == "AT":
                self.advance()
                has_label = True
            pname = self.expect("IDENT").val
            self.expect("COLON")
            pty = self._parse_type(context="field" if for_variant else "param")
            if for_variant:
                self._forbid_second_class(pty, ptok, f"variant payload '{pname}'")
            else:
                for a in pty.args:
                    self._forbid_second_class(a, ptok, f"parameter '{pname}' type argument")
            if self.peek().kind == "BIND":
                self.advance()
                self._skip_default_expr()
            params.append(ParamSig(pname, pty.with_mode("val" if pty.mode in ("in", "inout", "mut") else pty.mode), pty.mode, has_label))
            if self.peek().kind == "COMMA":
                self.advance()
            else:
                break
        self.expect("RPAREN")
        return params

    def _skip_default_expr(self) -> None:
        depth = 0
        while self.peek().kind != "EOF":
            k = self.peek().kind
            if k in ("LPAREN", "LBRACK"):
                depth += 1
            elif k in ("RPAREN", "RBRACK"):
                if depth == 0:
                    return
                depth -= 1
            elif k == "COMMA" and depth == 0:
                return
            self.advance()

    def _parse_ret_sig(self, ftok: Token, fname: str) -> tuple[SemaType, Optional[SemaType]]:
        ok_ty = self._parse_type(context="ret")
        self._forbid_second_class(ok_ty, ftok, f"return type of '{fname}'")
        err_ty: Optional[SemaType] = None
        if self.peek().kind == "BANG":
            self.advance()
            err_ty = self._parse_type(context="ret")
            self._forbid_second_class(err_ty, ftok, f"error type of '{fname}'")
        return ok_ty, err_ty

    def _collect_fn(self, attrs: list[str]) -> None:
        ftok = self.expect("FN")
        name = self.expect("IDENT").val
        tparams, brands = self._parse_type_params_decl()
        params = self._parse_param_list(for_variant=False, owner_tok=ftok)
        ret_ok = UNIT_TYPE
        ret_err: Optional[SemaType] = None
        if self.peek().kind == "ARROW":
            self.advance()
            ret_ok, ret_err = self._parse_ret_sig(ftok, name)

        for idx, p in enumerate(params):
            if p.ty.base in self.schemas and self.schemas[p.ty.base].brand_params and not p.ty.brand:
                inferred_b = self.schemas[p.ty.base].brand_params[0]
                if inferred_b not in brands:
                    brands.append(inferred_b)
                params[idx] = ParamSig(p.name, p.ty.with_brand(inferred_b), p.mode, p.has_label)
                if ret_ok.base == p.ty.base and not ret_ok.brand:
                    ret_ok = ret_ok.with_brand(inferred_b)

        explicit_caps: Optional[list[str]] = None
        if self.peek().kind == "USING":
            self.advance()
            self.expect("LBRACK")
            explicit_caps = []
            if self.peek().kind != "RBRACK":
                explicit_caps.append(self._parse_type(context="cap").base)
                while self.peek().kind == "COMMA":
                    self.advance()
                    explicit_caps.append(self._parse_type(context="cap").base)
            self.expect("RBRACK")

        sig = FnSig(
            name=name, attrs=attrs, type_params=tparams, brand_params=brands,
            params=params, ret_ok=ret_ok, ret_err=ret_err,
            explicit_caps=explicit_caps, start_line=ftok.line,
        )
        self.functions[name] = sig
        self._outline_order.append(("fn", name))

        body_pos = self.pos
        self._fn_body_ranges.append((sig, body_pos))
        if self.peek().kind == "FATARROW":
            self.advance()
            self.skip_nls()
            self._skip_to_nl()
            self.consume_opt_nl()
        else:
            self.skip_nls()
            while self.peek().kind in ("REQUIRE", "ENSURE"):
                ck = self.advance().val
                start_c = self.pos
                self._skip_to_nl()
                c_toks = [self.toks[i].val for i in range(start_c, self.pos)]
                sig.contracts.append(f"{ck} {' '.join(c_toks)}")
                self.consume_opt_nl()
                self.skip_nls()
            self._skip_balanced_block()
            self.consume_opt_nl()

    def _pass2_check_bodies(self) -> None:
        for sig, body_pos in self._fn_body_ranges:
            self.pos = body_pos
            self._check_fn_body(sig)

        for v_pos in self._verify_ranges:
            self.pos = v_pos
            self._check_verify_block()

    def _check_fn_body(self, sig: FnSig) -> None:
        self._cur_fn = sig
        self._scope_depth = 1
        self._locals = {}
        self._consumed_iso = set()
        self._outer_iso_floor = -1
        self._live_pools = {}
        self._existential_brands = {}
        self._handled_effects = set()
        self._in_isr = any(a.startswith("@isr") for a in sig.attrs)

        for p in sig.params:
            is_mut = p.mode in ("inout", "mut", "iso")
            is_iso = p.mode == "iso" or p.ty.mode == "iso"
            is_sec = p.mode == "secret" or p.ty.mode == "secret"
            self._locals[p.name] = VarBinding(
                name=p.name, ty=p.ty, mutable=is_mut, scope_depth=1,
                is_iso=is_iso, is_secret=is_sec,
            )
            if p.ty.base == "topology":
                elem_name = p.ty.args[0].base if p.ty.args else "Unknown"
                b_tag = p.ty.brand or f"@G#{p.name}"
                self._live_pools[b_tag] = (elem_name, is_mut, 1)

        if self.peek().kind == "FATARROW":
            self.advance()
            self.skip_nls()
            rtok = self.peek()
            res = self._check_expr(expected=sig.ret_ok)
            self._verify_return_value(res, rtok)
            self.consume_opt_nl()
            return

        self.skip_nls()
        while self.peek().kind in ("REQUIRE", "ENSURE"):
            ck = self.advance().val
            if ck == "ensure":
                self._locals["result"] = VarBinding("result", sig.ret_ok, False, 1)
            self._check_cond_expr()
            self._locals.pop("result", None)
            self.consume_opt_nl()
            self.skip_nls()

        self._expect_open()
        self._check_block(CLOSE_BLOCK_KINDS)
        self._expect_close()

    def _check_verify_block(self) -> None:
        self._cur_fn = None
        self._scope_depth = 1
        self._locals = {}
        self._consumed_iso = set()
        self._outer_iso_floor = -1
        self._live_pools = {}
        self._existential_brands = {}
        self._handled_effects = set()
        self._in_isr = False

        self.expect("VERIFY")
        self.expect("STR")
        self._expect_open()
        self._check_block(CLOSE_BLOCK_KINDS)
        self._expect_close()

    def _check_block(self, terminators: set[str]) -> None:
        self._scope_depth += 1
        saved_locals = dict(self._locals)
        saved_pools = dict(self._live_pools)
        saved_brands = dict(self._existential_brands)
        try:
            self.skip_nls()
            while self.peek().kind not in (terminators | {"EOF"}):
                self._check_stmt()
                self.skip_nls()
        finally:
            self._locals = saved_locals
            self._live_pools = saved_pools
            self._existential_brands = saved_brands
            self._scope_depth -= 1

    def _check_no_existential_escape(self, ty: SemaType, target_depth: int, tok: Token, action: str) -> None:
        for b in ty.collect_brands():
            minted_depth = self._existential_brands.get(b)
            if minted_depth is not None and target_depth < minted_depth:
                raise self.err(
                    "E_BRAND_ESCAPE",
                    f"Handle/value carrying existential pool brand '{b}' cannot escape its topology scope via {action}",
                    tok,
                    "keep Link[T @G] inside its topology block or return extracted value data",
                )

    def _verify_return_value(self, res: ExprResult, tok: Token) -> None:
        if self._cur_fn is None:
            return
        self._check_no_existential_escape(res.ty, 0, tok, "return")
        self._verify_assignable(self._cur_fn.ret_ok, res, tok, f"return from '{self._cur_fn.name}'")

    def _verify_assignable(self, target: SemaType, rhs: ExprResult, tok: Token, context: str) -> None:
        rty = rhs.ty
        if target.base == "Unknown" or rty.base in ("Unknown", "Hole"):
            return

        if target.is_link():
            if rty.is_numeric() or not (rty.is_link() or (rty.base == "None" and target.optional)):
                raise self.err(
                    "E_LINK_FORGERY",
                    f"Cannot forge '{target.display(include_mode=False)}' from '{rty.display(include_mode=False)}' in {context}",
                    tok,
                    "mint handles exclusively via pool.mint(value)",
                )
            _, t_brand = target.link_target_and_brand()
            _, r_brand = rty.link_target_and_brand()
            if t_brand and r_brand and t_brand != r_brand:
                raise self.err(
                    "E_BRAND_MISMATCH",
                    f"Pool brand mismatch in {context}: expected '{t_brand}', got '{r_brand}'",
                    tok,
                    "use handle from the matching topology pool",
                )
            return

        if target.brand and rty.brand and target.brand != rty.brand:
            if not target.brand.startswith("@G_param"):
                raise self.err(
                    "E_BRAND_MISMATCH",
                    f"Brand mismatch in {context}: expected '{target.brand}', got '{rty.brand}'",
                    tok,
                    "pass value from matching branded context",
                )

        if target.state and rty.state and target.state != rty.state and target.base == rty.base:
            raise self.err(
                "E_TYPESTATE_MISMATCH",
                f"Typestate mismatch in {context}: expected '{target.base}@{target.state}', got '{rty.base}@{rty.state}'",
                tok,
                f"transition value to @{target.state} before {context}",
            )

        if target.is_numeric() and rty.is_numeric():
            if target.units != rty.units:
                raise self.err(
                    "E_UNIT_MISMATCH",
                    f"Dimensional unit mismatch in {context}: expected [{format_units(target.unit_map)}], got [{format_units(rty.unit_map)}]",
                    tok,
                    "align physical/currency units explicitly",
                )

    def _consume_iso_var(self, var_name: str, tok: Token) -> None:
        vb = self._locals.get(var_name)
        if vb is None or not vb.is_iso:
            return
        if var_name in self._consumed_iso:
            raise self.err(
                "E_USE_AFTER_MOVE",
                f"Linear 'iso' binding {var_name!r} used after already being consumed/moved",
                tok,
                "each 'iso' value may be consumed at most once",
            )
        if self._outer_iso_floor >= 0 and vb.scope_depth <= self._outer_iso_floor:
            raise self.err(
                "E_USE_AFTER_MOVE",
                f"Outer linear 'iso' binding {var_name!r} cannot be consumed inside a loop body",
                tok,
                "borrow via 'in'/'inout' inside loop or move outside loop",
            )
        self._consumed_iso.add(var_name)

    def _check_var_live(self, var_name: str, tok: Token) -> Optional[VarBinding]:
        vb = self._locals.get(var_name)
        if vb is not None and var_name in self._consumed_iso:
            raise self.err(
                "E_USE_AFTER_MOVE",
                f"Linear 'iso' binding {var_name!r} accessed after move/typestate consumption",
                tok,
                "bind and use the new returned handle/typestate value instead",
            )
        return vb

    def _check_stmt(self) -> None:
        t = self.peek()
        k = t.kind

        if k in ("LET", "VAR"):
            is_var = (k == "VAR")
            self.advance()
            names: list[str] = []
            if self.peek().kind == "LPAREN":
                self.advance()
                names.append(self.expect("IDENT").val)
                while self.peek().kind == "COMMA":
                    self.advance()
                    names.append(self.expect("IDENT").val)
                self.expect("RPAREN")
            else:
                names.append(self.expect("IDENT").val)

            ann_ty: Optional[SemaType] = None
            if self.peek().kind == "COLON":
                self.advance()
                ann_ty = self._parse_type(context="local")
                self._forbid_second_class(ann_ty, t, f"local binding '{names[0]}'")

            self.expect("BIND")
            rhs = self._check_expr(expected=ann_ty)
            if ann_ty is not None:
                self._verify_assignable(ann_ty, rhs, t, f"binding '{names[0]}'")
            if rhs.explicit_mode == "iso" and rhs.path and not rhs.path.steps:
                self._consume_iso_var(rhs.path.root, t)

            final_ty = ann_ty if ann_ty is not None else rhs.ty
            self.consume_opt_nl()

            if len(names) > 1 and final_ty.base == "Pair" and len(final_ty.args) == 2:
                for bn, elem_t in zip(names, final_ty.args):
                    self._locals[bn] = VarBinding(
                        bn, elem_t, is_var, self._scope_depth,
                        is_iso=(elem_t.mode == "iso"), is_secret=(elem_t.mode == "secret"),
                    )
            else:
                for bn in names:
                    self._locals[bn] = VarBinding(
                        bn, final_ty, is_var, self._scope_depth,
                        is_iso=(final_ty.mode == "iso"), is_secret=(final_ty.mode == "secret"),
                    )

        elif k == "MUST":
            self.advance()
            self._check_cond_expr()
            self.expect("ELSE")
            self._check_inline_action()

        elif k == "FAIL":
            self.advance()
            self._check_expr()
            self.consume_opt_nl()

        elif k in ("BREAK", "CONTINUE"):
            self.advance()
            self.consume_opt_nl()

        elif k == "TOPOLOGY":
            self.advance()
            pname = self.expect("IDENT").val
            self.expect("OF")
            elem_ty = self._parse_type(context="type_arg")
            self._expect_open()

            pool_depth = self._scope_depth + 1
            ex_brand = f"@G#{pname}_{t.line}"
            pool_ty = SemaType(base="topology", mode="mut", brand=ex_brand, args=(elem_ty.with_brand(ex_brand),))

            self._scope_depth += 1
            saved_locals = dict(self._locals)
            saved_pools = dict(self._live_pools)
            saved_brands = dict(self._existential_brands)
            try:
                self._existential_brands[ex_brand] = pool_depth
                self._live_pools[ex_brand] = (elem_ty.base, True, pool_depth)
                self._locals[pname] = VarBinding(pname, pool_ty, True, pool_depth)
                self.skip_nls()
                while self.peek().kind not in (CLOSE_BLOCK_KINDS | {"EOF"}):
                    self._check_stmt()
                    self.skip_nls()
            finally:
                self._locals = saved_locals
                self._live_pools = saved_pools
                self._existential_brands = saved_brands
                self._scope_depth -= 1

            self._expect_close()
            self.consume_opt_nl()

        elif k == "ARENA":
            self.advance()
            aname = self.expect("IDENT").val
            self._expect_open()
            self._locals[aname] = VarBinding(aname, SemaType("Arena", mode="mut"), True, self._scope_depth + 1)
            self._check_block(CLOSE_BLOCK_KINDS)
            self._expect_close()
            self.consume_opt_nl()

        elif k in ("WHEN", "IF"):
            self._check_when()

        elif k == "MATCH":
            self.advance()
            self._check_cond_expr()
            self._expect_open()
            self.skip_nls()
            base_consumed = set(self._consumed_iso)
            joined_consumed = set(base_consumed)
            while self.peek().kind not in (CLOSE_BLOCK_KINDS | {"EOF"}):
                self._consumed_iso = set(base_consumed)
                if self.peek().kind == "CASE":
                    self.advance()
                self._parse_pattern_bindings()
                self.expect("FATARROW")
                if self.peek().kind == "NL":
                    self.advance()
                    self._check_block(CLOSE_BLOCK_KINDS | {"CASE"})
                else:
                    self._check_stmt()
                joined_consumed |= self._consumed_iso
                self.skip_nls()
            self._consumed_iso = joined_consumed
            self._expect_close()
            self.consume_opt_nl()

        elif k in ("FOR", "REPEAT"):
            self.advance()
            loop_var: Optional[tuple[str, SemaType, bool]] = None
            if k == "FOR":
                iname = self.expect("IDENT").val
                self.expect("IN")
                coll = self._check_expr()
                elem_ty, elem_mut = self._collection_elem_type(coll)
                loop_var = (iname, elem_ty, elem_mut)
            elif self.peek().kind == "EACH":
                self.advance()
                iname = self.expect("IDENT").val
                self.expect("IN")
                coll = self._check_expr()
                elem_ty, elem_mut = self._collection_elem_type(coll)
                loop_var = (iname, elem_ty, elem_mut)
            elif self.peek().kind == "WHILE":
                self.advance()
                self._check_cond_expr()

            self._expect_open()
            prev_floor = self._outer_iso_floor
            self._outer_iso_floor = max(self._outer_iso_floor, self._scope_depth)
            try:
                if loop_var is not None:
                    self._locals[loop_var[0]] = VarBinding(loop_var[0], loop_var[1], loop_var[2], self._scope_depth + 1)
                self._check_block(CLOSE_BLOCK_KINDS)
            finally:
                self._outer_iso_floor = prev_floor
                if loop_var is not None:
                    self._locals.pop(loop_var[0], None)
            self._expect_close()
            self.consume_opt_nl()

        elif k == "PAR":
            self.advance()
            self._expect_open()
            self.skip_nls()
            while self.peek().kind == "BRANCH":
                self.advance()
                bname = self.expect("IDENT").val
                self.expect("BIND")
                bres = self._check_expr()
                self._locals[bname] = VarBinding(bname, bres.ty, False, self._scope_depth + 1)
                self.consume_opt_nl()
                self.skip_nls()
            self._check_block(CLOSE_BLOCK_KINDS)
            self._expect_close()
            self.consume_opt_nl()

        elif k == "HANDLE":
            self.advance()
            self._expect_open()
            body_start = self.pos
            depth = 1
            scan = self.pos
            while scan < len(self.toks) and depth > 0:
                tk = self.toks[scan].kind
                if tk in OPEN_BLOCK_KINDS:
                    depth += 1
                elif tk in CLOSE_BLOCK_KINDS:
                    depth -= 1
                scan += 1
            local_handled: set[str] = set()
            if scan < len(self.toks):
                wscan = scan
                while wscan < len(self.toks) and self.toks[wscan].kind == "NL":
                    wscan += 1
                if wscan < len(self.toks) and self.toks[wscan].kind == "WITH":
                    end_w = wscan + 1
                    wdepth = 0
                    while end_w < len(self.toks):
                        wk = self.toks[end_w].kind
                        if wk in OPEN_BLOCK_KINDS:
                            wdepth += 1
                        elif wk in CLOSE_BLOCK_KINDS:
                            wdepth -= 1
                            if wdepth <= 0:
                                break
                        elif wk == "DOT" and end_w > 0 and self.toks[end_w - 1].kind == "IDENT":
                            local_handled.add(self.toks[end_w - 1].val)
                        end_w += 1

            self.pos = body_start
            prev_handled = set(self._handled_effects)
            self._handled_effects |= local_handled
            try:
                self._check_block({"RBRACE", "WITH"})
            finally:
                self._handled_effects = prev_handled

            if self.peek().kind in CLOSE_BLOCK_KINDS:
                self.advance()
            self.skip_nls()
            self.expect("WITH")
            self._skip_balanced_block()
            self.consume_opt_nl()

        elif k == "LAW":
            self.advance()
            self.expect("IDENT")
            self.expect("FORALL")
            ps = self._parse_param_list(for_variant=False, owner_tok=t)
            self._expect_open()
            saved_locals = dict(self._locals)
            for p in ps:
                self._locals[p.name] = VarBinding(p.name, p.ty, False, self._scope_depth + 1)
            try:
                self._check_block(CLOSE_BLOCK_KINDS)
            finally:
                self._locals = saved_locals
            self._expect_close()
            self.consume_opt_nl()

        elif k == "RETURN":
            self.advance()
            if self.peek().kind not in ({"NL"} | CLOSE_BLOCK_KINDS):
                res = self._check_expr(expected=self._cur_fn.ret_ok if self._cur_fn else None)
                if res.explicit_mode == "iso" and res.path and not res.path.steps:
                    self._consume_iso_var(res.path.root, t)
                self._verify_return_value(res, t)
            self.consume_opt_nl()

        elif k == "CHECK":
            self.advance()
            self._check_cond_expr()
            self.consume_opt_nl()

        else:
            lhs_start_tok = self.peek()
            lhs, link_deref_brand = self._check_postfix_with_meta()
            if self.peek().kind in MUT_OPS:
                op_tok = self.advance()
                rhs = self._check_expr(expected=lhs.ty)
                self._verify_mutation_target(lhs, link_deref_brand, lhs_start_tok, op_tok, rhs)
            elif self.peek().kind in ("PIPE", "PIPE_TRY"):
                while self.peek().kind in ("PIPE", "PIPE_TRY"):
                    self.advance()
                    self._check_pipe_stage(lhs)
            self.consume_opt_nl()

    def _verify_mutation_target(
        self,
        lhs: ExprResult,
        link_deref_brand: Optional[str],
        lhs_tok: Token,
        op_tok: Token,
        rhs: ExprResult,
    ) -> None:
        if link_deref_brand is not None:
            pool_info = self._live_pools.get(link_deref_brand)
            if pool_info is None:
                raise self.err(
                    "E_DEAD_POOL_DEREF",
                    f"Cannot mutate link field: no live topology pool for brand '{link_deref_brand}' in scope",
                    op_tok,
                    "pass 'inout topology[T] @G' into scope",
                )
            _, pool_mutable, pool_depth = pool_info
            if not pool_mutable:
                raise self.err(
                    "E_IMMUT_MUTATION",
                    f"Cannot mutate through 'Link[{pool_info[0]} {link_deref_brand}]' when pool is borrowed read-only",
                    op_tok,
                    "take 'inout topology[...]' or 'mut topology[...]' to mutate nodes",
                )
            self._verify_assignable(lhs.ty, rhs, op_tok, "link field mutation")
            self._check_no_existential_escape(rhs.ty, pool_depth, op_tok, "topology link mutation")
            return

        if lhs.path is not None:
            vb = self._locals.get(lhs.path.root)
            if vb is not None:
                if not vb.mutable:
                    raise self.err(
                        "E_IMMUT_MUTATION",
                        f"Cannot mutate immutable binding {vb.name!r} (mode '{vb.ty.mode}')",
                        lhs_tok,
                        "declare local with 'var' or take parameter as 'inout'",
                    )
                self._check_no_existential_escape(rhs.ty, vb.scope_depth, op_tok, f"assignment to outer variable {vb.name!r}")

        self._verify_assignable(lhs.ty, rhs, op_tok, "mutation")
        if op_tok.kind in ("ADD_MUT", "SUB_MUT") and lhs.ty.is_numeric() and rhs.ty.is_numeric():
            if lhs.ty.units != rhs.ty.units:
                raise self.err(
                    "E_UNIT_MISMATCH",
                    f"Unit mismatch in '{op_tok.val}': [{format_units(lhs.ty.unit_map)}] vs [{format_units(rhs.ty.unit_map)}]",
                    op_tok,
                    "align units on both sides of compound assignment",
                )

    def _check_inline_action(self) -> None:
        k = self.peek().kind
        if k == "RETURN":
            rtok = self.advance()
            if self.peek().kind not in ({"NL"} | CLOSE_BLOCK_KINDS):
                res = self._check_expr(expected=self._cur_fn.ret_ok if self._cur_fn else None)
                self._verify_return_value(res, rtok)
            self.consume_opt_nl()
        elif k == "FAIL":
            self.advance()
            self._check_expr()
            self.consume_opt_nl()
        else:
            self._check_stmt()

    def _check_when(self) -> None:
        self.advance()
        self._check_cond_expr()
        if self.peek().kind == "FATARROW":
            base_c = set(self._consumed_iso)
            self.advance()
            self._check_inline_action()
            self._consumed_iso |= base_c
            return

        open_tok = self._expect_open()
        base_consumed = set(self._consumed_iso)
        joined_consumed = set(base_consumed)

        if open_tok.kind == "LBRACE":
            self._consumed_iso = set(base_consumed)
            self._check_block({"RBRACE"})
            self.expect("RBRACE")
            joined_consumed |= self._consumed_iso
            self.skip_nls()
            while self.peek().kind == "ELSE":
                self.advance()
                self.skip_nls()
                if self.peek().kind in ("WHEN", "IF"):
                    self.advance()
                    self._check_cond_expr()
                self.expect("LBRACE")
                self._consumed_iso = set(base_consumed)
                self._check_block({"RBRACE"})
                self.expect("RBRACE")
                joined_consumed |= self._consumed_iso
                self.skip_nls()
            self._consumed_iso = joined_consumed
            return

        self._check_block({"ELSE", "END"})
        joined_consumed |= self._consumed_iso
        while self.peek().kind == "ELSE":
            self.advance()
            if self.peek().kind in ("WHEN", "IF"):
                self.advance()
                self._check_cond_expr()
                self._expect_open()
            self._consumed_iso = set(base_consumed)
            self._check_block({"ELSE", "END"})
            joined_consumed |= self._consumed_iso
        self._expect_close()
        self._consumed_iso = joined_consumed
        self.consume_opt_nl()

    def _parse_pattern_bindings(self) -> None:
        self._parse_path()
        if self.peek().kind == "LPAREN":
            self.advance()
            while self.peek().kind not in ("RPAREN", "EOF"):
                bname = self.expect("IDENT").val
                self._locals[bname] = VarBinding(bname, UNKNOWN_TYPE, False, self._scope_depth + 1)
                if self.peek().kind == "COMMA":
                    self.advance()
            self.expect("RPAREN")

    def _collection_elem_type(self, coll: ExprResult) -> tuple[SemaType, bool]:
        is_mut = False
        if coll.path and coll.path.root in self._locals:
            is_mut = self._locals[coll.path.root].mutable
        if coll.ty.base in ("Columnar", "Slice", "Vec", "Batch") and coll.ty.args:
            return coll.ty.args[0], is_mut
        return UNKNOWN_TYPE, is_mut

    def _check_cond_expr(self) -> ExprResult:
        prev = self._in_branch_cond
        self._in_branch_cond = True
        try:
            return self._check_expr()
        finally:
            self._in_branch_cond = prev

    def _check_expr(self, expected: Optional[SemaType] = None) -> ExprResult:
        lhs = self._check_logic(expected=expected)
        while self.peek().kind in ("PIPE", "PIPE_TRY"):
            self.advance()
            lhs = self._check_pipe_stage(lhs)
        return lhs

    def _check_pipe_stage(self, piped_arg: ExprResult) -> ExprResult:
        tok = self.peek()
        if tok.kind == "IDENT" and self.peek(1).kind not in ("LPAREN", "DOT"):
            fname = self.advance().val
            return self._check_call_target(fname, None, [(None, piped_arg)], tok)
        rhs = self._check_logic()
        return ExprResult(rhs.ty, None, None, tok.line, tok.col)

    def _check_logic(self, expected: Optional[SemaType] = None) -> ExprResult:
        lhs = self._check_not(expected=expected)
        while self.peek().kind in ("AND", "OR"):
            self.advance()
            self._check_not()
            lhs = ExprResult(BOOL_TYPE, None, None, lhs.line, lhs.col)
        return lhs

    def _check_not(self, expected: Optional[SemaType] = None) -> ExprResult:
        if self.peek().kind == "NOT":
            tok = self.advance()
            self._check_cmp()
            return ExprResult(BOOL_TYPE, None, None, tok.line, tok.col)
        return self._check_cmp(expected=expected)

    def _check_cmp(self, expected: Optional[SemaType] = None) -> ExprResult:
        lhs = self._check_range(expected=expected)
        if self.peek().kind in ("EQ", "NEQ", "LT", "LE", "GT", "GE"):
            op_tok = self.advance()
            rhs = self._check_range()
            if lhs.ty.is_numeric() and rhs.ty.is_numeric() and lhs.ty.units != rhs.ty.units:
                raise self.err(
                    "E_UNIT_MISMATCH",
                    f"Cannot compare incompatible units [{format_units(lhs.ty.unit_map)}] '{op_tok.val}' [{format_units(rhs.ty.unit_map)}]",
                    op_tok,
                    "convert both operands to identical units before comparing",
                )
            if lhs.ty.is_link() or rhs.ty.is_link():
                if lhs.ty.is_numeric() or rhs.ty.is_numeric():
                    raise self.err(
                        "E_LINK_FORGERY",
                        "Cannot compare opaque Link[T @G] directly with raw integers",
                        op_tok,
                        "compare handles from the same pool or inspect fields via '~>'",
                    )
            return ExprResult(BOOL_TYPE, None, None, op_tok.line, op_tok.col)
        return lhs

    def _check_range(self, expected: Optional[SemaType] = None) -> ExprResult:
        lhs = self._check_add(expected=expected)
        if self.peek().kind == "RANGE":
            tok = self.advance()
            self._check_add()
            return ExprResult(SemaType("Range", args=(lhs.ty,)), None, None, tok.line, tok.col)
        return lhs

    def _check_add(self, expected: Optional[SemaType] = None) -> ExprResult:
        lhs = self._check_mul(expected=expected)
        while self.peek().kind in ("PLUS", "MINUS"):
            op_tok = self.advance()
            rhs = self._check_mul()
            if lhs.ty.is_numeric() and rhs.ty.is_numeric():
                if lhs.ty.units != rhs.ty.units:
                    raise self.err(
                        "E_UNIT_MISMATCH",
                        f"Cannot '{op_tok.val}' incompatible units [{format_units(lhs.ty.unit_map)}] and [{format_units(rhs.ty.unit_map)}]",
                        op_tok,
                        "operands of '+' and '-' must carry identical dimensional units",
                    )
                base = lhs.ty.base if not lhs.ty.is_numeric_lit else rhs.ty.base
                lhs = ExprResult(
                    SemaType(base, units=lhs.ty.units, is_numeric_lit=(lhs.ty.is_numeric_lit and rhs.ty.is_numeric_lit)),
                    None, None, op_tok.line, op_tok.col,
                )
            else:
                lhs = ExprResult(UNKNOWN_TYPE, None, None, op_tok.line, op_tok.col)
        return lhs

    def _check_mul(self, expected: Optional[SemaType] = None) -> ExprResult:
        lhs = self._check_unary(expected=expected)
        while self.peek().kind in ("STAR", "SLASH", "PERCENT"):
            op_tok = self.advance()
            rhs = self._check_unary()
            if lhs.ty.is_numeric() and rhs.ty.is_numeric():
                base = lhs.ty.base if not lhs.ty.is_numeric_lit else rhs.ty.base
                if op_tok.kind == "STAR":
                    u = add_units(lhs.ty.unit_map, rhs.ty.unit_map, sign=1)
                elif op_tok.kind == "SLASH":
                    u = add_units(lhs.ty.unit_map, rhs.ty.unit_map, sign=-1)
                else:
                    u = lhs.ty.unit_map
                lhs = ExprResult(
                    SemaType(base, is_numeric_lit=(lhs.ty.is_numeric_lit and rhs.ty.is_numeric_lit)).with_units(u),
                    None, None, op_tok.line, op_tok.col,
                )
            else:
                lhs = ExprResult(UNKNOWN_TYPE, None, None, op_tok.line, op_tok.col)
        return lhs

    def _check_unary(self, expected: Optional[SemaType] = None) -> ExprResult:
        if self.peek().kind == "MINUS":
            tok = self.advance()
            inner = self._check_postfix()
            return ExprResult(inner.ty, None, None, tok.line, tok.col)
        return self._check_postfix(expected=expected)

    def _check_postfix(self, expected: Optional[SemaType] = None) -> ExprResult:
        res, _ = self._check_postfix_with_meta(expected=expected)
        return res

    def _check_postfix_with_meta(self, expected: Optional[SemaType] = None) -> tuple[ExprResult, Optional[str]]:
        expr = self._check_primary(expected=expected)
        last_link_brand: Optional[str] = None

        while True:
            k = self.peek().kind
            if k == "DOT":
                self.advance()
                member_tok = self.expect("IDENT")
                member = member_tok.val
                if self.peek().kind == "LPAREN":
                    args = self._parse_call_args()
                    expr = self._check_method_or_effect_call(expr, member, args, member_tok)
                    last_link_brand = None
                else:
                    fty = self._resolve_field_type(expr.ty, member)
                    npath = AccessPath(expr.path.root, expr.path.steps + (member,)) if expr.path else None
                    expr = ExprResult(fty, npath, None, member_tok.line, member_tok.col)
                    last_link_brand = None

            elif k == "LINK_PIPE":
                op_tok = self.advance()
                fname = self.expect("IDENT").val
                if not expr.ty.is_link() or expr.ty.optional:
                    msg = (
                        f"Optional handle '{expr.ty.display(include_mode=False)}' must be unwrapped before '~>'"
                        if expr.ty.optional else
                        f"Operator '~>' requires 'Link[T @G]', got '{expr.ty.display(include_mode=False)}'"
                    )
                    raise self.err("E_LINK_DEREF", msg, op_tok, "use a valid non-optional Link[T @G]")

                target_schema, l_brand = expr.ty.link_target_and_brand()
                if l_brand is None or l_brand not in self._live_pools:
                    raise self.err(
                        "E_DEAD_POOL_DEREF",
                        f"Cannot dereference Link[{target_schema} {l_brand or ''}]: matching topology pool is not live in scope",
                        op_tok,
                        "ensure 'topology[T] @G' pool is in scope before '~>'",
                    )
                fty = self._resolve_field_type(SemaType(target_schema or "Unknown", brand=l_brand), fname)
                if l_brand and target_schema in self.schemas and self.schemas[target_schema].brand_params:
                    formal_b = self.schemas[target_schema].brand_params[0]
                    fty = fty.substitute_brand(formal_b, l_brand)
                expr = ExprResult(fty, None, None, op_tok.line, op_tok.col)
                last_link_brand = l_brand

            elif k == "AT":
                at_tok = self.advance()
                new_state = self.expect("IDENT").val
                if self.peek().kind == "LPAREN":
                    self._parse_call_args()
                if expr.path and not expr.path.steps:
                    self._consume_iso_var(expr.path.root, at_tok)
                morphed = SemaType(
                    base=expr.ty.base, mode="iso" if expr.ty.mode == "iso" else expr.ty.mode,
                    state=new_state, brand=expr.ty.brand, args=expr.ty.args,
                )
                expr = ExprResult(morphed, None, None, at_tok.line, at_tok.col)
                last_link_brand = None

            elif k == "LPAREN":
                call_tok = self.peek()
                args = self._parse_call_args()
                callee_name = expr.path.root if (expr.path and not expr.path.steps) else expr.ty.base
                expr = self._check_call_target(callee_name, None, args, call_tok)
                last_link_brand = None

            elif k == "LBRACK":
                br_tok = self.advance()
                if expr.ty.is_numeric():
                    u = self._parse_unit_expr()
                    self.expect("RBRACK")
                    expr = ExprResult(expr.ty.with_units(u), expr.path, expr.explicit_mode, br_tok.line, br_tok.col)
                else:
                    while self.peek().kind not in ("RBRACK", "EOF"):
                        self.advance()
                    self.expect("RBRACK")
                last_link_brand = None

            elif k == "QMARK":
                q_tok = self.advance()
                expr = ExprResult(expr.ty.with_optional(False), None, None, q_tok.line, q_tok.col)
                last_link_brand = None

            else:
                break

        return expr, last_link_brand

    def _check_primary(self, expected: Optional[SemaType] = None) -> ExprResult:
        t = self.peek()
        k = t.kind

        if k == "HOLE":
            self.advance()
            return ExprResult(SemaType("Hole"), None, None, t.line, t.col)

        if k == "INT":
            self.advance()
            base = expected.base if (expected and expected.base in INT_SCALARS) else "i64"
            return ExprResult(SemaType(base, is_numeric_lit=True), None, None, t.line, t.col)

        if k == "FLOAT":
            self.advance()
            base = expected.base if (expected and expected.base in ("f16", "f32", "f64")) else "f32"
            return ExprResult(SemaType(base, is_numeric_lit=True), None, None, t.line, t.col)

        if k == "STR":
            self.advance()
            return ExprResult(STR_TYPE, None, None, t.line, t.col)

        if k in ("TRUE", "FALSE"):
            self.advance()
            return ExprResult(BOOL_TYPE, None, None, t.line, t.col)

        if k in ("IN", "INOUT", "ISO", "MUT", "VAL", "SECRET"):
            mode = self.advance().val
            id_tok = self.expect("IDENT")
            vb = self._check_var_live(id_tok.val, id_tok)
            if mode in ("inout", "mut") and vb is not None and not vb.mutable:
                raise self.err(
                    "E_IMMUT_MUTATION",
                    f"Cannot take '{mode}' borrow of immutable binding {id_tok.val!r}",
                    id_tok,
                    "declare variable with 'var' or pass as 'in'",
                )
            vty = vb.ty.with_mode(mode) if vb else SemaType("Unknown", mode=mode)
            return ExprResult(vty, AccessPath(id_tok.val), mode, id_tok.line, id_tok.col)

        if k == "IDENT":
            ident = self.advance().val
            if ident in LINK_TYPES and self.peek().kind in ("LPAREN", "LBRACK", "DOT"):
                raise self.err(
                    "E_LINK_FORGERY",
                    f"Direct '{ident}' construction/cast is forbidden in safe code",
                    t,
                    "mint handles exclusively via pool.mint(value)",
                )
            if ident == "None":
                return ExprResult(SemaType("None", optional=True), None, None, t.line, t.col)
            vb = self._check_var_live(ident, t)
            if vb is not None:
                return ExprResult(vb.ty, AccessPath(ident), None, t.line, t.col)
            if ident in self.consts:
                return ExprResult(self.consts[ident], None, None, t.line, t.col)
            return ExprResult(SemaType(ident), AccessPath(ident), None, t.line, t.col)

        if k == "LPAREN":
            self.advance()
            inner = self._check_expr(expected=expected)
            self.expect("RPAREN")
            return inner

        raise self.err("E_EXPR", f"Unexpected token {t.kind} ({t.val!r}) in expression", t, "valid expression")

    def _parse_call_args(self) -> list[tuple[Optional[str], ExprResult]]:
        self.expect("LPAREN")
        args: list[tuple[Optional[str], ExprResult]] = []
        while self.peek().kind not in ("RPAREN", "EOF"):
            if self.peek().kind == "AT":
                self.advance()
                lbl_tok = self.expect("IDENT")
                lbl = lbl_tok.val
                if self.peek().kind in ("COMMA", "RPAREN"):
                    vb = self._check_var_live(lbl, lbl_tok)
                    pty = vb.ty if vb else UNKNOWN_TYPE
                    args.append((lbl, ExprResult(pty, AccessPath(lbl), None, lbl_tok.line, lbl_tok.col)))
                else:
                    args.append((lbl, self._check_expr()))
            else:
                args.append((None, self._check_expr()))
            if self.peek().kind == "COMMA":
                self.advance()
            else:
                break
        self.expect("RPAREN")
        return args

    def _resolve_field_type(self, recv_ty: SemaType, member: str) -> SemaType:
        if member == "len":
            return SemaType("usize")
        if member == "first" and recv_ty.base == "Pair" and len(recv_ty.args) >= 1:
            return recv_ty.args[0]
        if member == "second" and recv_ty.base == "Pair" and len(recv_ty.args) >= 2:
            return recv_ty.args[1]
        sdef = self.schemas.get(recv_ty.base)
        if sdef and member in sdef.fields:
            fty = sdef.fields[member]
            if recv_ty.brand and sdef.brand_params:
                fty = fty.substitute_brand(sdef.brand_params[0], recv_ty.brand)
            return fty
        return UNKNOWN_TYPE

    def _check_method_or_effect_call(
        self,
        recv: ExprResult,
        method: str,
        args: list[tuple[Optional[str], ExprResult]],
        tok: Token,
    ) -> ExprResult:
        if recv.path and not recv.path.steps and recv.path.root in self.effects:
            eff_name = recv.path.root
            if self._cur_fn is not None and eff_name not in self._handled_effects:
                self._cur_fn.inferred_caps.add(eff_name)
            op_sig = self.effects[eff_name].get(method)
            if op_sig is not None:
                return self._verify_call_signature(op_sig, None, args, tok)
            return ExprResult(UNKNOWN_TYPE, None, None, tok.line, tok.col)

        if method in ("as_link", "to_link", "from_raw_link"):
            raise self.err(
                "E_LINK_FORGERY",
                f"Integer-to-Link cast '.{method}()' is forbidden in safe code",
                tok,
                "use pool.mint(value) on a live topology pool",
            )

        if recv.ty.base == "topology":
            pool_brand = recv.ty.brand
            elem_ty = recv.ty.args[0] if recv.ty.args else UNKNOWN_TYPE
            recv_mut = True
            if recv.path and recv.path.root in self._locals:
                recv_mut = self._locals[recv.path.root].mutable

            if method == "mint":
                if not recv_mut:
                    raise self.err(
                        "E_IMMUT_MUTATION",
                        f"Cannot call 'mint' on read-only topology pool '{recv.path.display() if recv.path else 'pool'}'",
                        tok,
                        "take pool as 'inout' or 'mut'",
                    )
                if args:
                    self._verify_assignable(elem_ty, args[0][1], tok, "pool.mint")
                self._check_pairwise_disjoint(
                    [("inout", recv), ("in", args[0][1])] if args else [("inout", recv)], tok, "pool.mint"
                )
                minted_link = SemaType("Link", brand=pool_brand, args=(SemaType(elem_ty.base, brand=pool_brand),))
                return ExprResult(minted_link, None, None, tok.line, tok.col)

            if method in ("destroy", "get", "get_mut"):
                if method in ("destroy", "get_mut") and not recv_mut:
                    raise self.err(
                        "E_IMMUT_MUTATION",
                        f"Cannot call '{method}' on read-only topology pool",
                        tok,
                        "take pool as 'inout' or 'mut'",
                    )
                if not args:
                    raise self.err("E_ARITY", f"pool.{method} expects 1 Link[T @G] argument", tok, "pass handle")
                arg_expr = args[0][1]
                expected_link = SemaType("Link", brand=pool_brand, args=(SemaType(elem_ty.base, brand=pool_brand),))
                self._verify_assignable(expected_link, arg_expr, tok, f"pool.{method}")
                recv_mode = "inout" if method in ("destroy", "get_mut") else "in"
                self._check_pairwise_disjoint([(recv_mode, recv), ("in", arg_expr)], tok, f"pool.{method}")
                if method == "destroy":
                    return ExprResult(elem_ty, None, None, tok.line, tok.col)
                return ExprResult(elem_ty.with_optional(True), None, None, tok.line, tok.col)

        if method in ("u8", "u16_le", "u32_le", "u64_le", "i64_le"):
            ret_map = {"u8": "u8", "u16_le": "u16", "u32_le": "u32", "u64_le": "u64", "i64_le": "i64"}
            return ExprResult(SemaType(ret_map[method]), None, None, tok.line, tok.col)
        if method == "slice":
            return ExprResult(recv.ty, AccessPath(recv.path.root, recv.path.steps + ("*",)) if recv.path else None, None, tok.line, tok.col)
        if method == "read_volatile" and self._cur_fn is not None:
            self._cur_fn.inferred_caps.add("UnsafeHw")
            return ExprResult(SemaType("u32"), None, None, tok.line, tok.col)

        mut_methods = {"push", "try_push", "pop", "clear", "upsert", "add_or_insert"}
        rmode = "inout" if method in mut_methods else "in"
        if rmode == "inout" and recv.path and recv.path.root in self._locals and not self._locals[recv.path.root].mutable:
            raise self.err("E_IMMUT_MUTATION", f"Cannot call mutating method '{method}' on immutable binding", tok, "use 'var' or 'inout'")
        call_pairs = [(rmode, recv)] + [(a.explicit_mode or "in", a) for _, a in args]
        self._check_pairwise_disjoint(call_pairs, tok, method)
        return ExprResult(UNKNOWN_TYPE, None, None, tok.line, tok.col)

    def _check_call_target(
        self,
        callee_name: str,
        recv: Optional[ExprResult],
        args: list[tuple[Optional[str], ExprResult]],
        tok: Token,
    ) -> ExprResult:
        if callee_name in LINK_TYPES:
            raise self.err(
                "E_LINK_FORGERY",
                f"Direct '{callee_name}(...)' handle construction is forbidden",
                tok,
                "use pool.mint(value) instead",
            )

        if callee_name == "Some" and len(args) == 1:
            return ExprResult(args[0][1].ty.with_optional(True), None, None, tok.line, tok.col)

        if callee_name == "Pair" and len(args) == 2:
            a0, a1 = args[0][1], args[1][1]
            for a in (a0, a1):
                if a.explicit_mode == "iso" and a.path and not a.path.steps:
                    self._consume_iso_var(a.path.root, tok)
            return ExprResult(SemaType("Pair", args=(a0.ty, a1.ty)), None, None, tok.line, tok.col)

        if callee_name in self.schemas:
            sdef = self.schemas[callee_name]
            brand_env: dict[str, str] = {}
            for idx, (lbl, aexpr) in enumerate(args):
                fname = lbl
                if fname is None:
                    fkeys = list(sdef.fields.keys())
                    fname = fkeys[idx] if idx < len(fkeys) else None
                if fname and fname in sdef.fields:
                    expected_fty = sdef.fields[fname]
                    if sdef.brand_params:
                        fb = sdef.brand_params[0]
                        _, rb = aexpr.ty.link_target_and_brand()
                        actual_b = rb or aexpr.ty.brand
                        if actual_b:
                            if fb in brand_env and brand_env[fb] != actual_b:
                                raise self.err("E_BRAND_MISMATCH", f"Conflicting brands '{brand_env[fb]}' vs '{actual_b}' in {callee_name}", tok, "unify pool brands")
                            brand_env[fb] = actual_b
                            expected_fty = expected_fty.substitute_brand(fb, actual_b)
                    self._verify_assignable(expected_fty, aexpr, tok, f"field '{callee_name}.{fname}'")
                if aexpr.explicit_mode == "iso" and aexpr.path and not aexpr.path.steps:
                    self._consume_iso_var(aexpr.path.root, tok)
            res_brand = next(iter(brand_env.values()), None)
            return ExprResult(SemaType(callee_name, brand=res_brand), None, None, tok.line, tok.col)

        if callee_name in self.variant_ctors:
            vname, param_tys = self.variant_ctors[callee_name]
            for (_, aexpr), pty in zip(args, param_tys):
                self._verify_assignable(pty, aexpr, tok, f"variant '{callee_name}'")
            return ExprResult(SemaType(vname), None, None, tok.line, tok.col)

        if callee_name in self.functions:
            if self._cur_fn is not None:
                self._cur_fn.callees.add(callee_name)
            return self._verify_call_signature(self.functions[callee_name], recv, args, tok)

        mode_args: list[tuple[str, ExprResult]] = []
        for _, aexpr in args:
            m = aexpr.explicit_mode or "in"
            mode_args.append((m, aexpr))
            if m == "iso" and aexpr.path and not aexpr.path.steps:
                self._consume_iso_var(aexpr.path.root, tok)
        self._check_pairwise_disjoint(mode_args, tok, callee_name)
        return ExprResult(UNKNOWN_TYPE, None, None, tok.line, tok.col)

    def _verify_call_signature(
        self,
        sig: FnSig,
        recv: Optional[ExprResult],
        args: list[tuple[Optional[str], ExprResult]],
        tok: Token,
    ) -> ExprResult:
        bound: list[tuple[ParamSig, ExprResult]] = []
        used_params: set[str] = set()
        pos_idx = 0
        for lbl, aexpr in args:
            psig: Optional[ParamSig] = None
            if lbl is not None:
                psig = next((p for p in sig.params if p.name == lbl), None)
            if psig is None:
                while pos_idx < len(sig.params) and sig.params[pos_idx].name in used_params:
                    pos_idx += 1
                if pos_idx < len(sig.params):
                    psig = sig.params[pos_idx]
                    pos_idx += 1
            if psig is not None:
                used_params.add(psig.name)
                bound.append((psig, aexpr))

        brand_bindings: dict[str, str] = {}
        mode_pairs: list[tuple[str, ExprResult]] = []

        for psig, aexpr in bound:
            eff_mode = psig.mode
            mode_pairs.append((eff_mode, aexpr))

            if eff_mode in ("inout", "mut"):
                if aexpr.path is None:
                    raise self.err(
                        "E_IMMUT_MUTATION",
                        f"Parameter '{psig.name}' requires mutable place ('{eff_mode}'), got temporary value",
                        tok,
                        "bind value to a mutable 'var' local first",
                    )
                vb = self._locals.get(aexpr.path.root)
                if vb is not None and not vb.mutable:
                    raise self.err(
                        "E_IMMUT_MUTATION",
                        f"Cannot pass immutable binding {vb.name!r} to '{eff_mode}' parameter '{psig.name}' of '{sig.name}'",
                        tok,
                        "declare variable with 'var' or take caller parameter as 'inout'",
                    )

            expected_ty = psig.ty
            for fb in sig.brand_params:
                if fb in expected_ty.collect_brands():
                    _, link_b = aexpr.ty.link_target_and_brand()
                    actual_b = link_b or aexpr.ty.brand
                    if actual_b:
                        if fb in brand_bindings and brand_bindings[fb] != actual_b:
                            raise self.err(
                                "E_BRAND_MISMATCH",
                                f"Conflicting pool brands in call to '{sig.name}': '{fb}' bound to '{brand_bindings[fb]}' vs '{actual_b}'",
                                tok,
                                "all handles and topology pools for '@G' must belong to the same pool instance",
                            )
                        brand_bindings[fb] = actual_b
                    if fb in brand_bindings:
                        expected_ty = expected_ty.substitute_brand(fb, brand_bindings[fb])

            self._verify_assignable(expected_ty, aexpr, tok, f"argument '{psig.name}' of '{sig.name}'")

        self._check_pairwise_disjoint(mode_pairs, tok, sig.name)

        for psig, aexpr in bound:
            if psig.mode == "iso" or aexpr.explicit_mode == "iso":
                if aexpr.path and not aexpr.path.steps:
                    self._consume_iso_var(aexpr.path.root, tok)

        ret_ty = sig.ret_ok
        for fb, ab in brand_bindings.items():
            ret_ty = ret_ty.substitute_brand(fb, ab)
        return ExprResult(ret_ty, None, None, tok.line, tok.col)

    def _check_pairwise_disjoint(
        self,
        mode_args: list[tuple[str, ExprResult]],
        tok: Token,
        callee_name: str,
    ) -> None:
        n = len(mode_args)
        for i in range(n):
            m1, e1 = mode_args[i]
            if e1.path is None:
                continue
            for j in range(i + 1, n):
                m2, e2 = mode_args[j]
                if e2.path is None:
                    continue
                either_exclusive = (m1 in ("inout", "mut", "iso")) or (m2 in ("inout", "mut", "iso"))
                if either_exclusive and e1.path.overlaps(e2.path):
                    raise self.err(
                        "E_ALIAS_OVERLAP",
                        f"Overlapping access paths '{e1.path.display()}' ({m1}) and '{e2.path.display()}' ({m2}) in call to '{callee_name}'",
                        tok,
                        "pass disjoint struct fields or clone/evaluate shared read into a temporary first",
                    )

    def _pass3_propagate_and_verify_capabilities(self) -> None:
        changed = True
        while changed:
            changed = False
            for fn in self.functions.values():
                before = len(fn.inferred_caps)
                for callee_name in fn.callees:
                    callee = self.functions.get(callee_name)
                    if callee is not None:
                        callee_caps = set(callee.explicit_caps) if callee.explicit_caps is not None else callee.inferred_caps
                        fn.inferred_caps |= callee_caps
                if len(fn.inferred_caps) > before:
                    changed = True

        for fn in self.functions.values():
            if fn.explicit_caps is not None:
                allowed = set(fn.explicit_caps)
            elif self.module_ceiling is not None:
                allowed = set(self.module_ceiling)
            else:
                allowed = set()

            ungranted = sorted(fn.inferred_caps - allowed)
            if ungranted:
                tok = Token("FN", fn.name, fn.start_line, 1)
                raise self.err(
                    "E_CAP_ESCALATION",
                    f"Function '{fn.name}' invokes ungranted capability [{', '.join(ungranted)}] (allowed: [{', '.join(sorted(allowed))}])",
                    tok,
                    f"add 'using [{', '.join(sorted(allowed | set(ungranted)))}]' to '{fn.name}' or module ceiling",
                )


def check_source_freeze02(source: str, filename: str = "<input>") -> SemaModuleReport:
    tokens = lex_bck(source, filename)
    return Freeze02SemanticChecker(tokens, filename).check_module()
