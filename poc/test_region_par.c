/*
 * test_region_par.c — Verification Suite for Deterministic Parallel Tree
 * Reductions (R026) and Bounded Lock-Free MPMC DkIdChannel (R030)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -pthread -Ipoc poc/test_region_par.c -o poc/test_region_par -lm
 *   ./poc/test_region_par
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_region_par.h"

#include <stdio.h>

#define CHECK_PAR(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

static bool test_deterministic_parallel_reductions(void) {
    const DkColSpec specs[3] = {
        { sizeof(uint64_t), DK_COL_NORMAL },
        { sizeof(int64_t),  DK_COL_NORMAL },
        { sizeof(double),   DK_COL_TMR    }
    };
    DkRegion r = {0};
    CHECK_PAR(dk_region_init(&r, 2048u, specs, 3u, true));

    /* Empty region must return identity */
    CHECK_PAR(dk_region_reduce_u64(&r, 0u, DK_REDUCE_ADD, 7u) == 7u);
    CHECK_PAR(dk_region_reduce_i64(&r, 1u, DK_REDUCE_MIN, INT64_MAX) == INT64_MAX);
    CHECK_PAR(dk_region_reduce_f64(&r, 2u, DK_REDUCE_ADD, 0.0) == 0.0);

    DkId ids[2000];
    uint64_t *ucol = (uint64_t *)dk_region_col_ptr(&r, 0u);
    int64_t  *icol = (int64_t *)dk_region_col_ptr(&r, 1u);
    uint64_t *f0   = (uint64_t *)dk_region_tmr_bank(&r, 2u, 0u);
    uint64_t *f1   = (uint64_t *)dk_region_tmr_bank(&r, 2u, 1u);
    uint64_t *f2   = (uint64_t *)dk_region_tmr_bank(&r, 2u, 2u);

    uint64_t expected_sum_u64 = 0u;
    uint64_t expected_or_u64  = 0u;
    uint64_t expected_and_u64 = UINT64_MAX;
    int64_t  expected_min_i64 = INT64_MAX;
    int64_t  expected_max_i64 = INT64_MIN;

    for (uint32_t i = 0u; i < 2000u; i++) {
        ids[i] = dk_region_spawn(&r);
        CHECK_PAR(ids[i] != DK_ID_NONE);
        uint32_t s = dk_id_slot(ids[i]);
        ucol[s] = (uint64_t)(i * 3u + 5u);
        icol[s] = (int64_t)i - 1000;

        /* Deliberately non-associative IEEE-754 double pattern */
        double dv = (i % 4u == 0u) ? 1e12 :
                    (i % 4u == 1u) ? -1e12 :
                    (i % 4u == 2u) ? 0.1 : -0.3 + (double)(i % 7u) * 0.01;
        uint64_t bits = 0u;
        memcpy(&bits, &dv, sizeof(bits));
        f0[s] = bits;
        f1[s] = bits;
        f2[s] = bits;
        /* Inject a single-bank TMR cosmic-ray bit-flip on every 9th slot */
        if (i % 9u == 0u) {
            f1[s] ^= (UINT64_C(1) << (i & 63u));
        }
    }

    /* Punch sparse holes across multiple 64-slot liveness words */
    for (uint32_t i = 0u; i < 2000u; i += 5u) {
        CHECK_PAR(dk_region_destroy(&r, ids[i]));
    }

    for (uint32_t i = 0u; i < 2000u; i++) {
        if (i % 5u == 0u) continue;
        uint64_t uv = (uint64_t)(i * 3u + 5u);
        int64_t  iv = (int64_t)i - 1000;
        expected_sum_u64 += uv;
        expected_or_u64  |= uv;
        expected_and_u64 &= uv;
        if (iv < expected_min_i64) expected_min_i64 = iv;
        if (iv > expected_max_i64) expected_max_i64 = iv;
    }

    /* Compare single-threaded deterministic vs multi-worker parallel */
    dk_par_set_deterministic(true);
    uint64_t u_sum_1 = dk_region_reduce_u64(&r, 0u, DK_REDUCE_ADD, 0u);
    uint64_t u_or_1  = dk_region_reduce_u64(&r, 0u, DK_REDUCE_BITOR, 0u);
    uint64_t u_and_1 = dk_region_reduce_u64(&r, 0u, DK_REDUCE_BITAND, UINT64_MAX);
    int64_t  i_min_1 = dk_region_reduce_i64(&r, 1u, DK_REDUCE_MIN, INT64_MAX);
    int64_t  i_max_1 = dk_region_reduce_i64(&r, 1u, DK_REDUCE_MAX, INT64_MIN);
    double   f_sum_1 = dk_region_reduce_f64(&r, 2u, DK_REDUCE_ADD, 0.0);

    dk_par_set_deterministic(false);
    uint64_t u_sum_p = dk_region_reduce_u64(&r, 0u, DK_REDUCE_ADD, 0u);
    uint64_t u_or_p  = dk_region_reduce_u64(&r, 0u, DK_REDUCE_BITOR, 0u);
    uint64_t u_and_p = dk_region_reduce_u64(&r, 0u, DK_REDUCE_BITAND, UINT64_MAX);
    int64_t  i_min_p = dk_region_reduce_i64(&r, 1u, DK_REDUCE_MIN, INT64_MAX);
    int64_t  i_max_p = dk_region_reduce_i64(&r, 1u, DK_REDUCE_MAX, INT64_MIN);
    double   f_sum_p = dk_region_reduce_f64(&r, 2u, DK_REDUCE_ADD, 0.0);

    CHECK_PAR(u_sum_1 == expected_sum_u64 && u_sum_p == expected_sum_u64);
    CHECK_PAR(u_or_1 == expected_or_u64 && u_or_p == expected_or_u64);
    CHECK_PAR(u_and_1 == expected_and_u64 && u_and_p == expected_and_u64);
    CHECK_PAR(i_min_1 == expected_min_i64 && i_min_p == expected_min_i64);
    CHECK_PAR(i_max_1 == expected_max_i64 && i_max_p == expected_max_i64);
    /* Bit-exact IEEE-754 double equivalence across thread counts! */
    CHECK_PAR(memcmp(&f_sum_1, &f_sum_p, sizeof(double)) == 0);

    dk_region_free(&r);
    printf("  [PASS] Bit-exact deterministic parallel tree reductions (u64, i64, [Tmr] f64)\n");
    return true;
}

