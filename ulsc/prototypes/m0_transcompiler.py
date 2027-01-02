#!/usr/bin/env python3
"""
Canonical Semantic Core (CSC) & Multi-Skin Bidirectional Lens Prototype
=======================================================================
Zero-dependency executable reference implementation proving:
  1. Word-Vector Identifier Canonicalization (PascalCase <-> camelCase <-> snake_case)
  2. Bidirectional Surface Lenses:
       - Skin A (.dek): Flagship C#-ergonomic / brace skin
       - Skin B (.pyk): Pythonic indentation skin
       - Skin C (.rsk): Rust / ML systems renderer
  3. Lossless Round-Tripping of Anchored Trivia (docstrings + inline comments)
  4. Deterministic Binary Core Format (BCAST) + Alpha-Equivalent De Bruijn Hashing
  5. Region Escape & Reference Capability (iso / mut / val) Static Verifier
     with Skin-Parameterized Diagnostics and Fix-It suggestions.
"""

from __future__ import annotations
from dataclasses import dataclass, field
from enum import Enum
import hashlib
import re
import struct
import sys
from typing import Dict, List, Optional, Tuple, Union


# ============================================================================
# 1. WORD-VECTOR IDENTIFIER CANONICALIZATION
# ============================================================================

KNOWN_ACRONYMS = {"simd", "mmu", "io", "kib", "mib", "gib", "abi", "tls", "cpu", "gpu", "id"}


@dataclass(frozen=True)
class WordVec:
    """Skin-neutral identifier representation segmented into canonical lowercase words."""
    words: Tuple[str, ...]
    locked_verbatim: Optional[str] = None

    @staticmethod
    def parse(raw: str) -> "WordVec":
        if raw in ("u8", "u16", "u32", "u64", "usize", "i32", "i64", "bool", "KiB"):
            return WordVec((raw.lower(),), locked_verbatim=raw)
        if "_" in raw:
            parts = [p.lower() for p in raw.split("_") if p]
            return WordVec(tuple(parts))
        # Split PascalCase / camelCase including acronym runs (e.g. ExtractPayloadISO -> extract, payload, iso)
        tokens = re.findall(r"[A-Z]+(?=[A-Z][a-z]|[0-9]|$)|[A-Z]?[a-z0-9]+", raw)
        if not tokens:
            return WordVec((raw.lower(),), locked_verbatim=raw)
        return WordVec(tuple(t.lower() for t in tokens))

    def to_pascal(self) -> str:
        if self.locked_verbatim:
            return self.locked_verbatim
        return "".join(w.upper() if w in KNOWN_ACRONYMS else w.capitalize() for w in self.words)

    def to_camel(self) -> str:
        if self.locked_verbatim:
            return self.locked_verbatim
        if not self.words:
            return ""
        first = self.words[0].lower()
        rest = "".join(w.upper() if w in KNOWN_ACRONYMS else w.capitalize() for w in self.words[1:])
        return first + rest

    def to_snake(self) -> str:
        if self.locked_verbatim:
            return self.locked_verbatim
        return "_".join(self.words)


# ============================================================================
# 2. CANONICAL SEMANTIC CORE (CSC) AST & RVSDG NODES
# ============================================================================

class Cap(Enum):
    ISO = "iso"
    MUT = "mut"
    VAL = "val"
    TAG = "tag"
    SCALAR = "scalar"


@dataclass(frozen=True)
class CoreType:
    cap: Cap
    base: WordVec
    type_args: Tuple["CoreType", ...] = ()


@dataclass(frozen=True)
class Trivia:
    doc: Tuple[str, ...] = ()
    pre: Tuple[str, ...] = ()


# --- Expressions ---

@dataclass(frozen=True)
class VarExpr:
    name: WordVec


@dataclass(frozen=True)
class IntLit:
    value: int
    unit: Optional[str] = None  # e.g., "KiB"


@dataclass(frozen=True)
class BoolLit:
    value: bool


@dataclass(frozen=True)
class FieldExpr:
    receiver: "CoreExpr"
    field_name: WordVec


@dataclass(frozen=True)
class BinaryExpr:
    op: str  # "&&", "<=", ">", "<", "+"
    left: "CoreExpr"
    right: "CoreExpr"


@dataclass(frozen=True)
class CallArg:
    label: Optional[WordVec]
    value: "CoreExpr"
    is_region_target: bool = False


@dataclass(frozen=True)
class CallExpr:
    receiver: Optional["CoreExpr"]  # None for free function, VarExpr/Type for static/method
    callee: WordVec
    args: Tuple[CallArg, ...]
    is_static_type_call: bool = False


@dataclass(frozen=True)
class TryEffectExpr:
    inner: "CoreExpr"


@dataclass(frozen=True)
class ConsumeExpr:
    target: WordVec


CoreExpr = Union[VarExpr, IntLit, BoolLit, FieldExpr, BinaryExpr, CallExpr, TryEffectExpr, ConsumeExpr]


# --- Structured RVSDG Statements ---

@dataclass(frozen=True)
class BindStmt:
    name: WordVec
    is_mutable_binding: bool
    explicit_cap: Optional[Cap]
    explicit_type: Optional[CoreType]
    value: CoreExpr
    trivia: Trivia = Trivia()


@dataclass(frozen=True)
class AssignAddStmt:
    target: WordVec
    delta: CoreExpr
    trivia: Trivia = Trivia()


@dataclass(frozen=True)
class ExprStmt:
    expr: CoreExpr
    trivia: Trivia = Trivia()


@dataclass(frozen=True)
class AbortStmt:
    effect_type: WordVec
    variant: WordVec
    args: Tuple[CallArg, ...]
    trivia: Trivia = Trivia()


@dataclass(frozen=True)
class ReturnStmt:
    value: CoreExpr
    trivia: Trivia = Trivia()


@dataclass(frozen=True)
class BranchStmt:
    cond: CoreExpr
    then_body: Tuple["CoreStmt", ...]
    else_body: Tuple["CoreStmt", ...]
    trivia: Trivia = Trivia()


@dataclass(frozen=True)
class LoopStmt:
    cond: CoreExpr
    body: Tuple["CoreStmt", ...]
    trivia: Trivia = Trivia()


@dataclass(frozen=True)
class RegionScopeStmt:
    region_name: WordVec
    quota: IntLit
    body: Tuple["CoreStmt", ...]
    trivia: Trivia = Trivia()


CoreStmt = Union[
    BindStmt, AssignAddStmt, ExprStmt, AbortStmt,
    ReturnStmt, BranchStmt, LoopStmt, RegionScopeStmt
]


@dataclass(frozen=True)
class Param:
    name: WordVec
    ty: CoreType


@dataclass(frozen=True)
class CoreFnDef:
    is_pub: bool
    name: WordVec
    params: Tuple[Param, ...]
    return_type: CoreType
    requires: Optional[CoreExpr]
    effects: Tuple[WordVec, ...]
    body: Tuple[CoreStmt, ...]
    trivia: Trivia = Trivia()


# ============================================================================
# 3. DETERMINISTIC BINARY FORMAT (BCAST) & ALPHA-EQUIVALENT HASHING
# ============================================================================

