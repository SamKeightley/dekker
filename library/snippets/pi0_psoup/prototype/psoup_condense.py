#!/usr/bin/env python3
"""
Pi0 (.psoup) Primordial Proof-Soup Parser & Upward Algebraic Condensation Engine.

Demonstrates ground-truth x86-64 instructions reacting inside a Bit-Vector
Separation Logic soup (&*) and condensing upward into Canonical DIR / ISO C11
contracts. Zero external dependencies (Python 3.10+ standard library only).
"""

from __future__ import annotations

from dataclasses import dataclass, field
from enum import Enum
from pathlib import Path
import re
from typing import Dict, FrozenSet, List, Optional, Set, Tuple


class SecTaint(Enum):
    PUBLIC = "Public"
    SECRET = "Secret"

    @staticmethod
    def join(a: "SecTaint", b: "SecTaint") -> "SecTaint":
        if a == SecTaint.SECRET or b == SecTaint.SECRET:
            return SecTaint.SECRET
        return SecTaint.PUBLIC


class PsoupVerificationError(Exception):
    def __init__(self, code: str, pc: int, inst_text: str, detail: str) -> None:
        super().__init__(f"{code} at inst#{pc} {inst_text}: {detail}")
        self.code = code
        self.pc = pc
        self.inst_text = inst_text
        self.detail = detail


@dataclass(frozen=True)
class Interval32:
    lo: int
    hi: int

    def fits_i32(self) -> bool:
        return -2_147_483_648 <= self.lo and self.hi <= 2_147_483_647

    def add(self, other: "Interval32") -> "Interval32":
        return Interval32(self.lo + other.lo, self.hi + other.hi)

    def sub(self, other: "Interval32") -> "Interval32":
        return Interval32(self.lo - other.hi, self.hi - other.lo)

    def mul(self, other: "Interval32") -> "Interval32":
        products = (self.lo * other.lo, self.lo * other.hi, self.hi * other.lo, self.hi * other.hi)
        return Interval32(min(products), max(products))


@dataclass(frozen=True)
class IsaRuleSpec:
    mnemonic: str
    params: Tuple[str, ...]
    op_kind: str
    cyc: int
    stack_dir: int
    ct_safe: bool
    rfo_free: bool


@dataclass
class IsaCatalog:
    arch: str
    pinned_regs: FrozenSet[str]
    flags: FrozenSet[str]
    rules: Dict[str, IsaRuleSpec]


def parse_psoup_catalog(text: str) -> IsaCatalog:
    """Stateless O(N) parser for isa/x86_64_core.psoup."""
    pinned: Set[str] = set()
    flags: Set[str] = set()
    rules: Dict[str, IsaRuleSpec] = {}

    clean_lines = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if line:
            clean_lines.append(line)
    blob = "\n".join(clean_lines)

    m_isa = re.search(r"isa\s+([A-Za-z0-9_]+)\s*\{([^}]*)\}", blob)
    if not m_isa:
        raise SyntaxError("Missing `isa <arch> { ... }` header in .psoup file")
    arch = m_isa.group(1)
    header_body = m_isa.group(2)

    m_pin = re.search(r"pinned\s*:\s*\[([^\]]*)\]", header_body)
    if m_pin and m_pin.group(1).strip():
        pinned = {x.strip() for x in m_pin.group(1).split(",") if x.strip()}

    m_flg = re.search(r"flags\s*:\s*\[([^\]]*)\]", header_body)
    if m_flg and m_flg.group(1).strip():
        flags = {x.strip() for x in m_flg.group(1).split(",") if x.strip()}

    rule_re = re.compile(
        r"rule\s+([A-Za-z0-9_]+)\s*\(([^)]*)\)\s*\{\s*"
        r"op\s*:\s*([A-Za-z0-9_]+)\s*,\s*"
        r"cyc\s*:\s*(\d+)\s*,\s*"
        r"stack\s*:\s*(-?\d+)\s*,\s*"
        r"ct_safe\s*:\s*(true|false)\s*,\s*"
        r"rfo_free\s*:\s*(true|false)\s*\}"
    )
    for m in rule_re.finditer(blob):
        name = m.group(1)
        params = tuple(p.strip() for p in m.group(2).split(",") if p.strip())
        rules[name] = IsaRuleSpec(
            mnemonic=name,
            params=params,
            op_kind=m.group(3),
            cyc=int(m.group(4)),
            stack_dir=int(m.group(5)),
            ct_safe=(m.group(6) == "true"),
            rfo_free=(m.group(7) == "true"),
        )

    if not rules:
        raise SyntaxError("No valid `rule` declarations parsed from .psoup catalog")
    return IsaCatalog(arch=arch, pinned_regs=frozenset(pinned), flags=frozenset(flags), rules=rules)


