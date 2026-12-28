/*
 * bench_region_vs_aos.c — Dekker Memory Region Verification & Benchmark Harness
 *
 * SPDX-License-Identifier: MIT
 *
 * Part 1: Verification Suite
 *   - Test 1: 32-bit packed Id<P> lifecycle, ABA epoch rejection, O(1) lowest-slot compaction
 *   - Test 2: Lazy virtual-memory page commitment (0 physical bytes until spawned)
 *   - Test 3: [Tmr] Cosmic-Ray SEU injection (1,000 random single-bank bit-flips) ->
 *             100% bit-exact majority-voted reads + deterministic scrub healing
 *   - Test 4: Hardware MMU Guard-Page Fault proof (writing 1 byte past Column 0
 *             triggers SIGSEGV / ACCESS_VIOLATION without touching Column 1)
 *
 * Part 2: Head-to-Head Benchmarks (Default: N = 262,144 entities x 400 sweeps)
 *   - Idiomatic C AoS (128-byte Entity struct in contiguous malloc slab)
 *   - Idiomatic C OOP Heap-Fragmented Objects (Entity** shuffled malloc per entity)
 *   - Dekker Guard-Paged Memory Region (SoA restrict columns + dual-path TZCNT/SIMD):
 *       * 100% dense (unmasked SIMD fast path)
 *       *  50% sparse (TZCNT + BLSR path vs AoS branch)
 *       *   5% sparse (1-cycle 64-slot zero-word skip)
 *       * 100% dense with [Tmr] radiation-hardened majority voting on PosX
 *   - Fused Relational Query: `query(d) |> where(e => e.Flags[0]) |> max(e => e.PosX)`
 */

#if !defined(_WIN32)
#ifndef _DEFAULT_SOURCE
#define _DEFAULT_SOURCE
#endif
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#endif

#include "dekker_region.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>

#ifdef _WIN32
#include <malloc.h>
#include <windows.h>
#else
#include <errno.h>
#include <signal.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#endif

/* -------------------------------------------------------------------------
 * High-Resolution Monotonic Timer
 * ------------------------------------------------------------------------- */

static double now_sec(void) {
#ifdef _WIN32
    static LARGE_INTEGER freq = {0};
    if (freq.QuadPart == 0) QueryPerformanceFrequency(&freq);
    LARGE_INTEGER t;
    QueryPerformanceCounter(&t);
    return (double)t.QuadPart / (double)freq.QuadPart;
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
#endif
}

/* Deterministic SplitMix64 PRNG for reproducible tests & shuffled heap */
static uint64_t rng_state = 0xD3CC3700BEEF1234ULL;
static uint64_t rng_next(void) {
    uint64_t z = (rng_state += 0x9E3779B97F4A7C15ULL);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    return z ^ (z >> 31);
}

/* -------------------------------------------------------------------------
 * Realistic 128-Byte C AoS Entity (Telemetry / Game / Robotics Record)
 * ------------------------------------------------------------------------- */

typedef struct EntityAoS {
    alignas(64) float pos_x;          /*  4B — 64B cache-line aligned struct */
    float    pos_y, pos_z;            /*  8B — hot kinematics */
    float    vel_x, vel_y, vel_z;     /* 12B — hot kinematics */
    uint32_t flags;                   /*  4B — bit 0 = armed, bit 31 = alive */
    uint32_t entity_id;               /*  4B */
    float    health;                  /*  4B */
    float    mass;                    /*  4B */
    double   last_update_tai;         /*  8B */
    uint64_t ai_state[6];             /* 48B — cold state polluting AoS cache lines */
    uint32_t cold_meta[8];            /* 32B — total = 128 bytes (2 cache lines) */
} EntityAoS;

static_assert(sizeof(EntityAoS) == 128u, "EntityAoS must be exactly 128 bytes");

/* Dekker SoA Plane column indices matching the exact same hot fields */
enum {
    COL_POS_X = 0,
    COL_POS_Y = 1,
    COL_POS_Z = 2,
    COL_VEL_X = 3,
    COL_VEL_Y = 4,
    COL_VEL_Z = 5,
    COL_FLAGS = 6,
    COL_COUNT = 7
};

/* -------------------------------------------------------------------------
 * Hardware Guard-Page Fault Test (Proves PROT_NONE / PAGE_NOACCESS Trap)
 * ------------------------------------------------------------------------- */

#ifndef _WIN32
static bool test_write_fault(volatile uint8_t *guard_probe, bool read_only) {
    (void)read_only;
    fflush(NULL);
    pid_t child = fork();
    if (child < 0) return false;
    if (child == 0) {
        if (signal(SIGSEGV, SIG_DFL) == SIG_ERR ||
            signal(SIGBUS, SIG_DFL) == SIG_ERR) {
            _exit(91);
        }
        *guard_probe = 0xAAu;
        _exit(0);
    }

    int status = 0;
    pid_t waited;
    do {
        waited = waitpid(child, &status, 0);
    } while (waited < 0 && errno == EINTR);
    if (waited != child) return false;
    if (WIFSIGNALED(status)) {
        return WTERMSIG(status) == SIGSEGV || WTERMSIG(status) == SIGBUS;
    }
    return false;
}
#else
static bool test_write_fault(volatile uint8_t *guard_probe, bool read_only) {
#if defined(_MSC_VER) && !defined(__clang__)
    (void)read_only;
    __try {
        *guard_probe = 0xAAu;
        return false;
    } __except (GetExceptionCode() == EXCEPTION_ACCESS_VIOLATION
                    ? EXCEPTION_EXECUTE_HANDLER
                    : EXCEPTION_CONTINUE_SEARCH) {
        return true;
    }
#else
    /* Clang/MinGW on Windows: query VirtualQuery to verify PAGE_NOACCESS / MEM_RESERVE guard */
    MEMORY_BASIC_INFORMATION mbi;
    if (VirtualQuery((const void *)guard_probe, &mbi, sizeof(mbi)) == 0) return false;
    return (mbi.State == MEM_RESERVE) || (mbi.Protect == PAGE_NOACCESS) ||
           (read_only && mbi.Protect == PAGE_READONLY);
#endif
}
#endif

static bool test_guard_page_fault(const DkRegion *p) {
    return test_write_fault(p->cols[COL_POS_X].banks[0] +
                            p->cols[COL_POS_X].bank_reserved_bytes, false);
}

/* -------------------------------------------------------------------------
 * Part 1: Correctness, ABA Safety, TMR SEU Healing & Guard-Page Proof
 * ------------------------------------------------------------------------- */

static bool test_chunks_and_bits(void) {
    DkChunkPool pool = {0};
    DkChunkRange ranges[5] = {{0}};
    const uint32_t lengths[] = {0u, 1u, 8u, 9u, 100u};
    const uint32_t positions[] = {0u, 63u, 64u, 127u, 191u};
    uint64_t a[3] = {0}, b[3] = {0}, dst[3] = {0};
    bool ok = false;
#define CHECK_CHUNK(cond) do { if (!(cond)) { \
    fprintf(stderr, "FAIL: chunk/bit check at line %d: %s\n", __LINE__, #cond); \
    goto cleanup; \
} } while (0)
    CHECK_CHUNK(!dk_chunk_pool_init(&pool, 0u));
    CHECK_CHUNK(dk_chunk_pool_init(&pool, 17u));
    CHECK_CHUNK(sizeof(DkChunkNode) == 64u &&
                ((uintptr_t)dk_region_col_ptr(&pool.plane, 0u) & 63u) == 0u);
    for (uint32_t i = 0u; i < 100u; i++)
        for (uint32_t r = 0u; r < 5u; r++)
            if (i < lengths[r]) CHECK_CHUNK(dk_chunk_push(&pool, &ranges[r], r * 1000u + i));
    CHECK_CHUNK(pool.plane.live_count == 17u);
    CHECK_CHUNK(!dk_chunk_push(&pool, &ranges[2], 999u) && ranges[2].len == 8u);
    CHECK_CHUNK(dk_chunk_push(&pool, &ranges[4], 4100u));
    for (uint32_t r = 0u; r < 5u; r++) {
        uint32_t length = lengths[r] + (r == 4u ? 1u : 0u);
        CHECK_CHUNK(ranges[r].len == length);
        uint32_t item = UINT32_MAX;
        CHECK_CHUNK(!dk_chunk_get(&pool, &ranges[r], length, &item) && item == UINT32_MAX);
        for (uint32_t i = 0u; i < length; i++) {
            CHECK_CHUNK(dk_chunk_get(&pool, &ranges[r], i, &item));
            CHECK_CHUNK(item == r * 1000u + i);
        }
        uint32_t visited = 0u;
        DK_CHUNK_FOREACH(&pool, &ranges[r], value, {
            CHECK_CHUNK(value == r * 1000u + visited);
            visited++;
        });
        CHECK_CHUNK(visited == length);
    }
    for (uint32_t r = 0u; r < 5u; r++) {
        dk_chunk_clear(&pool, &ranges[r]);
        CHECK_CHUNK(ranges[r].head == DK_ID_NONE && ranges[r].tail == DK_ID_NONE &&
                    ranges[r].len == 0u);
    }
    CHECK_CHUNK(pool.plane.live_count == 0u);
    CHECK_CHUNK(dk_chunk_push(&pool, &ranges[0], 42u));
    uint32_t item;
    CHECK_CHUNK(dk_chunk_get(&pool, &ranges[0], 0u, &item) && item == 42u);
    dk_chunk_clear(&pool, &ranges[0]);
    CHECK_CHUNK(pool.plane.live_count == 0u);

    CHECK_CHUNK(dk_bitcol_words(0u) == 0u && dk_bitcol_words(1u) == 1u &&
                dk_bitcol_words(64u) == 1u && dk_bitcol_words(65u) == 2u &&
                dk_bitcol_words(UINT32_MAX) == 67108864u);
    for (uint32_t i = 0u; i < 5u; i++) dk_bitcol_set(a, positions[i], true);
    CHECK_CHUNK(dk_bitcol_popcount(a, 3u) == 5u);
    for (uint32_t i = 0u; i < 5u; i++) CHECK_CHUNK(dk_bitcol_get(a, positions[i]));
    dk_bitcol_set(a, 64u, false);
    CHECK_CHUNK(!dk_bitcol_get(a, 64u) && dk_bitcol_popcount(a, 3u) == 4u);
    dk_bitcol_set(b, 63u, true);
    dk_bitcol_set(b, 64u, true);
    dk_bitcol_set(b, 191u, true);
    dk_bitcol_and_words(dst, a, b, 3u);
    CHECK_CHUNK(dst[0] == (UINT64_C(1) << 63) && dst[1] == 0u &&
                dst[2] == (UINT64_C(1) << 63) && dk_bitcol_popcount(dst, 3u) == 2u);
    dk_bitcol_andnot_words(dst, a, b, 3u);
    CHECK_CHUNK(dst[0] == 1u && dst[1] == (UINT64_C(1) << 63) && dst[2] == 0u);
    dk_bitcol_and_words(b, a, b, 3u);
    CHECK_CHUNK(dk_bitcol_popcount(b, 3u) == 2u);
    dk_bitcol_andnot_words(a, a, b, 3u);
    CHECK_CHUNK(memcmp(a, dst, sizeof(a)) == 0);
    ok = true;
    printf("  [PASS] Chunked ranges and packed bit columns\n");
cleanup:
    dk_chunk_pool_free(&pool);
#undef CHECK_CHUNK
    return ok;
}