enum {
    DK_LARGE_SPARSE_CAP = 65536u
};

static DkId s_large_sparse_ids[DK_LARGE_SPARSE_CAP];

static bool large_sparse_is_candidate(uint32_t i) {
    if (i == 65530u) return true; /* Anchor word 1023 so high_water_word == 1024 */
    if (((i >> 6) % 23u) == 5u) return false; /* Leave scattered empty liveness words */
    return (((i * 2654435761u) ^ (i >> 9)) & 0xFFFFu) < 6291u;
}

static bool test_large_sparse_deterministic_reduction_parity(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint64_t), DK_COL_NORMAL },
        { sizeof(double),   DK_COL_TMR    }
    };
    DkRegion r = {0};
    CHECK_PAR(dk_region_init(&r, DK_LARGE_SPARSE_CAP, specs, 2u, true));

    uint64_t *ucol = (uint64_t *)dk_region_col_ptr(&r, 0u);
    uint64_t *f0   = (uint64_t *)dk_region_tmr_bank(&r, 1u, 0u);
    uint64_t *f1   = (uint64_t *)dk_region_tmr_bank(&r, 1u, 1u);
    uint64_t *f2   = (uint64_t *)dk_region_tmr_bank(&r, 1u, 2u);

    for (uint32_t i = 0u; i < DK_LARGE_SPARSE_CAP; i++) {
        s_large_sparse_ids[i] = dk_region_spawn(&r);
        CHECK_PAR(s_large_sparse_ids[i] != DK_ID_NONE);
        uint32_t s = dk_id_slot(s_large_sparse_ids[i]);
        ucol[s] = ((uint64_t)i * UINT64_C(1315423911)) ^ UINT64_C(0x5A5AA5A5);

        /* Strongly non-associative IEEE-754 double magnitudes across 1,024 words */
        uint32_t m = (i * 40503u) & 7u;
        double dv = (m == 0u) ?  1e14 :
                    (m == 1u) ? -1e14 :
                    (m == 2u) ?  1e7  :
                    (m == 3u) ? -1e7  :
                    (m == 4u) ?  0.3333333333333333 :
                    (m == 5u) ? -0.2500000000000001 :
                    (m == 6u) ? ((double)(i & 1023u) * 1e-3) :
                                (-(double)((i >> 3) & 511u) * 1e-4);
        uint64_t bits = 0u;
        memcpy(&bits, &dv, sizeof(bits));
        f0[s] = bits;
        f1[s] = ((i % 13u) == 0u) ? (bits ^ (UINT64_C(1) << (i & 63u))) : bits;
        f2[s] = bits;
    }
    CHECK_PAR(r.high_water_word == 1024u);

    /* Keep ~6,000 pseudo-randomly scattered slots, then destroy every 3rd (~4,000 live) */
    uint32_t cand_rank = 0u;
    uint64_t expected_u64 = 0u;
    for (uint32_t i = 0u; i < DK_LARGE_SPARSE_CAP; i++) {
        bool keep = false;
        if (large_sparse_is_candidate(i)) {
            keep = (i == 65530u) || ((cand_rank % 3u) != 0u);
            cand_rank++;
        }
        if (!keep) {
            CHECK_PAR(dk_region_destroy(&r, s_large_sparse_ids[i]));
            s_large_sparse_ids[i] = DK_ID_NONE;
        } else {
            expected_u64 += ((uint64_t)i * UINT64_C(1315423911)) ^ UINT64_C(0x5A5AA5A5);
        }
    }
    CHECK_PAR(r.high_water_word == 1024u);
    CHECK_PAR(r.live_count >= 3500u && r.live_count <= 4500u);

    /* Default multi-worker reduction */
    uint64_t u_multi   = dk_region_reduce_u64(&r, 0u, DK_REDUCE_ADD, 0u);
    double   sum_multi = dk_region_reduce_f64(&r, 1u, DK_REDUCE_ADD, 0.0);

    /* Single-thread deterministic reduction */
    dk_par_set_deterministic(true);
    uint64_t u_det   = dk_region_reduce_u64(&r, 0u, DK_REDUCE_ADD, 0u);
    double   sum_det = dk_region_reduce_f64(&r, 1u, DK_REDUCE_ADD, 0.0);