@dataclass
class ValAtom:
    expr: str
    taint: SecTaint = SecTaint.PUBLIC
    bounds: Optional[Interval32] = None
    pow2_bound: Optional[int] = None
    ptr_block: Optional[Tuple[str, int]] = None
    pending_c11_ovf: Optional[str] = None


@dataclass
class MemSliceDroplet:
    block_id: str
    offset: int
    byte_width: int
    perm: str
    val: ValAtom


@dataclass
class SoupState:
    regs: Dict[str, ValAtom] = field(default_factory=dict)
    flags: Dict[str, ValAtom] = field(default_factory=dict)
    mem: Dict[Tuple[str, int, int], MemSliceDroplet] = field(default_factory=dict)
    block_capacities: Dict[str, int] = field(default_factory=dict)
    dirty_secret_slots: Set[Tuple[str, int, int]] = field(default_factory=set)

    nominal_cycles: int = 0
    cycles_since_fuel_check: int = 0
    max_unyielded_fuel_delta: int = 0
    stack_delta: int = 0
    peak_stack_bytes: int = 0
    clobbered_regs: Set[str] = field(default_factory=set)
    proof_obligations: List[str] = field(default_factory=list)
    discharged_traps: List[str] = field(default_factory=list)
    elidable_instructions: List[Tuple[int, str]] = field(default_factory=list)
    rfo_streaming_blocks: Set[str] = field(default_factory=set)
    spectre_masked_loads: int = 0


@dataclass
class CondensedMolecule:
    name: str
    final_regs: Dict[str, ValAtom]
    final_flags: Dict[str, ValAtom]
    final_mem: Dict[Tuple[str, int, int], MemSliceDroplet]
    nominal_cycles: int
    max_unyielded_fuel_delta: int
    peak_stack_bytes: int
    stack_balanced: bool
    clobbered_regs: Tuple[str, ...]
    ct_clean: bool
    c11_ub_obligations: Tuple[str, ...]
    elidable_guards: Tuple[Tuple[int, str], ...]
    rfo_streaming_blocks: Tuple[str, ...]
    spectre_masked_loads: int


def is_pow2_mask(n: int) -> bool:
    return n > 0 and ((n + 1) & n) == 0


def canonical_reg_family(reg: str) -> str:
    alias = {
        "eax": "rax",
        "ebx": "rbx",
        "ecx": "rcx",
        "edx": "rdx",
        "esi": "rsi",
        "edi": "rdi",
        "ebp": "rbp",
        "esp": "rsp",
        "r8d": "r8",
        "r9d": "r9",
        "r10d": "r10",
        "r11d": "r11",
        "r12d": "r12",
        "r13d": "r13",
        "r14d": "r14",
        "r15d": "r15",
    }
    return alias.get(reg, reg)


