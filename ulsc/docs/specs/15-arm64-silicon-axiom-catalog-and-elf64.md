# 15 - Spec 12: ARM64 (`aarch64`) Silicon Axiom Catalog (`.ulsc`) & Dual-ISA Native ELF64 Backend

## 1. Dual-ISA Convergence on One 64-Byte `UlscCapsule`

To prove that **ULSC** (*Unified Logic Separation Core* / *ULSC Locally Separates & Condenses*) is genuinely architecture-neutral at Plane 0 while remaining hardware-exact at Stratum 0, `ulsc-workspace` v1.1 (`crates/ulsc-condense::aarch64` and `crates/ulsc-codegen-native::aarch64`) pairs `isa/x86_64_core.ulsc` with `isa/aarch64_core.ulsc` targeting Apple Silicon (M-series), AWS Graviton, Ampere, and Cortex-A/Neoverse servers.

Both ISAs condense their respective native machine instructions bottom-up into the exact same **64-byte cache-line-aligned `UlscCapsule` binary structure** (`sizeof == 64`, `align == 64`), allowing cross-architecture proof caching, WCET budgeting, constant-time secret auditing, and zero-spill register allocation (U2) without LLVM.

```text
+---------------------------------------------------------------------------------------------------+
|                                  64-Byte UlscCapsule Layout                                       |
+--------------------+-------------------+--------------------+------------------+------------------+
| struct_magic (4B)  | isa_marker (4B)   | proof_hash (16B)   | verified_flags   | pipeline_budget  |
| 0x554C5343 'ULSC'  | 0x01=x86 / 0x02=A64| BLAKE3-128 Digest | bitmask [63:0]   | (Nominal WCET)   |
+--------------------+-------------------+--------------------+------------------+------------------+
| elided_guards (4B) | stack_depth (4B)  | machine_size (4B)  | reserved (8B)    | canary_word (8B) |
| U5 Proof Counter   | Alloc Frame Size  | Byte/Word Count    | 0x000000000000   | Sentinel Token   |
+--------------------+-------------------+--------------------+------------------+------------------+
```

## 2. Reconciling x86-64 vs. ARM64 Hardware Physics at Stratum 0

| Hardware Axis | x86-64 (`isa/x86_64_core.ulsc`) | ARM64 (`isa/aarch64_core.ulsc`) | Unified `UlscCapsule` / Plane-0 Invariant |
| --- | --- | --- | --- |
| **Pinned Registers** | `r14` (Evidence), `r15` (Cycle Fuel) | `x18` (Apple/Win OS Platform), `x27` (Evidence), `x28` (Cycle Fuel) | `ULSC_PROP_PINNED_REGS_INTACT` (`1 << 4`) |
| **`S0LoopScratch` Pair** | `r12` (watermark), `r13` (bump cursor) | `x19` (watermark), `x20` (bump cursor) | 1-cycle `mov r13, r12` / `mov x20, x19` loop rewind |
| **Unsigned `CMP` Borrow Wire** | `CF = 1` on borrow (`a < b` -> `jb`) | **Inverted:** `NZCV.C = 0` on borrow (`a < b` -> `b.lo`) | Abstracted cleanly inside `.ulsc` flag droplets |
| **Carry-Flag Error Return ABI** | `clc` (`CF = 0` Ok), `stc` (`CF = 1` Err) | `cmn wzr, wzr` (`C = 0` Ok), `cmp wzr, wzr` (`C = 1` Err) | Identical caller polarity (`C == 0` Ok, `C == 1` Err in `W0`/`EAX`) |
| **Signed 32-Bit C11 Overflow** | `add` (`OF = 1`) + `jo .trap` | `adds` (`NZCV.V = 1`) + `b.vs .trap` | `ULSC_PROP_C11_UB_FREE` + `elidable_guard_count` (`U5`) |
| **Spectre-Masked Pool Load** | `and esi, 0x3ff` + 2x `mov [rdi+rsi*8]` | `and w1, w1, #0x3ff` + **1x fused 64B `ldr x8, [x0, x1, lsl #3]`** | `ULSC_PROP_SPECTRE_MASKED_LOADS` (`1 << 7`) |
| **Constant-Time Select** | `cmovcc dst, src` | `csel wd, wn, wm, cond` | Legal on `Secret` flags (`ULSC_PROP_CONSTANT_TIME_CLEAN`) |
| **RFO-Bypassing Stream (`U1`)** | `vmovntps [rdi], ymm0` | `stnp x0, x1, [x2]` / `stnp q0, q1, [x2]` | `ULSC_PROP_RFO_STREAMING_STORES` (`1 << 6`) |