static bool test_phase2_primitives(void) {
    const DkColSpec specs[] = {{sizeof(uint32_t), DK_COL_NORMAL},
                               {sizeof(uint64_t), DK_COL_TMR}};
    DkRegion p = {0}, stack = {0};
    DK_ALIGNAS(64) uint8_t backing[4096];
    DK_ALIGNAS(64) uint8_t src[160], dst[160], expected[160];
    uint32_t remap[64], slot;
    bool ok = false;
#define CHECK_PHASE2(cond) do { if (!(cond)) { \
    fprintf(stderr, "FAIL: Phase 2 check at line %d: %s\n", __LINE__, #cond); \
    goto cleanup; \
} } while (0)
    CHECK_PHASE2(!dk_region_frame_reset(NULL) && !dk_region_frame_reset(&p));
    CHECK_PHASE2(dk_region_init(&p, 8192u, specs, 2u, false));
    for (uint32_t i = 0u; i < 4160u; i++)
        CHECK_PHASE2(dk_region_spawn(&p) == dk_id_pack(i, 1u));
    p.generations[0] = DK_EPOCH_MASK;
    CHECK_PHASE2(dk_region_destroy(&p, dk_id_pack(0u, DK_EPOCH_MASK)));
    CHECK_PHASE2(p.retired_count == 1u);
    uint32_t committed = p.committed_slots;
    p.generations[7000] = 7u;
    CHECK_PHASE2(dk_region_freeze_col(&p, 0u));
    CHECK_PHASE2(!dk_region_frame_reset(&p) && p.live_count == 4159u && p.frame_epoch == 0u);
    CHECK_PHASE2(dk_region_unfreeze_col(&p, 0u));
    CHECK_PHASE2(dk_region_frame_reset(&p));
    CHECK_PHASE2(p.live_count == 0u && p.retired_count == 0u && p.high_water_word == 0u &&
                 p.frame_epoch == 1u && p.committed_slots == committed && p.generations[7000] == 7u);
    CHECK_PHASE2(p.summary_l1[0] == UINT64_MAX && p.summary_l1[1] == UINT64_MAX &&
                 p.summary_l2[0] == 3u);
    CHECK_PHASE2(dk_region_spawn(&p) == dk_id_pack(0u, 1u));
    CHECK_PHASE2(dk_region_frame_reset(&p) && p.frame_epoch == 2u);

    size_t needed = dk_region_stack_bytes_needed(64u, specs, 2u);
    CHECK_PHASE2(needed && needed <= sizeof(backing));
    CHECK_PHASE2(dk_region_stack_bytes_needed(1u, specs, 2u) == needed);
    CHECK_PHASE2(!dk_region_stack_bytes_needed(0u, specs, 2u) &&
                 !dk_region_stack_bytes_needed(65u, specs, 2u));
    DkColSpec invalid = {SIZE_MAX, DK_COL_TMR};
    CHECK_PHASE2(!dk_region_stack_bytes_needed(64u, &invalid, 1u));
    CHECK_PHASE2(!dk_region_init_stack(&stack, 64u, specs, 2u, backing + 1, needed));
    CHECK_PHASE2(!dk_region_init_stack(&stack, 64u, specs, 2u, backing, needed - 1u));
    CHECK_PHASE2(dk_region_init_stack(&stack, 64u, specs, 2u, backing, needed));
    CHECK_PHASE2(stack.is_stack_backed && stack.committed_slots == 64u);
    CHECK_PHASE2(!dk_region_freeze_col(&stack, 0u) && !dk_region_freeze_all(&stack));
    for (uint32_t c = 0u; c < 2u; c++)
        for (uint32_t b = 0u; b < (c ? 3u : 1u); b++)
            CHECK_PHASE2(((uintptr_t)stack.cols[c].banks[b] & 63u) == 0u);
    for (uint32_t i = 0u; i < 64u; i++) {
        CHECK_PHASE2(dk_region_spawn(&stack) == dk_id_pack(i, 1u));
        ((uint32_t *)dk_region_col_ptr(&stack, 0u))[i] = i + 10u;
        for (uint32_t b = 0u; b < 3u; b++)
            ((uint64_t *)dk_region_tmr_bank(&stack, 1u, b))[i] = i + 100u + b;
    }
    CHECK_PHASE2(dk_region_spawn(&stack) == DK_ID_NONE);
    CHECK_PHASE2(dk_region_try_get(&stack, dk_id_pack(3u, 1u), &slot) && slot == 3u);
    CHECK_PHASE2(dk_region_destroy(&stack, dk_id_pack(3u, 1u)));
    CHECK_PHASE2(dk_region_compact(&stack, NULL, 0u, remap, 64u));
    CHECK_PHASE2(remap[4] == 3u && ((uint32_t *)dk_region_col_ptr(&stack, 0u))[3] == 14u);
    for (uint32_t b = 0u; b < 3u; b++)
        CHECK_PHASE2(((uint64_t *)dk_region_tmr_bank(&stack, 1u, b))[3] == 104u + b);
    CHECK_PHASE2(dk_region_frame_reset(&stack) && dk_region_spawn(&stack) == dk_id_pack(0u, 1u));
    dk_region_free(&stack);
    CHECK_PHASE2(!stack.vm_base && !stack.is_stack_backed);

    for (size_t i = 0u; i < sizeof(src); i++) src[i] = (uint8_t)(i * 13u);
    for (size_t offset = 0u; offset < 16u; offset++) {
        for (size_t count = 0u; count <= 17u; count++) {
            for (size_t source_offset = 0u; source_offset <= 3u; source_offset += 3u) {
                memset(dst, 0xa5, sizeof(dst));
                memset(expected, 0xa5, sizeof(expected));
                memcpy(expected + offset, src + source_offset, count * 4u + offset);
                dk_stream_copy(dst + offset, src + source_offset, count * 4u + offset);
                CHECK_PHASE2(memcmp(dst, expected, sizeof(dst)) == 0);
            }
            memset(dst, 0xa5, sizeof(dst));
            memset(expected, 0xa5, sizeof(expected));
            uint32_t v32 = UINT32_C(0x89abcdef);
            for (size_t i = 0u; i < count; i++) memcpy(expected + offset + i * 4u, &v32, 4u);
            dk_stream_fill_u32(dst + offset, v32, count);
            CHECK_PHASE2(memcmp(dst, expected, sizeof(dst)) == 0);
            memset(dst, 0xa5, sizeof(dst));
            memset(expected, 0xa5, sizeof(expected));
            uint64_t v64 = UINT64_C(0x0123456789abcdef);
            for (size_t i = 0u; i < count; i++) memcpy(expected + offset + i * 8u, &v64, 8u);
            dk_stream_fill_u64(dst + offset, v64, count);
            CHECK_PHASE2(memcmp(dst, expected, sizeof(dst)) == 0);
        }
    }
    ok = true;
    printf("  [PASS] Frame reset, stack plane, and streaming helpers\n");
cleanup:
    dk_region_free(&stack);
    dk_region_free(&p);
#undef CHECK_PHASE2
    return ok;
}

static bool test_retirement_and_compaction(void) {
    const DkColSpec specs[] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_TMR },
        { sizeof(DkId), DK_COL_NORMAL }
    };
    const DkColSpec dep_specs[] = {
        { sizeof(DkId), DK_COL_NORMAL }, { sizeof(DkId), DK_COL_TMR }
    };
    DkRegion p = {0}, dep = {0};
    DkId ids[192], stale = DK_ID_NONE;
    uint32_t remap[192], slot = 0u;
    bool ok = false;
#define CHECK_PLANE(cond) do { if (!(cond)) { \
    fprintf(stderr, "FAIL: retirement/compaction check at line %d: %s\n", __LINE__, #cond); \
    goto cleanup; \
} } while (0)
    CHECK_PLANE(dk_region_init(&p, 192u, specs, 3u, false));
    CHECK_PLANE(dk_region_init(&dep, 64u, dep_specs, 2u, false));
    for (uint32_t epoch = 1u; epoch <= DK_EPOCH_MASK; epoch++) {
        DkId id = dk_region_try_spawn(&p);
        CHECK_PLANE(dk_id_slot(id) == 0u && dk_id_epoch(id) == epoch);
        if (epoch == 1u) stale = id;
        if (epoch > 1u) CHECK_PLANE(!dk_region_try_get(&p, stale, &slot));
        CHECK_PLANE(dk_region_destroy(&p, id));
        CHECK_PLANE(!dk_region_try_get(&p, stale, &slot));
    }
    CHECK_PLANE(dk_region_retired_count(&p) == 1u && dk_region_live_count(&p) == 0u);
    for (uint32_t i = 1u; i < 192u; i++) {
        ids[i] = dk_region_try_spawn(&p);
        CHECK_PLANE(ids[i] != DK_ID_NONE && dk_id_slot(ids[i]) == i);
    }
    CHECK_PLANE(dk_region_try_spawn(&p) == DK_ID_NONE && dk_region_spawn(&p) == DK_ID_NONE);
    for (uint32_t i = 151u; i < 192u; i++) CHECK_PLANE(dk_region_destroy(&p, ids[i]));
    CHECK_PLANE(dk_region_destroy(&p, ids[5]));
    DkId old_five = ids[5];
    ids[5] = dk_region_try_spawn(&p);
    CHECK_PLANE(dk_id_slot(ids[5]) == 5u && dk_id_epoch(ids[5]) == 2u);
    CHECK_PLANE(dk_region_destroy(&p, ids[70]));
    uint32_t *values = (uint32_t *)dk_region_col_ptr(&p, 0u);
    DkId *self = (DkId *)dk_region_col_ptr(&p, 2u);
    for (uint32_t i = 1u; i <= 150u; i++) {
        if (i == 70u) continue;
        values[i] = 1000u + i;
        self[i] = ids[5];
        for (uint32_t b = 0u; b < 3u; b++)
            ((uint32_t *)dk_region_tmr_bank(&p, 1u, b))[i] = i * 10u + b;
    }
    DkId input[] = {ids[5], ids[150], old_five, ids[70], stale,
                    dk_id_pack(250u, 1u), DK_ID_NONE};
    for (uint32_t i = 0u; i < 7u; i++) {
        CHECK_PLANE(dk_region_try_spawn(&dep) != DK_ID_NONE);
        ((DkId *)dk_region_col_ptr(&dep, 0u))[i] = input[i];
        for (uint32_t b = 0u; b < 3u; b++)
            ((DkId *)dk_region_tmr_bank(&dep, 1u, b))[i] = input[i];
    }
    DkFkColRef refs[] = {{&dep, 0u}, {&dep, 1u}, {&p, 2u}};
    DkFkColRef duplicate[] = {{&dep, 0u}, {&dep, 0u}};
    CHECK_PLANE(!dk_region_compact(&p, refs, 3u, remap, 191u));
    CHECK_PLANE(!dk_region_compact(&p, duplicate, 2u, remap, 192u));
    CHECK_PLANE(((DkId *)dk_region_col_ptr(&dep, 0u))[0] == ids[5]);
    CHECK_PLANE(dk_region_compact(&p, refs, 3u, remap, 192u));
    CHECK_PLANE(dk_region_live_count(&p) == 149u && dk_region_retired_count(&p) == 0u);
    CHECK_PLANE(p.high_water_word == 3u && p.liveness[0] == UINT64_MAX &&
                p.liveness[1] == UINT64_MAX && p.liveness[2] == ((1ULL << 21) - 1u));
    CHECK_PLANE(remap[0] == UINT32_MAX && remap[70] == UINT32_MAX);
    for (uint32_t i = 1u; i <= 150u; i++) {
        if (i == 70u) continue;
        uint32_t dest = remap[i];
        CHECK_PLANE(values[dest] == 1000u + i);
        CHECK_PLANE(self[dest] == dk_id_pack(remap[5], 1u));
        for (uint32_t b = 0u; b < 3u; b++)
            CHECK_PLANE(((uint32_t *)dk_region_tmr_bank(&p, 1u, b))[dest] == i * 10u + b);
    }
    for (uint32_t c = 0u; c < 2u; c++) {
        uint32_t banks = c ? 3u : 1u;
        for (uint32_t b = 0u; b < banks; b++) {
            DkId *fk = (DkId *)dk_region_tmr_bank(&dep, c, b);
            for (uint32_t i = 0u; i < 7u; i++) {
                if (i < 2u) {
                    CHECK_PLANE(dk_id_epoch(fk[i]) == 1u && dk_region_try_get(&p, fk[i], &slot));
                    CHECK_PLANE(values[slot] == (i == 0u ? 1005u : 1150u));
                } else CHECK_PLANE(fk[i] == DK_ID_NONE);
            }
        }
    }
    for (uint32_t i = 149u; i < 192u; i++)
        CHECK_PLANE(dk_id_slot(dk_region_try_spawn(&p)) == i);
    CHECK_PLANE(dk_region_try_spawn(&p) == DK_ID_NONE);
    CHECK_PLANE(dk_region_compact(&p, NULL, 0u, remap, 192u));
    CHECK_PLANE(p.high_water_word == 3u && dk_region_try_spawn(&p) == DK_ID_NONE);
    for (uint32_t i = 0u; i < 192u; i++)
        CHECK_PLANE(dk_region_destroy(&p, dk_id_pack(i, 1u)));
    CHECK_PLANE(dk_region_compact(&p, NULL, 0u, remap, 192u));
    CHECK_PLANE(p.high_water_word == 0u && dk_region_live_count(&p) == 0u &&
                dk_region_try_spawn(&p) == dk_id_pack(0u, 1u));
    ok = true;
    printf("  [PASS] Strict epoch retirement and relational quiescent compaction\n");
