#!/usr/bin/env python3
"""
Spec 07 Reference Verifier: Whole-Function Capability & Laminar Region Inference
================================================================================
Demonstrates how a 30-year C# or Python veteran can write clean, unannotated
imperative code (zero `iso`/`mut`/`val` noise, zero `region Scratch` blocks,
zero `consume` keywords, zero effect boilerplate) while the Canonical Semantic
Core deterministically infers:
  1. Graded Multiplicity (0 = unused, 1 = linear/unique, omega = shared/loop)
     & Automatic Last-Use `consume` synthesis
  2. Reference Capability Lattice (`tag` < `val` < `mut` < `iso`)
     & Disjoint Syntactic Access-Path exclusivity
  3. Four Laminar Memory Escape Strata:
       - S0_LOOP_SCRATCH : Auto loop-rewound bump scratch (O(1) per iteration!)
       - S0_FRAME_LOCAL  : Function-local stack / micro-region (M13 register/stack)
       - S1_CALLER_DPS   : Destination-Passing Style return construction (0 copy)
       - S2_PERCEUS      : In-place linear slot reuse
       - S3_POOL_HANDLE  : Generational/Columnar pool handle (`Handle<T, @G>`)
  4. Bottom-Up Algebraic Effect Row (`! {ParseAbort}`)
  5. Dual Lens Projection:
       - `--view=logic` : Preserves clean, zero-ceremony human code across skins
       - `--view=audit` : Overlays inferred capabilities, strata, and consumes
"""

from __future__ import annotations
from dataclasses import dataclass, field
from enum import IntEnum, Enum
from typing import Dict, List, Optional, Set, Tuple


class Cap(IntEnum):
    """Join-semilattice: TAG < VAL < MUT < ISO"""
    TAG = 0
    VAL = 1
    MUT = 2
    ISO = 3

    def label(self) -> str:
        return self.name.lower()


class Multiplicity(IntEnum):
    ZERO = 0
    ONE = 1
    OMEGA = 2


class Stratum(Enum):
    SCALAR_REG = "Reg"
    BORROW_PARAM = "ParamBorrow"
    S0_LOOP_SCRATCH = "S0:LoopScratch(auto-rewind)"
    S0_FRAME_LOCAL = "S0:FrameStack"
    S1_CALLER_DPS = "S1:CallerDPS(zero-copy-ret)"
    S2_PERCEUS_REUSE = "S2:PerceusInPlace"
    S3_POOL_HANDLE = "S3:ColumnarPool"


@dataclass
class VarSummary:
    name: str
    is_param: bool
    is_scalar: bool = False
    allocated_fresh: bool = False
    alloc_inside_loop: bool = False
    used_across_loop_iter: bool = False
    read_count: int = 0
    mutated: bool = False
    escaped_via_return: bool = False
    stored_into: Optional[str] = None
    promoted_fresh_copy: bool = False
    explicit_cap: Optional[Cap] = None

    # Inferred outputs
    inferred_cap: Cap = Cap.TAG
    multiplicity: Multiplicity = Multiplicity.ZERO
    stratum: Stratum = Stratum.SCALAR_REG
    auto_consume_at_exit: bool = False


@dataclass
class UnannotatedOp:
    kind: str  # "alloc", "alloc_loop_temp", "read", "mutate", "store_into", "abort_effect", "return_var", "call_pair"
    target: str = ""
    arg: str = ""
    arg2: str = ""
    in_loop: bool = False
    promotes_copy: bool = False
    effect_name: str = ""


@dataclass
class UnannotatedFn:
    name: str
    params: List[Tuple[str, str, bool]]  # (name, base_type, is_scalar)
    return_type: str
    ops: List[UnannotatedOp]


@dataclass
class InferenceResult:
    vars: Dict[str, VarSummary]
    inferred_effects: List[str]
    synthesized_loop_scratch_bytes: int
    diagnostics: List[str]

    def render_dek(self, audit: bool = False) -> str:
        eff_clause = f" effects {', '.join(self.inferred_effects)}" if self.inferred_effects else ""
        lines: List[str] = []
        if audit:
            lines.append(f"// [AUDIT] Effects={self.inferred_effects} | AutoLoopScratch={self.synthesized_loop_scratch_bytes}B")
        p_strs = []
        for pname, v in self.vars.items():
            if not v.is_param:
                continue
            if v.is_scalar:
                p_strs.append(f"usize {pname}")
            elif audit:
                p_strs.append(f"{v.inferred_cap.label().capitalize()}<{pname.capitalize()}Type> {pname} /* {v.stratum.value} */")
            else:
                p_strs.append(f"{pname.capitalize()}Type {pname}")

        ret_v = next((v for v in self.vars.values() if v.escaped_via_return), None)
        ret_cap_str = f"{ret_v.inferred_cap.label().capitalize()}<PacketBatch>" if (audit and ret_v) else "PacketBatch"
        eff_hdr = eff_clause if audit else ""
        lines.append(f"pub {ret_cap_str} {self.fn_name}({', '.join(p_strs)}){eff_hdr} {{")
        for pname, v in self.vars.items():
            if v.is_param:
                continue
            if audit:
                cons = " + auto-consume" if v.auto_consume_at_exit else ""
                lines.append(
                    f"    // local `{pname}`: cap={v.inferred_cap.label()}, "
                    f"mult={v.multiplicity.name}, stratum={v.stratum.value}{cons}"
                )
        lines.append("}")
        return "\n".join(lines)

    fn_name: str = ""