### The `cmn wzr, wzr` / `cmp wzr, wzr` ARM64 Carry-Flag Breakthrough

Unlike x86-64, ARMv8-A has no dedicated 1-byte `clc` or `stc` instruction, and ARM's `SUBS`/`CMP` sets `NZCV.C = 1` when there is **no borrow** (`lhs >= rhs`). `isa/aarch64_core.ulsc` exploits two 1-cycle zero-register arithmetic identities that leave `W0`/`X0` completely untouched:

- **Success Exit (`C = 0`, `V = 0`):** `cmn wzr, wzr` (`adds wzr, wzr, wzr`, machine word `0x2B1F03FF`) computes `0 + 0 = 0`, producing unsigned carry `C = 0`.
- **Error Exit (`C = 1`, `V = 0`):** `cmp wzr, wzr` (`subs wzr, wzr, wzr`, machine word `0x6B1F03FF`) computes `0 + 0xFFFFFFFF + 1 = 0x1_0000_0000`, producing carry-out `C = 1`.

Callers check `b.cs .on_err` (Carry Set, `C == 1`) on ARM64 just like `jc .on_err` (Carry Set, `CF == 1`) on x86-64—preserving `C = 0` (Ok) / `C = 1` (Error) symmetry across both architectures with zero register clobbers and zero `.eh_frame` unwind tables.

```text
; --- ARM64 Carry State Machine Synthesis ---
; OK Return:    CMN WZR, WZR -> 0x2B1F03FF  [NZCV: N=0, Z=1, C=0, V=0] (C Clear)
; ERROR Return: CMP WZR, WZR -> 0x6B1F03FF  [NZCV: N=0, Z=1, C=1, V=0] (C Set)
; Verification: Both instructions discard ALU result via WZR and touch zero general-purpose registers.
```

## 3. Fused Single-Load Graph Traversal on ARM64 (`sum_graph_hops`)

In Mask32 mode, each `PacketNode` hot slot occupies 8 bytes (`{ payload_len: u32, next_hop: u32 }`). On ARM64, scaled register-offset addressing (`LSL #3`) pairs naturally with 64-bit `LDR Xt`, allowing `A64DirectEmitter` to load **both fields in a single memory micro-op** (`ldr x8, [x0, x1, lsl #3]`):

```text
; === Skin -1b (ARM64 A64 & ULSC Silicon Capsule) for `net.wire_graph::sum_graph_hops` ===
; CodeSize=56B (14 words) | NominalWCET=16 cyc | LoadUopsPerHop=1 | Flags=0xbf
  0x00: 09008052  movz w9, #0x0                     ; acc = 0
  0x04: 42010034  cbz  w2, +40                      ; if steps == 0 -> 0x2c (.done)
  0x08: 03008052  movz w3, #0x0                     ; i = 0
  ; --- .loop (1 load uop/hop, 0 safety branches/hop!) ---
  0x0c: 21240012  and  w1, w1, #0x3ff               ; Spectre-PHT 2^10 logical bitmask immediate
  0x10: 087861f8  ldr  x8, [x0, x1, lsl #3]         ; Fused 8B load: w8=payload_len, x8[63:32]=next_hop
  0x14: ea03082a  mov  w10, w8                      ; Zero-extend payload_len
  0x18: 29010a8b  add  x9, x9, x10                  ; acc += payload_len
  0x1c: 01fd60d3  lsr  x1, x8, #32                  ; cur = next_hop
  0x20: 63040091  add  x3, x3, #1                   ; i += 1
  0x24: 7f00026b  cmp  w3, w2
  0x28: 21ffff54  b.ne -28                          ; -> 0x0c (.loop)
  ; --- .done ---
  0x2c: 20011f8b  add  x0, x9, x31                  ; return acc in x0
  0x30: ff031f2b  cmn  wzr, wzr                     ; C = 0 (Ok)
  0x34: c0035fd6  ret
```