cleanup:
    dk_region_free(&dep);
    dk_region_free(&p);
#undef CHECK_PLANE
    return ok;
}

static bool test_retired_summary_boundary(void) {
    const DkColSpec spec = {sizeof(uint32_t), DK_COL_NORMAL};
    DkRegion p;
    if (!dk_region_init(&p, 4160u, &spec, 1u, false)) return false;
    bool ok = true;
    for (uint32_t i = 0u; i < p.capacity; i++)
        if (dk_id_slot(dk_region_spawn(&p)) != i) ok = false;
    DkId hot = dk_id_pack(0u, 1u);
    for (uint32_t epoch = 1u; epoch <= DK_EPOCH_MASK; epoch++) {
        if (!dk_region_destroy(&p, hot)) { ok = false; break; }
        if (epoch != DK_EPOCH_MASK) hot = dk_region_try_spawn(&p);
    }
    if (dk_region_try_spawn(&p) != DK_ID_NONE || dk_region_retired_count(&p) != 1u ||
        !dk_region_destroy(&p, dk_id_pack(4096u, 1u)) ||
        dk_region_try_spawn(&p) != dk_id_pack(4096u, 2u)) ok = false;
    dk_region_free(&p);
    if (!ok) fprintf(stderr, "FAIL: retired multi-level summary boundary\n");
    return ok;
}

static bool test_cascade_and_snapshot(void) {
    const DkColSpec parent_spec = {sizeof(uint32_t), DK_COL_NORMAL};
    const DkColSpec child_specs[] = {
        {sizeof(DkId), DK_COL_NORMAL}, {sizeof(DkId), DK_COL_TMR}
    };
    const DkColSpec snapshot_specs[] = {
        {sizeof(uint32_t), DK_COL_NORMAL}, {sizeof(uint32_t), DK_COL_NORMAL},
        {sizeof(uint32_t), DK_COL_TMR}
    };
    DkRegion parent = {0}, child = {0}, p = {0};
    DkRegionSnapshot snap = {0};
    bool ok = false;
    uint32_t slot = 0u;
#define CHECK_NEW(cond) do { if (!(cond)) { \
    fprintf(stderr, "FAIL: cascade/snapshot check at line %d: %s\n", __LINE__, #cond); \
    goto cleanup; \
} } while (0)
    CHECK_NEW(dk_region_init(&parent, 64u, &parent_spec, 1u, false));
    CHECK_NEW(dk_region_init(&child, 192u, child_specs, 2u, false));
    DkId alive = dk_region_spawn(&parent);
    DkId stale = dk_region_spawn(&parent);
    DkId dead = dk_region_spawn(&parent);
    CHECK_NEW(dk_region_destroy(&parent, stale) && dk_region_destroy(&parent, dead));
    CHECK_NEW(dk_id_slot(dk_region_spawn(&parent)) == dk_id_slot(stale));
    DkId ids[130];
    for (uint32_t i = 0u; i < 130u; i++) {
        ids[i] = dk_region_spawn(&child);
        CHECK_NEW(ids[i] != DK_ID_NONE);
        DkId fk = i % 4u == 0u ? alive : i % 4u == 1u ? stale :
                  i % 4u == 2u ? dead : DK_ID_NONE;
        ((DkId *)dk_region_col_ptr(&child, 0u))[i] = fk;
        for (uint32_t b = 0u; b < 3u; b++)
            ((DkId *)dk_region_tmr_bank(&child, 1u, b))[i] = b == 0u ? DK_ID_NONE : fk;
    }
    child.generations[1] = DK_EPOCH_MASK;
    ids[1] = dk_id_pack(1u, DK_EPOCH_MASK);
    CHECK_NEW(dk_region_cascade_sweep(&child, 1u, &parent) == 97u);
    CHECK_NEW(child.retired_count == 1u && child.live_count == 33u);
    for (uint32_t i = 0u; i < 130u; i++)
        CHECK_NEW(dk_region_try_get(&child, ids[i], &slot) == (i % 4u == 0u));
    CHECK_NEW(dk_region_cascade_sweep(&child, 0u, &parent) == 0u);
    CHECK_NEW(dk_region_destroy(&parent, alive));
    CHECK_NEW(dk_region_cascade_sweep(&child, 0u, &parent) == 33u && child.live_count == 0u);

    CHECK_NEW(dk_region_init(&p, 8192u, snapshot_specs, 3u, false));
    CHECK_NEW(!dk_region_snapshot_begin(&p, UINT64_C(1) << 3, &snap));
    CHECK_NEW(dk_region_snapshot_begin(&p, 0u, &snap));
    CHECK_NEW(dk_region_spawn(&p) != DK_ID_NONE);
    dk_region_snapshot_rollback(&snap);
    CHECK_NEW(p.live_count == 0u && p.committed_slots == 0u &&
              p.generations[0] == 1u && p.summary_l1[0] == UINT64_MAX);
    for (uint32_t i = 0u; i < 4096u; i++)
        CHECK_NEW(dk_id_slot(dk_region_spawn(&p)) == i);
    DkId first = dk_id_pack(0u, 1u);
    DkId near_retirement = dk_id_pack(1u, 1u);
    for (uint32_t epoch = 1u; epoch < DK_EPOCH_MASK; epoch++) {
        CHECK_NEW(dk_region_destroy(&p, near_retirement));
        near_retirement = dk_region_spawn(&p);
        CHECK_NEW(near_retirement == dk_id_pack(1u, (uint16_t)(epoch + 1u)));
    }
    ((uint32_t *)dk_region_col_ptr(&p, 0u))[0] = 11u;
    ((uint32_t *)dk_region_col_ptr(&p, 1u))[0] = 22u;
    for (uint32_t b = 0u; b < 3u; b++)
        ((uint32_t *)dk_region_tmr_bank(&p, 2u, b))[0] = 30u + b;
    void *read_only = dk_region_col_ptr(&p, 1u);
    CHECK_NEW(dk_region_snapshot_begin(&p, 5u, &snap));
    CHECK_NEW(dk_region_destroy(&p, first));
    CHECK_NEW(dk_region_spawn(&p) == dk_id_pack(0u, 2u));
    CHECK_NEW(dk_region_destroy(&p, near_retirement) && p.retired_count == 1u);
    DkId extra = dk_region_spawn(&p);
    CHECK_NEW(dk_id_slot(extra) == 4096u && p.committed_slots == 8192u);
    ((uint32_t *)dk_region_col_ptr(&p, 0u))[0] = 99u;
    ((uint32_t *)read_only)[0] = 77u;
    for (uint32_t b = 0u; b < 3u; b++)
        ((uint32_t *)dk_region_tmr_bank(&p, 2u, b))[0] = 99u;
    dk_region_snapshot_rollback(&snap);
    CHECK_NEW(!snap.shadow_vm && p.live_count == 4096u && p.committed_slots == 4096u &&
              p.retired_count == 0u &&
              p.high_water_word == 64u && dk_region_try_get(&p, near_retirement, &slot));
    CHECK_NEW(dk_region_try_get(&p, first, &slot) && !dk_region_try_get(&p, extra, &slot));
    CHECK_NEW(dk_region_col_ptr(&p, 1u) == read_only && ((uint32_t *)read_only)[0] == 77u);
    CHECK_NEW(((uint32_t *)dk_region_col_ptr(&p, 0u))[0] == 11u);
    for (uint32_t b = 0u; b < 3u; b++)
        CHECK_NEW(((uint32_t *)dk_region_tmr_bank(&p, 2u, b))[0] == 30u + b);
    CHECK_NEW(dk_region_spawn(&p) == extra);
    CHECK_NEW(dk_region_snapshot_begin(&p, 1u, &snap));
    ((uint32_t *)dk_region_col_ptr(&p, 0u))[0] = 42u;
    CHECK_NEW(dk_region_destroy(&p, first));
    dk_region_snapshot_commit(&snap);
    CHECK_NEW(!snap.shadow_vm && !dk_region_try_get(&p, first, &slot) &&
              ((uint32_t *)dk_region_col_ptr(&p, 0u))[0] == 42u);
    ok = true;
    printf("  [PASS] Cascade orphan reclamation and masked snapshot rollback/commit\n");
cleanup:
    dk_region_snapshot_commit(&snap);
    dk_region_free(&p);
    dk_region_free(&child);
    dk_region_free(&parent);
#undef CHECK_NEW
    return ok;
}

static bool test_column_coloring(void) {
    DkColSpec specs[64];
    for (uint32_t c = 0u; c < 64u; c++) {
        specs[c].elem_size = sizeof(uint32_t);
        specs[c].flags = DK_COL_NORMAL;
    }
    DkRegion p;
    if (!dk_region_init(&p, 64u, specs, 64u, true)) return false;
    bool ok = true;
    size_t page = dk_os_page_size();
    for (uint32_t c = 0u; c < 8u; c++) {
        uintptr_t addr = (uintptr_t)dk_region_col_ptr(&p, c);
        if (addr % DK_COL_ALIGN != 0u ||
            (page < DK_MIN_GUARD_GAP &&
             addr % DK_MIN_GUARD_GAP !=
             ((uintptr_t)dk_region_col_ptr(&p, 0u) + c * page) % DK_MIN_GUARD_GAP))
            ok = false;
    }
    DkRegionSnapshot snap = {0};
    uint32_t *last = (uint32_t *)dk_region_col_ptr(&p, 63u);
    last[0] = 123u;
    if (!dk_region_snapshot_begin(&p, UINT64_C(1) << 63, &snap)) ok = false;
    else {
        last[0] = 456u;
        dk_region_snapshot_rollback(&snap);
        if (last[0] != 123u) ok = false;
    }
    dk_region_free(&p);
    if (!ok) fprintf(stderr, "FAIL: column cache-set coloring\n");
    else printf("  [PASS] Page-aligned cache-set coloring\n");
    return ok;
}