class Pi0Condenser:
    """Executes bottom-up CHAM reactions over an x86-64 instruction stream."""

    def __init__(self, catalog: IsaCatalog) -> None:
        self.catalog = catalog

    def condense(
        self,
        name: str,
        initial_soup: SoupState,
        instructions: List[Tuple[str, Tuple[object, ...]]],
        c11_strict_ub: bool = True,
        enforce_menhir_fuel: bool = False,
    ) -> CondensedMolecule:
        s = initial_soup

        for pc, (mnemonic, args) in enumerate(instructions):
            inst_repr = f"{mnemonic}({', '.join(map(str, args))})"
            if mnemonic not in self.catalog.rules:
                raise PsoupVerificationError(
                    "E_UNKNOWN_ISA_RULE", pc, inst_repr, f"Opcode '{mnemonic}' not in .psoup catalog"
                )
            rule = self.catalog.rules[mnemonic]

            s.nominal_cycles += rule.cyc
            if rule.op_kind == "fuel_check":
                s.max_unyielded_fuel_delta = max(s.max_unyielded_fuel_delta, s.cycles_since_fuel_check)
                s.cycles_since_fuel_check = 0
            else:
                s.cycles_since_fuel_check += rule.cyc

            self._react_instruction(pc, inst_repr, rule, args, s, c11_strict_ub)

        s.max_unyielded_fuel_delta = max(s.max_unyielded_fuel_delta, s.cycles_since_fuel_check)

        if enforce_menhir_fuel and s.max_unyielded_fuel_delta > 256:
            raise PsoupVerificationError(
                "E_FUEL_BOUND_EXCEEDED",
                len(instructions) - 1,
                "end_of_block",
                f"Un-yielded cycle window {s.max_unyielded_fuel_delta} exceeds 256-cycle Menhir Pass-5 ceiling",
            )

        return CondensedMolecule(
            name=name,
            final_regs=dict(s.regs),
            final_flags=dict(s.flags),
            final_mem=dict(s.mem),
            nominal_cycles=s.nominal_cycles,
            max_unyielded_fuel_delta=s.max_unyielded_fuel_delta,
            peak_stack_bytes=s.peak_stack_bytes,
            stack_balanced=(s.stack_delta == 0),
            clobbered_regs=tuple(sorted(s.clobbered_regs)),
            ct_clean=True,
            c11_ub_obligations=tuple(s.proof_obligations),
            elidable_guards=tuple(s.elidable_instructions),
            rfo_streaming_blocks=tuple(sorted(s.rfo_streaming_blocks)),
            spectre_masked_loads=s.spectre_masked_loads,
        )

    def _guard_writable_reg(self, pc: int, inst_repr: str, reg: str, s: SoupState) -> None:
        canon = canonical_reg_family(reg)
        if canon in self.catalog.pinned_regs:
            raise PsoupVerificationError(
                "E_PINNED_REG_CLOBBER",
                pc,
                inst_repr,
                f"Register '{reg}' aliases globally pinned ABI register '{canon}'",
            )
        if canon != "rsp":
            s.clobbered_regs.add(canon)

    def _require_reg(self, pc: int, inst_repr: str, reg: str, s: SoupState) -> ValAtom:
        if reg not in s.regs:
            raise PsoupVerificationError("E_UNINIT_REG", pc, inst_repr, f"Register '{reg}' missing from input soup")
        return s.regs[reg]

    def _require_public(self, pc: int, inst_repr: str, atom: ValAtom, sink_desc: str) -> None:
        if atom.taint == SecTaint.SECRET:
            raise PsoupVerificationError(
                "E_SECRET_ISA_LEAK",
                pc,
                inst_repr,
                f"`Secret`-tainted value `{atom.expr}` reached {sink_desc} (timing/cache side-channel)",
            )

    def _react_instruction(
        self,
        pc: int,
        inst_repr: str,
        rule: IsaRuleSpec,
        args: Tuple[object, ...],
        s: SoupState,
        c11_strict_ub: bool,
    ) -> None:
        op = rule.op_kind

        if op == "mov_reg":
            dst, src = str(args[0]), str(args[1])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            val = self._require_reg(pc, inst_repr, src, s)
            s.regs[dst] = ValAtom(val.expr, val.taint, val.bounds, val.pow2_bound, val.ptr_block, val.pending_c11_ovf)

        elif op == "mov_imm":
            dst, imm = str(args[0]), int(args[1])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            s.regs[dst] = ValAtom(str(imm), SecTaint.PUBLIC, Interval32(imm, imm))

        elif op == "load32":
            dst, base_reg, off = str(args[0]), str(args[1]), int(args[2])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            ptr = self._require_reg(pc, inst_repr, base_reg, s)
            self._require_public(pc, inst_repr, ptr, "memory base pointer")
            if ptr.ptr_block is None:
                raise PsoupVerificationError("E_FORGED_PTR", pc, inst_repr, f"Register '{base_reg}' lacks CompCert BlockId")
            blk, base_off = ptr.ptr_block
            key = (blk, base_off + off, 4)
            if key not in s.mem:
                raise PsoupVerificationError(
                    "E_SEPARATION_FAULT", pc, inst_repr, f"Disjoint droplet mem({blk}, {base_off + off}, 4) not in soup"
                )
            cell = s.mem[key].val
            s.regs[dst] = ValAtom(cell.expr, cell.taint, cell.bounds)

        elif op == "load32_idx":
            dst, base_reg, idx_reg = str(args[0]), str(args[1]), str(args[2])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            ptr = self._require_reg(pc, inst_repr, base_reg, s)
            idx = self._require_reg(pc, inst_repr, idx_reg, s)
            self._require_public(pc, inst_repr, ptr, "memory base pointer")
            self._require_public(pc, inst_repr, idx, "indexed memory effective address")
            if ptr.ptr_block is None:
                raise PsoupVerificationError("E_FORGED_PTR", pc, inst_repr, f"Register '{base_reg}' lacks BlockId")
            blk, base_off = ptr.ptr_block
            cap_bytes = s.block_capacities.get(blk, 0)
            if idx.pow2_bound is None or base_off != 0 or (idx.pow2_bound + 1) * 4 > cap_bytes:
                raise PsoupVerificationError(
                    "E_UNPROVEN_SPATIAL_IDX",
                    pc,
                    inst_repr,
                    f"Dynamic index `{idx.expr}` into block `{blk}` lacks power-of-two mask within {cap_bytes}B capacity",
                )
            s.spectre_masked_loads += 1
            s.regs[dst] = ValAtom(f"{blk}[{idx.expr}]", SecTaint.PUBLIC)

        elif op == "store32":
            base_reg, off, src_reg = str(args[0]), int(args[1]), str(args[2])
            ptr = self._require_reg(pc, inst_repr, base_reg, s)
            val = self._require_reg(pc, inst_repr, src_reg, s)
            self._require_public(pc, inst_repr, ptr, "memory store address")
            if ptr.ptr_block is None:
                raise PsoupVerificationError("E_FORGED_PTR", pc, inst_repr, f"Register '{base_reg}' lacks BlockId")
            blk, base_off = ptr.ptr_block
            key = (blk, base_off + off, 4)
            if key not in s.mem or s.mem[key].perm != "RW":
                raise PsoupVerificationError(
                    "E_SEPARATION_PERM", pc, inst_repr, f"Writable droplet mem({blk}, {base_off + off}, 4, RW) missing"
                )
            if c11_strict_ub and val.pending_c11_ovf is not None:
                s.proof_obligations.append(f"C11_SIGNED_OVERFLOW_UB: must prove `{val.pending_c11_ovf}` before storing")
            s.mem[key] = MemSliceDroplet(blk, base_off + off, 4, "RW", ValAtom(val.expr, val.taint, val.bounds))
            if val.taint == SecTaint.SECRET:
                s.dirty_secret_slots.add(key)

        elif op in ("wipe32", "vwipe256"):
            base_reg, off = str(args[0]), int(args[1])
            width = 4 if op == "wipe32" else 32
            ptr = self._require_reg(pc, inst_repr, base_reg, s)
            if ptr.ptr_block is None:
                raise PsoupVerificationError("E_FORGED_PTR", pc, inst_repr, f"Register '{base_reg}' lacks BlockId")
            blk, base_off = ptr.ptr_block
            key = (blk, base_off + off, width)
            if key not in s.mem or s.mem[key].perm != "RW":
                raise PsoupVerificationError(
                    "E_SEPARATION_PERM", pc, inst_repr, f"Writable droplet mem({blk}, {base_off + off}, {width}, RW) missing"
                )
            s.mem[key] = MemSliceDroplet(blk, base_off + off, width, "RW", ValAtom("0", SecTaint.PUBLIC, Interval32(0, 0)))
            s.dirty_secret_slots.discard(key)

        elif op in ("add32", "sub32", "imul32"):
            dst, src = str(args[0]), str(args[1])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            a = self._require_reg(pc, inst_repr, dst, s)
            b = self._require_reg(pc, inst_repr, src, s)
            taint = SecTaint.join(a.taint, b.taint)
            sym = {"add32": "+", "sub32": "-", "imul32": "*"}[op]
            fn_ovf = {"add32": "sadd_ovf32", "sub32": "ssub_ovf32", "imul32": "smul_ovf32"}[op]
            new_expr = f"({a.expr} {sym} {b.expr})"

            new_bounds: Optional[Interval32] = None
            ovf_proven_false = False
            if a.bounds is not None and b.bounds is not None:
                new_bounds = (
                    a.bounds.add(b.bounds)
                    if op == "add32"
                    else a.bounds.sub(b.bounds)
                    if op == "sub32"
                    else a.bounds.mul(b.bounds)
                )
                ovf_proven_false = new_bounds.fits_i32()

            ovf_pred = "false" if ovf_proven_false else f"{fn_ovf}({a.expr}, {b.expr})"
            pending_ovf = None if (ovf_proven_false or taint == SecTaint.SECRET) else f"not {ovf_pred}"

            s.regs[dst] = ValAtom(new_expr, taint, new_bounds, pending_c11_ovf=pending_ovf)
            s.flags["OF"] = ValAtom(ovf_pred, taint)
            s.flags["CF"] = ValAtom(f"u_{fn_ovf}({a.expr}, {b.expr})", taint)
            s.flags["ZF"] = ValAtom(f"({new_expr} == 0)", taint)
            s.clobbered_regs.add("eflags")

        elif op == "idiv32":
            divisor_reg = str(args[0])
            dividend = self._require_reg(pc, inst_repr, "eax", s)
            divisor = self._require_reg(pc, inst_repr, divisor_reg, s)
            self._require_public(pc, inst_repr, dividend, "variable-latency `idiv` dividend")
            self._require_public(pc, inst_repr, divisor, "variable-latency `idiv` divisor")
            self._guard_writable_reg(pc, inst_repr, "eax", s)
            self._guard_writable_reg(pc, inst_repr, "edx", s)

            div_zero_safe = divisor.bounds is not None and (divisor.bounds.lo > 0 or divisor.bounds.hi < 0)
            if not div_zero_safe:
                s.proof_obligations.append(f"C11_DIV_BY_ZERO_UB: must prove `{divisor.expr} != 0`")
            s.regs["eax"] = ValAtom(f"({dividend.expr} / {divisor.expr})", SecTaint.PUBLIC)
            s.regs["edx"] = ValAtom(f"({dividend.expr} % {divisor.expr})", SecTaint.PUBLIC)
            s.clobbered_regs.add("eflags")

        elif op == "and32_mask":
            dst, mask = str(args[0]), int(args[1])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            a = self._require_reg(pc, inst_repr, dst, s)
            p2 = mask if is_pow2_mask(mask) else None
            bnds = Interval32(0, mask) if mask >= 0 else None
            s.regs[dst] = ValAtom(f"({a.expr} & 0x{mask:X})", a.taint, bounds=bnds, pow2_bound=p2)
            s.clobbered_regs.add("eflags")

        elif op == "xor32":
            dst, src = str(args[0]), str(args[1])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            if dst == src:
                s.regs[dst] = ValAtom("0", SecTaint.PUBLIC, Interval32(0, 0))
                s.flags["OF"] = ValAtom("false", SecTaint.PUBLIC)
                s.flags["CF"] = ValAtom("false", SecTaint.PUBLIC)
                s.flags["ZF"] = ValAtom("true", SecTaint.PUBLIC)
            else:
                a = self._require_reg(pc, inst_repr, dst, s)
                b = self._require_reg(pc, inst_repr, src, s)
                s.regs[dst] = ValAtom(f"({a.expr} ^ {b.expr})", SecTaint.join(a.taint, b.taint))
            s.clobbered_regs.add("eflags")

        elif op == "shl32_imm":
            dst, shamt = str(args[0]), int(args[1])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            if not (0 <= shamt < 32):
                raise PsoupVerificationError("E_SHIFT_PAST_WIDTH_UB", pc, inst_repr, f"Shift count {shamt} outside [0, 31]")
            a = self._require_reg(pc, inst_repr, dst, s)
            s.regs[dst] = ValAtom(f"({a.expr} << {shamt})", a.taint)
            s.clobbered_regs.add("eflags")

        elif op == "cmp32":
            lhs, rhs = str(args[0]), str(args[1])
            a = self._require_reg(pc, inst_repr, lhs, s)
            b = self._require_reg(pc, inst_repr, rhs, s)
            t = SecTaint.join(a.taint, b.taint)
            s.flags["ZF"] = ValAtom(f"({a.expr} == {b.expr})", t)
            s.flags["CF"] = ValAtom(f"ult32({a.expr}, {b.expr})", t)
            s.flags["OF"] = ValAtom(f"ssub_ovf32({a.expr}, {b.expr})", t)
            s.clobbered_regs.add("eflags")

        elif op == "cmov32":
            cc, dst, src = str(args[0]), str(args[1]), str(args[2])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            d_val = self._require_reg(pc, inst_repr, dst, s)
            s_val = self._require_reg(pc, inst_repr, src, s)
            flg = s.flags.get("ZF", ValAtom(cc, SecTaint.PUBLIC))
            merged_taint = SecTaint.join(flg.taint, SecTaint.join(d_val.taint, s_val.taint))
            s.regs[dst] = ValAtom(f"select({cc}:{flg.expr}, {s_val.expr}, {d_val.expr})", merged_taint)

        elif op == "vload256_masked":
            dst, base_reg, idx_reg = str(args[0]), str(args[1]), str(args[2])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            ptr = self._require_reg(pc, inst_repr, base_reg, s)
            idx = self._require_reg(pc, inst_repr, idx_reg, s)
            self._require_public(pc, inst_repr, ptr, "SIMD column base")
            self._require_public(pc, inst_repr, idx, "SIMD column index")
            if ptr.ptr_block is None:
                raise PsoupVerificationError("E_FORGED_PTR", pc, inst_repr, f"Register '{base_reg}' lacks BlockId")
            blk, base_off = ptr.ptr_block
            cap_bytes = s.block_capacities.get(blk, 0)
            if idx.pow2_bound is None or base_off != 0 or (idx.pow2_bound + 1) * 32 > cap_bytes:
                raise PsoupVerificationError("E_UNPROVEN_SIMD_IDX", pc, inst_repr, f"Unmasked SIMD vector index into `{blk}`")
            s.spectre_masked_loads += 1
            s.regs[dst] = ValAtom(f"vec8({blk}[{idx.expr}])", SecTaint.PUBLIC)

        elif op in ("vstore256", "vstore256_nt"):
            base_reg, idx_reg, src_reg = str(args[0]), str(args[1]), str(args[2])
            ptr = self._require_reg(pc, inst_repr, base_reg, s)
            idx = self._require_reg(pc, inst_repr, idx_reg, s)
            val = self._require_reg(pc, inst_repr, src_reg, s)
            self._require_public(pc, inst_repr, ptr, "SIMD store base")
            self._require_public(pc, inst_repr, idx, "SIMD store index")
            if ptr.ptr_block is None:
                raise PsoupVerificationError("E_FORGED_PTR", pc, inst_repr, f"Register '{base_reg}' lacks BlockId")
            blk, _ = ptr.ptr_block
            cap_bytes = s.block_capacities.get(blk, 0)
            if idx.pow2_bound is None or (idx.pow2_bound + 1) * 32 > cap_bytes:
                raise PsoupVerificationError("E_UNPROVEN_SIMD_IDX", pc, inst_repr, f"Unmasked SIMD vector store into `{blk}`")
            if op == "vstore256_nt":
                s.rfo_streaming_blocks.add(blk)
            s.mem[(blk, 0, 32)] = MemSliceDroplet(blk, 0, 32, "RW", ValAtom(val.expr, val.taint))

        elif op in ("vadd256", "vmul256", "vfma256"):
            dst, a_reg, b_reg = str(args[0]), str(args[1]), str(args[2])
            self._guard_writable_reg(pc, inst_repr, dst, s)
            d_val = self._require_reg(pc, inst_repr, dst, s) if op == "vfma256" else ValAtom("0")
            a_val = self._require_reg(pc, inst_repr, a_reg, s)
            b_val = self._require_reg(pc, inst_repr, b_reg, s)
            t = SecTaint.join(d_val.taint, SecTaint.join(a_val.taint, b_val.taint))
            if op == "vadd256":
                expr = f"vadd({a_val.expr}, {b_val.expr})"
            elif op == "vmul256":
                expr = f"vmul({a_val.expr}, {b_val.expr})"
            else:
                expr = f"vfma({a_val.expr}, {b_val.expr}, {d_val.expr})"
            s.regs[dst] = ValAtom(expr, t)

        elif op == "clc_flag":
            s.flags["CF"] = ValAtom("false", SecTaint.PUBLIC)
            s.clobbered_regs.add("eflags")

        elif op == "stc_flag":
            s.flags["CF"] = ValAtom("true", SecTaint.PUBLIC)
            s.clobbered_regs.add("eflags")

        elif op == "guard_ovf":
            of_atom = s.flags.get("OF")
            if of_atom is None:
                raise PsoupVerificationError("E_MISSING_FLAG", pc, inst_repr, "OF flag not live before `jo_cold_trap`")
            self._require_public(pc, inst_repr, of_atom, "conditional branch `jo`")
            if of_atom.expr == "false":
                s.elidable_instructions.append((pc, inst_repr))
            else:
                s.discharged_traps.append(f"runtime_trap_if({of_atom.expr})")
            for rname, ratom in list(s.regs.items()):
                if ratom.pending_c11_ovf is not None:
                    s.regs[rname] = ValAtom(
                        ratom.expr, ratom.taint, ratom.bounds, ratom.pow2_bound, ratom.ptr_block, None
                    )
            s.flags["OF"] = ValAtom("false", SecTaint.PUBLIC)

        elif op == "guard_cf_err":
            cf_atom = s.flags.get("CF")
            if cf_atom is None:
                raise PsoupVerificationError("E_MISSING_FLAG", pc, inst_repr, "CF flag not live before `jc_cold_fail`")
            self._require_public(pc, inst_repr, cf_atom, "Carry-Flag error branch `jc`")
            if cf_atom.expr == "false":
                s.elidable_instructions.append((pc, inst_repr))

        elif op == "fuel_check":
            cost = int(args[0])
            if cost <= 0 or cost > 256:
                raise PsoupVerificationError("E_BAD_FUEL_QUANTUM", pc, inst_repr, f"Fuel quantum {cost} outside 1..256")

        elif op == "stack_alloc":
            nbytes = int(args[0])
            s.stack_delta += nbytes
            s.peak_stack_bytes = max(s.peak_stack_bytes, s.stack_delta)

        elif op == "stack_free":
            nbytes = int(args[0])
            s.stack_delta -= nbytes
            if s.stack_delta < 0:
                raise PsoupVerificationError("E_STACK_UNDERFLOW", pc, inst_repr, "Popped more stack bytes than allocated")

        elif op == "ret_exit":
            if s.stack_delta != 0:
                raise PsoupVerificationError(
                    "E_STACK_IMBALANCE", pc, inst_repr, f"Non-zero stack delta {s.stack_delta}B at `ret`"
                )
            if s.dirty_secret_slots:
                raise PsoupVerificationError(
                    "E_UNWIPED_SECRET_SLOT",
                    pc,
                    inst_repr,
                    f"Secret memory slots {sorted(s.dirty_secret_slots)} were not volatile-zeroed before `ret`",
                )
            ret_val = s.regs.get("eax")
            if c11_strict_ub and ret_val is not None and ret_val.pending_c11_ovf is not None:
                s.proof_obligations.append(
                    f"C11_SIGNED_OVERFLOW_UB: return value `{ret_val.expr}` requires `{ret_val.pending_c11_ovf}`"
                )


