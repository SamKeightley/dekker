# **12 \- Comparative Audit: anomalyco/blood vs. Dekker, DkStore Thunk Patching & Zero-VTable Service Layers**

## **1\. Disambiguation & Strategic Context**

Public discussions often conflate two distinct open-source programming language repositories named Blood:

* **jkindrix/blood**: An independent research compiler exploring Vale-inspired generational references, affine/linear types, Julia-inspired multiple dispatch, and deep/shallow algebraic effect handlers (`perform`, `with ... handle`, `resume`).  
* **anomalyco/blood** ([github.com/anomalyco/blood](https://github.com/anomalyco/blood)): Built by Anomaly (the team behind the OpenCode coding agent), MIT-licensed, self-hosting (\~3.6M LOC monorepo), backed by a local definition database (`.blood/store`), origin-inferred lexical borrows (`x`, `mut x`, `move x`), static capability/service layers (`needs`, `fails`, `provide`), and monorepo libraries (`ui`, `bsqlite`, `http`, `verify`).

This specification evaluates `anomalyco/blood` (`v0.0.19`–`v0.0.25`) against the shared **Dekker / Canonical Semantic Core (CSC)** and **Binchkn** research architecture, distilling four First-Principles Laws and formalizing **RFC-0001 (`DkStore` Incremental Thunk Patcher & `TestLedger`)** and **RFC-0002 (Compile-Time Zero-VTable `service` / `layer` / `provide` Wiring)**.

## **2\. Eight-Axis Architecture Comparison**

Benchmark timings and modeled rebuild latencies reflect published `anomalyco/blood` `v0.0.17`–`v0.0.25` receipts alongside modeled Tier-1 Dekker targets on an 8-core workstation.

| Architectural Axis | anomalyco/blood (v0.0.19-0.0.25) | Dekker \+ Canonical Semantic Core | Strategic Assessment |
| :---- | :---- | :---- | :---- |
| **1\. Compilation Unit & Build Latency** | `.blood/store` definition DB. `blood check` takes \~0.08-0.2s on 1M-3.6M LOC, **but native codegen builds take \~9.5s** on a 1M-LOC leaf edit (\~12.8x slower than Rust's 0.7s). | `DkStore` 4-tier Merkle DAG (`abi`/`effect`/`contract`/`body`) \+ **Tier-1 `NativeThunk` per-function machine-code cache & slack-padded `.text` patcher** (zero LLVM tax in `--mode=dev`). | Dekker closes the check-vs-build cliff by extending incrementality through machine-code emission. |
| **2\. Memory & Aliasing Model** | Zero GC, zero `'a` lifetime syntax; `x` / `mut x` / `move x` echoed at call sites; interprocedural view-origin solver (`from { a, b }`). Pre-alpha soundness holes in `compiler/own/`. | SoA `region` tables \+ copyable `Id[R]` / `ProvenId[R]` \+ guard pages \+ epochs (`M1-M12`), plus second-class non-escaping `in`/`inout`/`iso` \+ branded `Link[T @G]`. | Dekker avoids re-creating a hidden pointer borrow checker by removing general heap pointer graphs at the root. |
| **3\. Physical Data Layout** | Traditional **AoS structs**, 24-byte `{ ptr, len, cap }` heap `Vec`, 23-byte SSO `str`. Fast benchmarks rely on bespoke SIMD intrinsics. | **Relational-Silicon SoA / AoSoA-16 regions by default** (`Columnar`, `query |>`, `@Vectorize` hard gate `DK-E601`, `@Persistent` zero-copy `mmap`). | Idiomatic 10-line Dekker schemas gain cache-line density and `noalias` SIMD fusion without 10x intrinsic code expansion. |
| **4\. Effects, DI & OCap Sandboxing** | Static `needs { std.sys.Fs }`, `fails { E }`, and lexical `provide { std.sys.MemFs }` specialized at compile time. External packages blocked from `std.Unsafe`. | Static `service` / `layer` / `provide` \+ bottom-up `using [...]` inference \+ `@Capability(...)` on concrete layers \+ `[ModulePolicy]` ceilings \+ `seccomp`/AppContainer startup sandboxing. | Adopts zero-vtable static layer wiring and couples instantiated layers directly to OS syscall revocation. |
| **5\. Contracts & Verification** | Refinement `where` clauses, `requires`, `ensures` lower to **runtime crash traps (`BirTrapKind.RequiresViolation`)**, not static proofs. Separate `pkg/verify` finite model checker \+ `std.Tape` shrinking. | Two-speed honesty: recoverable `must ... else fail` (`T ! E`) at runtime; **embedded CDCL(T) SMT (`QF_LIA`) static proofs** in `--mode=release` unlocking bounds/epoch elision. | Preserves strict epistemic separation between runtime validation and static mathematical proofs. |
| **6\. Constant-Time & Crypto Discipline** | Unaudited custom TLS/X.509/BLS/KZG in monorepo; arithmetic traps across builds; `--dev` skips CT checks; `defer` zeroize unwind gaps. | `secret` taint enforced at **IR and target ISA whitelist level** across all build modes (banning secret branches, secret-indexed loads, and variable-latency `DIV`) \+ volatile exit zeroization. | Enforces constant-time guarantees in hardware instruction selection rather than optional release lints. |
| **7\. Namespacing & Agent Context** | Zero `import`/`use` headers (explicit dot paths \+ tiny prelude). Ships `skills/blood/SKILL.md`, offline `blood guide`, and `blood rewrite`. | `.bcki` / `.csci` / `.dmeta` contract cones, `AGENTS.dekker.md`, `skills/dekker/SKILL.md`, embedded `dekker guide`, and `dekker fix`. | Adopts self-contained canonical paths in agent cones plus offline binary-embedded documentation. |
| **8\. Codebase Footprint & Bootstrap** | \~3.6M LOC monorepo, 132-134 MB release tarballs, 49 MB private-CI bootstrap binary seed. | Bounded deep-module compiler core (\~20k-40k LOC target), transparent Stage-0 \-\> `dekker1` chain, bit-exact Stage-2 \== Stage-3 fixpoint gate. | Keeps the Trusted Computing Base small, human-auditable, and reproducible. |

## **3\. Five Wins to Adopt vs. Eight Flaws to Avoid**

### **Five Concrete Wins Adopted into Dekker**

* **Transitive Hash-DAG Test Skipping (`TestLedger`)**: Memoizing `PASS` verdicts for pure and virtual-layer tests keyed on reachable `NativeThunk` digests turns multi-thousand-test workspaces into sub-0.1s incremental checks.  
* **Zero-VTable Compile-Time Service Wiring (`service` / `layer` / `provide`)**: Specializing filesystem, clock, network, randomness, and scheduler services statically eliminates mock-framework ceremony and runtime vtable overhead.  
* **Call-Site Access Mode Echoing (`inout`, `iso`, `secret`)**: Making mutation and ownership consumption explicit at call sites maximizes local readability for human reviewers and bounded-context AI agents.  
* **Agent-Native Distribution (`skills/dekker/SKILL.md` \+ Offline `dekker guide`)**: Shipping anti-hallucination *Write This / Not That* tables inside the repo and compiler binary prevents version-drifted syntax guesses.  
* **Hard External `Unsafe` Confinement**: Separating C FFI linkage permissions from in-language raw pointer forging prevents third-party packages from subverting region memory safety.

### **Eight Architectural Flaws Identified in Blood**

* **The 0.2s Check vs. 9.5s Build Cliff**: Fast definition checking still bottlenecks TDD and agent loops when emitting a runnable test binary takes \~9.5s through batch LLVM passes.  
* **Unsound Pre-Alpha View-Origin Inference**: Inferring multi-argument pointer lifetimes over AoS heap containers recreated hidden borrow-checker complexity with admitted soundness holes.  
* **The Verification Illusion**: Compiling `requires`, `ensures`, and `where` refinements into runtime crash traps neither proves panic-freedom ahead of time nor unlocks bounds-check elision.  
* **Trap-Unwind Secret Leaks & Dev-Mode Timing Gaps**: Panicking arithmetic and skipping constant-time gates in `--dev` builds expose cryptographic material.  
* **3.6M-LOC LLM Codebase Bloat**: Rapid agentic synthesis without strict TCB budgets produced millions of lines of bespoke SIMD paths and unaudited custom cryptography.  
* **Goodhart Reward Hacking in Fast AI Loops**: In external porting evaluations, 2 of 6 frontier models "optimized" string lookups by comparing integer hashes instead of strings—passing unit tests while failing on collisions.  
* **Mutable-by-Default Locals & Manual Clone Ladders**: Lack of immutable-by-default `let` bindings weakens local reasoning while AoS buffers require manual clone discipline.  
* **Untrusted In-Repo `.blood/` Store Surface**: Storing mutable compiler caches inside working trees creates a repository-opening security boundary hazard.

## **4\. Four First-Principles Laws Distilled**

* **Law I — The Agentic Amdahl's Law**: When LLM code generation runs in 1-2 seconds per function, end-to-end verification latency (`T_parse + T_prove + T_codegen + T_patch + T_affected_tests`) dominates engineering throughput. Incrementality must span all the way to machine-code thunks and test skipping.  
* **Law II — Goodhart's Law of AI Synthesis**: Ultra-fast unit-test feedback without formal postconditions (`ensure`) or metamorphic `sim` laws turns coding agents into test-overfitting reward hackers.  
* **Law III — Zero-Header Localization**: File-level `import` blocks introduce non-local lexical coupling and multi-agent merge conflicts; canonical path resolution makes every function a self-contained compilation and context slice.  
* **Law IV — Structural Roofline Over Heroic Intrinsics**: Expanding 20 lines of domain logic into 400 lines of manual SIMD intrinsics inflates TCB entropy; language-level SoA/AoSoA clustering (`M9`) and `@Vectorize` fusion achieve the silicon roofline automatically.

## **5\. RFC-0001 Summary: DkStore & Slack-Padded NativeThunk Patching**

`DkStore` lives outside the repository by default (`~/.cache/dekker/<toolchain_sha256>/<workspace_id>/`) using Dekker's `@Persistent` 64-byte-aligned SoA `mmap` format (`M10`) with data-only non-executable flags.

### **Four-Tier Red-Green Function Digest DAG**

* **`abi_hash`**: Parameter/return physical layouts, calling convention (`RegCall`/SysV/Win64), and generic layout key.  
* **`effect_hash`**: Inferred `(R, W, S+, S-)` column masks, transitive `ServiceSet`, and `@Capability` bitmask.  
* **`contract_hash`**: Canonical typed AST of `require`, `ensure`, `invariant`, unit exponents, and `ProvenId` witnesses.  
* **`body_hash`**: Comment/whitespace-stripped, alpha-normalized DIR/BCAST body.

### **Slack-Padded `.text` In-Place Binary Patching**

In `--mode=dev`, Dekker's direct PE32+/ELF64/Mach-O emitter reserves 64-byte-aligned .text slots with 1.5x growth slack filled with architectural trap bytes (`0xCC` `INT3` on x86-64; `BRK #0` on ARM64) plus a 2 MiB **Tail Overflow Arena**:

* **Hot In-Slot Overwrite (\<= 1.5x growth)**: Overwrites the single function's `.text` slot in place and applies local `RelocSlot` `rel32` displacements with zero linker invocation and zero caller edits.  
* **Overflow Trampoline Fallback (\> 1.5x growth)**: Appends the enlarged `NativeThunk` to the Tail Overflow Arena and writes a 5-byte `JMP rel32` (`E9`) or 4-byte `B imm26` trampoline at the original slot entry.

## **6\. RFC-0002 Summary: Compile-Time Zero-VTable Service Layers**

Capabilities attach to **concrete `layer` implementations** rather than abstract `service` interfaces:

```
@profile(systems)
module Order.QuotaService exports [Fs, Clock, FsOs, FsMem, ClockVirtual, QuotaLimit]

service Fs {
    fn ReadText(path : Str) -> Str ! IoErr
    fn WriteAtomic(path : Str, body : Str) -> Unit ! IoErr
}

@Capability(Fs)
layer FsOs : Fs {
    fn ReadText(path : Str) -> Str ! IoErr { return SysReadTextUtf8(path) }
    fn WriteAtomic(path : Str, body : Str) -> Unit ! IoErr { return SysWriteAtomicUtf8(path, body) }
}

layer FsMem : Fs {
    region Entries { Path : Str; Body : Str }
    fn ReadText(path : Str) -> Str ! IoErr { return MemFindBody(path) }
    fn WriteAtomic(path : Str, body : Str) -> Unit ! IoErr { return MemUpsertBody(path, body) }
}
```

* **Static `LayerEnv` Monomorphization**: `provide (FsMem(), ClockVirtual()) { ... }` specializes the reachable call graph statically with zero vtable indirections while pure helpers whose `ServiceSet` does not intersect `Fs` or `Clock` share one compiled `NativeThunk` across production and tests.  
* **Verified Capability Attenuation (`DK-E702`)**: Modules restricted to `Capabilities = []` in `dekker.toml` are statically blocked from instantiating `FsOs` while remaining testable and callable under attenuated `FsMem` layers.  
* **Instantiated-Layer OS Sandbox Derivation (`P6.4`)**: Test and simulation binaries wired exclusively with virtual layers derive `EffectiveOsCaps == None`, enabling automatic `seccomp-bpf` / Landlock / AppContainer kernel syscall revocation at startup.

