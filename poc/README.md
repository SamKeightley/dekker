# Dekker Memory Region Allocator — C23 Proof-of-Concept & Benchmark

> [← Documentation Hub](../docs/README.md) · [Why `plane` Became `region`](../docs/rationale/03-memory-regions-over-flat-heaps.md)

This directory contains the standalone C23 reference implementation of Dekker's **Virtual-Memory Guard-Paged Memory Region** runtime (`dekker_region.h`), **10 companion runtime headers** (`dekker_region_par.h`, `dekker_silicon.h`, `dekker_compress.h`, `dekker_interned.h`, `dekker_pageflip.h`, `dekker_replay.h`, `dekker_sandbox.h`, `dekker_hardening.h`, `dekker_tasks.h`, `dekker_trace.h`), **11 standalone `test_*.c` verification harnesses**, and the AoS vs. SoA benchmark (`bench_region_vs_aos.c`). *(The filenames `dekker_region.h` and `bench_region_vs_aos.c` are preserved from the initial PoC for runtime include compatibility after the `plane` → `region` keyword rename.)*

In addition to proving the performance and hardware-safety thesis of the Dekker Memory Region model, `dekker_region.h` serves as the Tier-2 C23 runtime header linked by both the Stage 0 (`dekker0`) and Stage 1 (`dekker1`) compilers.

## What This PoC Verifies

1. **Lazy Virtual-Memory Reservation & Hardware Guard Pages:** Reserves contiguous virtual space (`VirtualAlloc(MEM_RESERVE, PAGE_NOACCESS)` on Windows; `mmap(PROT_NONE)` on POSIX) with permanent **>= 64 KiB unmapped guard gaps** isolating metadata, every SoA column, and every `[Tmr]` replica bank. Physical pages commit lazily in 64 KiB-aligned increments on spawn. The test suite deliberately writes 1 byte past Column 0 and proves the hardware MMU traps it before Column 1 is touched.
2. **32-Bit Packed `Id<P>` Handles & ABA Immunity:** 22-bit slot index (up to 4,194,304 slots) + 10-bit generation epoch (`0` reserved as `DK_ID_NONE` niche). Verifies that destroying and re-spawning the same slot rejects stale handles.
3. **O(1) 2-Level Summary `TZCNT` Compaction:** Locates the lowest non-full 64-slot block via hardware `TZCNT`/`_BitScanForward64` so active entities naturally compact toward index `0`.
4. **`[Tmr]` Radiation-Hardened Majority Voting & SEU Scrubbing:** Allocates 3 spatially separated, guard-paged banks per column. Injects 1,000 simulated cosmic-ray single-bit flips across random banks, verifies 100% bit-exact reads via branchless majority voting `(a & b) | (b & c) | (a & c)`, and heals all 1,000 faults deterministically via `dk_tmr_scrub_col_u32`.
5. **Dual-Path `TZCNT` + Unmasked SIMD Iteration:** Skips empty 64-slot blocks in 1 cycle (`word == 0`), executes unmasked `restrict` SIMD loops on full blocks (`word == ~0ULL`), and steps directly over sparse live slots via `TZCNT` + `BLSR`.

## Build & Run

Run these commands from the repository root.

### Windows (MSVC Developer Prompt)
```powershell
cl /std:clatest /O2 /W4 /arch:AVX2 poc\bench_region_vs_aos.c /Fe:poc\bench_region_vs_aos.exe
.\poc\bench_region_vs_aos.exe
```

### Windows (Clang / MinGW GCC)
```powershell
clang -std=c23 -O3 -march=native -Wall -Wextra -Wpedantic poc/bench_region_vs_aos.c -o poc/bench_region_vs_aos.exe
.\poc\bench_region_vs_aos.exe
```

### Linux / macOS (GCC or Clang)
```bash
# GCC 14+ / Clang 18+ (-std=c23) or GCC 12/13 (-std=c2x)
gcc -std=c23 -O3 -march=native -Wall -Wextra -Wpedantic -Werror poc/bench_region_vs_aos.c -o poc/bench_region_vs_aos -lm
./poc/bench_region_vs_aos
```

Optional CLI arguments: `./poc/bench_region_vs_aos [entity_count] [sweep_iterations]` (defaults: `262144` entities, `400` sweeps).

## Reference Verification Results (Linux x86_64, GCC 12 `-std=c2x -O3 -march=native`)

All four verification gates pass with zero compiler warnings (`-Wall -Wextra -Wpedantic -Werror`) and bit-exact checksum verification across contenders:

| Benchmark (`N = 262,144` x `400` sweeps) | Total (ms) | ns / entity | Speedup vs. C AoS |
|---|---:|---:|---:|
| C AoS (128B contiguous struct, 100% dense) | 2388.53 | 22.779 | 1.00x |
| C OOP Heap (shuffled `malloc`, 100% dense) | 2272.24 | 21.670 | 1.05x |
| **Dekker Region (SoA + SIMD, 100% dense)** | **187.77** | **1.791** | **12.72x** |
| **Dekker Region + `[Tmr]` PosX (100% dense)** | **532.67** | **5.080** | **4.48x** |
| C AoS Filtered Query (`max PosX`) | 814.97 | 7.772 | 1.00x |
| **Dekker Region Fused Query (SIMD)** | **156.33** | **1.491** | **5.21x** |
| C AoS Sparse (50% alive) | 727.87 | 6.942 | 1.00x |
| **Dekker Region Sparse (50% `TZCNT`+`BLSR`)** | **119.24** | **1.137** | **6.10x** |
| C AoS Clustered Sparse (2.5% live) | 720.73 | 6.873 | 1.00x |
| **Dekker Region Zero-Word Skip (2.5% live)** | **12.84** | **0.122** | **56.13x** |