BCAST_MAGIC = b"BCAST\x00\x01\x00"


class AlphaNormalizer:
    """
    Encodes Core AST into a deterministic binary stream where local variable
    and parameter names are replaced by canonical De Bruijn lexical indices
    (slot_0, slot_1, ...), while external nominal types/methods retain canonical
    word vectors. Renaming a local variable or switching skins leaves the
    semantic hash 100% invariant!
    """

    def __init__(self) -> None:
        self.scopes: List[Dict[Tuple[str, ...], int]] = []
        self.next_slot = 0
        self.buf = bytearray(BCAST_MAGIC)

    def _push_scope(self) -> None:
        self.scopes.append({})

    def _pop_scope(self) -> None:
        self.scopes.pop()

    def _bind(self, wv: WordVec) -> int:
        slot = self.next_slot
        self.next_slot += 1
        self.scopes[-1][wv.words] = slot
        return slot

    def _lookup(self, wv: WordVec) -> Optional[int]:
        for scope in reversed(self.scopes):
            if wv.words in scope:
                return scope[wv.words]
        return None

    def _emit_tag(self, tag: int) -> None:
        self.buf.append(tag)

    def _emit_u32(self, val: int) -> None:
        self.buf.extend(struct.pack("<I", val))

    def _emit_str(self, s: str) -> None:
        raw = s.encode("utf-8")
        self._emit_u32(len(raw))
        self.buf.extend(raw)

    def _emit_words(self, wv: WordVec) -> None:
        self._emit_u32(len(wv.words))
        for w in wv.words:
            self._emit_str(w)

    def _emit_type(self, ty: CoreType) -> None:
        self._emit_tag(0x10)
        self._emit_str(ty.cap.value)
        self._emit_words(ty.base)
        self._emit_u32(len(ty.type_args))
        for arg in ty.type_args:
            self._emit_type(arg)

    def encode_fn(self, fn: CoreFnDef) -> bytes:
        self._push_scope()
        self._emit_tag(0x01)
        self._emit_tag(1 if fn.is_pub else 0)
        self._emit_words(fn.name)
        self._emit_u32(len(fn.params))
        for p in fn.params:
            slot = self._bind(p.name)
            self._emit_u32(slot)
            self._emit_type(p.ty)
        self._emit_type(fn.return_type)
        if fn.requires is not None:
            self._emit_tag(1)
            self._emit_expr(fn.requires)
        else:
            self._emit_tag(0)
        self._emit_u32(len(fn.effects))
        for eff in sorted(fn.effects, key=lambda x: x.words):
            self._emit_words(eff)
        self._emit_block(fn.body)
        self._pop_scope()
        return bytes(self.buf)

    def _emit_block(self, stmts: Tuple[CoreStmt, ...]) -> None:
        self._push_scope()
        self._emit_u32(len(stmts))
        for st in stmts:
            self._emit_stmt(st)
        self._pop_scope()

    def _emit_stmt(self, st: CoreStmt) -> None:
        if isinstance(st, RegionScopeStmt):
            self._emit_tag(0x20)
            r_slot = self._bind(st.region_name)
            self._emit_u32(r_slot)
            self._emit_expr(st.quota)
            self._emit_block(st.body)
        elif isinstance(st, BindStmt):
            self._emit_tag(0x21)
            self._emit_tag(1 if st.is_mutable_binding else 0)
            self._emit_str(st.explicit_cap.value if st.explicit_cap else "")
            if st.explicit_type:
                self._emit_tag(1)
                self._emit_type(st.explicit_type)
            else:
                self._emit_tag(0)
            self._emit_expr(st.value)
            slot = self._bind(st.name)
            self._emit_u32(slot)
        elif isinstance(st, AssignAddStmt):
            self._emit_tag(0x22)
            slot = self._lookup(st.target)
            self._emit_u32(slot if slot is not None else 0xFFFFFFFF)
            self._emit_expr(st.delta)
        elif isinstance(st, ExprStmt):
            self._emit_tag(0x23)
            self._emit_expr(st.expr)
        elif isinstance(st, AbortStmt):
            self._emit_tag(0x24)
            self._emit_words(st.effect_type)
            self._emit_words(st.variant)
            self._emit_args(st.args)
        elif isinstance(st, ReturnStmt):
            self._emit_tag(0x25)
            self._emit_expr(st.value)
        elif isinstance(st, BranchStmt):
            self._emit_tag(0x26)
            self._emit_expr(st.cond)
            self._emit_block(st.then_body)
            self._emit_block(st.else_body)
        elif isinstance(st, LoopStmt):
            self._emit_tag(0x27)
            self._emit_expr(st.cond)
            self._emit_block(st.body)

    def _emit_args(self, args: Tuple[CallArg, ...]) -> None:
        self._emit_u32(len(args))
        for a in args:
            self._emit_tag(1 if a.is_region_target else 0)
            if a.label:
                self._emit_tag(1)
                self._emit_words(a.label)
            else:
                self._emit_tag(0)
            self._emit_expr(a.value)

    def _emit_expr(self, ex: CoreExpr) -> None:
        if isinstance(ex, VarExpr):
            slot = self._lookup(ex.name)
            if slot is not None:
                self._emit_tag(0x30)
                self._emit_u32(slot)
            else:
                self._emit_tag(0x31)
                self._emit_words(ex.name)
        elif isinstance(ex, IntLit):
            self._emit_tag(0x32)
            bytes_per_unit = 1024 if ex.unit == "KiB" else 1
            self._emit_u32(ex.value * bytes_per_unit)
        elif isinstance(ex, BoolLit):
            self._emit_tag(0x33)
            self._emit_tag(1 if ex.value else 0)
        elif isinstance(ex, FieldExpr):
            self._emit_tag(0x34)
            self._emit_expr(ex.receiver)
            self._emit_words(ex.field_name)
        elif isinstance(ex, BinaryExpr):
            self._emit_tag(0x35)
            self._emit_str(ex.op)
            self._emit_expr(ex.left)
            self._emit_expr(ex.right)
        elif isinstance(ex, CallExpr):
            self._emit_tag(0x36)
            self._emit_tag(1 if ex.is_static_type_call else 0)
            if ex.receiver is not None:
                self._emit_tag(1)
                self._emit_expr(ex.receiver)
            else:
                self._emit_tag(0)
            self._emit_words(ex.callee)
            self._emit_args(ex.args)
        elif isinstance(ex, TryEffectExpr):
            self._emit_tag(0x37)
            self._emit_expr(ex.inner)
        elif isinstance(ex, ConsumeExpr):
            self._emit_tag(0x38)
            slot = self._lookup(ex.target)
            self._emit_u32(slot if slot is not None else 0xFFFFFFFF)


def compute_semantic_hash(fn: CoreFnDef) -> Tuple[str, bytes]:
    bcast = AlphaNormalizer().encode_fn(fn)
    digest = hashlib.blake2b(bcast, digest_size=32).hexdigest()
    return digest, bcast


