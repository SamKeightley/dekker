# 14 - Spec 11: ISO C11 & C23 Surface Docking (`ulsc cc`, Skin 4) & Upward UB Condensation

## 1. Architectural Goal: C11 as Skin 4 Over Plane-0 ULSC (Zero-FFI Legacy Docking)

Billions of lines of battle-tested systems software (kernels, codecs, cryptographic primitives, embedded drivers, numeric libraries) live in ISO C11/C23. Traditional replacement languages force a painful binary choice:

- **Opaque FFI Boundary:** Link precompiled `.o`/`.a` C blobs across an unverified ABI curtain—losing inlining, interprocedural register-clobber masks (U2), spatial separation proofs, and constant-time secret side-channel checking.
- **Manual Rewrite:** Spend years hand-porting working C code into an unfamiliar borrow-checked or garbage-collected dialect.

`ulsc cc` (`crates/ulsc-c11` + `SkinId::IsoC11`) solves both problems simultaneously by treating a disciplined systems subset of ISO C11/C23 as **Skin 4** over the exact same **16-byte Plane-0 `UlscNode` RVSDG** and **64-byte `UlscCapsule` silicon condenser**:

- Existing `.c` files compile directly through `ulsc-c11 -> ulsc-core -> ulsc-condense`, inheriting **upward Undefined Behavior (UB) verification**, **interprocedural 64-bit register clobber bitmasks**, and **zero-FFI cross-skin inlining** with `.bck`, `.dek`, `.pyk`, and `.rsk` modules.
- Legacy C functions can be losslessly inspected or lifted into safe `.bck`, `.dek`, `.pyk`, or `.rsk` syntax via `ulsc lens --from=c --to=dek|pyk|bck|rsk`.

## 2. Formal Semantic Mapping: ISO C11 Qualifiers <-> Separation Logic Droplets (`&*`)

Mainstream C compilers treat pointers as raw virtual addresses into a single monolithic memory array, relying on fragile type-based alias analysis (TBAA) heuristics. `ulsc-c11` maps ISO C11 §6.7.3.1 qualifiers directly onto Bit-Vector Separation Logic (`&*`) and Plane-0 capabilities:

| ISO C11 Parameter / Construct | Plane-0 ULSC Lowering | Stratum-0 `.ulsc` Droplet Contract | Verification Behavior |
| --- | --- | --- | --- |
| `const T * restrict p` | `Cap::Val` (in second-class projection) | `reg(p : ptr(Blk_p, 0)) &* mem(Blk_p, R)` | Disjoint read-only slice; unlocks SIMD vectorization |
| `T * restrict p` | `Cap::Mut` (inout second-class projection) | `reg(p : ptr(Blk_p, 0)) &* mem(Blk_p, RW)` | Disjoint writable block; unlocks RFO-free streaming |
| `T * a, T * b` (unqualified multi-ptr write) | `C11Diag::UnprovenPointerSeparation` | Missing `&*` separating conjunction | Rejects in strict mode (`ULSC-E031`) or inserts alias fence |
| `a + b`, `a - b`, `a * b` (signed int) | Checked `Opcode::Add`/`Sub`/`Mul` | `flag(OF / V == sadd_ovf32(a, b))` | Bubbles `C11_SIGNED_OVERFLOW_UB` or elides trap (U5) |
| `sbox[secret_idx]` / `if (secret_k)` | `SecTaint::Secret` dataflow | `taint(idx : Public)` required by load/branch | Fails closed with `ULSC-E920` `C11SecretCacheLeak` |

## 3. Upward C11 Undefined Behavior (UB) Bubbling vs. U5 Proof-Unlocked Trap Elision

In standard ISO C11 (§6.5), signed integer overflow (`INT_MAX + 1`) is Undefined Behavior—allowing `gcc`/`clang -O3` to silently assume overflow never happens and delete downstream security checks. `ulsc cc` turns hardware overflow flags (x86-64 `OF` / ARM64 `NZCV.V`) into a two-speed safety contract:

### Worked Trace: `step_counter.c`

```c
int step_counter(int * restrict counter, int delta) {
    int next = *counter + delta;
    *counter = next;
    return next;
}
```

### Execution Pathways

1. **Unbounded C11 Call Context (`--mode=dev` / Unproven Library Entry):**
   - `ulsc-c11` infers `counter -> Cap::Mut` (`inout i32`) and `delta -> Cap::Scalar` (`i32`), verifies `&*` separation, and bubbles up `C11_SIGNED_OVERFLOW_UB(step_counter): prove not sadd_ovf32(counter, delta)`.
   - Instead of allowing silent memory corruption when `*counter == INT_MAX` and `delta == 1`, the native backend emits a 1-cycle overflow check (`jo .ovf_trap` on x86-64; `adds w8, w8, w1` + `b.vs .ovf_trap` on ARM64) before writing back to `*counter`, returning `CF = 1` / `NZCV.C = 1` (`0xE11`) with `*counter` uncorrupted.

2. **Bounded Caller Context (U5 Proof-Unlocked Branch Deletion):**
   - When caller intervals or `requires` contracts establish `counter` in `[0, 10000]` and `delta` in `[0, 100]`, `Interval32::add` proves `[0, 10100]` fits strictly inside `[-2147483648, 2147483647]`.
   - `sadd_ovf32` folds statically to `false`: `undischarged_vc_count` drops to `0`, `ULSC_PROP_C11_UB_FREE` sets in the 64-byte `UlscCapsule`, and the backend deletes `jo` / `b.vs` plus the cold error tail—shrinking ARM64 machine code from 40 bytes (10 words) down to 24 bytes (6 words, `-40.0%` size).

## 4. Cross-Skin Lifting (`ulsc lens --from=c`)

Because `step_counter.c` docks onto Plane-0 `UlscArena` + `WordInterner`, teams migrating legacy C modules can project them directly into any idiomatic ULSC skin:

### Lifted `.bck` (Strict `k=1` LL(1) Precision Brace)

```text
fn step_counter(counter : inout i32, delta : i32) -> i32 {
    let next := counter + delta
    counter <- next
    return next
}
```

### Lifted `.pyk` (Pythonic Significant-Indentation Skin)

```python
pub def step_counter(counter: inout[i32], delta: i32) -> i32:
    next_val = counter + delta
    counter = next_val
    return next_val
```

### Lifted `.dek` (C#-Ergonomic Brace Skin)

```csharp
public i32 StepCounter(inout i32 counter, i32 delta) {
    var next = counter + delta;
    counter = next;
    return next;
}
```
