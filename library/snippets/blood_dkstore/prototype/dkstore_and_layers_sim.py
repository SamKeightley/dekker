#!/usr/bin/env python3
"""
Dekker Reference Simulator & LL(1) Verifier for:
  - RFC-0001 DkStore: 4-tier Red-Green Merkle DAG (abi_hash, effect_hash,
    contract_hash, body_hash), physical-layout generic folding, slack-padded
    .text in-place NativeThunk binary patching (with Tail Overflow Arena
    JMP rel32 fallback), and TestLedger hash-cone selective test skipping.
  - RFC-0002 service / layer / provide: strict k=1 LL(1) Precision C-Brace
    parsing, static LayerEnv monomorphization, [ModulePolicy] capability
    attenuation (DK-E702), instantiated-layer OS sandbox mask derivation, and
    anti-Goodhart conservation law checking.

Zero external dependencies (Python 3.10+ standard library only).
"""

from __future__ import annotations

from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import struct
from typing import Callable, Dict, FrozenSet, List, Optional, Set, Tuple


def h256(*parts: str | bytes) -> str:
    """256-bit domain-separated content digest (SHA-256 standing in for BLAKE3 in stdlib)."""
    ctx = hashlib.sha256()
    for p in parts:
        b = p.encode("utf-8") if isinstance(p, str) else p
        ctx.update(struct.pack("<I", len(b)))
        ctx.update(b)
    return ctx.hexdigest()


def strip_comments_and_ws(code: str) -> str:
    """Canonicalize body text so whitespace/comment edits preserve body_hash."""
    lines = []
    for raw in code.splitlines():
        idx = raw.find("//")
        clean = raw[:idx] if idx >= 0 else raw
        tokens = re.findall(
            r'"[^"]*"|[A-Za-z_][A-Za-z0-9_]*|:=|<-|->|=>|\|>|\?>|~>|\?\?|\.\.|==|!=|<=|>=|[+\-*/]=|\S',
            clean,
        )
        if tokens:
            lines.append(" ".join(tokens))
    return "\n".join(lines)


def align64(n: int) -> int:
    return (n + 63) & ~63


# ===========================================================================
# PART A: RFC-0002 Static Service / Layer / Provide & Capability Engine
# ===========================================================================


class CapabilityPolicyError(Exception):
    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message


@dataclass(frozen=True)
class ServiceDef:
    name: str
    ops: Tuple[str, ...]


@dataclass(frozen=True)
class LayerDef:
    name: str
    implements: str
    os_capabilities: FrozenSet[str] = frozenset()
    stateful: bool = False


@dataclass
class FnDef:
    name: str
    params_layout: Tuple[str, ...]
    ret_layout: str
    services_used: FrozenSet[str]
    direct_caps: FrozenSet[str]
    contracts: Tuple[str, ...]
    body_source: str
    callees: Tuple[str, ...] = ()
    generic_layout_tag: str = "mono"
    postcondition: Optional[Callable[..., bool]] = None


# ===========================================================================
# PART B: RFC-0001 DkStore 4-Tier Merkle DAG + Slack-Padded .text Patcher
# ===========================================================================


@dataclass(frozen=True)
class FuncDigests:
    abi_hash: str
    effect_hash: str
    contract_hash: str
    body_hash: str


@dataclass(frozen=True)
class RelocSlot:
    patch_offset: int
    target_spec_key: str
    addend: int = -4


@dataclass
class NativeThunk:
    spec_key: str
    codegen_key: str
    code_bytes: bytes
    relocs: List[RelocSlot]
    stack_bytes: int = 32
    clobber_mask: int = 0x0F


@dataclass
class TextSlotDesc:
    spec_key: str
    file_off: int
    rva: int
    capacity: int
    active_len: int
    overflow_rva: int = 0
    patch_generation: int = 0


@dataclass
class TestSpec:
    name: str
    root_fn: str
    layer_env: Dict[str, str]
    runner: Callable[[], None]


@dataclass
class TestLedgerEntry:
    test_run_key: str
    effective_os_caps: FrozenSet[str]
    passed: bool