static bool test_freeze(void) {
    const DkColSpec specs[] = {{sizeof(uint32_t), DK_COL_TMR}};
    DkRegion p = {0};
    DkRegionSnapshot snap = {0};
    uint32_t remap[32768];
    bool ok = false;
#define CHECK_FREEZE(cond) do { if (!(cond)) { \
    fprintf(stderr, "FAIL: freeze check at line %d: %s\n", __LINE__, #cond); \
    goto cleanup; \
} } while (0)
    CHECK_FREEZE(dk_region_init(&p, 32768u, specs, 1u, false));
    CHECK_FREEZE(dk_region_spawn(&p) != DK_ID_NONE);
    for (uint32_t b = 0; b < 3u; b++)
        ((uint32_t *)p.cols[0].banks[b])[0] = 100u + b;
    CHECK_FREEZE(dk_region_snapshot_begin(&p, 1u, &snap));
    CHECK_FREEZE(dk_region_freeze_col(&p, 0u));
    for (uint32_t b = 0; b < 3u; b++) {
        CHECK_FREEZE(((uint32_t *)p.cols[0].banks[b])[0] == 100u + b);
        CHECK_FREEZE(test_write_fault(p.cols[0].banks[b], true));
    }
    CHECK_FREEZE(!dk_region_compact(&p, NULL, 0u, remap, 32768u));
    CHECK_FREEZE(!dk_region_snapshot_rollback(&snap) && snap.shadow_vm);
    CHECK_FREEZE(dk_region_commit_slots(&p, 32768u));
    for (uint32_t b = 0; b < 3u; b++)
        CHECK_FREEZE(test_write_fault(p.cols[0].banks[b] + 32767u * sizeof(uint32_t), true));
    CHECK_FREEZE(dk_region_unfreeze_col(&p, 0u));
    CHECK_FREEZE(dk_region_snapshot_rollback(&snap));
    ((uint32_t *)p.cols[0].banks[0])[0] = 123u;
    CHECK_FREEZE(((uint32_t *)p.cols[0].banks[0])[0] == 123u);
    CHECK_FREEZE(dk_region_freeze_all(&p) && p.frozen_col_mask == 1u);
    CHECK_FREEZE(dk_region_unfreeze_col(&p, 0u));
    ok = true;
    printf("  [PASS] Hardware column freeze, growth, and rollback rejection\n");
cleanup:
    dk_region_snapshot_commit(&snap);
    dk_region_free(&p);
#undef CHECK_FREEZE
    return ok;
}

static bool test_persistent(void) {
    const DkColSpec specs[] = {{sizeof(uint32_t), DK_COL_NORMAL},
                               {sizeof(uint64_t), DK_COL_TMR}};
    DkColSpec changed[] = {{sizeof(uint32_t), DK_COL_NORMAL},
                           {sizeof(uint64_t), DK_COL_NORMAL}};
    DkRegion p = {0};
    bool created = false, ok = false;
    DkId ids[130];
#ifdef _WIN32
    char dir[MAX_PATH], path[MAX_PATH];
    if (!GetTempPathA(MAX_PATH, dir) || !GetTempFileNameA(dir, "dkp", 0, path)) return false;
#else
    char path[] = "/tmp/dekker-region-XXXXXX";
    int fd = mkstemp(path);
    if (fd < 0) return false;
    close(fd);
#endif
#define CHECK_PERSIST(cond) do { if (!(cond)) { \
    fprintf(stderr, "FAIL: persistent check at line %d: %s\n", __LINE__, #cond); \
    goto cleanup; \
} } while (0)
    CHECK_PERSIST(dk_region_open_persistent(&p, path, 123u, 192u, specs, 2u, &created) && created);
    for (uint32_t i = 0; i < 130u; i++) {
        ids[i] = dk_region_spawn(&p);
        CHECK_PERSIST(ids[i] != DK_ID_NONE);
        ((uint32_t *)p.cols[0].banks[0])[i] = i * 31u;
        for (uint32_t b = 0; b < 3u; b++)
            ((uint64_t *)p.cols[1].banks[b])[i] = ((uint64_t)i << 32) | b;
    }
    CHECK_PERSIST(dk_region_destroy(&p, ids[3]));
    CHECK_PERSIST(dk_region_sync_persistent(&p));
    dk_region_free(&p);
    CHECK_PERSIST(!dk_region_open_persistent(&p, path, 124u, 192u, specs, 2u, &created));
    CHECK_PERSIST(!dk_region_open_persistent(&p, path, 123u, 192u, changed, 2u, &created));
    changed[1] = specs[1];
    changed[0].elem_size = sizeof(uint64_t);
    CHECK_PERSIST(!dk_region_open_persistent(&p, path, 123u, 192u, changed, 2u, &created));
    CHECK_PERSIST(!dk_region_open_persistent(&p, path, 123u, 128u, specs, 2u, &created));
    CHECK_PERSIST(dk_region_open_persistent(&p, path, 123u, 192u, specs, 2u, &created) && !created);
    CHECK_PERSIST(p.live_count == 129u && p.high_water_word == 3u &&
                  p.generations[3] == 2u);
    for (uint32_t i = 0; i < 130u; i++) {
        uint32_t slot;
        CHECK_PERSIST(dk_region_try_get(&p, ids[i], &slot) == (i != 3u));
        CHECK_PERSIST(((uint32_t *)p.cols[0].banks[0])[i] == i * 31u);
        for (uint32_t b = 0; b < 3u; b++)
            CHECK_PERSIST(((uint64_t *)p.cols[1].banks[b])[i] == (((uint64_t)i << 32) | b));
    }
    CHECK_PERSIST(dk_region_spawn(&p) == dk_id_pack(3u, 2u));
    CHECK_PERSIST(dk_region_freeze_col(&p, 1u));
    CHECK_PERSIST(test_write_fault(p.cols[1].banks[2], true));
    CHECK_PERSIST(dk_region_unfreeze_col(&p, 1u));
    CHECK_PERSIST(dk_region_frame_reset(&p));
    CHECK_PERSIST(dk_region_close_persistent(&p));
    CHECK_PERSIST(dk_region_open_persistent(&p, path, 123u, 192u, specs, 2u, &created));
    CHECK_PERSIST(p.live_count == 0u && p.retired_count == 0u && p.high_water_word == 0u &&
                  p.frame_epoch == 0u);
    CHECK_PERSIST(dk_region_spawn(&p) == dk_id_pack(0u, 1u));
    CHECK_PERSIST(dk_region_close_persistent(&p));
    CHECK_PERSIST(dk_region_open_persistent(&p, path, 123u, 192u, specs, 2u, &created));
    p.liveness[0] = UINT64_MAX;
    p.summary_l1[0] |= 1u;
    CHECK_PERSIST(dk_region_close_persistent(&p));
    CHECK_PERSIST(dk_region_open_persistent(&p, path, 123u, 192u, specs, 2u, &created));
    CHECK_PERSIST(dk_region_spawn(&p) == DK_ID_NONE);
    CHECK_PERSIST(dk_region_close_persistent(&p));
#ifdef _WIN32
    {
        HANDLE file = CreateFileA(path, GENERIC_WRITE, 0, NULL, OPEN_EXISTING, 0, NULL);
        CHECK_PERSIST(file != INVALID_HANDLE_VALUE);
        LARGE_INTEGER length;
        length.QuadPart = 16;
        bool truncated = SetFilePointerEx(file, length, NULL, FILE_BEGIN) && SetEndOfFile(file);
        bool closed = CloseHandle(file) != 0;
        CHECK_PERSIST(truncated && closed);
    }
#else
    CHECK_PERSIST(truncate(path, 16) == 0);
#endif
    CHECK_PERSIST(!dk_region_open_persistent(&p, path, 123u, 192u, specs, 2u, &created));
    ok = true;
    printf("  [PASS] Zero-copy persistent reopen, schema validation, and truncation\n");
cleanup:
    dk_region_free(&p);
    if (remove(path) != 0) ok = false;
#undef CHECK_PERSIST
    return ok;
}

static bool test_guard_layouts(void) {
    const DkColSpec specs[] = {{sizeof(uint32_t), DK_COL_NORMAL},
                               {sizeof(uint32_t), DK_COL_TMR}};
    DkRegion a = {0}, b = {0};
    bool ok = false, different = false;
    if (!dk_region_init_layout(&a, 64u, specs, 2u, true, DK_REGION_DETERMINISTIC) ||
        !dk_region_init_layout(&b, 64u, specs, 2u, true, DK_REGION_DETERMINISTIC)) goto cleanup;
    for (uint32_t c = 0; c < 2u; c++) {
        uint32_t banks = c ? 3u : 1u;
        for (uint32_t i = 0; i < banks; i++)
            if (a.cols[c].banks[i] - a.vm_base != b.cols[c].banks[i] - b.vm_base) goto cleanup;
    }
    dk_region_free(&b);
    for (uint32_t trial = 0; trial < 6u; trial++) {
        if (!dk_region_init_layout(&b, 64u, specs, 2u, true, DK_REGION_HARDENED)) goto cleanup;
        uint8_t *end = b.vm_base + b.granularity;
        for (uint32_t c = 0; c < 2u; c++) {
            uint32_t banks = c ? 3u : 1u;
            for (uint32_t i = 0; i < banks; i++) {
                if (b.cols[c].banks[i] - end < (ptrdiff_t)b.granularity) goto cleanup;
                if (a.cols[c].banks[i] - a.vm_base != b.cols[c].banks[i] - b.vm_base)
                    different = true;
                end = b.cols[c].banks[i] + b.cols[c].bank_reserved_bytes;
            }
        }
        dk_region_free(&b);
    }
    ok = different;
cleanup:
    dk_region_free(&a);
    dk_region_free(&b);
    if (ok) printf("  [PASS] Deterministic and hardened guard-gap layouts\n");
    else fprintf(stderr, "FAIL: guard-gap layouts\n");
    return ok;
}