### Pipeline and Execution Invariant Verification

- **Scale-and-Offset Integration:** The operand `[x0, x1, lsl #3]` directly issues to ARM execution port Load-0/1 without requiring a pre-shift arithmetic micro-op.
- **Transient Execution Mitigation:** Immediate `and w1, w1, #0x3ff` ensures index `w1` is clamped in the structural range `[0, 1023]`, precluding out-of-bounds speculation under speculative execution attacks.
- **Accumulator Linearity:** Accumulator register `x9` maintains clean unsigned 64-bit precision across cyclic iterations.

## 4. Three-Way Differential Execution Parity & Zero-Linker ARM64 `ELF64`

`ulsc_c11_arm64_suite.py` verifies `sum_graph_hops`, `extract_and_account`, and docked ISO C11 `step_counter` across three independent execution engines:

1. **GCC 12.2 `-std=c11 -O3` Native Binary Oracle**
2. **Direct x86-64 Machine Bytes Executed Live via `mmap(PROT_READ | PROT_EXEC)`**
3. **Direct ARMv8-A A64 32-Bit Words Executed on `A64CpuSimulator`** (verifying exact ARM DDI 0487 bit-fields, `X0..X30`, `NZCV` flags, canary sentinels on pinned `X18`/`X27`/`X28`, `C=0`/`C=1` wire parser error vectors, and `INT_MAX + 1` overflow trapping via `adds` + `b.vs` without memory corruption).

### Cross-ISA Direct Native Footprint Summary

| Kernel / Binary Artifact | Direct x86-64 (`EM_X86_64`) | Direct ARM64 (`EM_AARCH64 = 0xB7`) | Verified `UlscCapsule` Guarantees |
| --- | --- | --- | --- |
| **`sum_graph_hops`** (Mask32 cyclic pool) | 33 B (12 variable-len insns, 2 loads/hop) | **56 B (14 fixed 32-bit words, 1 fused 64b load/hop)** | `SPECTRE_MASKED_LOADS`, `PINNED_REGS_INTACT` |
| **`extract_and_account`** (`T ! WireErr`) | 52 B (18 insns, `clc`/`stc` `CF=1` ABI) | **104 B (26 words, `cmn`/`cmp wzr` `C=1` ABI)** | `CARRY_FLAG_ABI`, 2 `QF_LIA` checks elided |
| **Docked C11 `step_counter`** (Dev vs. U5 Elided) | `jo` guarded -> U5 elided | **40 B (10 words) -> 24 B (6 words, `-40.0%` size)** | `C11_UB_FREE`, overflow trap preserves `*counter` |
| **Zero-Linker `ELF64` Header Overhead** | 120 B (`Elf64_Ehdr` + `Elf64_Phdr`, 4 KiB align) | **120 B (`Elf64_Ehdr` + `Elf64_Phdr`, 64 KiB ARM64 align)** | Deterministic zero-timestamp reproducible image |

### Binary Header Alignment Specification

ARM64 native execution mandates 64 KiB page alignment for virtual memory translation tables (`p_align = 0x10000`). The zero-linker builder guarantees reproducible image emission without dynamic relocations (`.rela.dyn`), string tables (`.strtab`), or section headers (`.shstrtab` stripped at Stratum 0).

```text
+---------------------------------------------------------------------------------------------------+
|                        Minimal Dual-ISA Native ELF64 Layout (Zero-Linker)                         |
+------------------+---------+----------------------------------------------------------------------+
|  Offset Range    | Size    | Structural Purpose                                                   |
+------------------+---------+----------------------------------------------------------------------+
|  0x0000 - 0x003F | 64 B    | Elf64_Ehdr (e_machine: 0x3E for x86-64 / 0xB7 for AArch64)           |
|  0x0040 - 0x0077 | 56 B    | Elf64_Phdr (PT_LOAD, PF_R | PF_X, p_vaddr = 0x400000)                |
|  0x0078 - 0x007F | 8 B     | Padding / Alignment Sizing Pad                                       |
|  0x0080 - 0x00BF | 64 B    | Embedded UlscCapsule Binary Metadata Block                           |
|  0x00C0 - END    | Varied  | Pure Direct-Emitted Native Text Payload                              |
+------------------+---------+----------------------------------------------------------------------+
```