# ============================================================================
# 4. STATIC REGION & CAPABILITY VERIFIER + SKIN-NATIVE DIAGNOSTICS
# ============================================================================

@dataclass(frozen=True)
class SemanticDiagnostic:
    kind: str  # "RegionEscape" | "ConsumedUseAfterMove" | "CapabilityViolation"
    subject_var: WordVec
    region_name: Optional[WordVec]
    container_var: Optional[WordVec]
    target_cap: Optional[Cap]

    def render(self, skin: str) -> str:
        if self.kind == "RegionEscape":
            assert self.region_name and self.container_var
            if skin == "dek":
                subj = self.subject_var.to_camel()
                reg = self.region_name.to_pascal()
                cont = self.container_var.to_camel()
                return (
                    f"[CSC-E014 RegionEscape (.dek)] Cannot store `{reg}`-allocated `{subj}` "
                    f"into escaping `Iso` container `{cont}`.\n"
                    f"  -> Fix-It: Call `{subj}.ExtractPayloadIso()` to promote payload out of `region {reg}`."
                )
            elif skin == "pyk":
                subj = self.subject_var.to_snake()
                reg = self.region_name.to_pascal()
                cont = self.container_var.to_snake()
                return (
                    f"[CSC-E014 RegionEscape (.pyk)] Cannot store `{reg}`-allocated `{subj}` "
                    f"into escaping `iso` container `{cont}`.\n"
                    f"  -> Fix-It: Call `{subj}.extract_payload_iso()` before `with region {reg}:` exits."
                )
            else:
                subj = self.subject_var.to_snake()
                reg = self.region_name.to_pascal()
                cont = self.container_var.to_snake()
                return (
                    f"[CSC-E014 RegionEscape (.rsk)] `{subj}` is tied to `region {reg}` and cannot "
                    f"escape into `iso` binding `{cont}`.\n"
                    f"  -> Fix-It: Use `{subj}.extract_payload_iso()`."
                )
        elif self.kind == "ConsumedUseAfterMove":
            name = self.subject_var.to_camel() if skin == "dek" else self.subject_var.to_snake()
            return f"[CSC-E021 LinearConsume ({skin})] Linear `iso` binding `{name}` used after `consume`."
        return f"[CSC-E000 ({skin})] Semantic error on `{self.subject_var.words}`."


class CoreVerifier:
    """Checks Region non-escape and linear `iso` consumption invariants on CoreFnDef."""

    def __init__(self) -> None:
        self.var_region: Dict[Tuple[str, ...], Optional[WordVec]] = {}
        self.var_cap: Dict[Tuple[str, ...], Cap] = {}
        self.consumed: set[Tuple[str, ...]] = set()
        self.active_regions: List[WordVec] = []
        self.diagnostics: List[SemanticDiagnostic] = []

    def verify(self, fn: CoreFnDef) -> List[SemanticDiagnostic]:
        for p in fn.params:
            self.var_cap[p.name.words] = p.ty.cap
            self.var_region[p.name.words] = None
        self._check_stmts(fn.body, fn.return_type)
        return self.diagnostics

    def _expr_region(self, ex: CoreExpr) -> Optional[WordVec]:
        if isinstance(ex, VarExpr):
            if ex.name.words in self.consumed:
                self.diagnostics.append(
                    SemanticDiagnostic("ConsumedUseAfterMove", ex.name, None, None, None)
                )
            return self.var_region.get(ex.name.words)
        if isinstance(ex, TryEffectExpr):
            return self._expr_region(ex.inner)
        if isinstance(ex, CallExpr):
            # Explicit promotion methods ending in ("iso",) allocate fresh isolated ownership outside scratch
            if ex.callee.words and ex.callee.words[-1] == "iso":
                return None
            for a in ex.args:
                if a.is_region_target and isinstance(a.value, VarExpr):
                    return a.value.name
            return None
        if isinstance(ex, ConsumeExpr):
            if ex.target.words in self.consumed:
                self.diagnostics.append(
                    SemanticDiagnostic("ConsumedUseAfterMove", ex.target, None, None, None)
                )
            reg = self.var_region.get(ex.target.words)
            self.consumed.add(ex.target.words)
            return reg
        return None

    def _check_stmts(self, stmts: Tuple[CoreStmt, ...], ret_ty: CoreType) -> None:
        for st in stmts:
            if isinstance(st, RegionScopeStmt):
                self.active_regions.append(st.region_name)
                self._check_stmts(st.body, ret_ty)
                self.active_regions.pop()
            elif isinstance(st, BindStmt):
                reg = self._expr_region(st.value)
                self.var_region[st.name.words] = reg
                if st.explicit_cap:
                    self.var_cap[st.name.words] = st.explicit_cap
                elif isinstance(st.value, CallExpr) and st.value.callee.words[-1] == "iso":
                    self.var_cap[st.name.words] = Cap.ISO
            elif isinstance(st, ExprStmt):
                if isinstance(st.expr, CallExpr) and isinstance(st.expr.receiver, VarExpr):
                    recv_words = st.expr.receiver.name.words
                    recv_cap = self.var_cap.get(recv_words)
                    recv_reg = self.var_region.get(recv_words)
                    for arg in st.expr.args:
                        arg_reg = self._expr_region(arg.value)
                        if recv_cap == Cap.ISO and recv_reg is None and arg_reg is not None:
                            subj = arg.value.name if isinstance(arg.value, VarExpr) else st.expr.callee
                            self.diagnostics.append(
                                SemanticDiagnostic(
                                    kind="RegionEscape",
                                    subject_var=subj,
                                    region_name=arg_reg,
                                    container_var=st.expr.receiver.name,
                                    target_cap=Cap.ISO,
                                )
                            )
                else:
                    self._expr_region(st.expr)
            elif isinstance(st, BranchStmt):
                self._expr_region(st.cond)
                saved = set(self.consumed)
                self._check_stmts(st.then_body, ret_ty)
                then_consumed = set(self.consumed)
                self.consumed = saved
                self._check_stmts(st.else_body, ret_ty)
                self.consumed |= then_consumed
            elif isinstance(st, LoopStmt):
                self._expr_region(st.cond)
                self._check_stmts(st.body, ret_ty)
            elif isinstance(st, ReturnStmt):
                reg = self._expr_region(st.value)
                if reg is not None and reg in self.active_regions:
                    subj = st.value.target if isinstance(st.value, ConsumeExpr) else WordVec(("return_val",))
                    self.diagnostics.append(
                        SemanticDiagnostic("RegionEscape", subj, reg, WordVec(("return",)), ret_ty.cap)
                    )


# ============================================================================
# 5. BIDIRECTIONAL PARSERS & RENDERERS (SKIN A .dek, SKIN B .pyk, SKIN C .rsk)
# ============================================================================