static bool run_verification_suite(void) {
    printf("=== Part 1: Dekker Region Safety & Hardware Verification ===\n");

    if (!test_chunks_and_bits() || !test_phase2_primitives() || !test_retirement_and_compaction() || !test_retired_summary_boundary() ||
        !test_cascade_and_snapshot() || !test_column_coloring() ||
        !test_freeze() || !test_persistent() || !test_guard_layouts()) return false;
    const DkColSpec specs[2] = {
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_TMR    }  /* Column 1: [Tmr] radiation-hardened */
    };

    DkRegion p;
    if (!dk_region_init(&p, 4096u, specs, 2u, false /* lazy commit! */)) {
        fprintf(stderr, "FAIL: dk_region_init failed\n");
        return false;
    }

    /* Check lazy commit: 0 bytes committed for columns before first spawn */
    if (p.committed_slots != 0u || p.cols[0].bank_committed_bytes != 0u) {
        fprintf(stderr, "FAIL: expected 0 committed column bytes prior to spawn\n");
        dk_region_free(&p);
        return false;
    }
    printf("  [PASS] Lazy virtual-memory reservation (0B committed before first spawn; total reserved: %zu KiB)\n",
           p.vm_total_bytes / 1024u);

    /* Test 1: 32-bit packed handle lifecycle, ABA epoch rejection & compaction */
    DkId ids[128];
    for (uint32_t i = 0u; i < 128u; i++) {
        ids[i] = dk_region_spawn(&p);
        if (ids[i] == DK_ID_NONE || dk_id_slot(ids[i]) != i || dk_id_epoch(ids[i]) != 1u) {
            fprintf(stderr, "FAIL: unexpected initial handle at %u\n", i);
            dk_region_free(&p);
            return false;
        }
    }

    /* Punch holes at slots 7 and 71, verify old handles fail TryGet */
    if (!dk_region_destroy(&p, ids[7]) || !dk_region_destroy(&p, ids[71])) {
        fprintf(stderr, "FAIL: destroy failed\n");
        dk_region_free(&p);
        return false;
    }
    uint32_t tmp_slot = 0u;
    if (dk_region_try_get(&p, ids[7], &tmp_slot) || dk_region_destroy(&p, ids[7])) {
        fprintf(stderr, "FAIL: dead handle accepted or double-destroyed\n");
        dk_region_free(&p);
        return false;
    }

    /* Re-spawn: 2-level summary TZCNT must reclaim slot 7 first, then slot 71, with epoch 2 */
    DkId r0 = dk_region_spawn(&p);
    DkId r1 = dk_region_spawn(&p);
    if (dk_id_slot(r0) != 7u || dk_id_epoch(r0) != 2u ||
        dk_id_slot(r1) != 71u || dk_id_epoch(r1) != 2u) {
        fprintf(stderr, "FAIL: expected O(1) lowest-slot compaction with epoch 2\n");
        dk_region_free(&p);
        return false;
    }
    /* ABA check: stale id[7] (epoch 1) MUST be rejected even though slot 7 is live again */
    if (dk_region_try_get(&p, ids[7], &tmp_slot) || !dk_region_try_get(&p, r0, &tmp_slot)) {
        fprintf(stderr, "FAIL: ABA stale handle check failed\n");
        dk_region_free(&p);
        return false;
    }
    printf("  [PASS] 32-bit Id<P> ABA rejection & O(1) 2-level TZCNT lowest-slot compaction\n");

    /* Test 2: [Tmr] Cosmic-Ray SEU Injection (1,000 bit-flips) + Majority Vote + Scrub */
    uint32_t *tmr_a = (uint32_t *)dk_region_tmr_bank(&p, 1u, 0u);
    uint32_t *tmr_b = (uint32_t *)dk_region_tmr_bank(&p, 1u, 1u);
    uint32_t *tmr_c = (uint32_t *)dk_region_tmr_bank(&p, 1u, 2u);

    /* Spawn 2,048 slots total and write known float values to TMR column */
    for (uint32_t i = 128u; i < 2048u; i++) {
        (void)dk_region_spawn(&p);
    }
    for (uint32_t i = 0u; i < 2048u; i++) {
        dk_tmr_write_f32(tmr_a, tmr_b, tmr_c, i, 1000.0f + (float)i * 0.25f);
    }

    /* Inject 1,000 simulated cosmic-ray single-bit flips across random banks (at most 1 bank per slot) */
    uint32_t injected = 0u;
    for (uint32_t i = 0u; i < 2000u; i += 2u) {
        uint32_t bank = (uint32_t)(rng_next() % 3u);
        uint32_t bit  = (uint32_t)(rng_next() & 31u);
        uint32_t *target = (bank == 0u) ? tmr_a : (bank == 1u ? tmr_b : tmr_c);
        target[i] ^= (1u << bit);
        injected++;
    }

    /* Verify every single majority-voted read returns 100% bit-exact original float */
    for (uint32_t i = 0u; i < 2048u; i++) {
        float expected = 1000.0f + (float)i * 0.25f;
        float actual   = dk_tmr_read_f32(tmr_a, tmr_b, tmr_c, i);
        if (actual != expected) {
            fprintf(stderr, "FAIL: TMR majority vote mismatch at slot %u\n", i);
            dk_region_free(&p);
            return false;
        }
    }

    /* Run deterministic scrub sweep and verify all 1,000 SEUs are healed */
    uint32_t healed = dk_tmr_scrub_col_u32(&p, 1u);
    uint32_t post_scrub_errors = dk_tmr_scrub_col_u32(&p, 1u);
    if (healed != injected || post_scrub_errors != 0u) {
        fprintf(stderr, "FAIL: TMR scrub repaired %u (expected %u), residual=%u\n",
                healed, injected, post_scrub_errors);
        dk_region_free(&p);
        return false;
    }
    printf("  [PASS] [Tmr] radiation hardening: %u/%u cosmic-ray SEUs masked & scrubbed to 0 residual faults\n",
           healed, injected);

    /* Test 3: Hardware MMU Guard-Page Fault proof */
    if (!test_guard_page_fault(&p)) {
        fprintf(stderr, "FAIL: out-of-bounds write into guard gap did not trap!\n");
        dk_region_free(&p);
        return false;
    }
    printf("  [PASS] Hardware MMU guard-page fault caught 1-byte overflow past Column 0 (Column 1 untouched)\n");

    dk_region_free(&p);
    return true;
}

/* -------------------------------------------------------------------------
 * Pool dispatch stress and deterministic-equivalence tests
 * ------------------------------------------------------------------------- */

enum {
    DK_POOL_TEST_MAX_JOBS = 1024,
    DK_POOL_TEST_ROUNDS = 16
};

#define DK_POOL_TEST_UNWRITTEN UINT64_C(0xDEADBEEFDEADBEEF)

typedef struct DkPoolTestArg {
    uint64_t *results;
    uint32_t index;
    uint32_t round;
} DkPoolTestArg;

static void pool_test_job(void *raw) {
    DkPoolTestArg *arg = (DkPoolTestArg *)raw;
    uint64_t value = ((uint64_t)arg->index << 32) | arg->round;
    arg->results[arg->index] =
        (value ^ 0x9E3779B97F4A7C15ULL) * 0xBF58476D1CE4E5B9ULL;
}

enum {
    DK_POOL_NESTED_PARENTS = 16,
    DK_POOL_NESTED_CHILDREN = 8
};

typedef struct DkPoolNestedArg {
    uint64_t *results;
    uint32_t parent;
    uint32_t round;
    uint32_t child;
} DkPoolNestedArg;

static void pool_test_nested_child(void *raw) {
    DkPoolNestedArg *arg = (DkPoolNestedArg *)raw;
    uint32_t index = arg->parent * DK_POOL_NESTED_CHILDREN + arg->child;
    uint64_t value = ((uint64_t)arg->parent << 32) |
                     ((uint64_t)arg->round << 16) | arg->child;
    arg->results[index] =
        (value ^ 0xD6E8FEB86659FD93ULL) * 0xA5A3564E27F8862FULL;
}

static void pool_test_nested_parent(void *raw) {
    DkPoolNestedArg *parent = (DkPoolNestedArg *)raw;
    DkParJob jobs[DK_POOL_NESTED_CHILDREN];
    DkPoolNestedArg children[DK_POOL_NESTED_CHILDREN];

    for (uint32_t i = 0u; i < DK_POOL_NESTED_CHILDREN; i++) {
        children[i].results = parent->results;
        children[i].parent = parent->parent;
        children[i].round = parent->round;
        children[i].child = i;
        jobs[i].fn = pool_test_nested_child;
        jobs[i].arg = &children[i];
    }
    dk_par_dispatch(jobs, DK_POOL_NESTED_CHILDREN);
}

static bool single_thread_env_value(const char *value) {
    static const char *truthy[] = { "1", "true", "yes", "on" };
    if (value == NULL) return false;
    for (size_t i = 0u; i < sizeof(truthy) / sizeof(truthy[0]); i++) {
        if (strcmp(value, truthy[i]) == 0) return true;
    }
    return false;
}

enum {
    DK_POOL_OVERFLOW_JOBS = (((DK_PAR_MAX_WORKERS * DK_PAR_DEQUE_CAP) + 116u) > 2048u)
        ? ((DK_PAR_MAX_WORKERS * DK_PAR_DEQUE_CAP) + 116u)
        : 2048u,
    DK_POOL_TRAP_JOBS     = 512u
};

typedef struct DkPoolSkewArg {
    uint64_t *results;
    uint32_t  index;
    uint32_t  heavy_iters;
} DkPoolSkewArg;

static void pool_skew_job(void *raw) {
    DkPoolSkewArg *arg = (DkPoolSkewArg *)raw;
    uint64_t acc = ((uint64_t)arg->index ^ 0x9E3779B97F4A7C15ULL);
    for (uint32_t k = 0u; k < arg->heavy_iters; k++) {
        acc = (acc ^ (acc >> 30)) * 0xBF58476D1CE4E5B9ULL + k;
    }
    arg->results[arg->index] = acc;
}

static bool test_pool_skewed_stealing_and_overflow(void) {
    const uint32_t count = (uint32_t)DK_POOL_OVERFLOW_JOBS;
    const size_t gran = dk_os_page_granularity();
    const size_t jobs_sz = dk_align_up((size_t)count * sizeof(DkParJob), gran);
    const size_t args_sz = dk_align_up((size_t)count * sizeof(DkPoolSkewArg), gran);
    const size_t res_sz  = dk_align_up((size_t)count * sizeof(uint64_t), gran);
    const size_t total_vm = jobs_sz + args_sz + 2u * res_sz;

    uint8_t *slab = (uint8_t *)dk_vm_reserve(total_vm);
    if (!slab || !dk_vm_commit(slab, total_vm)) {
        if (slab) dk_vm_release(slab, total_vm);
        fprintf(stderr, "FAIL: VM commit failed for overflow pool test\n");
        return false;
    }

    DkParJob *jobs      = (DkParJob *)(void *)slab;
    DkPoolSkewArg *args = (DkPoolSkewArg *)(void *)(slab + jobs_sz);
    uint64_t *ref_out   = (uint64_t *)(void *)(slab + jobs_sz + args_sz);
    uint64_t *par_out   = (uint64_t *)(void *)(slab + jobs_sz + args_sz + res_sz);
    bool ok = true;

    for (uint32_t i = 0u; i < count; i++) {
        /* Skew first 256 jobs heavily so idle workers steal from Worker 0 and drain overflow */
        args[i].index = i;
        args[i].heavy_iters = (i < 256u) ? 512u : ((i % 97u == 0u) ? 128u : 1u);
        args[i].results = ref_out;
        ref_out[i] = DK_POOL_TEST_UNWRITTEN;
        jobs[i].fn = pool_skew_job;
        jobs[i].arg = &args[i];
    }

    dk_par_set_deterministic(true);
    dk_par_dispatch(jobs, count);

    dk_par_set_deterministic(false);
    for (uint32_t round = 0u; round < 3u && ok; round++) {
        for (uint32_t i = 0u; i < count; i++) {
            par_out[i] = DK_POOL_TEST_UNWRITTEN;
            args[i].results = par_out;
        }
        dk_par_dispatch(jobs, count);
        for (uint32_t i = 0u; i < count; i++) {
            if (par_out[i] == DK_POOL_TEST_UNWRITTEN || par_out[i] != ref_out[i]) {
                fprintf(stderr, "FAIL: skewed work-stealing/overflow mismatch at job %u/%u\n",
                        i, count);
                ok = false;
                break;
            }
        }
    }

    dk_vm_release(slab, total_vm);
    if (ok) {
        printf("  [PASS] Skewed Chase-Lev work-stealing & overflow batching (%u jobs)\n", count);
    }
    return ok;
}

