# RFC-0001: DkStore — Four-Tier Merkle Definition Store, NativeThunk Binary Patcher & TestLedger

Status: Draft Normative Specification

Target Subsystems: dekker0 / dekker1 (dir.dk, lir.dk, emit_x64.dk, emit_arm64.dk, link.dk, cli/test.dk)

Roadmap Alignment: Phases P4.6, P5.8, P8.2 (extending C1–C8, F11, M10)

1. Motivation & Design Goals

Traditional file-based compilers re-typecheck and re-lower whole crates or translation units on a 1-line edit. Store-backed typecheckers (such as anomalyco/blood's .blood/store) achieve ~0.08–0.2s check latency on 1M+ LOC workspaces, yet still suffer ~9.5s executable build times when codegen funnels large monomorphized modules through LLVM and an external linker.

DkStore eliminates both bottlenecks while closing the untrusted-cache security surface:

Sub-50ms Modeled Edit-to-Check AND Edit-to-Run: On a warm 1M-LOC workspace (modeled 8-core Tier-1 --mode=dev build), a body-only edit re-checks, emits machine bytes for that single function, patches the executable in place without invoking ld/link.exe, and runs only transitively affected tests.

Zero-Deserialization Startup (M10): DkStore uses Dekker's own @Persistent 64-byte-aligned SoA column format, mapping read-only index slabs via mmap / CreateFileMapping in 
𝑂
(
1
)
O(1) microseconds.

Data-Only Non-Poisonable Trust Boundary: Cache files live outside the working tree by default (~/.cache/dekker/<toolchain_sha256>/<workspace_id>/, overrideable via DEKKER_CACHE_DIR) and contain zero executable plugin code, zero serialized pointers, and bounds-masked table offsets.

2. Four-Tier Red-Green Function Digest DAG

Every top-level item and function specialization 
𝑓
f in DkStore computes four orthogonal 256-bit BLAKE3 digests. Downstream invalidation halts at the earliest unchanged digest tier:

Tier	Field	Canonical Hashed Projection	Invalidation Blast Radius on Change
Tier 1	abi_hash	Parameter & return physical layouts, calling convention (RegCall / SysV / Win64), generic layout key	Direct callers re-emit call-site register shuffles and stack frame descriptors.
Tier 2	effect_hash	Resolved (R, W, S+, S-) region column bitmasks, using [...] service set, @Capability(...) mask	Callers re-validate Kahn wave schedules and [ModulePolicy] capability ceilings (DK-E702).
Tier 3	contract_hash	Canonical typed AST of require, ensure, invariant, unit exponents, ProvenId witnesses	Zero cost in --mode=dev; incremental SMT WP cone re-verifies in --mode=release (P3.4).
Tier 4	body_hash	Alpha-normalized, comment/whitespace-stripped DIR body + referenced const values	Single-function rebuild only: re-lowers 
f to NativeThunk, patches 1 .text slot, runs affected TestLedger cone.
Layout-Key Generic Folding (C8 / F24)

Generic specializations key their NativeThunk on physical column/register layout rather than nominal type names where semantics are layout-identical. For example, List.Push[Id[Users]] and List.Push[Id[Orders]] share the exact same 64-bit handle layout and compile to one shared NativeThunk.

3. NativeThunk & Slack-Padded .text In-Place Patching
3.1 Per-Function Relocatable Thunk Representation

Tier-1 codegen (lir.dk -> regalloc.dk -> emit_x64.dk / emit_arm64.dk) lowers each specialized function (FnId, LayoutKey, LayerBindingHash) into an independent position-independent NativeThunk:

Plaintext
DkNativeThunk {
    codegen_key   : [u8; 32]       // blake3(compiler_sha, target_isa, opt_mode, body_hash, callee_abi_hashes, layer_binding_hash)
    code_offset   : u64            // Offset into mapped `thunks.blob`
    code_len      : u32            // Machine byte length
    reloc_offset  : u32            // Index into `RelocSlot` SoA table
    reloc_count   : u16            // Number of relative fixups (CALL rel32, RIP-rel .rodata, cold trap stub)
    flags         : u16            // Leaf | TailResumptive | ConstantTimeVerified | SimdAligned
    clobber_mask  : u64            // Touched GP/SIMD registers (enables caller spill elision in --mode=release)
    stack_bytes   : u32            // Exact frame size (feeds static @isr / MaxStackBytes gate immediately)
}

3.2 Slack-Padded Dev Executable Layout

To avoid invoking an external linker on every edit in --mode=dev:

Initial Cold Emit: Dekker's direct PE32+/ELF64/Mach-O writer (link.dk) assigns each reachable NativeThunk a 64-byte-aligned slot in .text sized to:

\text{slot\\_cap}(f) = \text{align}_{64}\big(\max(\text{code\\_len}(f) \times 3 / 2,\\; \text{code\\_len}(f) + 64)\big)

Unused slack bytes are filled with architectural trap bytes (0xCC INT3 on x86-64; 0xD4200000 BRK #0 on ARM64), and a pre-mapped Tail Overflow Arena (default 2 MiB) is reserved at the end of .text.

Hot In-Slot Overwrite (Common Case, 
≤
1.5
×
≤1.5× growth): When body_hash(f) changes while abi_hash(f) is unchanged, link.dk copies the new code_bytes directly into f's existing .text virtual/file offset, applies f's local RelocSlot rel32 displacements against the fixed symbol VA table, pads trailing slack with INT3/BRK, and updates the executable checksum. Zero caller call-sites change.

Overflow Trampoline Fallback (
>
1.5
×
>1.5× growth): If the edited function outgrows slot_cap(f), link.dk appends the new machine bytes into the Tail Overflow Arena and writes a 5-byte JMP rel32 (x86-64) or 4-byte B imm26 (ARM64) trampoline at f's original slot entry address. Callers still require zero relocation edits; the next background compaction re-packs .text cleanly.

4. TestLedger Selective Execution & Incremental SMT Certificates

Every test and sim block 
𝑇
T produces a deterministic reachability digest:

\text{test\\_run\\_key}(T) = \text{blake3}\Big(\text{compiler\\_sha} \\;\parallel\\; \text{layer\\_wiring\\_hash}(T) \\;\parallel\\; \bigoplus_{g \in \text{Reachable}(T)} \text{codegen\\_key}(g)\Big)
Soundness Requirement for Skipping

A test 
𝑇
T is eligible for TestLedger memoization if and only if its instantiated LayerEnv carries an effective OS capability mask of None (for example, Std.Fs.Mem, Std.Clock.Virtual, Std.Net.LoopbackSim, Std.Rand.Seeded, or pure computation).

Tests touching live ambient OS layers (Fs.Os, Net.Os, Clock.Os) are flagged CAP_LIVE_OS and always re-run unless --offline-only is passed.

Pure and virtual-layer tests with a matching PASS entry in TestLedger are skipped in 
𝑂
(
1
)
O(1) table lookup time.

Incremental --mode=release Proof Certificates (ProofLedger)

In --mode=release, each function's verification conditions depend exclusively on its own body_hash, its own contract_hash, and the contract_hash + abi_hash of its direct callees. DkStore caches ProofCert { vc_key: [u8; 32], status: Proven | Counterexample, elapsed_us: u32 }, ensuring unchanged modules pay 0 ms of SMT solving on subsequent release builds.

---

# RFC-0002: Compile-Time Zero-VTable Service Layers (service / layer / provide)

Status: Draft Normative Specification

Target Subsystems: dekker-syntax, dekker-dir, dekker-c23, dekker1, Std.*

Roadmap Alignment: Phases P1.9, P6.6 (concretizing F3, F4, G1, P6.1, P6.4)

1. Core Architectural Principle: Capabilities Live on Concrete Layers, Not Abstract Services

A classic mistake in effect and capability systems is permanently welding ambient OS authority onto high-level interfaces (treating every call to Fs.ReadText as requiring kernel filesystem privileges).

Dekker separates what domain code asks for (service Fs) from how that service is fulfilled (layer FsOs : Fs vs. layer FsMem : Fs):

service declares an abstract operational contract (Fs, Clock, Net, Rand, Tasks, or user-defined domain services like OrderStore). It carries zero intrinsic kernel privileges.

layer implements a service and declares any real hardware/OS privileges (@Capability(Fs), @Capability(Net)) required by that specific implementation.

provide (LayerExpr, ...) { ... } binds concrete layers lexically at compile time, specializing the reachable call graph with zero vtable indirections in native Dekker code.

2. Precision C-Brace Surface Grammar (k=1 LL(1))

The three constructs integrate into Dekker's k=1 LL(1) grammar with zero parser ambiguity:

EBNF
ServiceDecl  ::= Attr* "service" Ident TypeParams? "{" ServiceOp* "}"
ServiceOp    ::= Attr* "fn" Ident TypeParams? "(" ParamList? ")" ("->" Type)? UsingClause? NL

LayerDecl    ::= Attr* "layer" Ident TypeParams? ":" Type "{" LayerMember* "}"
LayerMember  ::= RegionDecl | SchemaDecl | ConstDecl | LetFieldDecl | FnDecl

ProvideStmt  ::= "provide" "(" ExprList ")" "{" Stmt* "}"

Ergonomic Inference & Stratified Defaults (G1 / E1)

Intra-module inference: Functions inside an application module do not need boilerplate using [...] clauses; dir.dk infers the transitive ServiceSet bottom-up and emits it into .dmeta / .bcki outlines and dekker doc.

Public library boundaries: Exported functions in library packages declare using [Fs, Clock] explicitly (or enforce signature locking via dekker check --strict-api) so accidental I/O additions cannot silently widen a public contract.

Zero-ceremony Std.Env.App entrypoint: In app profile, Main() is implicitly wrapped in provide (FsOs(), ClockOs(), NetOs(), RandOs()), filtered by dekker.toml's [ModulePolicy].

3. End-to-End Example
Plaintext
@profile(systems)
module Config.Loader exports [Fs, Clock, FsOs, FsMem, ClockVirtual, LoadPageSize]

service Fs {
    fn ReadText(path : Str) -> Str ! IoErr
    fn WriteAtomic(path : Str, data : in Slice[u8]) -> Unit ! IoErr
}

service Clock {
    @tail
    fn NowMillis() -> i64[ms]
}

// Concrete live OS layer: carries the physical @Capability(Fs) ceiling tag!
@Capability(Fs)
layer FsOs : Fs {
    fn ReadText(path : Str) -> Str ! IoErr {
        return OsReadFileUtf8(path)
    }
    fn WriteAtomic(path : Str, data : in Slice[u8]) -> Unit ! IoErr {
        return OsWriteFileAtomic(path, in data)
    }
}

// Pure in-memory SoA region layer: requires ZERO OS capabilities & supports M4 [Snapshot] CoW!
layer FsMem : Fs {
    region Files {
        Path : Str
        Data : Str
    }

    fn ReadText(path : Str) -> Str ! IoErr {
        return MemLookupText(path)
    }
    fn WriteAtomic(path : Str, data : in Slice[u8]) -> Unit ! IoErr {
        return MemStoreAtomic(path, in data)
    }
}

layer ClockVirtual : Clock {
    let mut now : i64[ms] := 1_000[ms]

    @tail
    fn NowMillis() -> i64[ms] => now
}

// Clean domain logic: `using [Fs, Clock]` is inferred (or explicit on exported boundary)
fn LoadPageSize() -> u64 using [Fs, Clock] {
    let stamp := Clock.NowMillis()
    must stamp >= 0[ms] else return 25
    let raw := Fs.ReadText("config/page_size.cfg")
    return ParseU64OrDefault(raw, 25)
}

4. Lowering Mechanics (LayerEnv Specialization)

During reachability & monomorphization (dir.dk -> lir.dk):

Compile-Time LayerEnv Propagation: Each root entrypoint (Main, verify/test, sim, or @Export C symbol) constructs a finite sorted map:

LayerEnv
=
ServiceId
1
↦
LayerType
1
,
…
,
ServiceId
𝑘
↦
LayerType
𝑘
LayerEnv=
ServiceId
1
	​

↦LayerType
1
	​

,…,ServiceId
k
	​

↦LayerType
k
	​


Entering a provide (L1, L2) { ... } block shadows the corresponding entries in LayerEnv for the lexical scope of the block and allocates the layer instance state on the current stack frame or scoped region slab.

Direct Static Call Resolution: Every service call S.Op(args...) inside a function specialized under LayerEnv rewrites directly to LayerType__Op(layer_ctx_ptr, args...).

Stateless layers (FsOs): layer_ctx_ptr is zero-sized (ZST) and elided completely from register allocation.

Stateful layers (FsMem, ClockVirtual): A single pointer to the scoped layer state (or SoA region base) is passed in the dedicated pinned context register (or hidden parameter 0), enabling full inlining of @tail operations such as ClockVirtual.NowMillis() down to a single L1 load.

Zero-Duplication of Unrelated Helpers: When lowerer specializes callee 
𝑔
g under LayerEnv, it projects LayerEnv onto 
𝑔
g's transitive effect_hash service set:

LayerBindingHash
(
𝑔
,
LayerEnv
)
=
blake3
(
LayerEnv
;
∣
Services
(
𝑔
)
)
LayerBindingHash(g,LayerEnv)=blake3(LayerEnv
;∣
Services(g)
	​

)

Any helper 
ℎ
h that does not use Fs has 
Services
(
ℎ
)
∩
Fs
=
∅
Services(h)∩
Fs=∅, so Main() (using FsOs) and test (using FsMem) share the exact same compiled NativeThunk for 
ℎ
h in DkStore.

C-ABI / Dynamic Plugin Boundary Fallback: When a function using [Fs] is exported across a dynamic --emit=c-lib boundary where the caller is C/Rust/C#, Dekker emits a flat const DkFsVTable* parameter (void* ctx + direct function pointers) for @tail services—zero closures, zero heap allocation.

5. Security & Simulation Multipliers
5.1 Verified Capability Attenuation under [ModulePolicy]

Suppose dekker.toml restricts a third-party dependency pkg.csv_analytics to Capabilities = [] (None).

If pkg.csv_analytics attempts to instantiate or reference FsOs directly, compilation fails with DK-E702: Layer 'FsOs' requires @Capability(Fs), exceeding module policy ceiling [].

However, pkg.csv_analytics can declare using [Fs], allowing your trusted host module to invoke it inside provide (FsReadOnlyMem(fixture)) { ... } while keeping mathematical certainty that the dependency never touches the host kernel.

5.2 Instantiated-Layer OS Sandbox Derivation (P6.4)

For any compiled binary or test runner 
𝐵
B, Dekker computes the effective hardware/OS capability mask from the union of instantiated layers reachable from 
𝐵
B's entrypoint:

EffectiveOsCaps
(
𝐵
)
=
⋃
𝐿
∈
InstantiatedLayers
(
𝐵
)
DeclaredCaps
(
𝐿
)
EffectiveOsCaps(B)=
L∈InstantiatedLayers(B)
⋃
	​

DeclaredCaps(L)

A test suite or dekker sim binary wired exclusively with FsMem, NetSim, ClockVirtual, and RandSeeded yields 
EffectiveOsCaps
(
𝐵
)
=
∅
EffectiveOsCaps(B)=∅. Dekker's startup preamble automatically installs a strict Linux seccomp-bpf / Landlock filter (or Windows Job/AppContainer restriction) revoking openat, socket, and execve before user code begins.

5.3 Microsecond Cluster Rewind in dekker sim (F4 + M4)

Because virtual layers (FsMem, NetSim, TasksDeterministic) store all simulated disks, in-flight packets, and timer heaps inside Dekker SoA region tables, decorating a simulation world with @Snapshot (M4) allows dekker sim to explore 10,000 fault-injection branches by rewinding dirty 64-byte column pages via WriteMask copy-on-write in microseconds.

---

# Dekker Roadmap Delta: Integrating DkStore, Static Service Layers & Agent Tooling

This delta slots the five verified architectural lessons from the anomalyco/blood audit into Dekker's existing Phases 1–8 roadmap without disrupting active Phase 0–2 milestones.

Slotted Milestone Additions
Task ID	Phase	Deliverable	Exit / Verification Gate
P1.9	Phase 1 (Frontend & DIR Core)	service / layer / provide Grammar & LayerEnv Monomorphizer (RFC-0002): Parse service, layer, and lexical provide (...) at k=1 LL(1); implement bottom-up ServiceSet inference and static LayerEnv specialization in dekker-dir and dekker-c23.	Positive conformance tests calling the same domain function against FsOs and FsMem with zero vtables; DK-E702 negative test rejecting FsOs inside a zero-capability module.
P3.9	Phase 3 (Verification & Anti-Goodhart)	Proof-Honesty Split & Incremental ProofLedger: Keep runtime validation explicit via must ... else fail (T ! E) while caching --mode=release CDCL(T) SMT certificates per (body_hash, contract_hash, callee_contract_hashes) + deterministic counterexample shrinking (Std.Tape).	Modifying 1 function re-runs SMT on that function's cone only (0 ms on untouched functions); intentional hash-collision shortcut in string-lookup test is caught by ensure postcondition.
P4.6	Phase 4 (Self-Hosted dekker1 Frontend)	DkStore 4-Tier Merkle Ledger (RFC-0001): External ~/.cache/dekker/ @Persistent SoA mmap tables storing abi_hash, effect_hash, contract_hash, and body_hash per symbol.	Whitespace/comment edits trigger 0 recompilations; private body edits preserve abi_hash and effect_hash across 100% of callers.
P5.8	Phase 5 (Tier-1 Native Codegen & Linker)	NativeThunk Cache & Slack-Padded .text Patcher (RFC-0001): Cache relocatable machine-byte thunks per (FnId, LayoutKey, LayerBindingHash); emit 1.5x slack-padded .text slots (INT3/BRK fill) + 2 MiB Tail Overflow Arena for linker-free in-place patching.	1-line leaf function edit on synthetic 1M-LOC 50-module benchmark completes dekker build --mode=dev (including patched runnable binary) in <50 ms modeled target; >1.5x function growth cleanly routes via JMP rel32 / B imm26 trampoline.
P6.6	Phase 6 (Capabilities & Stdlib Virtual Layers)	First-Party Virtual Layers & Sandbox Tightening (RFC-0002): Ship Std.Fs.Mem, Std.Clock.Virtual, Std.Net.LoopbackSim, Std.Rand.Seeded, and Std.Tasks.Deterministic; compute seccomp/Landlock/AppContainer masks from instantiated layers.	dekker test binary wired only with virtual layers runs with EffectiveOsCaps == None and passes full HTTP + SQL/KV + timeout race tests with zero sockets or kernel file opens.
P8.2	Phase 8 (DX, Agent Loop & Tooling)	TestLedger Selective Test Skipping + dekker guide + skills/dekker/SKILL.md: Skip CAP_NONE tests whose test_run_key matches PASS; embed offline dekker guide <topic> into compiler binary alongside dekker0 spec --agent.	Editing 1 leaf module in a 1,000-test workspace executes only the reachable test cone in <100 ms; dekker guide --check passes byte-drift CI gate.
Guardrails Preserved Across All Additions

TCB Budget Gate: Compiler core (dekker1/src/ + Std.Core) remains under a strict LOC ceiling with zero unaudited custom TLS/crypto rolled into core.

Constant-Time secret Lowering Across All Modes: Unlike Blood's --dev exemption, E_SECRET_BRANCH and target ISA constant-time instruction selection remain active in both --mode=dev and --mode=release.

Zero Ambient Cache Trust: DkStore never resides inside cloned Git repositories and never executes cached code hooks during compilation.