def run_demo() -> None:
    root = Path(__file__).resolve().parent.parent
    psoup_path = root / "isa" / "x86_64_core.psoup"
    catalog = parse_psoup_catalog(psoup_path.read_text(encoding="utf-8"))
    engine = Pi0Condenser(catalog)

    print(
        f"=== Loaded Pi0 Silicon Catalog: arch={catalog.arch}, "
        f"{len(catalog.rules)} rules, pinned={sorted(catalog.pinned_regs)} ===\n"
    )

    soup_bounded = SoupState(
        regs={
            "rdi": ValAtom("ptr_counter", ptr_block=("Blk_Counter", 0)),
            "esi": ValAtom("Delta", bounds=Interval32(0, 100)),
        },
        mem={
            ("Blk_Counter", 0, 4): MemSliceDroplet(
                "Blk_Counter", 0, 4, "RW", ValAtom("V0", bounds=Interval32(0, 10_000))
            ),
        },
    )
    insts_counter = [
        ("sub_r15_fuel_jle", (6, ".L_yield")),
        ("mov_r32_m32", ("eax", "rdi", 0)),
        ("add_r32_r32", ("eax", "esi")),
        ("jo_cold_trap", (".L_cold_ovf",)),
        ("mov_m32_r32", ("rdi", 0, "eax")),
        ("clc", ()),
        ("ret", ()),
    ]
    mol_proven = engine.condense("step_counter_bounded", soup_bounded, insts_counter)
    print("=== Case 1: C11 `step_counter` With Bounded Intervals (U5 Trap Elision) ===")
    print("Condensed eax     :", mol_proven.final_regs["eax"].expr)
    print("Updated Blk_Counter:", mol_proven.final_mem[("Blk_Counter", 0, 4)].val.expr)
    print("Clobber mask (U2) :", mol_proven.clobbered_regs)
    print("Nominal cycles    :", mol_proven.nominal_cycles)
    print("C11 UB obligations:", mol_proven.c11_ub_obligations)
    print("Elidable guards   :", mol_proven.elidable_guards)


if __name__ == "__main__":
    run_demo()