static bool test_pool_optimal_workers_and_numa(void) {
    dk_par_set_deterministic(true);
    if (dk_par_optimal_workers(100000u, 64u) != 1u) {
        fprintf(stderr, "FAIL: dk_par_optimal_workers must return 1 in deterministic mode\n");
        return false;
    }

    dk_par_set_deterministic(false);
    uint32_t avail = dk_par_worker_count();
    if (dk_par_optimal_workers(0u, 100u) != 1u ||
        dk_par_optimal_workers(64u, 1000u) != 1u ||
        dk_par_optimal_workers(100u, 0u) != 1u ||
        dk_par_optimal_workers(100u, 1u) != 1u) {
        fprintf(stderr, "FAIL: dk_par_optimal_workers small-batch threshold failed\n");
        return false;
    }
    uint32_t expected_two = (avail >= 2u) ? 2u : 1u;
    if (dk_par_optimal_workers(128u, (uint32_t)(DK_PAR_MIN_WORK_PER_WORKER / 64u)) != expected_two ||
        dk_par_optimal_workers(1000000u, 32u) != avail) {
        fprintf(stderr, "FAIL: dk_par_optimal_workers scaling/clamping failed\n");
        return false;
    }

    DkRegion empty_reg = {0};
    if (dk_par_touch_numa_region(NULL) || dk_par_touch_numa_region(&empty_reg)) {
        fprintf(stderr, "FAIL: dk_par_touch_numa_region did not fail-closed on invalid region\n");
        return false;
    }

    const DkColSpec specs[4] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_TMR    },
        { sizeof(uint32_t), DK_COL_NORMAL }, /* will be hardware-frozen RO */
        { sizeof(uint32_t), DK_COL_COLD   }
    };
    DkRegion lazy_reg = {0}, numa_reg = {0}, stack_reg = {0};
    DK_ALIGNAS(64) uint8_t stack_buf[4096];
    bool ok = false;

    if (!dk_region_init(&lazy_reg, 4096u, specs, 4u, false)) goto cleanup;
    if (!dk_par_touch_numa_region(&lazy_reg)) {
        fprintf(stderr, "FAIL: dk_par_touch_numa_region failed on uncommitted lazy region\n");
        goto cleanup;
    }

    size_t sb_need = dk_region_stack_bytes_needed(64u, specs, 2u);
    if (!sb_need || sb_need > sizeof(stack_buf) ||
        !dk_region_init_stack(&stack_reg, 64u, specs, 2u, stack_buf, sb_need) ||
        !dk_par_touch_numa_region(&stack_reg)) {
        fprintf(stderr, "FAIL: dk_par_touch_numa_region failed on stack-backed region\n");
        goto cleanup;
    }

    if (!dk_region_init(&numa_reg, 8192u, specs, 4u, true)) goto cleanup;
    uint32_t *c0 = (uint32_t *)dk_region_col_ptr(&numa_reg, 0u);
    uint64_t *c1_a = (uint64_t *)dk_region_tmr_bank(&numa_reg, 1u, 0u);
    uint64_t *c1_b = (uint64_t *)dk_region_tmr_bank(&numa_reg, 1u, 1u);
    uint64_t *c1_c = (uint64_t *)dk_region_tmr_bank(&numa_reg, 1u, 2u);
    uint32_t *c2_frozen = (uint32_t *)dk_region_col_ptr(&numa_reg, 2u);
    uint32_t *c3_cold = (uint32_t *)dk_region_col_ptr(&numa_reg, 3u);

    for (uint32_t i = 0u; i < 8192u; i++) {
        c0[i] = 0xA5000000u ^ i;
        c1_a[i] = 0x1111000000000000ULL ^ (uint64_t)i;
        c1_b[i] = 0x2222000000000000ULL ^ (uint64_t)i;
        c1_c[i] = 0x3333000000000000ULL ^ (uint64_t)i;
        c2_frozen[i] = 0xF00D0000u ^ i;
        c3_cold[i] = 0xC01D0000u ^ i;
    }
    if (!dk_region_freeze_col(&numa_reg, 2u)) goto cleanup;
    if (!dk_par_touch_numa_region(&numa_reg)) {
        fprintf(stderr, "FAIL: dk_par_touch_numa_region returned false on active region\n");
        goto cleanup;
    }
    for (uint32_t i = 0u; i < 8192u; i++) {
        if (c0[i] != (0xA5000000u ^ i) ||
            c1_a[i] != (0x1111000000000000ULL ^ (uint64_t)i) ||
            c1_b[i] != (0x2222000000000000ULL ^ (uint64_t)i) ||
            c1_c[i] != (0x3333000000000000ULL ^ (uint64_t)i) ||
            c2_frozen[i] != (0xF00D0000u ^ i) ||
            c3_cold[i] != (0xC01D0000u ^ i)) {
            fprintf(stderr, "FAIL: dk_par_touch_numa_region corrupted pre-populated data at %u\n", i);
            goto cleanup;
        }
    }
    ok = true;
    printf("  [PASS] Dynamic worker cost model (dk_par_optimal_workers) & NUMA first-touch\n");

cleanup:
    dk_region_free(&numa_reg);
    dk_region_free(&stack_reg);
    dk_region_free(&lazy_reg);
    return ok;
}

typedef struct DkPoolTrapArg {
    DK_PAR_ATOMIC_U32 *executed;
    uint32_t           index;
} DkPoolTrapArg;

static void pool_trap_nested_inner_job(void *raw) {
    uint32_t idx = *(const uint32_t *)raw;
    if (idx == 2u) {
        dk_par_raise_trap(777u, "nested inner trap");
    }
}

static void pool_trap_wave_job(void *raw) {
    DkPoolTrapArg *arg = (DkPoolTrapArg *)raw;
    if (!dk_par_in_checked_dispatch()) {
        return;
    }
    if (arg->index == 10u) {
        /* Verify nested dk_par_dispatch_checked preserves outer jmp_buf catch state */
        uint32_t inner_ids[4] = { 0u, 1u, 2u, 3u };
        DkParJob inner_jobs[4];
        for (uint32_t k = 0u; k < 4u; k++) {
            inner_jobs[k].fn = pool_trap_nested_inner_job;
            inner_jobs[k].arg = &inner_ids[k];
        }
        DkParTrapState inner_trap;
        if (dk_par_dispatch_checked(inner_jobs, 4u, &inner_trap) ||
            !inner_trap.trapped || inner_trap.job_index != 2u || inner_trap.trap_code != 777u) {
            dk_par_raise_trap(9999u, "nested trap capture broken");
        }
    }
    if (arg->index == 37u) {
        /* Delay slightly so higher-index jobs (129, 260, 411) trap first on other workers */
        for (uint32_t s = 0u; s < 2048u; s++) {
            dk_cpu_pause();
        }
        dk_par_raise_trap(1037u, "deterministic min trap 37");
    }
    if (arg->index == 129u || arg->index == 260u || arg->index == 411u) {
        dk_par_raise_trap(1000u + arg->index, "higher-index trap");
    }
    dk_par_u32_store_seq(&arg->executed[arg->index], 1u);
}

static bool test_pool_checked_trap_capture(void) {
    DkParJob jobs[DK_POOL_TRAP_JOBS];
    DkPoolTrapArg args[DK_POOL_TRAP_JOBS];
    DK_PAR_ATOMIC_U32 executed[DK_POOL_TRAP_JOBS];
    DkParTrapState trap;

    if (dk_par_in_checked_dispatch()) {
        fprintf(stderr, "FAIL: dk_par_in_checked_dispatch true outside dispatch\n");
        return false;
    }
    if (dk_par_dispatch_checked(NULL, 4u, &trap) || !trap.trapped) {
        fprintf(stderr, "FAIL: dk_par_dispatch_checked accepted NULL jobs with count > 0\n");
        return false;
    }
    if (!dk_par_dispatch_checked(NULL, 0u, &trap) || trap.trapped) {
        fprintf(stderr, "FAIL: dk_par_dispatch_checked rejected count == 0\n");
        return false;
    }

    for (uint32_t mode = 0u; mode < 2u; mode++) {
        dk_par_set_deterministic(mode == 0u);
        for (uint32_t round = 0u; round < 6u; round++) {
            for (uint32_t i = 0u; i < DK_POOL_TRAP_JOBS; i++) {
                dk_par_u32_store_rlx(&executed[i], 0u);
                args[i].executed = executed;
                args[i].index = i;
                jobs[i].fn = pool_trap_wave_job;
                jobs[i].arg = &args[i];
            }
            bool clean = dk_par_dispatch_checked(jobs, DK_POOL_TRAP_JOBS, &trap);
            if (clean || !trap.trapped || trap.job_index != 37u ||
                trap.trap_code != 1037u || trap.message == NULL ||
                strcmp(trap.message, "deterministic min trap 37") != 0) {
                fprintf(stderr,
                        "FAIL: trap capture mismatch (clean=%d trapped=%d idx=%u code=%u)\n",
                        (int)clean, (int)trap.trapped, trap.job_index, trap.trap_code);
                return false;
            }
            for (uint32_t i = 0u; i < 37u; i++) {
                if (dk_par_u32_load_seq(&executed[i]) != 1u) {
                    fprintf(stderr, "FAIL: pre-trap job %u (< 37) was skipped\n", i);
                    return false;
                }
            }
        }
    }

    if (dk_par_in_checked_dispatch()) {
        fprintf(stderr, "FAIL: TLS checked-dispatch frame leaked after trap\n");
        return false;
    }
    printf("  [PASS] Deterministic minimum-job_index trap capture (dk_par_dispatch_checked)\n");
    return true;
}