def _parse_type_str(raw: str) -> CoreType:
    raw = raw.strip()
    # Match Iso<T>, Val<Slice<u8>>, iso[PacketBatch], val[Slice[u8]]
    m = re.match(r"^([A-Za-z_][A-Za-z0-9_]*)\s*[<\[](.+)[>\]]$", raw)
    if m:
        head, inner = m.group(1), m.group(2)
        head_low = head.lower()
        if head_low in ("iso", "mut", "val", "tag"):
            sub = _parse_type_str(inner)
            return CoreType(Cap(head_low), sub.base, sub.type_args)
        else:
            sub = _parse_type_str(inner)
            return CoreType(Cap.SCALAR, WordVec.parse(head), (sub,))
    return CoreType(Cap.SCALAR, WordVec.parse(raw), ())


def _split_top_level(s: str, sep: str = ",") -> List[str]:
    out, depth, cur = [], 0, []
    for ch in s:
        if ch in "([<":
            depth += 1
        elif ch in ")]>":
            depth -= 1
        if ch == sep and depth == 0:
            if "".join(cur).strip():
                out.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
    if "".join(cur).strip():
        out.append("".join(cur).strip())
    return out


def _parse_expr(raw: str, skin: str) -> CoreExpr:
    s = raw.strip()
    if s.startswith("consume "):
        return ConsumeExpr(WordVec.parse(s[len("consume "):].strip()))
    if skin == "dek" and s.endswith("!"):
        return TryEffectExpr(_parse_expr(s[:-1], skin))
    if skin == "pyk" and s.startswith("try "):
        return TryEffectExpr(_parse_expr(s[4:], skin))

    # Boolean / comparison operators (lowest precedence first)
    for op_token, canonical_op in [("&&", "&&"), (" and ", "&&")]:
        idx = _find_top_level_op(s, op_token)
        if idx != -1:
            return BinaryExpr(
                canonical_op,
                _parse_expr(s[:idx], skin),
                _parse_expr(s[idx + len(op_token):], skin),
            )
    for op_token in ("<=", ">=", "<", ">", "+"):
        idx = _find_top_level_op(s, op_token)
        if idx != -1:
            return BinaryExpr(
                op_token,
                _parse_expr(s[:idx], skin),
                _parse_expr(s[idx + len(op_token):], skin),
            )

    # Literals
    m_kib = re.match(r"^(\d+)\.KiB$", s)
    if m_kib:
        return IntLit(int(m_kib.group(1)), "KiB")
    if s.isdigit():
        return IntLit(int(s), None)
    if s in ("true", "True"):
        return BoolLit(True)
    if s in ("false", "False"):
        return BoolLit(False)

    # Function or method call: target(args...)
    if s.endswith(")"):
        open_idx = _find_matching_open_paren(s)
        if open_idx > 0:
            callee_part = s[:open_idx].strip()
            args_str = s[open_idx + 1:-1].strip()
            parsed_args = _parse_call_args(args_str, skin)
            if "." in callee_part:
                dot_idx = _find_last_top_level_dot(callee_part)
                recv_str = callee_part[:dot_idx].strip()
                meth_str = callee_part[dot_idx + 1:].strip()
                is_static = recv_str[0].isupper()
                return CallExpr(
                    receiver=VarExpr(WordVec.parse(recv_str)),
                    callee=WordVec.parse(meth_str),
                    args=tuple(parsed_args),
                    is_static_type_call=is_static,
                )
            return CallExpr(
                receiver=None,
                callee=WordVec.parse(callee_part),
                args=tuple(parsed_args),
                is_static_type_call=False,
            )

    # Field access: a.b
    dot_idx = _find_last_top_level_dot(s)
    if dot_idx != -1:
        return FieldExpr(
            receiver=_parse_expr(s[:dot_idx], skin),
            field_name=WordVec.parse(s[dot_idx + 1:]),
        )

    return VarExpr(WordVec.parse(s))


def _parse_call_args(args_str: str, skin: str) -> List[CallArg]:
    if not args_str:
        return []
    items = _split_top_level(args_str, ",")
    result: List[CallArg] = []
    for item in items:
        if skin == "dek" and ":" in item:
            k, v = item.split(":", 1)
            k = k.strip()
            if k == "in":
                result.append(CallArg(None, _parse_expr(v, skin), is_region_target=True))
            else:
                result.append(CallArg(WordVec.parse(k), _parse_expr(v, skin), False))
        elif skin == "pyk" and "=" in item:
            k, v = item.split("=", 1)
            k = k.strip()
            if k == "region":
                result.append(CallArg(None, _parse_expr(v, skin), is_region_target=True))
            else:
                result.append(CallArg(WordVec.parse(k), _parse_expr(v, skin), False))
        else:
            result.append(CallArg(None, _parse_expr(item, skin), False))
    return result


def _find_matching_open_paren(s: str) -> int:
    depth = 0
    for i in range(len(s) - 1, -1, -1):
        if s[i] == ")":
            depth += 1
        elif s[i] == "(":
            depth -= 1
            if depth == 0:
                return i
    return -1


def _find_top_level_op(s: str, op: str) -> int:
    depth = 0
    i = 0
    while i <= len(s) - len(op):
        ch = s[i]
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        elif depth == 0 and s[i:i + len(op)] == op:
            return i
        i += 1
    return -1


def _find_last_top_level_dot(s: str) -> int:
    depth = 0
    for i in range(len(s) - 1, -1, -1):
        if s[i] in ")]":
            depth += 1
        elif s[i] in "([":
            depth -= 1
        elif depth == 0 and s[i] == ".":
            return i
    return -1


# --- Skin A (.dek) Parser ---

def parse_dek(source: str) -> CoreFnDef:
    lines = [ln.rstrip() for ln in source.strip().splitlines()]
    idx = 0
    doc_comments: List[str] = []
    while idx < len(lines) and lines[idx].strip().startswith("///"):
        doc_comments.append(lines[idx].strip()[3:].strip())
        idx += 1

    # Collect header up to opening '{'
    header_lines: List[str] = []
    while idx < len(lines):
        header_lines.append(lines[idx].strip())
        if lines[idx].strip().endswith("{"):
            idx += 1
            break
        idx += 1
    header = " ".join(header_lines)[:-1].strip()

    is_pub = header.startswith("pub ")
    if is_pub:
        header = header[4:].strip()

    # Extract return type, fn name, params
    paren_open = header.index("(")
    paren_close = _find_close_forward(header, paren_open)
    prefix = header[:paren_open].strip()
    last_space = prefix.rfind(" ")
    ret_ty = _parse_type_str(prefix[:last_space])
    fn_name = WordVec.parse(prefix[last_space + 1:])

    params_raw = _split_top_level(header[paren_open + 1:paren_close], ",")
    params: List[Param] = []
    for pr in params_raw:
        sp = pr.rfind(" ")
        params.append(Param(WordVec.parse(pr[sp + 1:]), _parse_type_str(pr[:sp])))

    tail = header[paren_close + 1:].strip()
    requires_expr: Optional[CoreExpr] = None
    effects: List[WordVec] = []
    if "effects " in tail:
        where_part, eff_part = tail.split("effects ", 1)
        effects = [WordVec.parse(e) for e in _split_top_level(eff_part.strip(), ",")]
    else:
        where_part = tail
    if where_part.strip().startswith("where "):
        requires_expr = _parse_expr(where_part.strip()[6:], "dek")

    body_stmts, _ = _parse_dek_block(lines, idx)
    return CoreFnDef(
        is_pub=is_pub,
        name=fn_name,
        params=tuple(params),
        return_type=ret_ty,
        requires=requires_expr,
        effects=tuple(effects),
        body=tuple(body_stmts),
        trivia=Trivia(doc=tuple(doc_comments)),
    )


