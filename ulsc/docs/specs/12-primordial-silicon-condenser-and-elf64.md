# **12 \- Spec 10: Primordial Soup Condenser (csc-pi0), Direct x86-64 Byte Emitter & Zero-Linker ELF64 Backend**

## **1\. Closing the Full Vertical Stack: Silicon Droplets \<-\> Plane-0 Core \<-\> Human Skins**

With the addition of crates/csc-pi0 and crates/csc-codegen-native in csc-workspace v0.3 (csc\_workspace\_v3\_pi0\_native.zip), the Canonical Semantic Core (CSC) now spans the entire vertical stack without depending on LLVM, an external C compiler, an external assembler (`as`), or an external system linker (`ld`):

```

  Human Muscle-Memory Skins (.bck LL(1) | .dek C# | .pyk Pythonic | .rsk Rust | .csci Cone)
|---|---|---|
                                         |  Bidirectional Lenses (`csc-lens`)
                                         v
            Plane-0 Canonical Semantic Core (16B `CscNode` RVSDG + BCAST Digests)
                                         ^
                                         |  Direct Lowering + Upward CHAM Condensation
                                         v
       Stratum-0 Primordial Silicon Soup (`csc-pi0` + `csc-codegen-native` + Skin `-1` Asm)
                                         |
                     +-------------------+-------------------+
                     v                                       v
       In-Memory `mmap` JIT REPL (<1 ms)        Standalone Zero-Linker `ELF64` (480 B)
```

The unified pipeline couples structural language representations directly with mechanical execution targets. By bypassing multi-pass intermediate representation (IR) serialization and generic platform abstraction layers, compilation operates directly on regional value-state dependency graphs (RVSDG) and lowers into validated hardware operation streams within single-digit millisecond latency budgets.

## **2\. Crate `csc-pi0`: The 64-Byte `Pi0CondensedSummary` Hardware Physics Capsule**

Every instruction emitted by `X64DirectEmitter` simultaneously emits a typed SiliconOp droplet into csc\_pi0::condense\_silicon\_stream. During single-pass O(N) emission, transient hardware wires (`CF`, `OF`, `ZF`) and masked index hazards react and condense into an exact 64-byte cache-line-aligned Pi0CondensedSummary attached to each `NativeThunk`:

```
#[repr(C, align(64))]
pub struct Pi0CondensedSummary {
    pub gp_clobber_mask: u64,           // 0x00: Exact touched GP regs (drives U2 zero-spill RegCall)
    pub simd_clobber_mask: u64,         // 0x08: Exact touched YMM/ZMM/V vector registers
    pub nominal_wcet_cycles: u32,       // 0x10: Condensed straight-line / loop-body cycle sum
    pub fuel_checkpoint_max_delta: u32, // 0x14: Verified <= 256 cycles for Menhir Pass-5 fuel
    pub peak_stack_frame_bytes: u32,    // 0x18: Static stack depth (feeds @isr MaxStack verification)
    pub assurance_flags: u32,           // 0x1C: CT_CLEAN | C11_UB_FREE | STACK_BALANCED | CF_ABI...
    pub undischarged_vc_count: u32,     // 0x20: 0 once QF_LIA / KnownBits discharges all VCs
    pub elidable_guard_count: u32,      // 0x24: Count of `jo`/`jc` branches proven dead (U5)
    pub read_block_mask: u64,           // 0x28: Condensed Separation-Logic ReadMask
    pub write_block_mask: u64,          // 0x30: Condensed Separation-Logic WriteMask
    pub secret_taint_out_mask: u64,     // 0x38: Return registers carrying `secret` taint
}
const _: () = assert!(core::mem::size_of::<Pi0CondensedSummary>() == 64);
```

### **Six Fail-Closed Hardware Invariants Enforced at Stratum 0**

* **Globally Pinned Executive Registers (`R14` / `R15`):** Any instruction attempting to overwrite `R14` (`@tail` evidence / `CoreShard*`) or `R15` (Menhir deterministic cycle fuel) fails closed with `Pi0Violation::PinnedRegisterClobbered`.
* **Constant-Time `secret` Silicon Whitelist:** Any `SecTaint::Secret` operand reaching an indexed memory address (`LoadMasked32`), variable-latency divider (`VarTimeDiv` / `idiv`), or conditional branch (`BranchCond`) fails closed with `Pi0Violation::SecretTimingOrCacheLeak`—while branchless `cmovcc` (`CmovBranchless`) and `xor r, r` architectural zeroing pass cleanly.
* **Volatile Secret Stack-Wipe Gate:** Spilling a `Secret` register onto `[rsp + disp]` inserts `disp` into `dirty_secret_slots`; executing `Ret` before `VolatileZeroSlot` fails closed with `Pi0Violation::UnwipedSecretStackSlot`.
* **Spectre-PHT Power-of-Two Coordinate Masking:** Dynamic `LoadMasked32` requires `idx` to hold an active `pow2_masked` token from `and idx, (2^k - 1)` (and automatically invalidates that token when `mov esi, [rdi + rsi*8 + 4]` overwrites `rsi` with the next unmasked hop!).
* **Exact Stack Balance & `@isr` Depth Accounting:** Tracks `StackAdjust` across the frame and rejects non-zero `rsp` delta at `Ret` (`StackImbalanceAtExit`).
* **Menhir 256-Cycle Deterministic Fuel Window:** When `enforce_menhir_fuel` is enabled, any un-yielded instruction sequence exceeding 256 nominal cycles fails closed with `MenhirFuelWindowExceeded`.