class WholeFunctionInferencer:
    """5-Pass modular Capability, Multiplicity, Laminar Stratum & Effect solver."""

    def infer(self, fn: UnannotatedFn) -> InferenceResult:
        summaries: Dict[str, VarSummary] = {}
        effects: Set[str] = set()
        diags: List[str] = []

        for pname, _pty, is_scalar in fn.params:
            summaries[pname] = VarSummary(name=pname, is_param=True, is_scalar=is_scalar)

        # Pass 1 & 2: Collect usage multiplicities, mutation facts, and aliasing checks
        for op in fn.ops:
            if op.kind == "alloc":
                summaries[op.target] = VarSummary(
                    name=op.target,
                    is_param=False,
                    is_scalar=(op.arg == "scalar"),
                    allocated_fresh=(op.arg != "scalar"),
                    alloc_inside_loop=op.in_loop,
                )
            elif op.kind == "read":
                v = summaries[op.target]
                v.read_count += 1
                if op.in_loop and not v.alloc_inside_loop:
                    v.used_across_loop_iter = True
            elif op.kind == "mutate":
                v = summaries[op.target]
                v.mutated = True
                v.read_count += 1
                if op.in_loop and not v.alloc_inside_loop:
                    v.used_across_loop_iter = True
            elif op.kind == "store_into":
                container = summaries[op.target]
                item = summaries[op.arg]
                container.mutated = True
                item.read_count += 1
                item.stored_into = op.target
                item.promoted_fresh_copy = op.promotes_copy
            elif op.kind == "abort_effect":
                effects.add(op.effect_name)
            elif op.kind == "return_var":
                v = summaries[op.target]
                v.escaped_via_return = True
                v.read_count += 1
            elif op.kind == "call_pair_inout":
                # Disjoint Syntactic Access-Path check: e.g. "entity.pos" vs "entity.vel" vs "entity"
                if self._paths_overlap(op.arg, op.arg2):
                    diags.append(
                        f"[CSC-E031 AliasOverlap] Overlapping mutable projections `{op.arg}` and `{op.arg2}` in call `{op.target}`"
                    )

        # Pass 3: Solve Graded Multiplicity & Capability Lattice (`tag` < `val` < `mut` < `iso`)
        for v in summaries.values():
            if v.read_count == 0 and not v.mutated:
                v.multiplicity = Multiplicity.ZERO
            elif v.read_count == 1 and not v.used_across_loop_iter:
                v.multiplicity = Multiplicity.ONE
            else:
                v.multiplicity = Multiplicity.OMEGA

            if v.is_scalar:
                v.inferred_cap = Cap.VAL
                v.stratum = Stratum.SCALAR_REG
                continue

            # Join-semilattice capability solver
            cap = Cap.TAG
            if v.read_count > 0:
                cap = max(cap, Cap.VAL)
            if v.mutated:
                cap = max(cap, Cap.MUT)
            # Promotion to `iso` (Uniqueness Theorem): freshly allocated, never aliased outside, returned or transferred!
            if v.allocated_fresh and v.escaped_via_return:
                cap = Cap.ISO
                v.auto_consume_at_exit = True
            v.inferred_cap = cap

        # Pass 4: Solve 4-Stratum Laminar Escape Topology & Detect Hidden Region Escapes
        loop_scratch_bytes = 0
        for v in summaries.values():
            if v.is_scalar:
                continue
            if v.is_param:
                v.stratum = Stratum.BORROW_PARAM
                continue

            if v.escaped_via_return:
                # Constructed directly into caller's destination slot (DPS)!
                v.stratum = Stratum.S1_CALLER_DPS
            elif v.stored_into is not None:
                dest = summaries[v.stored_into]
                if dest.escaped_via_return or dest.inferred_cap == Cap.ISO:
                    if v.alloc_inside_loop and not v.promoted_fresh_copy:
                        diags.append(
                            f"[CSC-E014 InferredRegionEscape] Loop-temporary `{v.name}` (inferred S0:LoopScratch) "
                            f"escapes into returning `iso` container `{dest.name}` without promotion!"
                        )
                    elif v.alloc_inside_loop and v.promoted_fresh_copy:
                        # `header` itself stays in S0 loop-rewound scratch; only extracted payload moves to `batch`!
                        v.stratum = Stratum.S0_LOOP_SCRATCH
                        loop_scratch_bytes += 64
                else:
                    v.stratum = Stratum.S0_FRAME_LOCAL
            elif v.alloc_inside_loop and not v.used_across_loop_iter:
                v.stratum = Stratum.S0_LOOP_SCRATCH
                loop_scratch_bytes += 64
            else:
                v.stratum = Stratum.S0_FRAME_LOCAL

        res = InferenceResult(
            vars=summaries,
            inferred_effects=sorted(effects),
            synthesized_loop_scratch_bytes=loop_scratch_bytes,
            diagnostics=diags,
            fn_name=fn.name,
        )
        return res


    @staticmethod
    def _paths_overlap(p1: str, p2: str) -> bool:
        s1 = p1.split(".")
        s2 = p2.split(".")
        if s1[0] != s2[0]:
            return False
        for a, b in zip(s1, s2):
            if a != b:
                return False
        return True


