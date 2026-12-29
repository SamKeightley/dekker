# 19 — Standard Library Audit & Five-Ring OS/Freestanding `bck.*` Specification

← [18 — Canonical Clean C-Brace Syntax Guide](./18-COMPREHENSIVE-DUAL-SYNTAX-GUIDE.md) · `Index` (`./INDEX.md`) · Next: `20 — Research Data Structures & Algorithms →` (`./20-NOVEL-ALGORITHMS-AND-DATA-STRUCTURES.md`)

---

## 1. Lessons from Existing Standard Libraries

| Ecosystem | Standout Pattern Adopted | Historic Trap Structurally Avoided |
| :--- | :--- | :--- |
| **Rust (`core`/`std`)** | OS-free `core` ring usable in kernels/firmware; UTF-8 `Str` vs. `Slice[u8]` separation; `Option` & value errors. | 6-string type proliferation (`String`/`&str`/`CStr`/`OsStr`/`PathBuf`) and ambient `std::fs`/`std::net` inside libraries. |
| **Go & C# (.NET 9/10)** | Small structural `Reader`/`Writer` traits, built-in endian readers (`buf.u32_le`), injectable clocks, batteries-included crypto. | Global mutable singletons (`http.DefaultClient`), implicit `nil` interface traps, and `Read` vs. `ReadAsync` duplication. |
| **C / C++ (`libc` / `STL`)** | Transparent memory layout and zero-cost contiguous spans. | Null-terminated `char*`, global `errno`/`strtok`, node-allocated `std::unordered_map`, locale-locked `<iostream>`, backtracking ReDoS `<regex>`. |
| **Zig, Pony & Elixir** | Explicit fallible allocation (`! AllocErr`), root capability attenuation (`Pony`), and **Subject-First** argument ordering for `\|>` pipes. | Manual `allocator` argument noise on every string helper when scoped `Arena` handles suffice. |

---

## 2. The Five Concentric Zero-Ambient Rings of `bck.*`

Rings `0`–`2` require **zero OS, zero MMU, and zero global heap**—operating over caller-provided static slabs or scoped arenas with fallible `T ! AllocErr` / `PoolFull` returns so kernel, firmware, and userspace share the exact same core libraries:

| Ring | Namespace | Authority & Storage Contract | Core Modules |
| :---: | :--- | :--- | :--- |
| **Ring 0** | **`bck.core`** | `using []` (`[UnsafeHw]` for `mmio`/`ffi`); caller-provided memory only | Fixed scalars, SI/IEC/currency `[units]`, `Option`, `T ! E`, `Slice[T]`, `Str` (23B inline SSO), `Endian` (`u16[le]..u64[be]`), `Mmio[T]`, `SpscRing[T, N]`, safe `CAbi` wrappers. |
| **Ring 1** | **`bck.math`** | `using []` (100% pure & deterministic) | `DetFloat` (strict IEEE-754), `Affine[@Frame]` (`Point`, `Vec3`, `Rotor`), `Conserved[T]` (remainder-exact splits), `Crypto` (`secret` BLAKE3, ChaCha20-Poly1305, Ed25519, volatile wipe). |
| **Ring 2** | **`bck.data`** | `using []`; caller-provided slabs + fallible `! AllocErr` / `! PoolFull` | `Pool[T]` (`Link[T @G]` generational lifecycle), `SealedPool[T, Cap2K]`, `Columnar[Schema, N]`, `Vec[T]`, `SwissMap[K, V]`, linear-time Thompson `Regex`, zero-copy wire `Codec`. |
| **Ring 3** | **`bck.sys`** | Explicit OCap `using [Fs, Net, Clock, Rng, Console]` | Branded `Clock[@Mono \| @Tai \| @Utc]`, durable `Fs` (`ReadFile`, `WriteDir`, real `fsync` barriers), Sans-I/O `Net` state machines, bounded `Channel[T, Cap, Policy]`, `Cli`. |
| **Ring 4** | **`bck.frontier`** | Research extensions (post-sequential baseline) | `Dst` (deterministic simulation handler for Ring-3 effects), finite-enum `Telemetry`, `DmaTicket` buffer pinning, research `Diachronic` `morph` readers. |

### Safe `extern "C"` Boundary Rule (Preventing FFI Undefined Behavior)
Crossing into C (`bck.core.ffi`) requires `using [UnsafeHw]` at the raw binding declaration and enforces three wrapper laws before exposing a safe function:
1. Raw C pointers (`CPtr[T]?`) default to **nullable** and must be unpacked via `must ptr.non_null() else fail ...` into a bounded `Slice[T]` copied or borrowed exclusively for the synchronous call duration.
2. `Link[T @G]` and `secret` values cannot be passed across `extern "C"` unless explicitly marshaled.
3. C callbacks accept only stateless functions or `@tail` capability thunks pinned to a live lexical `arena` scope (no unwinding or fiber suspension across C stack frames).

---

## 3. Canonical Clean C-Brace Standard-Library Showcase (`.bck`)

Notice how `Volatile -> Flushed -> Anchored` durability typestates in `bck.sys.fs` are gated strictly behind real OS `fsync_file()` and `fsync_parent_dir()` barriers, and every allocation (`SwissMap.with_slab`) is fallible and explicit:

```rust
@profile(systems)
module audit.rollup exports [rollup_verified]

import bck.math.crypto
import bck.data.swiss_map

fn rollup_verified(
    in_file : ReadFile,
    out_dir : WriteDir,
    mac_key : secret Slice[u8, 32]
) -> usize ! AppErr using [Fs, Clock, Telemetry] {
    let t0  := Clock.now_mono()
    let raw := in_file.read_bytes()?
    must raw.len >= 32 else fail TruncatedInput

    let body := raw.slice(0, raw.len - 32)
    let tag  := raw.slice(raw.len - 32, 32)
    must crypto.verify_blake3_mac(secret mac_key, body, tag) else fail BadSignature

    arena work {
        var totals := SwissMap.with_arena[u64, i64[aud_cents]](@region work, @cap 1024)?
        for rec in body.chunks_exact(16) {
            let acct := rec.u64_le(0)
            let amt  := rec.i64_le(8)[aud_cents]
            totals.add_or_insert(acct, amt)?
        }

        // Typestate transitions advance ONLY across real OS fsync barriers:
        let staged   := out_dir.create_temp("totals.bin.tmp", totals.encode_le(@region work))?
        let flushed  := staged |> Fs.fsync_file()?                        // @Volatile -> @Flushed
        let anchored := flushed |> Fs.atomic_rename_and_fsync_dir("totals.bin")? // @Flushed -> @Anchored

        Telemetry.record_ok(@op OpKind.Rollup, @bytes anchored.size, @dt Clock.now_mono() - t0)
        return totals.len
    }
}
```
