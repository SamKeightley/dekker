# `poc/` — Tier 2 C11/C23 Guard-Paged Runtime

[`dekker_region.h`](./dekker_region.h) is the live Tier 2 C runtime header linked by **both** `dekker0` and `dekker1` (`-I poc`), alongside 10 zero-`malloc` companion headers ([`dekker_region_par.h`](./dekker_region_par.h), [`dekker_compress.h`](./dekker_compress.h), [`dekker_hardening.h`](./dekker_hardening.h), [`dekker_interned.h`](./dekker_interned.h), [`dekker_pageflip.h`](./dekker_pageflip.h), [`dekker_replay.h`](./dekker_replay.h), [`dekker_sandbox.h`](./dekker_sandbox.h), [`dekker_silicon.h`](./dekker_silicon.h), [`dekker_tasks.h`](./dekker_tasks.h), [`dekker_trace.h`](./dekker_trace.h)) and 11 matching `test_*.c` harnesses.

## Local Invariants

- **Zero `malloc` & Guard Pages:** Reserve address space lazily via OS virtual memory (`mmap`/`VirtualAlloc`) with `>= 64 KiB` (`DK_MIN_GUARD_GAP`) unmapped guard pages between column buffers.
- **Handle Packing & TMR Voting:** Preserve `DkId` 22-bit slot / 10-bit epoch bit layout (`DK_ID_NONE = 0`) and branchless 3-bank `[Tmr]` majority voting.
- **Dual-Stage Impact:** Every edit to [`dekker_region.h`](./dekker_region.h) affects emitted C from both `dekker0` and `dekker1`.

## Local Verification

- **Smoke Benchmark:** Compile and run [`bench_region_vs_aos.c`](./bench_region_vs_aos.c) with arguments `4096 10`.
- **Harnesses & Strict Flags:** Compile and run affected `test_*.c` harnesses under `-std=c11` and `-std=c2x` with `-Wall -Wextra -Wpedantic -Werror` (Clang/GCC) and MSVC `/std:c11`.
- **Sanitizers:** Run ASan/UBSan on memory layout edits and TSan on [`dekker_region_par.h`](./dekker_region_par.h) or [`dekker_tasks.h`](./dekker_tasks.h) concurrency edits.

## Landmines

- **Legacy `plane` C ABI:** Keep existing `plane` C struct field names intact for C ABI compatibility with existing callers/harnesses, but never introduce `plane` terminology into `.dk` code or new public APIs.