#ifndef DK_SINGLE_THREAD_DETERMINISTIC
    dk_par_set_deterministic(false);
#endif

    CHECK_PAR(u_multi == expected_u64 && u_det == expected_u64);
    CHECK_PAR(memcmp(&sum_multi, &sum_det, sizeof(double)) == 0);

    dk_region_free(&r);
    printf("  [PASS] 65,536-slot (1,024-word, ~4,000 sparse live) bit-exact IEEE-754 reduction parity\n");
    return true;
}

enum {
    DK_CH_PRODUCERS = 4u,
    DK_CH_CONSUMERS = 4u,
    DK_CH_PER_PROD  = 256u,
    DK_CH_TOTAL     = DK_CH_PRODUCERS * DK_CH_PER_PROD
};

typedef struct DkChanTestArg {
    DkIdChannel       *ch;
    uint32_t           worker_id;
    bool               is_producer;
    DK_CH_ATOMIC_U32  *seen_counts;
    DK_CH_ATOMIC_U32  *received_total;
} DkChanTestArg;

static void channel_worker(void *raw) {
    DkChanTestArg *arg = (DkChanTestArg *)raw;
    if (arg->is_producer) {
        uint32_t base = arg->worker_id * DK_CH_PER_PROD;
        for (uint32_t i = 0u; i < DK_CH_PER_PROD; i++) {
            DkId tok = dk_id_pack(base + i, 1u);
            while (!dk_channel_try_send(arg->ch, tok)) {
                /* spin until consumer frees a slot */
            }
        }
    } else {
        for (;;) {
            DkId tok = DK_ID_NONE;
            if (dk_channel_try_recv(arg->ch, &tok)) {
                uint32_t slot = dk_id_slot(tok);
                if (slot < DK_CH_TOTAL) {
                    uint32_t cur = dk_ch_load_rlx(&arg->seen_counts[slot]);
                    while (!dk_ch_cas_rel(&arg->seen_counts[slot], &cur, cur + 1u)) {}
                }
                uint32_t tot = dk_ch_load_rlx(arg->received_total);
                while (!dk_ch_cas_rel(arg->received_total, &tot, tot + 1u)) {}
            } else if (dk_ch_load_acq(arg->received_total) >= DK_CH_TOTAL) {
                break;
            }
        }
    }
}