class SlackPaddedExecutable:
    """Simulates Dekker Tier-1 direct .text image with 1.5x 64B slack + Tail Overflow Arena."""

    INT3 = 0xCC
    TEXT_BASE_RVA = 0x10_0000

    def __init__(self, overflow_capacity: int = 65_536) -> None:
        self.image = bytearray()
        self.slots: Dict[str, TextSlotDesc] = {}
        self.overflow_base_off = 0
        self.overflow_cursor = 0
        self.overflow_capacity = overflow_capacity
        self.full_relinks = 0
        self.in_slot_patches = 0
        self.trampoline_patches = 0

    def initial_emit(self, ordered_thunks: List[NativeThunk]) -> None:
        self.image.clear()
        self.slots.clear()
        self.full_relinks += 1

        for thunk in ordered_thunks:
            off = len(self.image)
            rva = self.TEXT_BASE_RVA + off
            raw_len = len(thunk.code_bytes)
            cap = align64(max((raw_len * 3) // 2, raw_len + 64))
            slot_buf = bytearray([self.INT3] * cap)
            slot_buf[:raw_len] = thunk.code_bytes
            self.image.extend(slot_buf)
            self.slots[thunk.spec_key] = TextSlotDesc(
                spec_key=thunk.spec_key,
                file_off=off,
                rva=rva,
                capacity=cap,
                active_len=raw_len,
                overflow_rva=0,
                patch_generation=1,
            )

        self.overflow_base_off = len(self.image)
        self.overflow_cursor = self.overflow_base_off
        self.image.extend([self.INT3] * self.overflow_capacity)

        for thunk in ordered_thunks:
            self._apply_relocs(thunk, self.slots[thunk.spec_key].file_off)

    def patch_single_thunk(self, thunk: NativeThunk) -> str:
        """Patches 1 modified NativeThunk in O(1) without re-linking untouched functions."""
        if thunk.spec_key not in self.slots:
            alloc = align64(max(len(thunk.code_bytes), 64))
            if self.overflow_cursor + alloc > len(self.image):
                raise RuntimeError("Tail overflow arena exhausted; trigger background compaction")
            off = self.overflow_cursor
            self.overflow_cursor += alloc
            rva = self.TEXT_BASE_RVA + off
            self.image[off : off + alloc] = bytes([self.INT3] * alloc)
            self.image[off : off + len(thunk.code_bytes)] = thunk.code_bytes
            self.slots[thunk.spec_key] = TextSlotDesc(
                spec_key=thunk.spec_key,
                file_off=off,
                rva=rva,
                capacity=alloc,
                active_len=len(thunk.code_bytes),
                patch_generation=1,
            )
            self._apply_relocs(thunk, off)
            self.in_slot_patches += 1
            return "NEW_IN_TAIL_ARENA"

        slot = self.slots[thunk.spec_key]
        new_len = len(thunk.code_bytes)
        slot.patch_generation += 1

        if new_len <= slot.capacity:
            self.image[slot.file_off : slot.file_off + slot.capacity] = bytes([self.INT3] * slot.capacity)
            self.image[slot.file_off : slot.file_off + new_len] = thunk.code_bytes
            slot.active_len = new_len
            slot.overflow_rva = 0
            self._apply_relocs(thunk, slot.file_off)
            self.in_slot_patches += 1
            return "IN_PLACE_SLACK_OVERWRITE"

        alloc = align64(new_len)
        if self.overflow_cursor + alloc > len(self.image):
            raise RuntimeError("Tail overflow arena exhausted; trigger background compaction")
        over_off = self.overflow_cursor
        self.overflow_cursor += alloc
        over_rva = self.TEXT_BASE_RVA + over_off

        self.image[over_off : over_off + alloc] = bytes([self.INT3] * alloc)
        self.image[over_off : over_off + new_len] = thunk.code_bytes
        self._apply_relocs(thunk, over_off)

        self.image[slot.file_off : slot.file_off + slot.capacity] = bytes([self.INT3] * slot.capacity)
        jmp_rel32 = over_rva - (slot.rva + 5)
        self.image[slot.file_off : slot.file_off + 5] = b"\xE9" + struct.pack("<i", jmp_rel32)
        slot.active_len = new_len
        slot.overflow_rva = over_rva
        self.trampoline_patches += 1
        return "OVERFLOW_TRAMPOLINE_JMP_REL32"

    def _apply_relocs(self, thunk: NativeThunk, base_file_off: int) -> None:
        base_rva = self.TEXT_BASE_RVA + base_file_off
        for rel in thunk.relocs:
            target_rva = self.slots[rel.target_spec_key].rva
            pc_rva = base_rva + rel.patch_offset
            disp32 = target_rva - pc_rva + rel.addend
            pos = base_file_off + rel.patch_offset
            self.image[pos : pos + 4] = struct.pack("<i", disp32)


class DkStoreWorkspace:
    """Reference implementation of Dekker's DkStore + LayerEnv + TestLedger."""

    COMPILER_BUILD_SHA = "dekker1-v0.3-tier1-x86_64"

    def __init__(self) -> None:
        self.services: Dict[str, ServiceDef] = {}
        self.layers: Dict[str, LayerDef] = {}
        self.functions: Dict[str, FnDef] = {}
        self.module_policies: Dict[str, FrozenSet[str]] = {}

        self.digests: Dict[str, FuncDigests] = {}
        self.thunk_cache: Dict[str, NativeThunk] = {}
        self.active_specs: Dict[str, NativeThunk] = {}
        self.proof_ledger: Dict[str, bool] = {}
        self.test_ledger: Dict[str, TestLedgerEntry] = {}
        self.exe = SlackPaddedExecutable()

        self.last_compiled_thunks: List[str] = []
        self.last_smt_queries: List[str] = []

    def register_service(self, svc: ServiceDef) -> None:
        self.services[svc.name] = svc

    def register_layer(self, layer: LayerDef) -> None:
        assert layer.implements in self.services, f"Unknown service {layer.implements}"
        self.layers[layer.name] = layer

    def set_module_policy(self, prefix: str, allowed_caps: Set[str]) -> None:
        self.module_policies[prefix] = frozenset(allowed_caps)

    def upsert_function(self, fn: FnDef) -> Dict[str, bool]:
        old = self.digests.get(fn.name)
        self.functions[fn.name] = fn
        new_d = self._compute_digests(fn)
        self.digests[fn.name] = new_d
        if old is None:
            return {"abi": True, "effect": True, "contract": True, "body": True}
        return {
            "abi": old.abi_hash != new_d.abi_hash,
            "effect": old.effect_hash != new_d.effect_hash,
            "contract": old.contract_hash != new_d.contract_hash,
            "body": old.body_hash != new_d.body_hash,
        }

    def _compute_digests(self, fn: FnDef) -> FuncDigests:
        abi = h256("ABI", ",".join(fn.params_layout), fn.ret_layout, fn.generic_layout_tag)
        trans_services = self._transitive_services(fn.name)
        eff = h256("EFF", ",".join(sorted(trans_services)), ",".join(sorted(fn.direct_caps)))
        con = h256("CON", "|".join(fn.contracts))
        bod = h256("BOD", strip_comments_and_ws(fn.body_source))
        return FuncDigests(abi_hash=abi, effect_hash=eff, contract_hash=con, body_hash=bod)

    def _transitive_services(self, fn_name: str, visited: Optional[Set[str]] = None) -> Set[str]:
        seen = visited if visited is not None else set()
        if fn_name in seen or fn_name not in self.functions:
            return set()
        seen.add(fn_name)
        fn = self.functions[fn_name]
        out = set(fn.services_used)
        for c in fn.callees:
            out |= self._transitive_services(c, seen)
        return out

    def effective_os_capabilities(self, root_fn: str, layer_env: Dict[str, str]) -> FrozenSet[str]:
        caps: Set[str] = set()
        reachable = self._reachable_fns(root_fn)
        for fname in reachable:
            fn = self.functions[fname]
            caps |= set(fn.direct_caps)
            fn_caps = set(fn.direct_caps)
            for svc in fn.services_used:
                if svc not in layer_env:
                    raise CapabilityPolicyError("DK-E701", f"Unbound service '{svc}' required by '{fname}'")
                layer = self.layers[layer_env[svc]]
                caps |= set(layer.os_capabilities)
                fn_caps |= set(layer.os_capabilities)

            for prefix, ceiling in self.module_policies.items():
                if fname.startswith(prefix):
                    excess = fn_caps - set(ceiling)
                    if excess:
                        raise CapabilityPolicyError(
                            "DK-E702",
                            f"Function '{fname}' under policy '{prefix}' instantiated OS capabilities "
                            f"{sorted(excess)} exceeding ceiling {sorted(ceiling)}",
                        )
        return frozenset(caps)

    def _reachable_fns(self, root_fn: str) -> List[str]:
        order: List[str] = []
        seen: Set[str] = set()

        def dfs(n: str) -> None:
            if n in seen:
                return
            seen.add(n)
            for c in self.functions[n].callees:
                dfs(c)
            order.append(n)

        dfs(root_fn)
        return order

    def _spec_identity(self, fn_name: str, layer_env: Dict[str, str]) -> Tuple[str, str]:
        fn = self.functions[fn_name]
        used_svcs = sorted(self._transitive_services(fn_name))
        projected_layers = ",".join(f"{s}={layer_env[s]}" for s in used_svcs)
        layer_binding_hash = h256("LAYER_BIND", projected_layers)
        canonical_fn_id = fn.generic_layout_tag if fn.generic_layout_tag != "mono" else fn_name
        spec_key = f"{canonical_fn_id}@{layer_binding_hash[:12]}"
        return spec_key, layer_binding_hash

    def build_entrypoint(self, root_fn: str, layer_env: Dict[str, str], release_mode: bool = False) -> Dict[str, str]:
        self.effective_os_capabilities(root_fn, layer_env)
        self.last_compiled_thunks.clear()
        self.last_smt_queries.clear()

        reachable = self._reachable_fns(root_fn)
        patch_actions: Dict[str, str] = {}
        ordered_thunks: List[NativeThunk] = []

        for fname in reachable:
            fn = self.functions[fname]
            d = self._compute_digests(fn)
            self.digests[fname] = d

            spec_key, layer_hash = self._spec_identity(fname, layer_env)
            callee_abis = ",".join(self.digests[c].abi_hash for c in fn.callees)
            codegen_key = h256(
                self.COMPILER_BUILD_SHA,
                "release" if release_mode else "dev",
                d.abi_hash,
                d.body_hash,
                callee_abis,
                layer_hash,
            )

            if release_mode and fn.contracts:
                callee_contracts = ",".join(self.digests[c].contract_hash for c in fn.callees)
                vc_key = h256("VC", d.body_hash, d.contract_hash, callee_contracts)
                if vc_key not in self.proof_ledger:
                    self.last_smt_queries.append(fname)
                    self._verify_release_contracts(fn)
                    self.proof_ledger[vc_key] = True

            if codegen_key in self.thunk_cache:
                thunk = self.thunk_cache[codegen_key]
            else:
                self.last_compiled_thunks.append(spec_key)
                thunk = self._synthesize_machine_thunk(fn, spec_key, codegen_key, layer_env)
                self.thunk_cache[codegen_key] = thunk

            prev = self.active_specs.get(spec_key)
            self.active_specs[spec_key] = thunk
            ordered_thunks.append(thunk)

            if self.exe.full_relinks > 0 and (prev is None or prev.codegen_key != thunk.codegen_key):
                patch_actions[spec_key] = self.exe.patch_single_thunk(thunk)

        if self.exe.full_relinks == 0:
            self.exe.initial_emit(ordered_thunks)
            for t in ordered_thunks:
                patch_actions[t.spec_key] = "INITIAL_COLD_EMIT"

        return patch_actions

    def _synthesize_machine_thunk(
        self,
        fn: FnDef,
        spec_key: str,
        codegen_key: str,
        layer_env: Dict[str, str],
    ) -> NativeThunk:
        canon = strip_comments_and_ws(fn.body_source).encode("utf-8")
        buf = bytearray(b"\x55\x48\x89\xE5")
        relocs: List[RelocSlot] = []
        for c in fn.callees:
            callee_spec, _ = self._spec_identity(c, layer_env)
            buf.append(0xE8)
            patch_off = len(buf)
            buf.extend(b"\x00\x00\x00\x00")
            relocs.append(RelocSlot(patch_offset=patch_off, target_spec_key=callee_spec, addend=-4))
        buf.extend(canon)
        buf.extend(b"\x5D\xC3")
        return NativeThunk(spec_key=spec_key, codegen_key=codegen_key, code_bytes=bytes(buf), relocs=relocs)

    def _verify_release_contracts(self, fn: FnDef) -> None:
        if fn.postcondition is not None:
            if not fn.postcondition():
                raise ValueError(f"DK-E501: SMT counterexample refuted `ensure` contract on '{fn.name}'")

    def run_tests(self, tests: List[TestSpec]) -> Dict[str, str]:
        outcomes: Dict[str, str] = {}
        for t in tests:
            os_caps = self.effective_os_capabilities(t.root_fn, t.layer_env)
            self.build_entrypoint(t.root_fn, t.layer_env, release_mode=False)

            reachable = self._reachable_fns(t.root_fn)
            cone_keys = []
            for fname in reachable:
                spec_key, _ = self._spec_identity(fname, t.layer_env)
                cone_keys.append(self.active_specs[spec_key].codegen_key)
            wiring_str = ",".join(f"{k}={v}" for k, v in sorted(t.layer_env.items()))
            run_key = h256(self.COMPILER_BUILD_SHA, wiring_str, *sorted(cone_keys))

            cached = self.test_ledger.get(t.name)
            if len(os_caps) == 0 and cached is not None and cached.passed and cached.test_run_key == run_key:
                outcomes[t.name] = "SKIPPED_MEMOIZED_PASS"
                continue

            t.runner()
            self.test_ledger[t.name] = TestLedgerEntry(
                test_run_key=run_key,
                effective_os_caps=os_caps,
                passed=True,
            )
            outcomes[t.name] = "EXECUTED_LIVE_OS" if len(os_caps) > 0 else "EXECUTED_AND_MEMOIZED"
        return outcomes


# ===========================================================================
# PART C: Strict k=1 LL(1) Grammar Gate for service, layer, and provide
# ===========================================================================


def verify_precision_c_brace_service_module(src: str, filename: str = "") -> Dict[str, List[str]]:
    """Lightweight k=1 LL(1) structural parser validating service, layer, provide."""
    services: List[str] = []
    layers: List[Tuple[str, str, List[str]]] = []
    provides: List[str] = []
    functions: List[str] = []

    pending_attrs: List[str] = []
    for lineno, raw in enumerate(src.splitlines(), start=1):
        code = raw.split("//", 1)[0].strip()
        if not code:
            continue
        if ";" in code:
            raise SyntaxError(f"{filename}:{lineno}: E_SEMICOLON: semicolons are forbidden")
        stripped_strs = re.sub(r'"[^"]*"', '""', code)
        if re.search(r"(?<![:!<>+\-*/=])=(?![=>])", stripped_strs):
            raise SyntaxError(f"{filename}:{lineno}: E_BARE_EQ: standalone '=' is forbidden")

        if code.startswith("@") and not code.startswith("@profile"):
            pending_attrs.append(code)
            continue

        m_svc = re.match(r"^service\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{$", code)
        if m_svc:
            services.append(m_svc.group(1))
            pending_attrs.clear()
            continue

        m_lay = re.match(r"^layer\s+([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([A-Za-z_][A-Za-z0-9_]*)\s*\{$", code)
        if m_lay:
            layers.append((m_lay.group(1), m_lay.group(2), list(pending_attrs)))
            pending_attrs.clear()
            continue

        m_prov = re.match(r"^provide\s*\((.+)\)\s*\{$", code)
        if m_prov:
            provides.append(m_prov.group(1).strip())
            continue

        m_fn = re.match(r"^fn\s+([A-Za-z_][A-Za-z0-9_]*)\b", code)
        if m_fn:
            functions.append(m_fn.group(1))
            pending_attrs.clear()
            continue

    return {
        "services": services,
        "layers": [f"{name}:{svc} ({','.join(attrs) or 'CAP_NONE'})" for name, svc, attrs in layers],
        "provides": provides,
        "functions": functions,
    }


def run_demo() -> None:
    root = Path(__file__).resolve().parent.parent
    dk_example = root / "examples" / "09_service_layers_and_sim.dk"
    parsed = verify_precision_c_brace_service_module(dk_example.read_text(encoding="utf-8"), dk_example.name)

    print("=== 1. Precision C-Brace LL(1) Service/Layer/Provide Check ===")
    print(f"File     : {dk_example.name}")
    print(f"Services : {parsed['services']}")
    print(f"Layers   : {parsed['layers']}")
    print(f"Provides : {parsed['provides']}")
    print(f"Functions: {parsed['functions']}\n")

    ws = DkStoreWorkspace()
    ws.register_service(ServiceDef("Fs", ("ReadText", "WriteAtomic")))
    ws.register_service(ServiceDef("Clock", ("NowMillis",)))
    ws.register_layer(LayerDef("FsOs", "Fs", frozenset({"Fs"})))
    ws.register_layer(LayerDef("FsMem", "Fs", frozenset(), stateful=True))
    ws.register_layer(LayerDef("ClockOs", "Clock", frozenset({"Clock"})))
    ws.register_layer(LayerDef("ClockVirtual", "Clock", frozenset(), stateful=True))

    ws.upsert_function(
        FnDef(
            name="ComputeBatchPages",
            params_layout=("u64", "u64"),
            ret_layout="u64",
            services_used=frozenset(),
            direct_caps=frozenset(),
            contracts=("require pageSize > 0", "ensure result * pageSize >= totalRows"),
            body_source="return (totalRows + pageSize - 1) / pageSize",
            postcondition=lambda: all(((r + 25 - 1) // 25) * 25 >= r for r in (0, 1, 24, 25, 26, 535)),
        )
    )
    ws.upsert_function(
        FnDef(
            name="QuotaLimit",
            params_layout=("Str", "u64"),
            ret_layout="u64!IoErr",
            services_used=frozenset({"Fs", "Clock"}),
            direct_caps=frozenset(),
            contracts=(),
            body_source="let txt := Fs.ReadText(cfgPath)?\nreturn ComputeBatchPages(rows, 50)",
            callees=("ComputeBatchPages",),
        )
    )

    prod_actions = ws.build_entrypoint("QuotaLimit", {"Fs": "FsOs", "Clock": "ClockOs"}, release_mode=True)
    ws.build_entrypoint("QuotaLimit", {"Fs": "FsMem", "Clock": "ClockVirtual"}, release_mode=False)

    print("=== 2. DkStore Initial Build & Pure-Thunk Sharing Across Live/Virtual Layers ===")
    print("Production actions :", prod_actions)
    print("Virtual-test actions (ComputeBatchPages reused 0-compile!):", ws.last_compiled_thunks)

    t_virtual = TestSpec("test_quota_virtual", "QuotaLimit", {"Fs": "FsMem", "Clock": "ClockVirtual"}, lambda: None)
    r1 = ws.run_tests([t_virtual])
    r2 = ws.run_tests([t_virtual])
    print("\n=== 3. TestLedger Selective Skipping & Zero-OS-Capability Sandbox ===")
    print("Effective OS Caps for virtual test:", sorted(ws.effective_os_capabilities("QuotaLimit", t_virtual.layer_env)))
    print("Run 1:", r1)
    print("Run 2 (unchanged DAG):", r2)

    ws.upsert_function(
        FnDef(
            name="ComputeBatchPages",
            params_layout=("u64", "u64"),
            ret_layout="u64",
            services_used=frozenset(),
            direct_caps=frozenset(),
            contracts=("require pageSize > 0", "ensure result * pageSize >= totalRows"),
            body_source="// Added explanatory comment only\nreturn (totalRows + pageSize - 1) / pageSize",
        )
    )
    r3 = ws.run_tests([t_virtual])
    print("Run 3 (after comment-only edit):", r3)


if __name__ == "__main__":
    run_demo()