def _find_close_forward(s: str, start: int) -> int:
    depth = 0
    for i in range(start, len(s)):
        if s[i] == "(":
            depth += 1
        elif s[i] == ")":
            depth -= 1
            if depth == 0:
                return i
    raise ValueError("Unbalanced parentheses in header")


def _parse_dek_block(lines: List[str], idx: int) -> Tuple[List[CoreStmt], int]:
    stmts: List[CoreStmt] = []
    pending_comments: List[str] = []

    while idx < len(lines):
        raw = lines[idx].strip()
        if not raw:
            idx += 1
            continue
        if raw.startswith("//"):
            pending_comments.append(raw[2:].strip())
            idx += 1
            continue
        if raw == "}":
            return stmts, idx + 1

        trivia = Trivia(pre=tuple(pending_comments))
        pending_comments = []

        if raw.startswith("region ") and raw.endswith("{"):
            m = re.match(r"^region\s+([A-Za-z0-9_]+)\((.+)\)\s*\{$", raw)
            assert m, f"Malformed region header: {raw}"
            reg_name = WordVec.parse(m.group(1))
            quota = _parse_expr(m.group(2), "dek")
            assert isinstance(quota, IntLit)
            sub_body, idx = _parse_dek_block(lines, idx + 1)
            stmts.append(RegionScopeStmt(reg_name, quota, tuple(sub_body), trivia))
            continue

        if raw.startswith("while ") and raw.endswith("{"):
            cond_str = raw[len("while "):-1].strip()
            sub_body, idx = _parse_dek_block(lines, idx + 1)
            stmts.append(LoopStmt(_parse_expr(cond_str, "dek"), tuple(sub_body), trivia))
            continue

        if raw.startswith("if ") and raw.endswith("{"):
            cond_str = raw[len("if "):-1].strip()
            then_body, idx = _parse_dek_block(lines, idx + 1)
            else_body: List[CoreStmt] = []
            if idx - 1 < len(lines):
                # Check if previous line or current line starts else
                pass
            if idx < len(lines) and lines[idx].strip().startswith("else") and lines[idx].strip().endswith("{"):
                else_body, idx = _parse_dek_block(lines, idx + 1)
            stmts.append(BranchStmt(_parse_expr(cond_str, "dek"), tuple(then_body), tuple(else_body), trivia))
            continue

        if raw.startswith("} else {"):
            # Handled below by splitting "} else {" cleanly
            return stmts, idx

        # Handle "} else {" on single line when exiting `then_body`
        stmt_str = raw.rstrip(";").strip()
        idx += 1

        if stmt_str.startswith("var ") or stmt_str.startswith("val "):
            is_mut = stmt_str.startswith("var ")
            explicit_cap = None if is_mut else Cap.VAL
            rest = stmt_str[4:].strip()
            lhs, rhs = rest.split("=", 1)
            lhs = lhs.strip()
            explicit_ty: Optional[CoreType] = None
            if ":" in lhs:
                vname, vty = lhs.split(":", 1)
                name_wv = WordVec.parse(vname.strip())
                explicit_ty = _parse_type_str(vty.strip())
            else:
                name_wv = WordVec.parse(lhs)
            stmts.append(BindStmt(name_wv, is_mut, explicit_cap, explicit_ty, _parse_expr(rhs, "dek"), trivia))
        elif "+=" in stmt_str:
            lhs, rhs = stmt_str.split("+=", 1)
            stmts.append(AssignAddStmt(WordVec.parse(lhs.strip()), _parse_expr(rhs, "dek"), trivia))
        elif stmt_str.startswith("abort "):
            call_ex = _parse_expr(stmt_str[6:].strip(), "dek")
            assert isinstance(call_ex, CallExpr) and isinstance(call_ex.receiver, VarExpr)
            stmts.append(AbortStmt(call_ex.receiver.name, call_ex.callee, call_ex.args, trivia))
        elif stmt_str.startswith("return "):
            stmts.append(ReturnStmt(_parse_expr(stmt_str[7:].strip(), "dek"), trivia))
        else:
            stmts.append(ExprStmt(_parse_expr(stmt_str, "dek"), trivia))

        # Check if next line is `} else {`
        if idx < len(lines) and lines[idx].strip() == "} else {":
            return stmts, idx

    return stmts, idx


# Patch `if` handling for `} else {` single-line brace style
def _normalize_dek_lines(source: str) -> str:
    return source.replace("} else {", "}\nelse {")


def parse_dek_clean(source: str) -> CoreFnDef:
    return parse_dek(_normalize_dek_lines(source))


# --- Skin B (.pyk) Parser ---

def parse_pyk(source: str) -> CoreFnDef:
    raw_lines = [ln.rstrip() for ln in source.strip().splitlines()]
    idx = 0
    doc_comments: List[str] = []
    while idx < len(raw_lines) and raw_lines[idx].strip().startswith("#"):
        doc_comments.append(raw_lines[idx].strip()[1:].strip())
        idx += 1

    header_lines: List[str] = []
    while idx < len(raw_lines):
        s = raw_lines[idx].strip()
        header_lines.append(s)
        if s.endswith(":") and not s.endswith(","):
            # Make sure parentheses are closed before stopping header
            joined_so_far = " ".join(header_lines)
            if joined_so_far.count("(") == joined_so_far.count(")"):
                idx += 1
                break
        idx += 1

    header = " ".join(header_lines)[:-1].strip()
    is_pub = header.startswith("pub ")
    if is_pub:
        header = header[4:].strip()
    assert header.startswith("def ")
    header = header[4:].strip()

    paren_open = header.index("(")
    paren_close = _find_close_forward(header, paren_open)
    fn_name = WordVec.parse(header[:paren_open].strip())

    params_raw = _split_top_level(header[paren_open + 1:paren_close], ",")
    params: List[Param] = []
    for pr in params_raw:
        pname, pty = pr.split(":", 1)
        params.append(Param(WordVec.parse(pname.strip()), _parse_type_str(pty.strip())))

    tail = header[paren_close + 1:].strip()
    assert tail.startswith("->")
    tail = tail[2:].strip()

    effects: List[WordVec] = []
    requires_expr: Optional[CoreExpr] = None
    if " effects " in tail:
        tail, eff_str = tail.split(" effects ", 1)
        effects = [WordVec.parse(e) for e in _split_top_level(eff_str.strip(), ",")]
    if " where " in tail:
        ret_str, where_str = tail.split(" where ", 1)
        requires_expr = _parse_expr(where_str.strip(), "pyk")
    else:
        ret_str = tail

    ret_ty = _parse_type_str(ret_str.strip())
    body_stmts, _ = _parse_pyk_block(raw_lines, idx, base_indent=4)
    return CoreFnDef(
        is_pub=is_pub,
        name=fn_name,
        params=tuple(params),
        return_type=ret_ty,
        requires=requires_expr,
        effects=tuple(effects),
        body=tuple(body_stmts),
        trivia=Trivia(doc=tuple(doc_comments)),
    )


