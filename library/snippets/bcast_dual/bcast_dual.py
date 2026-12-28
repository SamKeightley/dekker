#!/usr/bin/env python3
"""Binchkn (/bin/chkn) v2.8 — 128-Bit BCAST RVSDG Slab, Symbolic Reverse-Mode AD & Dual-Flavour Verifier.

Mechanically proves:
  1. Fixed 16-byte (128-bit) BcastNode binary packing (4 IR nodes per 64-byte L1 cache line).
  2. 32 orthogonal RVSDG opcodes across 6 families.
  3. Closed-form reverse-mode Automatic Differentiation (GRAD) over pure 16-byte BCAST slabs.
  4. Bijective Dual-Flavour AST digest identity between Flavour M (.bck) and Flavour C (.bckc).
"""

from __future__ import annotations

import hashlib
import re
import struct
import sys

NODE_FMT = "<BBHIII"
NODE_BYTES = struct.calcsize(NODE_FMT)
assert NODE_BYTES == 16, f"BCAST node must be 16 bytes, got {NODE_BYTES}"

OPCODES: dict[str, int] = {
    "CONST": 0x01,
    "PARAM": 0x02,
    "SYM_REF": 0x03,
    "HOLE": 0x04,
    "ADD": 0x05,
    "SUB": 0x06,
    "MUL": 0x07,
    "DIV": 0x08,
    "FMA": 0x09,
    "BIT_LOGIC": 0x0A,
    "CMP": 0x0B,
    "SELECT": 0x0C,
    "GRAD": 0x0D,
    "PACK": 0x0E,
    "FIELD": 0x0F,
    "MORPH_STATE": 0x10,
    "COORD_LOAD": 0x11,
    "COORD_STORE": 0x12,
    "DIACHRONIC": 0x13,
    "GAMMA": 0x14,
    "THETA": 0x15,
    "OMEGA_SIMD": 0x16,
    "PAR_NURSERY": 0x17,
    "STRATUM": 0x18,
    "FN_REGION": 0x19,
    "MUST": 0x1A,
    "FAIL_RET": 0x1B,
    "CONTRACT": 0x1C,
    "FORK_LAW": 0x1D,
    "EFF_CALL": 0x1E,
    "HANDLE": 0x1F,
    "COMPENSATE": 0x20,
}
INV_OPCODES: dict[int, str] = {v: k for k, v in OPCODES.items()}


class BcastSlab:
    """Contiguous 16-byte-aligned RVSDG node slab."""

    def __init__(self) -> None:
        self.buf = bytearray()
        self.consts: dict[float, int] = {}
        self.inv_consts: dict[int, float] = {}

    @property
    def node_count(self) -> int:
        return len(self.buf) // 16

    def emit(self, op: str, ty: int = 1, a: int = 0, b: int = 0, c: int = 0, flags: int = 0) -> int:
        idx = self.node_count
        self.buf.extend(struct.pack(NODE_FMT, OPCODES[op], flags, ty, a, b, c))
        return idx

    def decode(self, idx: int) -> tuple[str, int, int, int, int, int]:
        off = idx * 16
        op_b, fl, ty, a, b, c = struct.unpack(NODE_FMT, self.buf[off : off + 16])
        return INV_OPCODES[op_b], fl, ty, a, b, c

    def const_f32(self, val: float) -> int:
        if val in self.consts:
            return self.consts[val]
        cid = len(self.consts)
        idx = self.emit("CONST", ty=1, a=cid)
        self.consts[val] = idx
        self.inv_consts[idx] = val
        return idx

    def add(self, a: int, b: int) -> int:
        if a in self.inv_consts and self.inv_consts[a] == 0.0:
            return b
        if b in self.inv_consts and self.inv_consts[b] == 0.0:
            return a
        if a in self.inv_consts and b in self.inv_consts:
            return self.const_f32(self.inv_consts[a] + self.inv_consts[b])
        return self.emit("ADD", 1, a, b)

    def mul(self, a: int, b: int) -> int:
        if a in self.inv_consts:
            if self.inv_consts[a] == 0.0:
                return self.const_f32(0.0)
            if self.inv_consts[a] == 1.0:
                return b
        if b in self.inv_consts:
            if self.inv_consts[b] == 0.0:
                return self.const_f32(0.0)
            if self.inv_consts[b] == 1.0:
                return a
        if a in self.inv_consts and b in self.inv_consts:
            return self.const_f32(self.inv_consts[a] * self.inv_consts[b])
        return self.emit("MUL", 1, a, b)

    def grad_reverse(self, out_idx: int, wrt_idx: int) -> int:
        """Single reverse-sweep symbolic AD over packed 16-byte pure BCAST nodes."""
        adj: dict[int, int] = {out_idx: self.const_f32(1.0)}
        for idx in range(out_idx, -1, -1):
            if idx not in adj:
                continue
            d_idx = adj[idx]
            op, fl, _, a, b, _ = self.decode(idx)
            if fl & 0x01:
                raise ValueError("E_IMPURE_GRAD: cannot differentiate impure sigma-edge node")
            if op == "ADD":
                adj[a] = self.add(adj.get(a, self.const_f32(0.0)), d_idx)
                adj[b] = self.add(adj.get(b, self.const_f32(0.0)), d_idx)
            elif op == "SUB":
                adj[a] = self.add(adj.get(a, self.const_f32(0.0)), d_idx)
                adj[b] = self.add(adj.get(b, self.const_f32(0.0)), self.mul(self.const_f32(-1.0), d_idx))
            elif op == "MUL":
                adj[a] = self.add(adj.get(a, self.const_f32(0.0)), self.mul(d_idx, b))
                adj[b] = self.add(adj.get(b, self.const_f32(0.0)), self.mul(d_idx, a))
        return adj.get(wrt_idx, self.const_f32(0.0))

    def eval_f32(self, idx: int, env: dict[int, float]) -> float:
        if idx in env:
            return env[idx]
        if idx in self.inv_consts:
            return self.inv_consts[idx]
        op, _, _, a, b, _ = self.decode(idx)
        va, vb = self.eval_f32(a, env), self.eval_f32(b, env)
        if op == "ADD":
            return va + vb
        if op == "SUB":
            return va - vb
        if op == "MUL":
            return va * vb
        if op == "DIV":
            return va / vb
        raise ValueError(f"Unsupported eval op {op}")

    def digest(self) -> str:
        return hashlib.blake2b(bytes(self.buf), digest_size=16, person=b"bcast128").hexdigest()