## **3\. Crate `csc-codegen-native`: Direct x86-64 Machine Bytes vs. GCC `-O3`**

In `csc_native_pi0_suite.py` and `crates/csc-codegen-native`, our two benchmark functions (`sum_graph_hops` and extract\_and\_account) lower directly to x86-64 machine bytes using the native **CPU Carry-Flag Error ABI (`CF = 0` Ok in `EAX`, `CF = 1` Fail error tag in `EAX`)** and `QF_LIA` dominator bounds-check elision.

### **Measured Machine-Code Footprint Comparison (x86-64)**

| Compiled Function / Artifact | GCC 12.2 \-O3 (Best C23 Switch Profile) | csc-codegen-native Direct Bytes | Measured Footprint Delta |
| :---- | :---- | :---- | :---- |
| **`sum_graph_hops`** (`Mask32` cyclic traversal) | 54 bytes (18 insns) | **33 bytes (12 insns)** | **\-38.9% smaller `.text`** |
| **`extract_and_account`** (`T ! WireErr` \+ `Telemetry`) | 86 bytes (24 insns, pointer-out ABI) | **52 bytes (18 insns, `CF=1` Carry-Flag ABI)** | **\-39.5% smaller `.text`, 0 B `.eh_frame`** |
| **Standalone Self-Testing Linux `ELF64` Binary** | \~16,100 bytes (standard `gcc` glibc dynamic ELF) | **480 bytes total on disk** (120 B ELF header \+ 360 B code/rodata) | **\~33.5x smaller standalone executable** |

### **Exact Emitted Machine Bytes & "Skin `-1`" Assembly Lens (`extract_and_account`)**

```
; === Skin -1 (Assembly & Pi_0 Silicon Capsule) for `net.wire_graph::extract_and_account` ===
; CodeSize=52B | NominalWCET=24 cyc | ElidedGuards=2 | Clobbers={rax, rcx, eflags} | Flags=0x3f
  0x00: 4883fe08        cmp rsi, 0x8                      ; sets CF=1 if buf_len < 8
  0x04: 7220            jb +32                            ; -> 0x26 (.fail_trunc)
  0x06: 813f42434b4e    cmp DWORD PTR [rdi], 0x4e4b4342   ; QF_LIA elided slice check #1!
  0x0c: 751f            jne +31                           ; -> 0x2d (.fail_magic)
  0x0e: 0fb74704        movzx eax, WORD PTR [rdi+0x4]     ; QF_LIA elided slice check #2!
  0x12: 488d4808        lea rcx, [rax+0x8]
  0x16: 4839ce          cmp rsi, rcx                      ; sets CF=1 if buf_len < 8 + pay_len
  0x19: 720b            jb +11                            ; -> 0x26 (.fail_trunc)
  0x1b: 4883420001      add QWORD PTR [rdx+0x0], 0x1      ; static_mono Telemetry.frames_ok++
  0x20: 48014208        add QWORD PTR [rdx+0x8], rax      ; static_mono Telemetry.bytes_ok += pay_len
  0x24: f8              clc                               ; CF = 0 (Ok!)
  0x25: c3              ret
  ; --- Cold out-of-line error exits (0 unwind tables!) ---
  0x26: b801000000      mov eax, 0x1                      ; WIRE_ERR_TRUNCATED
  0x2b: f9              stc                               ; CF = 1 (Fail!)
  0x2c: c3              ret
  0x2d: b802000000      mov eax, 0x2                      ; WIRE_ERR_BAD_MAGIC
  0x32: f9              stc                               ; CF = 1 (Fail!)
  0x33: c3              ret
```

Notice the U2 interprocedural register win exposed by Pi0CondensedSummary: extract\_and\_account clobbers only {rax, rcx, eflags} (gp\_clobber\_mask \= 0x1\_0003). An internal CSC caller loop knows in O(1) time that `rdx`, `rsi`, `rdi`, `r8..r13`, and all `xmm0..xmm15` registers survive untouched across the call with zero defensive stack spills.

## **4\. Dual Execution Verification: Live `mmap` JIT REPL & 480-Byte Standalone ELF64**

`csc_native_pi0_suite.py` verifies the emitted machine bytes through three independent hardware/tooling oracles:

* **GNU `objdump -D` Cross-Check:** Disassembles raw emitted machine bytes with `/usr/bin/objdump -D -b binary -m i386:x86-64 -M intel`, confirming 1-to-1 instruction identity with `csc-lens`'s built-in **Skin `-1`** renderer.
* **In-Memory `mmap(PROT_READ | PROT_EXEC)` JIT REPL (`S1`):** Maps both raw thunks directly into executable memory (plus a 19-byte `setb dl` Carry-Flag inspection bridge) and executes valid \+ adversarial wire packets directly from memory—matching the C23 GCC oracle bit-for-bit across both `EAX` payloads and CPU `CF` flag states.
* **480-Byte Zero-Linker Standalone Linux `ELF64` Execution (`B5`/`B8`/`S4`):** Packages a deterministic 120-byte `Elf64_Ehdr + Elf64_Phdr` header plus raw x86-64 machine code and test packets with zero timestamps, zero section-header bloat, and zero `ld`/`libc` dependencies, executing natively on Linux x86-64 to print `ELF64-DIRECT-OK hops=230 cf_abi=verified` and exit with status `0`.