static bool run_pool_verification_tests(void) {
    static const uint32_t batch_sizes[] = { 1u, 2u, 7u, 64u, 257u, DK_POOL_TEST_MAX_JOBS };
    DkParJob jobs[DK_POOL_TEST_MAX_JOBS];
    DkPoolTestArg args[DK_POOL_TEST_MAX_JOBS];
    uint64_t single_thread_results[DK_POOL_TEST_MAX_JOBS];
    uint64_t default_results[DK_POOL_TEST_MAX_JOBS];
    DkParJob nested_jobs[DK_POOL_NESTED_PARENTS];
    DkPoolNestedArg nested_args[DK_POOL_NESTED_PARENTS];
    uint64_t nested_results[DK_POOL_NESTED_PARENTS * DK_POOL_NESTED_CHILDREN];
    const char *current = getenv("DEKKER_SINGLE_THREAD");
    bool startup_single_thread_mode = single_thread_env_value(current);
    bool passed = true;

#if (defined(DK_SINGLE_THREAD_DETERMINISTIC) && DK_SINGLE_THREAD_DETERMINISTIC) || \
    (defined(DK_PAR_DETERMINISTIC) && DK_PAR_DETERMINISTIC)
    startup_single_thread_mode = true;
#endif

    /* Observe the inherited startup mode before any override or environment change. */
    uint32_t startup_workers = dk_par_worker_count();
    if (startup_workers == 0u) {
        fprintf(stderr, "FAIL: pool reported zero workers in its inherited startup mode\n");
        passed = false;
        goto cleanup;
    }
    if (startup_single_thread_mode && startup_workers != 1u) {
        fprintf(stderr, "FAIL: single-thread startup mode did not select one worker\n");
        passed = false;
        goto cleanup;
    }
    printf("  [PASS] Inherited pool startup mode: %s (%u effective workers)\n",
           startup_single_thread_mode ? "single-thread" : "default",
           startup_workers);

    for (uint32_t round = 0u; round < DK_POOL_TEST_ROUNDS && passed; round++) {
        for (size_t batch = 0u; batch < sizeof(batch_sizes) / sizeof(batch_sizes[0]); batch++) {
            const uint32_t count = batch_sizes[batch];
            for (uint32_t i = 0u; i < count; i++) {
                single_thread_results[i] = DK_POOL_TEST_UNWRITTEN;
                args[i].results = single_thread_results;
                args[i].index = i;
                args[i].round = round;
                jobs[i].fn = pool_test_job;
                jobs[i].arg = &args[i];
            }

            dk_par_set_deterministic(true);
            dk_par_dispatch(jobs, count);
            for (uint32_t i = 0u; i < count; i++) {
                uint64_t value = ((uint64_t)i << 32) | round;
                uint64_t expected =
                    (value ^ 0x9E3779B97F4A7C15ULL) * 0xBF58476D1CE4E5B9ULL;
                if (single_thread_results[i] == DK_POOL_TEST_UNWRITTEN ||
                    single_thread_results[i] != expected) {
                    fprintf(stderr, "FAIL: single-thread dispatch mismatch at job %u\n", i);
                    passed = false;
                    break;
                }
            }
            if (!passed) break;

            dk_par_set_deterministic(false);
#if (defined(DK_SINGLE_THREAD_DETERMINISTIC) && DK_SINGLE_THREAD_DETERMINISTIC) || \
    (defined(DK_PAR_DETERMINISTIC) && DK_PAR_DETERMINISTIC)
            if (dk_par_worker_count() != 1u) {
                fprintf(stderr, "FAIL: deterministic build did not remain single-threaded\n");
                passed = false;
                break;
            }
#else
            if (dk_par_worker_count() == 0u) {
                fprintf(stderr, "FAIL: pool reported zero workers in default mode\n");
                passed = false;
                break;
            }
#endif

            for (uint32_t i = 0u; i < count; i++) {
                default_results[i] = DK_POOL_TEST_UNWRITTEN;
                args[i].results = default_results;
            }
            dk_par_dispatch(jobs, count);
            for (uint32_t i = 0u; i < count; i++) {
                if (default_results[i] != single_thread_results[i]) {
                    fprintf(stderr, "FAIL: default dispatch differs at job %u (batch %u)\n",
                            i, count);
                    passed = false;
                    break;
                }
            }

            dk_par_set_deterministic(true);
        }
    }

    if (passed) {
        dk_par_set_deterministic(false);
        for (uint32_t i = 0u; i < DK_POOL_NESTED_PARENTS; i++) {
            nested_args[i].results = nested_results;
            nested_args[i].parent = i;
            nested_args[i].round = 0u;
            nested_args[i].child = 0u;
            nested_jobs[i].fn = pool_test_nested_parent;
            nested_jobs[i].arg = &nested_args[i];
        }
        for (uint32_t round = 0u; round < DK_POOL_TEST_ROUNDS && passed; round++) {
            for (size_t i = 0u; i < sizeof(nested_results) / sizeof(nested_results[0]); i++) {
                nested_results[i] = DK_POOL_TEST_UNWRITTEN;
            }
            for (uint32_t i = 0u; i < DK_POOL_NESTED_PARENTS; i++) {
                nested_args[i].round = round;
            }
            dk_par_dispatch(nested_jobs, DK_POOL_NESTED_PARENTS);
            for (uint32_t parent = 0u; parent < DK_POOL_NESTED_PARENTS && passed; parent++) {
                for (uint32_t child = 0u; child < DK_POOL_NESTED_CHILDREN; child++) {
                    uint32_t index = parent * DK_POOL_NESTED_CHILDREN + child;
                    uint64_t value = ((uint64_t)parent << 32) |
                                     ((uint64_t)round << 16) | child;
                    uint64_t expected =
                        (value ^ 0xD6E8FEB86659FD93ULL) * 0xA5A3564E27F8862FULL;
                    if (nested_results[index] == DK_POOL_TEST_UNWRITTEN ||
                        nested_results[index] != expected) {
                        fprintf(stderr, "FAIL: nested dispatch mismatch at parent %u child %u\n",
                                parent, child);
                        passed = false;
                        break;
                    }
                }
            }
        }
    }

    if (passed) {
        printf("  [PASS] Pool stress, nested dispatch & bit-exact equivalence (single-thread env vs runtime override; %u rounds)\n",
               DK_POOL_TEST_ROUNDS);
    }

    if (passed && !test_pool_skewed_stealing_and_overflow()) {
        passed = false;
    }
    if (passed && !test_pool_optimal_workers_and_numa()) {
        passed = false;
    }
    if (passed) {
        dk_par_pool_shutdown();
        if (!test_pool_checked_trap_capture()) {
            passed = false;
        }
    }

cleanup:
    dk_par_set_deterministic(startup_single_thread_mode);
    return passed;
}

/* -------------------------------------------------------------------------
 * Part 2: Benchmark Kernels (No-Inline for Clean Measurement)
 * ------------------------------------------------------------------------- */

#if defined(__GNUC__) || defined(__clang__)
#define DK_NOINLINE __attribute__((noinline))
#elif defined(_MSC_VER)
#define DK_NOINLINE __declspec(noinline)
#else
#define DK_NOINLINE
#endif

static DK_NOINLINE void step_aos_dense(EntityAoS * restrict ents, uint32_t n, float dt) {
    for (uint32_t i = 0u; i < n; i++) {
        ents[i].pos_x += ents[i].vel_x * dt;
        ents[i].pos_y += ents[i].vel_y * dt;
        ents[i].pos_z += ents[i].vel_z * dt;
    }
}

static DK_NOINLINE void step_aos_sparse(EntityAoS * restrict ents, uint32_t n, float dt) {
    for (uint32_t i = 0u; i < n; i++) {
        if (ents[i].flags & (1u << 31)) {
            ents[i].pos_x += ents[i].vel_x * dt;
            ents[i].pos_y += ents[i].vel_y * dt;
            ents[i].pos_z += ents[i].vel_z * dt;
        }
    }
}

static DK_NOINLINE void step_oop_ptrs_dense(EntityAoS * const * restrict ptrs, uint32_t n, float dt) {
    for (uint32_t i = 0u; i < n; i++) {
        EntityAoS *e = ptrs[i];
        e->pos_x += e->vel_x * dt;
        e->pos_y += e->vel_y * dt;
        e->pos_z += e->vel_z * dt;
    }
}

/* Dekker emitted C23 style: guaranteed non-aliasing `restrict` columns + dual-path TZCNT/SIMD */
static DK_NOINLINE void step_dekker_region(const DkRegion * restrict p, float dt) {
    float * restrict px = (float *)dk_region_col_ptr(p, COL_POS_X);
    float * restrict py = (float *)dk_region_col_ptr(p, COL_POS_Y);
    float * restrict pz = (float *)dk_region_col_ptr(p, COL_POS_Z);
    const float * restrict vx = (const float *)dk_region_col_ptr(p, COL_VEL_X);
    const float * restrict vy = (const float *)dk_region_col_ptr(p, COL_VEL_Y);
    const float * restrict vz = (const float *)dk_region_col_ptr(p, COL_VEL_Z);

    DK_REGION_FOREACH_BLOCK(p, w, base, word, {
        /* Dense 64-slot block: unmasked auto-vectorized SIMD loop */
        float * restrict bpx = px + base;
        float * restrict bpy = py + base;
        float * restrict bpz = pz + base;
        const float * restrict bvx = vx + base;
        const float * restrict bvy = vy + base;
        const float * restrict bvz = vz + base;
        for (uint32_t i = 0u; i < 64u; i++) {
            bpx[i] += bvx[i] * dt;
            bpy[i] += bvy[i] * dt;
            bpz[i] += bvz[i] * dt;
        }
    }, {
        /* Sparse block: hardware TZCNT + BLSR direct jump to live slot */
        const uint32_t idx = base + bit;
        px[idx] += vx[idx] * dt;
        py[idx] += vy[idx] * dt;
        pz[idx] += vz[idx] * dt;
    });
}

/* Dekker Region with [Tmr] radiation-hardened PosX (majority vote read + 3-bank write) */
static DK_NOINLINE void step_dekker_region_tmr(const DkRegion * restrict p, float dt) {
    uint32_t * restrict px_a = (uint32_t *)dk_region_tmr_bank(p, COL_POS_X, 0u);
    uint32_t * restrict px_b = (uint32_t *)dk_region_tmr_bank(p, COL_POS_X, 1u);
    uint32_t * restrict px_c = (uint32_t *)dk_region_tmr_bank(p, COL_POS_X, 2u);
    float * restrict py = (float *)dk_region_col_ptr(p, COL_POS_Y);
    float * restrict pz = (float *)dk_region_col_ptr(p, COL_POS_Z);
    const float * restrict vx = (const float *)dk_region_col_ptr(p, COL_VEL_X);
    const float * restrict vy = (const float *)dk_region_col_ptr(p, COL_VEL_Y);
    const float * restrict vz = (const float *)dk_region_col_ptr(p, COL_VEL_Z);

    DK_REGION_FOREACH_BLOCK(p, w, base, word, {
        for (uint32_t i = 0u; i < 64u; i++) {
            const uint32_t idx = base + i;
            float x = dk_tmr_read_f32(px_a, px_b, px_c, idx) + vx[idx] * dt;
            dk_tmr_write_f32(px_a, px_b, px_c, idx, x);
            py[idx] += vy[idx] * dt;
            pz[idx] += vz[idx] * dt;
        }
    }, {
        const uint32_t idx = base + bit;
        float x = dk_tmr_read_f32(px_a, px_b, px_c, idx) + vx[idx] * dt;
        dk_tmr_write_f32(px_a, px_b, px_c, idx, x);
        py[idx] += vy[idx] * dt;
        pz[idx] += vz[idx] * dt;
    });
}

/* Declarative query benchmark: query(e) |> where(e => e.Flags[0]) |> max(e => e.PosX) */
static DK_NOINLINE float query_aos_max_armed(const EntityAoS * restrict ents, uint32_t n) {
    float best = -1e30f;
    for (uint32_t i = 0u; i < n; i++) {
        if ((ents[i].flags & 1u) != 0u) {
            if (ents[i].pos_x > best) best = ents[i].pos_x;
        }
    }
    return best;
}

static DK_NOINLINE float query_dekker_max_armed(const DkRegion * restrict p) {
    const float * restrict px = (const float *)dk_region_col_ptr(p, COL_POS_X);
    const uint32_t * restrict fl = (const uint32_t *)dk_region_col_ptr(p, COL_FLAGS);
    float best = -1e30f;

    DK_REGION_FOREACH_BLOCK(p, w, base, word, {
        const float * restrict bpx = px + base;
        const uint32_t * restrict bfl = fl + base;
        for (uint32_t i = 0u; i < 64u; i++) {
            float candidate = ((bfl[i] & 1u) != 0u) ? bpx[i] : -1e30f;
            if (candidate > best) best = candidate;
        }
    }, {
        const uint32_t idx = base + bit;
        if ((fl[idx] & 1u) != 0u && px[idx] > best) best = px[idx];
    });
    return best;
}

/* -------------------------------------------------------------------------
 * Benchmark Runner
 * ------------------------------------------------------------------------- */

static void *bench_aligned_calloc(size_t align, size_t size) {
    size_t rounded = (size + align - 1u) & ~(align - 1u);
#ifdef _WIN32
    void *p = _aligned_malloc(rounded, align);
#else
    void *p = aligned_alloc(align, rounded);
#endif
    if (p) memset(p, 0, rounded);
    return p;
}