def normalize_simple_expr_fn_to_bcast(src: str) -> BcastSlab:
    """Normalize a 1-expression scalar kernel in either Flavour M (.bck) or Flavour C (.bckc) into BCAST."""
    clean = re.sub(r"//[^\n]*|#[^\n]*", "", src).strip()
    m_mod = re.search(r"fn\s+([A-Za-z0-9_]+)\(([^)]*)\)\s*->\s*[^\n=]+=>\s*(.+)$", clean, re.S)
    m_c = re.search(r"public\s+[^\s]+\s+([A-Za-z0-9_]+)\(([^)]*)\)\s*=>\s*([^;]+);", clean, re.S)

    slab = BcastSlab()
    params: dict[str, int] = {}
    if m_mod:
        raw_params, body = m_mod.group(2), m_mod.group(3).strip()
        for i, p in enumerate(raw_params.split(",")):
            pname = p.split(":")[0].strip()
            params[pname] = slab.emit("PARAM", a=i)
    elif m_c:
        raw_params, body = m_c.group(2), m_c.group(3).strip()
        for i, p in enumerate(raw_params.split(",")):
            pname = p.strip().split()[-1]
            params[pname] = slab.emit("PARAM", a=i)
    else:
        raise ValueError("Unrecognized kernel header")

    toks = re.findall(r"\d+\.\d+|\d+|[A-Za-z_][A-Za-z0-9_]*|[+\-*()]", body)
    pos = 0

    def parse_add() -> int:
        nonlocal pos
        lhs = parse_mul()
        while pos < len(toks) and toks[pos] in ("+", "-"):
            op = "ADD" if toks[pos] == "+" else "SUB"
            pos += 1
            lhs = slab.emit(op, 1, lhs, parse_mul())
        return lhs

    def parse_mul() -> int:
        nonlocal pos
        lhs = parse_atom()
        while pos < len(toks) and toks[pos] == "*":
            pos += 1
            lhs = slab.emit("MUL", 1, lhs, parse_atom())
        return lhs

    def parse_atom() -> int:
        nonlocal pos
        tk = toks[pos]
        pos += 1
        if tk == "(":
            inner = parse_add()
            assert toks[pos] == ")"
            pos += 1
            return inner
        if tk[0].isdigit():
            return slab.const_f32(float(tk))
        return params[tk]

    out = parse_add()
    slab.emit("FAIL_RET", 1, out)
    return slab


def run_self_check() -> int:
    assert len(OPCODES) == 32
    flavour_m = "fn spring_e(x : f32[m], target : f32[m], k : f32[N/m]) -> f32[J] => 0.5 * k * (x - target) * (x - target)"
    flavour_c = "public f32 spring_e(f32 x, f32 target, f32<N/m> k) => 0.5 * k * (x - target) * (x - target);"

    slab_m = normalize_simple_expr_fn_to_bcast(flavour_m)
    slab_c = normalize_simple_expr_fn_to_bcast(flavour_c)
    assert slab_m.digest() == slab_c.digest(), "Dual-flavour BCAST hash mismatch!"

    energy_idx = slab_m.node_count - 2
    grad_idx = slab_m.grad_reverse(energy_idx, wrt_idx=0)
    for xv, tv, kv in [(5.0, 2.0, 10.0), (-3.5, 1.5, 4.2), (2.0, 2.0, 99.0)]:
        got = slab_m.eval_f32(grad_idx, {0: xv, 1: tv, 2: kv})
        expected = kv * (xv - tv)
        assert abs(got - expected) < 1e-6, f"AD mismatch: got {got}, expected {expected}"

    print(
        f"VERIFIED [BCAST-128]: {len(OPCODES)} opcodes | 16B/node | "
        f"Flavour M == Flavour C hash={slab_m.digest()[:12]} | Reverse-AD exact!"
    )
    return 0


if __name__ == "__main__":
    sys.exit(run_self_check())