def _indent_of(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _parse_pyk_block(lines: List[str], idx: int, base_indent: int) -> Tuple[List[CoreStmt], int]:
    stmts: List[CoreStmt] = []
    pending_comments: List[str] = []

    while idx < len(lines):
        line = lines[idx]
        stripped = line.strip()
        if not stripped:
            idx += 1
            continue
        ind = _indent_of(line)
        if ind < base_indent:
            return stmts, idx
        if stripped.startswith("#"):
            pending_comments.append(stripped[1:].strip())
            idx += 1
            continue

        trivia = Trivia(pre=tuple(pending_comments))
        pending_comments = []

        if stripped.startswith("with region ") and stripped.endswith(":"):
            m = re.match(r"^with\s+region\s+([A-Za-z0-9_]+)\((.+)\):$", stripped)
            assert m, f"Malformed pyk region: {stripped}"
            reg_name = WordVec.parse(m.group(1))
            quota = _parse_expr(m.group(2), "pyk")
            assert isinstance(quota, IntLit)
            sub_body, idx = _parse_pyk_block(lines, idx + 1, ind + 4)
            stmts.append(RegionScopeStmt(reg_name, quota, tuple(sub_body), trivia))
            continue

        if stripped.startswith("while ") and stripped.endswith(":"):
            cond_str = stripped[len("while "):-1].strip()
            sub_body, idx = _parse_pyk_block(lines, idx + 1, ind + 4)
            stmts.append(LoopStmt(_parse_expr(cond_str, "pyk"), tuple(sub_body), trivia))
            continue

        if stripped.startswith("if ") and stripped.endswith(":"):
            cond_str = stripped[len("if "):-1].strip()
            then_body, idx = _parse_pyk_block(lines, idx + 1, ind + 4)
            else_body: List[CoreStmt] = []
            # Skip blank lines before checking else
            look = idx
            while look < len(lines) and not lines[look].strip():
                look += 1
            if look < len(lines) and _indent_of(lines[look]) == ind and lines[look].strip() == "else:":
                else_body, idx = _parse_pyk_block(lines, look + 1, ind + 4)
            stmts.append(BranchStmt(_parse_expr(cond_str, "pyk"), tuple(then_body), tuple(else_body), trivia))
            continue

        idx += 1
        if "+=" in stripped:
            lhs, rhs = stripped.split("+=", 1)
            stmts.append(AssignAddStmt(WordVec.parse(lhs.strip()), _parse_expr(rhs, "pyk"), trivia))
        elif stripped.startswith("abort "):
            call_ex = _parse_expr(stripped[6:].strip(), "pyk")
            assert isinstance(call_ex, CallExpr) and isinstance(call_ex.receiver, VarExpr)
            stmts.append(AbortStmt(call_ex.receiver.name, call_ex.callee, call_ex.args, trivia))
        elif stripped.startswith("return "):
            stmts.append(ReturnStmt(_parse_expr(stripped[7:].strip(), "pyk"), trivia))
        elif _is_pyk_assignment(stripped):
            lhs, rhs = stripped.split("=", 1)
            lhs = lhs.strip()
            if ":" in lhs:
                vname, annot = lhs.split(":", 1)
                annot = annot.strip()
                if annot == "val":
                    stmts.append(BindStmt(WordVec.parse(vname.strip()), False, Cap.VAL, None, _parse_expr(rhs, "pyk"), trivia))
                else:
                    stmts.append(BindStmt(WordVec.parse(vname.strip()), True, None, _parse_type_str(annot), _parse_expr(rhs, "pyk"), trivia))
            else:
                stmts.append(BindStmt(WordVec.parse(lhs), True, None, None, _parse_expr(rhs, "pyk"), trivia))
        else:
            stmts.append(ExprStmt(_parse_expr(stripped, "pyk"), trivia))

    return stmts, idx


def _is_pyk_assignment(s: str) -> bool:
    depth = 0
    for i, ch in enumerate(s):
        if ch in "([":
            depth += 1
        elif ch in ")]":
            depth -= 1
        elif depth == 0 and ch == "=":
            prev_ch = s[i - 1] if i > 0 else ""
            next_ch = s[i + 1] if i + 1 < len(s) else ""
            if prev_ch not in ("<", ">", "!", "=", "+") and next_ch != "=":
                return True
    return False


# --- Surface Renderers (.dek, .pyk, .rsk) ---

def _render_type(ty: CoreType, skin: str) -> str:
    base_str = ty.base.to_pascal()
    if ty.type_args:
        inner = ", ".join(_render_type(a, skin) for a in ty.type_args)
        if skin == "pyk":
            base_full = f"{base_str}[{inner}]"
        elif skin == "rsk" and base_str == "Slice":
            base_full = f"&[{inner}]"
        else:
            base_full = f"{base_str}<{inner}>"
    else:
        base_full = base_str

    if ty.cap == Cap.SCALAR:
        return base_full
    if skin == "dek":
        return f"{ty.cap.value.capitalize()}<{base_full}>"
    elif skin == "pyk":
        return f"{ty.cap.value}[{base_full}]"
    else:
        if base_full.startswith("&"):
            return f"{ty.cap.value} {base_full}"
        return f"{ty.cap.value} {base_full}"


def _render_expr(ex: CoreExpr, skin: str) -> str:
    if isinstance(ex, VarExpr):
        return ex.name.to_camel() if skin == "dek" else ex.name.to_snake()
    if isinstance(ex, IntLit):
        if ex.unit == "KiB":
            return f"{ex.value} * KiB" if skin == "rsk" else f"{ex.value}.KiB"
        return str(ex.value)
    if isinstance(ex, BoolLit):
        return ("True" if ex.value else "False") if skin == "pyk" else ("true" if ex.value else "false")
    if isinstance(ex, FieldExpr):
        recv = _render_expr(ex.receiver, skin)
        fname = ex.field_name.to_pascal() if skin == "dek" else ex.field_name.to_snake()
        return f"{recv}.{fname}"
    if isinstance(ex, BinaryExpr):
        op = "and" if (skin == "pyk" and ex.op == "&&") else ex.op
        return f"{_render_expr(ex.left, skin)} {op} {_render_expr(ex.right, skin)}"
    if isinstance(ex, CallExpr):
        args_rendered: List[str] = []
        for a in ex.args:
            val_s = a.value.name.to_pascal() if (a.is_region_target and isinstance(a.value, VarExpr)) else _render_expr(a.value, skin)
            if a.is_region_target:
                if skin == "dek":
                    args_rendered.append(f"in: {val_s}")
                elif skin == "pyk":
                    args_rendered.append(f"region={val_s}")
                else:
                    args_rendered.append(f"@{val_s}")
            elif a.label:
                lbl = a.label.to_camel() if skin == "dek" else a.label.to_snake()
                if skin == "dek":
                    args_rendered.append(f"{lbl}: {val_s}")
                elif skin == "pyk":
                    args_rendered.append(f"{lbl}={val_s}")
                else:
                    args_rendered.append(val_s)
            else:
                args_rendered.append(val_s)
        arg_join = ", ".join(args_rendered)
        mname = ex.callee.to_pascal() if skin == "dek" else ex.callee.to_snake()
        if ex.receiver is None:
            return f"{mname}({arg_join})"
        if ex.is_static_type_call and isinstance(ex.receiver, VarExpr):
            tname = ex.receiver.name.to_pascal()
            sep = "::" if skin == "rsk" else "."
            return f"{tname}{sep}{mname}({arg_join})"
        return f"{_render_expr(ex.receiver, skin)}.{mname}({arg_join})"
    if isinstance(ex, TryEffectExpr):
        inner = _render_expr(ex.inner, skin)
        if skin == "dek":
            return f"{inner}!"
        elif skin == "pyk":
            return f"try {inner}"
        else:
            return f"{inner}?"
    if isinstance(ex, ConsumeExpr):
        t = ex.target.to_camel() if skin == "dek" else ex.target.to_snake()
        return f"consume({t})" if skin == "rsk" else f"consume {t}"
    raise TypeError(f"Unhandled expr: {ex}")


def render_skin(fn: CoreFnDef, skin: str) -> str:
    assert skin in ("dek", "pyk", "rsk")
    out: List[str] = []
    for d in fn.trivia.doc:
        out.append(f"# {d}" if skin == "pyk" else f"/// {d}")

    vis = "pub " if fn.is_pub else ""
    if skin == "dek":
        ret_s = _render_type(fn.return_type, skin)
        fn_s = fn.name.to_pascal()
        out.append(f"{vis}{ret_s} {fn_s}(")
        for i, p in enumerate(fn.params):
            comma = "," if i + 1 < len(fn.params) else ""
            out.append(f"    {_render_type(p.ty, skin)} {p.name.to_camel()}{comma}")
        close_hdr = ")"
        if fn.requires:
            close_hdr += f" where {_render_expr(fn.requires, skin)}"
        out.append(close_hdr)
        if fn.effects:
            eff_s = ", ".join(e.to_pascal() for e in fn.effects)
            out.append(f"  effects {eff_s}")
        out.append("{")
        _render_stmts(fn.body, skin, 1, out)
        out.append("}")
    elif skin == "pyk":
        fn_s = fn.name.to_snake()
        out.append(f"{vis}def {fn_s}(")
        for p in fn.params:
            out.append(f"    {p.name.to_snake()}: {_render_type(p.ty, skin)},")
        out.append(f") -> {_render_type(fn.return_type, skin)}")
        if fn.requires and fn.effects:
            out.append(f"    where {_render_expr(fn.requires, skin)}")
            eff_s = ", ".join(e.to_pascal() for e in fn.effects)
            out.append(f"    effects {eff_s}:")
        elif fn.requires:
            out.append(f"    where {_render_expr(fn.requires, skin)}:")
        elif fn.effects:
            eff_s = ", ".join(e.to_pascal() for e in fn.effects)
            out.append(f"    effects {eff_s}:")
        else:
            out[-1] += ":"
        out.append("")
        _render_stmts(fn.body, skin, 1, out)
    else:
        fn_s = fn.name.to_snake()
        out.append(f"{vis}fn {fn_s}(")
        for p in fn.params:
            out.append(f"    {p.name.to_snake()}: {_render_type(p.ty, skin)},")
        out.append(f") -> {_render_type(fn.return_type, skin)}")
        if fn.requires:
            out.append(f"where {_render_expr(fn.requires, skin)}")
        eff_s = ", ".join(e.to_pascal() for e in fn.effects)
        out.append(f"effects [{eff_s}] {{")
        _render_stmts(fn.body, skin, 1, out)
        out.append("}")

    return "\n".join(out)


def _render_stmts(stmts: Tuple[CoreStmt, ...], skin: str, depth: int, out: List[str]) -> None:
    pad = "    " * depth
    semi = "" if skin == "pyk" else ";"
    c_prefix = "#" if skin == "pyk" else "//"

    for st in stmts:
        for c in st.trivia.pre:
            out.append(f"{pad}{c_prefix} {c}")

        if isinstance(st, RegionScopeStmt):
            rname = st.region_name.to_pascal()
            q = _render_expr(st.quota, skin)
            if skin == "pyk":
                out.append(f"{pad}with region {rname}({q}):")
                _render_stmts(st.body, skin, depth + 1, out)
            else:
                out.append(f"{pad}region {rname}({q}) {{")
                _render_stmts(st.body, skin, depth + 1, out)
                out.append(f"{pad}}}")
        elif isinstance(st, BindStmt):
            vname = st.name.to_camel() if skin == "dek" else st.name.to_snake()
            rhs = _render_expr(st.value, skin)
            ty_s = f": {_render_type(st.explicit_type, skin)}" if st.explicit_type else ""
            if skin == "dek":
                kw = "val" if st.explicit_cap == Cap.VAL else "var"
                out.append(f"{pad}{kw} {vname}{ty_s} = {rhs};")
            elif skin == "pyk":
                if st.explicit_cap == Cap.VAL:
                    out.append(f"{pad}{vname}: val = {rhs}")
                else:
                    out.append(f"{pad}{vname}{ty_s} = {rhs}")
            else:
                kw = "let" if st.explicit_cap == Cap.VAL else "let mut"
                cap_annot = ": val" if st.explicit_cap == Cap.VAL else ty_s
                out.append(f"{pad}{kw} {vname}{cap_annot} = {rhs};")
        elif isinstance(st, AssignAddStmt):
            tname = st.target.to_camel() if skin == "dek" else st.target.to_snake()
            out.append(f"{pad}{tname} += {_render_expr(st.delta, skin)}{semi}")
        elif isinstance(st, LoopStmt):
            cond = _render_expr(st.cond, skin)
            if skin == "pyk":
                out.append("")
                out.append(f"{pad}while {cond}:")
                _render_stmts(st.body, skin, depth + 1, out)
            else:
                out.append("")
                out.append(f"{pad}while {cond} {{")
                _render_stmts(st.body, skin, depth + 1, out)
                out.append(f"{pad}}}")
        elif isinstance(st, BranchStmt):
            cond = _render_expr(st.cond, skin)
            if skin == "pyk":
                out.append("")
                out.append(f"{pad}if {cond}:")
                _render_stmts(st.then_body, skin, depth + 1, out)
                if st.else_body:
                    out.append(f"{pad}else:")
                    _render_stmts(st.else_body, skin, depth + 1, out)
            else:
                out.append("")
                out.append(f"{pad}if {cond} {{")
                _render_stmts(st.then_body, skin, depth + 1, out)
                if st.else_body:
                    out.append(f"{pad}}} else {{")
                    _render_stmts(st.else_body, skin, depth + 1, out)
                out.append(f"{pad}}}")
        elif isinstance(st, ExprStmt):
            out.append(f"{pad}{_render_expr(st.expr, skin)}{semi}")
        elif isinstance(st, AbortStmt):
            eff = st.effect_type.to_pascal()
            var = st.variant.to_pascal() if skin != "pyk" else st.variant.to_snake()
            fake_call = CallExpr(VarExpr(st.effect_type), st.variant, st.args, is_static_type_call=True)
            if skin == "rsk":
                args_inner = ", ".join(
                    f"{a.label.to_snake()}: {_render_expr(a.value, skin)}" if a.label else _render_expr(a.value, skin)
                    for a in st.args
                )
                out.append(f"{pad}raise!({eff}::{var} {{ {args_inner} }});")
            else:
                rendered_call = _render_expr(fake_call, skin)
                out.append(f"{pad}abort {rendered_call}{semi}")
        elif isinstance(st, ReturnStmt):
            out.append("")
            if skin == "rsk":
                out.append(f"{pad}{_render_expr(st.value, skin)}")
            else:
                out.append(f"{pad}return {_render_expr(st.value, skin)}{semi}")


# ============================================================================
# 6. SELF-VERIFICATION SUITE
# ============================================================================

SAMPLE_DEK = """\
/// Decodes raw network frames into an isolated batch ready for worker handoff.
pub Iso<PacketBatch> IngestPacketBatch(
    Val<Slice<u8>> rawStream,
    Mut<TelemetrySink> telemetry,
    usize maxFrames
) where rawStream.Len > 0 && maxFrames <= 4096
  effects ParseAbort
{
    // Scratch region frees all temporary headers in O(1) at block exit
    region Scratch(64.KiB) {
        var batch = PacketBatch.CreateIso(capacity: maxFrames);
        var cursor: usize = 0;

        while cursor < rawStream.Len && batch.Count < maxFrames {
            val header = DecodeHeader(rawStream.SliceFrom(cursor), in: Scratch)!;
            cursor += header.FrameBytes;

            if header.IsChecksumValid {
                batch.Push(header.ExtractPayloadIso());
                telemetry.RecordAccepted(header.FrameBytes);
            } else {
                telemetry.RecordDropped();
                abort ParseAbort.CorruptChecksum(offset: cursor);
            }
        }

        return consume batch;
    }
}"""

SAMPLE_PYK = """\
# Decodes raw network frames into an isolated batch ready for worker handoff.
pub def ingest_packet_batch(
    raw_stream: val[Slice[u8]],
    telemetry: mut[TelemetrySink],
    max_frames: usize,
) -> iso[PacketBatch]
    where raw_stream.len > 0 and max_frames <= 4096
    effects ParseAbort:

    # Scratch region frees all temporary headers in O(1) at block exit
    with region Scratch(64.KiB):
        batch = PacketBatch.create_iso(capacity=max_frames)
        cursor: usize = 0

        while cursor < raw_stream.len and batch.count < max_frames:
            header: val = try decode_header(raw_stream.slice_from(cursor), region=Scratch)
            cursor += header.frame_bytes

            if header.is_checksum_valid:
                batch.push(header.extract_payload_iso())
                telemetry.record_accepted(header.frame_bytes)
            else:
                telemetry.record_dropped()
                abort ParseAbort.corrupt_checksum(offset=cursor)

        return consume batch"""

BUGGY_ESCAPE_DEK = SAMPLE_DEK.replace(
    "batch.Push(header.ExtractPayloadIso());",
    "batch.Push(header);"
)


def run_self_tests() -> None:
    print("=== Canonical Semantic Core (CSC) Prototype Verification ===")

    # 1. Parse Skin A (.dek) and Skin B (.pyk)
    core_from_dek = parse_dek_clean(SAMPLE_DEK)
    core_from_pyk = parse_pyk(SAMPLE_PYK)

    assert core_from_dek == core_from_pyk, (
        f"AST mismatch!\nFrom .dek: {core_from_dek}\nFrom .pyk: {core_from_pyk}"
    )
    print("[PASS] Law 1 (Syntactic Isomorphism): parse_dek(.dek) == parse_pyk(.pyk) (100% identical Core AST)")

    # 2. Lossless Bidirectional Round-Tripping (Get-Put & Put-Get)
    rendered_dek = render_skin(core_from_pyk, "dek")
    rendered_pyk = render_skin(core_from_dek, "pyk")
    rendered_rsk = render_skin(core_from_dek, "rsk")

    assert rendered_dek == SAMPLE_DEK, f"Dek roundtrip diff:\n{rendered_dek}\n---vs---\n{SAMPLE_DEK}"
    assert rendered_pyk == SAMPLE_PYK, f"Pyk roundtrip diff:\n{rendered_pyk}\n---vs---\n{SAMPLE_PYK}"
    assert parse_dek_clean(rendered_dek) == core_from_dek
    assert parse_pyk(rendered_pyk) == core_from_pyk
    print("[PASS] Law 2 (Bidirectional Lens Idempotence): .dek <-> Core <-> .pyk round-trips byte-for-byte with Trivia")

    # 3. Binary BCAST & Alpha-Equivalent Semantic Hashing
    hash_dek, bcast_bytes = compute_semantic_hash(core_from_dek)
    hash_pyk, _ = compute_semantic_hash(core_from_pyk)
    assert hash_dek == hash_pyk

    # Rename local variables (`batch` -> `outPackets`, `cursor` -> `readIdx`) and verify hash invariance!
    renamed_dek = (
        SAMPLE_DEK
        .replace("var batch =", "var outPackets =")
        .replace("batch.Count", "outPackets.Count")
        .replace("batch.Push", "outPackets.Push")
        .replace("consume batch", "consume outPackets")
        .replace("cursor", "readIdx")
    )
    hash_renamed, _ = compute_semantic_hash(parse_dek_clean(renamed_dek))
    assert hash_dek == hash_renamed, "Alpha-equivalent hash changed on local variable rename!"
    print(f"[PASS] Law 3 (De Bruijn Alpha-Equivalence): BCAST size = {len(bcast_bytes)} bytes, BLAKE2b-256 = {hash_dek[:24]}... (invariant across skins & local renames)")

    # 4. Region & Capability Static Verification (Valid program passes)
    clean_diags = CoreVerifier().verify(core_from_dek)
    assert len(clean_diags) == 0, f"Unexpected errors: {clean_diags}"
    print("[PASS] Law 4 (Valid Region/Capability Check): Clean program verified with 0 diagnostics")

    # 5. Region Escape Detection & Skin-Parameterized Diagnostics
    buggy_core = parse_dek_clean(BUGGY_ESCAPE_DEK)
    bug_diags = CoreVerifier().verify(buggy_core)
    assert len(bug_diags) == 1 and bug_diags[0].kind == "RegionEscape"
    print("[PASS] Law 5 (Region Escape Catch + Multi-Skin Diagnostics):")
    print("   " + bug_diags[0].render("dek").replace("\n", "\n   "))
    print("   " + bug_diags[0].render("pyk").replace("\n", "\n   "))
    print("   " + bug_diags[0].render("rsk").replace("\n", "\n   "))

    print("\n--- Rendered Skin C (.rsk) from the Unified Core ---")
    print(rendered_rsk)


if __name__ == "__main__":
    run_self_tests()