def run_inference_tests() -> None:
    print("=== Spec 07: Whole-Function Capability & 4-Stratum Region Inference Verification ===")
    solver = WholeFunctionInferencer()

    # 1. Naive unannotated `IngestPacketBatch` written with ZERO capability/region keywords!
    naive_fn = UnannotatedFn(
        name="IngestPacketBatch",
        params=[
            ("rawStream", "Slice<u8>", False),
            ("telemetry", "TelemetrySink", False),
            ("maxFrames", "usize", True),
        ],
        return_type="PacketBatch",
        ops=[
            UnannotatedOp("alloc", target="batch", arg="PacketBatch", in_loop=False),
            UnannotatedOp("alloc", target="cursor", arg="scalar", in_loop=False),
            UnannotatedOp("read", target="rawStream", in_loop=True),
            UnannotatedOp("alloc", target="header", arg="FrameHeader", in_loop=True),
            UnannotatedOp("mutate", target="cursor", in_loop=True),
            UnannotatedOp("store_into", target="batch", arg="header", in_loop=True, promotes_copy=True),
            UnannotatedOp("mutate", target="telemetry", in_loop=True),
            UnannotatedOp("abort_effect", effect_name="ParseAbort", in_loop=True),
            UnannotatedOp("return_var", target="batch", in_loop=False),
        ],
    )

    res = solver.infer(naive_fn)
    assert not res.diagnostics, f"Unexpected diagnostics: {res.diagnostics}"
    assert res.vars["rawStream"].inferred_cap == Cap.VAL
    assert res.vars["telemetry"].inferred_cap == Cap.MUT
    assert res.vars["batch"].inferred_cap == Cap.ISO
    assert res.vars["batch"].stratum == Stratum.S1_CALLER_DPS
    assert res.vars["batch"].auto_consume_at_exit is True
    assert res.vars["header"].inferred_cap == Cap.VAL
    assert res.vars["header"].stratum == Stratum.S0_LOOP_SCRATCH
    assert res.inferred_effects == ["ParseAbort"]
    print("[PASS] Check 1: Unannotated function inferred `val` rawStream, `mut` telemetry, `iso` + S1_DPS batch, and S0_LOOP_SCRATCH header!")

    # 2. Verify Logic View vs Audit View separation
    print("\n--- Logic View (Zero Ceremony Preserved) ---")
    print(res.render_dek(audit=False))
    print("\n--- Audit View (`csc view --audit` Overlay) ---")
    print(res.render_dek(audit=True))

    # 3. Verify unannotated escape bug is STILL caught even without explicit `region Scratch`!
    escape_ops = [
        op if op.kind != "store_into" else UnannotatedOp("store_into", target="batch", arg="header", in_loop=True, promotes_copy=False)
        for op in naive_fn.ops
    ]
    escape_fn = UnannotatedFn(naive_fn.name, naive_fn.params, naive_fn.return_type, escape_ops)
    res_escape = solver.infer(escape_fn)
    assert len(res_escape.diagnostics) == 1 and "CSC-E014" in res_escape.diagnostics[0]
    print(f"\n[PASS] Check 2 (Zero-Annotation Escape Safety): {res_escape.diagnostics[0]}")

    # 4. Verify Disjoint vs Overlapping Second-Class Access Paths (`entity.pos` vs `entity.vel` OK; `entity` vs `entity.pos` REJECTED)
    disjoint_fn = UnannotatedFn(
        name="StepPhysics",
        params=[("entity", "Entity", False)],
        return_type="Unit",
        ops=[UnannotatedOp("call_pair_inout", target="Integrate", arg="entity.pos", arg2="entity.vel")],
    )
    assert not solver.infer(disjoint_fn).diagnostics

    overlap_fn = UnannotatedFn(
        name="BadStepPhysics",
        params=[("entity", "Entity", False)],
        return_type="Unit",
        ops=[UnannotatedOp("call_pair_inout", target="Integrate", arg="entity", arg2="entity.pos")],
    )
    overlap_diags = solver.infer(overlap_fn).diagnostics
    assert len(overlap_diags) == 1 and "CSC-E031" in overlap_diags[0]
    print(f"[PASS] Check 3 (Disjoint Syntactic Path Borrow Inference): {overlap_diags[0]}")


if __name__ == "__main__":
    run_inference_tests()