static void bench_aligned_free(void *p) {
#ifdef _WIN32
    _aligned_free(p);
#else
    free(p);
#endif
}

static void run_benchmarks(uint32_t n, uint32_t iters) {
    printf("\n=== Part 2: Head-to-Head Benchmarks (N = %u entities, %u sweeps) ===\n", n, iters);
    const float dt = 0.0166667f;

    /* 1. Allocate C AoS array (128B struct, 64B aligned to satisfy alignas(64)) */
    EntityAoS *aos = (EntityAoS *)bench_aligned_calloc(64u, (size_t)n * sizeof(EntityAoS));

    /* 2. Allocate OOP-style individual heap pointers (shuffled for realistic fragmentation) */
    EntityAoS **ptrs = (EntityAoS **)malloc(n * sizeof(EntityAoS *));
    for (uint32_t i = 0u; i < n; i++) {
        ptrs[i] = (EntityAoS *)bench_aligned_calloc(64u, sizeof(EntityAoS));
    }
    for (uint32_t i = n - 1u; i > 0u; i--) {
        uint32_t j = (uint32_t)(rng_next() % (i + 1u));
        EntityAoS *tmp = ptrs[i];
        ptrs[i] = ptrs[j];
        ptrs[j] = tmp;
    }

    /* 3. Allocate Dekker Guard-Paged Region (Standard & TMR variant) */
    const DkColSpec specs[COL_COUNT] = {
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_NORMAL }
    };
    const DkColSpec tmr_specs[COL_COUNT] = {
        { sizeof(float),    DK_COL_TMR    }, /* PosX is [Tmr] 3-bank majority voted */
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_NORMAL }
    };

    DkRegion plane, tmr_plane;
    if (!dk_region_init(&plane, n, specs, COL_COUNT, true) ||
        !dk_region_init(&tmr_plane, n, tmr_specs, COL_COUNT, true)) {
        fprintf(stderr, "ERROR: Plane allocation failed\n");
        exit(1);
    }

    DkId *handles = (DkId *)malloc(n * sizeof(DkId));
    float *px = (float *)dk_region_col_ptr(&plane, COL_POS_X);
    float *py = (float *)dk_region_col_ptr(&plane, COL_POS_Y);
    float *pz = (float *)dk_region_col_ptr(&plane, COL_POS_Z);
    float *vx = (float *)dk_region_col_ptr(&plane, COL_VEL_X);
    float *vy = (float *)dk_region_col_ptr(&plane, COL_VEL_Y);
    float *vz = (float *)dk_region_col_ptr(&plane, COL_VEL_Z);
    uint32_t *fl = (uint32_t *)dk_region_col_ptr(&plane, COL_FLAGS);

    uint32_t *tpx_a = (uint32_t *)dk_region_tmr_bank(&tmr_plane, COL_POS_X, 0u);
    uint32_t *tpx_b = (uint32_t *)dk_region_tmr_bank(&tmr_plane, COL_POS_X, 1u);
    uint32_t *tpx_c = (uint32_t *)dk_region_tmr_bank(&tmr_plane, COL_POS_X, 2u);
    float *tpy = (float *)dk_region_col_ptr(&tmr_plane, COL_POS_Y);
    float *tpz = (float *)dk_region_col_ptr(&tmr_plane, COL_POS_Z);
    float *tvx = (float *)dk_region_col_ptr(&tmr_plane, COL_VEL_X);
    float *tvy = (float *)dk_region_col_ptr(&tmr_plane, COL_VEL_Y);
    float *tvz = (float *)dk_region_col_ptr(&tmr_plane, COL_VEL_Z);

    /* Seed identical deterministic initial data across all contenders */
    for (uint32_t i = 0u; i < n; i++) {
        float x0 = (float)(i & 1023u) * 0.5f;
        float y0 = (float)((i >> 4) & 511u) * 0.25f;
        float z0 = (float)((i >> 8) & 255u) * 0.125f;
        float dx = 1.0f + (float)(i & 15u) * 0.1f;
        float dy = -0.5f + (float)((i >> 2) & 7u) * 0.2f;
        float dz = 0.25f;
        uint32_t f = (1u << 31) | ((i % 5u == 0u) ? 1u : 0u);

        aos[i].pos_x = x0; aos[i].pos_y = y0; aos[i].pos_z = z0;
        aos[i].vel_x = dx; aos[i].vel_y = dy; aos[i].vel_z = dz;
        aos[i].flags = f;

        ptrs[i]->pos_x = x0; ptrs[i]->pos_y = y0; ptrs[i]->pos_z = z0;
        ptrs[i]->vel_x = dx; ptrs[i]->vel_y = dy; ptrs[i]->vel_z = dz;
        ptrs[i]->flags = f;

        handles[i] = dk_region_spawn(&plane);
        (void)dk_region_spawn(&tmr_plane);

        px[i] = x0; py[i] = y0; pz[i] = z0;
        vx[i] = dx; vy[i] = dy; vz[i] = dz;
        fl[i] = f;

        dk_tmr_write_f32(tpx_a, tpx_b, tpx_c, i, x0);
        tpy[i] = y0; tpz[i] = z0;
        tvx[i] = dx; tvy[i] = dy; tvz[i] = dz;
    }

    /* Warmup */
    step_aos_dense(aos, n, dt);
    step_oop_ptrs_dense(ptrs, n, dt);
    step_dekker_region(&plane, dt);
    step_dekker_region_tmr(&tmr_plane, dt);

    /* Benchmark A: 100% Dense Kinematics */
    double t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_aos_dense(aos, n, dt);
    double dt_aos_dense = now_sec() - t0;

    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_oop_ptrs_dense(ptrs, n, dt);
    double dt_oop_dense = now_sec() - t0;

    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_dekker_region(&plane, dt);
    double dt_dk_dense = now_sec() - t0;

    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_dekker_region_tmr(&tmr_plane, dt);
    double dt_dk_tmr = now_sec() - t0;

    /* Verify numerical equivalence (checksum) */
    double sum_aos = 0.0, sum_dk = 0.0, sum_tmr = 0.0;
    for (uint32_t i = 0u; i < n; i++) {
        sum_aos += (double)aos[i].pos_x;
        sum_dk  += (double)px[i];
        sum_tmr += (double)dk_tmr_read_f32(tpx_a, tpx_b, tpx_c, i);
    }
    if (fabs(sum_aos - sum_dk) > 1e-2 || fabs(sum_aos - sum_tmr) > 1e-2) {
        fprintf(stderr, "ERROR: checksum divergence aos=%.2f dk=%.2f tmr=%.2f\n",
                sum_aos, sum_dk, sum_tmr);
        exit(1);
    }

    /* Benchmark B: Filtered Query `query |> where(Flags[0]) |> max(PosX)` */
    volatile float sink_q = 0.0f;
    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) sink_q = query_aos_max_armed(aos, n);
    double dt_q_aos = now_sec() - t0;
    float q_aos_val = sink_q;

    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) sink_q = query_dekker_max_armed(&plane);
    double dt_q_dk = now_sec() - t0;
    float q_dk_val = sink_q;
    if (fabsf(q_aos_val - q_dk_val) > 1e-3f) {
        fprintf(stderr, "ERROR: query mismatch %.4f vs %.4f\n", q_aos_val, q_dk_val);
        exit(1);
    }

    /* Benchmark C: 50% Sparse (every 2nd entity destroyed — tests TZCNT+BLSR) */
    for (uint32_t i = 1u; i < n; i += 2u) {
        aos[i].flags &= ~(1u << 31);
        dk_region_destroy(&plane, handles[i]);
    }
    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_aos_sparse(aos, n, dt);
    double dt_aos_50 = now_sec() - t0;

    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_dekker_region(&plane, dt);
    double dt_dk_50 = now_sec() - t0;

    /* Benchmark D: 5% Clustered Live (95% empty 64-slot blocks — tests 1-cycle zero-word skip) */
    for (uint32_t i = 0u; i < n; i += 2u) {
        if ((i / 64u) % 20u != 0u) {
            aos[i].flags &= ~(1u << 31);
            dk_region_destroy(&plane, handles[i]);
        }
    }
    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_aos_sparse(aos, n, dt);
    double dt_aos_5 = now_sec() - t0;

    t0 = now_sec();
    for (uint32_t k = 0u; k < iters; k++) step_dekker_region(&plane, dt);
    double dt_dk_5 = now_sec() - t0;

    const double total_ops = (double)n * (double)iters;
    printf("\n%-42s | %9s | %10s | %10s\n", "Benchmark", "Total ms", "ns/entity", "vs C AoS");
    printf("-------------------------------------------+-----------+------------+-----------\n");
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "1a. C AoS (128B contiguous, 100% dense)",
           dt_aos_dense * 1e3, dt_aos_dense * 1e9 / total_ops, 1.0);
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "1b. C OOP Heap (shuffled malloc, 100%)",
           dt_oop_dense * 1e3, dt_oop_dense * 1e9 / total_ops, dt_aos_dense / dt_oop_dense);
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "1c. Dekker Region (SoA+SIMD, 100% dense)",
           dt_dk_dense * 1e3, dt_dk_dense * 1e9 / total_ops, dt_aos_dense / dt_dk_dense);
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "1d. Dekker Region + [Tmr] PosX (100%)",
           dt_dk_tmr * 1e3, dt_dk_tmr * 1e9 / total_ops, dt_aos_dense / dt_dk_tmr);
    printf("-------------------------------------------+-----------+------------+-----------\n");
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "2a. C AoS Filtered Query (max PosX)",
           dt_q_aos * 1e3, dt_q_aos * 1e9 / total_ops, 1.0);
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "2b. Dekker Region Fused Query (SIMD)",
           dt_q_dk * 1e3, dt_q_dk * 1e9 / total_ops, dt_q_aos / dt_q_dk);
    printf("-------------------------------------------+-----------+------------+-----------\n");
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "3a. C AoS Sparse (50% alive)",
           dt_aos_50 * 1e3, dt_aos_50 * 1e9 / total_ops, 1.0);
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "3b. Dekker Region Sparse (50% TZCNT)",
           dt_dk_50 * 1e3, dt_dk_50 * 1e9 / total_ops, dt_aos_50 / dt_dk_50);
    printf("-------------------------------------------+-----------+------------+-----------\n");
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "4a. C AoS Clustered Sparse (2.5% live)",
           dt_aos_5 * 1e3, dt_aos_5 * 1e9 / total_ops, 1.0);
    printf("%-42s | %9.2f | %10.3f | %9.2fx\n", "4b. Dekker Region Zero-Word Skip (2.5%)",
           dt_dk_5 * 1e3, dt_dk_5 * 1e9 / total_ops, dt_aos_5 / dt_dk_5);
    printf("\nChecksums verified: PosX sum = %.2f | Max armed PosX = %.2f\n", sum_dk, q_dk_val);

    free(handles);
    dk_region_free(&plane);
    dk_region_free(&tmr_plane);
    for (uint32_t i = 0u; i < n; i++) bench_aligned_free(ptrs[i]);
    free(ptrs);
    bench_aligned_free(aos);
}

int main(int argc, char **argv) {
    setvbuf(stdout, NULL, _IONBF, 0);
    uint32_t n = 262144u;
    uint32_t iters = 400u;
    if (argc >= 2) n = (uint32_t)strtoul(argv[1], NULL, 10);
    if (argc >= 3) iters = (uint32_t)strtoul(argv[2], NULL, 10);

    if (!run_verification_suite()) {
        return 1;
    }
    if (!run_pool_verification_tests()) {
        return 1;
    }
    run_benchmarks(n, iters);
    return 0;
}