static bool test_lockfree_id_channel(void) {
    DkIdChannel ch = {0};
    /* Reject non-power-of-two and tiny capacities */
    CHECK_PAR(!dk_channel_init(&ch, 0u));
    CHECK_PAR(!dk_channel_init(&ch, 1u));
    CHECK_PAR(!dk_channel_init(&ch, 3u));
    CHECK_PAR(dk_channel_init(&ch, 64u));
    CHECK_PAR(dk_channel_capacity(&ch) == 64u);

    /* Reject DK_ID_NONE fail-closed */
    CHECK_PAR(!dk_channel_try_send(&ch, DK_ID_NONE));
    DkId out = DK_ID_NONE;
    CHECK_PAR(!dk_channel_try_recv(&ch, &out));

    /* Fill to exact capacity and verify backpressure */
    for (uint32_t i = 0u; i < 64u; i++) {
        CHECK_PAR(dk_channel_try_send(&ch, dk_id_pack(i, 3u)));
    }
    CHECK_PAR(!dk_channel_try_send(&ch, dk_id_pack(99u, 3u)));
    for (uint32_t i = 0u; i < 64u; i++) {
        CHECK_PAR(dk_channel_try_recv(&ch, &out) && out == dk_id_pack(i, 3u));
    }
    CHECK_PAR(!dk_channel_try_recv(&ch, &out));

    /* Multi-producer / multi-consumer contention test (1,024 affine handles) */
    DK_CH_ATOMIC_U32 seen_counts[DK_CH_TOTAL];
    DK_CH_ATOMIC_U32 received_total;
    for (uint32_t i = 0u; i < DK_CH_TOTAL; i++) dk_ch_store_rlx(&seen_counts[i], 0u);
    dk_ch_store_rlx(&received_total, 0u);

    DkChanTestArg args[DK_CH_PRODUCERS + DK_CH_CONSUMERS];
    DkParJob jobs[DK_CH_PRODUCERS + DK_CH_CONSUMERS];
    for (uint32_t i = 0u; i < DK_CH_PRODUCERS; i++) {
        args[i].ch = &ch;
        args[i].worker_id = i;
        args[i].is_producer = true;
        args[i].seen_counts = seen_counts;
        args[i].received_total = &received_total;
        jobs[i].fn = channel_worker;
        jobs[i].arg = &args[i];
    }
    for (uint32_t i = 0u; i < DK_CH_CONSUMERS; i++) {
        uint32_t idx = DK_CH_PRODUCERS + i;
        args[idx].ch = &ch;
        args[idx].worker_id = i;
        args[idx].is_producer = false;
        args[idx].seen_counts = seen_counts;
        args[idx].received_total = &received_total;
        jobs[idx].fn = channel_worker;
        jobs[idx].arg = &args[idx];
    }

    DkThread threads[DK_CH_PRODUCERS + DK_CH_CONSUMERS];
    for (uint32_t i = 0u; i < DK_CH_PRODUCERS + DK_CH_CONSUMERS; i++) {
        dk_thread_spawn(&threads[i], &jobs[i]);
    }
    for (uint32_t i = 0u; i < DK_CH_PRODUCERS + DK_CH_CONSUMERS; i++) {
        dk_thread_join(threads[i]);
    }

    CHECK_PAR(dk_ch_load_acq(&received_total) == DK_CH_TOTAL);
    for (uint32_t i = 0u; i < DK_CH_TOTAL; i++) {
        CHECK_PAR(dk_ch_load_acq(&seen_counts[i]) == 1u);
    }

    dk_channel_free(&ch);
    printf("  [PASS] Lock-free MPMC DkIdChannel (backpressure + 1,024 concurrent affine handles)\n");
    return true;
}

int main(void) {
    int rc = 0;
    printf("=== Dekker Region Parallel Reduction & Lock-Free Channel Verification ===\n");
    if (!test_deterministic_parallel_reductions()) rc = 1;
    else if (!test_large_sparse_deterministic_reduction_parity()) rc = 1;
    else if (!test_lockfree_id_channel()) rc = 1;
    dk_par_pool_shutdown();
    return rc;
}
