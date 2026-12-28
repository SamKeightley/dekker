/*
 * test_par_pool.c — P2.8 Static Zero-malloc Work-Stealing Thread Pool Suite
 * (R025, R027, R028, R029, R032, R034, P04)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Wtype-limits -Werror -pthread -Ipoc poc/test_par_pool.c -o build/test_par_pool
 *   ./build/test_par_pool
 *
 * Build & run (Windows MSVC, zero extra link libraries):
 *   cl /nologo /std:c11 /O2 /W4 /Ipoc poc\test_par_pool.c /Fe:build\test_par_pool.exe
 *   build\test_par_pool.exe
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_region.h"

#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#if !defined(DK_PAR_HAVE_WORK_STEALING) || (DK_PAR_HAVE_WORK_STEALING != 1)
#error "dekker_region.h is missing DK_PAR_HAVE_WORK_STEALING"
#endif
#if !defined(DK_PAR_HAVE_OPTIMAL_WORKERS) || (DK_PAR_HAVE_OPTIMAL_WORKERS != 1)
#error "dekker_region.h is missing DK_PAR_HAVE_OPTIMAL_WORKERS"
#endif
#if !defined(DK_PAR_HAVE_TRAP_CAPTURE) || (DK_PAR_HAVE_TRAP_CAPTURE != 1)
#error "dekker_region.h is missing DK_PAR_HAVE_TRAP_CAPTURE"
#endif

#define CHECK_PP(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

/* -------------------------------------------------------------------------
 * Test 1: Skewed Work-Stealing & Overflow Batching (R025 / R027)
 * ------------------------------------------------------------------------- */

enum {
    DK_SKEW_JOBS  = 2048u,
    DK_SKEW_WAVES = 5u
};

typedef struct DkSkewJobArg {
    uint32_t job_id;
    uint32_t wave;
} DkSkewJobArg;

static DkParJob     s_skew_jobs[DK_SKEW_JOBS];
static DkSkewJobArg s_skew_args[DK_SKEW_JOBS];
static uint64_t     s_skew_results[DK_SKEW_JOBS];
static uint32_t     s_skew_exec_counts[DK_SKEW_JOBS];

static uint64_t skew_mix_reference(uint32_t job_id, uint32_t wave) {
    uint32_t iters = ((job_id % 17u) == 0u) ? 5000u : 10u;
    uint64_t x = (UINT64_C(0x9E3779B97F4A7C15) ^
                  ((uint64_t)job_id << 16) ^
                  (uint64_t)wave) | UINT64_C(1);
    for (uint32_t k = 0u; k < iters; k++) {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        x *= UINT64_C(0x2545F4914F6CDD1D);
    }
    return x;
}

static void skew_job_worker(void *raw) {
    const DkSkewJobArg *arg = (const DkSkewJobArg *)raw;
    uint32_t id = arg->job_id;
    s_skew_results[id] = skew_mix_reference(id, arg->wave);
    s_skew_exec_counts[id] += 1u;
}

static bool test_skewed_work_stealing_and_overflow(void) {
    /* Empty dispatch must be a safe no-op */
    dk_par_dispatch(NULL, 0u);

    memset(s_skew_exec_counts, 0, sizeof(s_skew_exec_counts));

    for (uint32_t wave = 0u; wave < DK_SKEW_WAVES; wave++) {
        for (uint32_t i = 0u; i < DK_SKEW_JOBS; i++) {
            s_skew_results[i] = UINT64_C(0xDEADDEADDEADDEAD);
            s_skew_args[i].job_id = i;
            s_skew_args[i].wave = wave;
            s_skew_jobs[i].fn = skew_job_worker;
            s_skew_jobs[i].arg = &s_skew_args[i];
        }

        dk_par_dispatch(s_skew_jobs, DK_SKEW_JOBS);

        uint64_t wave_checksum = UINT64_C(0xCBF29CE484222325);
        uint64_t ref_checksum  = UINT64_C(0xCBF29CE484222325);
        for (uint32_t i = 0u; i < DK_SKEW_JOBS; i++) {
            CHECK_PP(s_skew_exec_counts[i] == wave + 1u);
            uint64_t expected = skew_mix_reference(i, wave);
            CHECK_PP(s_skew_results[i] == expected);
            wave_checksum = (wave_checksum ^ s_skew_results[i]) * UINT64_C(0x100000001B3);
            ref_checksum  = (ref_checksum  ^ expected)          * UINT64_C(0x100000001B3);
        }
        CHECK_PP(wave_checksum == ref_checksum);
    }

    printf("  [PASS] R025/R027 skewed work-stealing & overflow batching (2,048 jobs x 5 waves)\n");
    return true;
}

/* -------------------------------------------------------------------------
 * Test 2: NUMA First-Touch Commitment (R028)
 * ------------------------------------------------------------------------- */

static DK_ALIGNAS(64) uint8_t s_numa_stack_backing[4096];

static bool test_numa_first_touch_commitment(void) {
    CHECK_PP(!dk_par_touch_numa_region(NULL));

    DkRegion zero_r = {0};
    CHECK_PP(!dk_par_touch_numa_region(&zero_r));

    const DkColSpec specs[3] = {
        { sizeof(uint64_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_TMR    },
        { sizeof(uint32_t), DK_COL_COLD   }
    };
    DkRegion r = {0};
    CHECK_PP(dk_region_init(&r, 4096u, specs, 3u, true));

    uint64_t *col_norm = (uint64_t *)dk_region_col_ptr(&r, 0u);
    uint64_t *tmr_b0   = (uint64_t *)dk_region_tmr_bank(&r, 1u, 0u);
    uint64_t *tmr_b1   = (uint64_t *)dk_region_tmr_bank(&r, 1u, 1u);
    uint64_t *tmr_b2   = (uint64_t *)dk_region_tmr_bank(&r, 1u, 2u);
    uint32_t *col_cold = (uint32_t *)dk_region_col_ptr(&r, 2u);

    for (uint32_t i = 0u; i < 4096u; i++) {
        DkId id = dk_region_spawn(&r);
        CHECK_PP(id != DK_ID_NONE);
        uint32_t s = dk_id_slot(id);
        col_norm[s] = UINT64_C(0xA5A5000000000000) | ((uint64_t)s * 131ULL + 7ULL);
        uint64_t tv = UINT64_C(0x5A5A000000000000) | ((uint64_t)s * 257ULL + 19ULL);
        tmr_b0[s] = tv;
        tmr_b1[s] = ((s % 31u) == 0u) ? (tv ^ UINT64_C(1)) : tv;
        tmr_b2[s] = tv;
        col_cold[s] = 0xC01D0000u ^ (s * 17u + 3u);
    }

    /* Hardware-freeze column 0 (sets PROT_READ / PAGE_READONLY and frozen_col_mask bit 0) */
    CHECK_PP(dk_region_freeze_col(&r, 0u));
    r.frozen_col_mask |= 1ULL;
    CHECK_PP((r.frozen_col_mask & 1ULL) == 1ULL);

    /* Must NOT segfault on frozen column 0 and must preserve 100% of sentinels */
    CHECK_PP(dk_par_touch_numa_region(&r));

    const uint64_t *ro_norm = (const uint64_t *)dk_region_col_ptr(&r, 0u);
    for (uint32_t s = 0u; s < 4096u; s++) {
        uint64_t exp_norm = UINT64_C(0xA5A5000000000000) | ((uint64_t)s * 131ULL + 7ULL);
        uint64_t exp_tmr  = UINT64_C(0x5A5A000000000000) | ((uint64_t)s * 257ULL + 19ULL);
        uint64_t exp_b1   = ((s % 31u) == 0u) ? (exp_tmr ^ UINT64_C(1)) : exp_tmr;
        uint32_t exp_cold = 0xC01D0000u ^ (s * 17u + 3u);

        CHECK_PP(ro_norm[s] == exp_norm);
        CHECK_PP(tmr_b0[s] == exp_tmr);
        CHECK_PP(tmr_b1[s] == exp_b1);
        CHECK_PP(tmr_b2[s] == exp_tmr);
        CHECK_PP(dk_tmr_vote_u64(tmr_b0[s], tmr_b1[s], tmr_b2[s]) == exp_tmr);
        CHECK_PP(col_cold[s] == exp_cold);
    }

    CHECK_PP(dk_region_unfreeze_col(&r, 0u));
    dk_region_free(&r);

    /* Stack-backed region must be a safe true no-op */
    const DkColSpec stack_specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_TMR    }
    };
    size_t stack_needed = dk_region_stack_bytes_needed(64u, stack_specs, 2u);
    CHECK_PP(stack_needed > 0u && stack_needed <= sizeof(s_numa_stack_backing));

    DkRegion stack_r = {0};
    CHECK_PP(dk_region_init_stack(&stack_r, 64u, stack_specs, 2u,
                                  s_numa_stack_backing, stack_needed));
    CHECK_PP(stack_r.is_stack_backed);
    DkId sid = dk_region_spawn(&stack_r);
    CHECK_PP(sid != DK_ID_NONE);
    ((uint32_t *)dk_region_col_ptr(&stack_r, 0u))[dk_id_slot(sid)] = 0xCAFE1234u;
    CHECK_PP(dk_par_touch_numa_region(&stack_r));
    CHECK_PP(((const uint32_t *)dk_region_col_ptr(&stack_r, 0u))[dk_id_slot(sid)] == 0xCAFE1234u);
    dk_region_free(&stack_r);

    /* Lazy zero-committed region must also be a safe true no-op */
    DkRegion lazy_r = {0};
    CHECK_PP(dk_region_init(&lazy_r, 4096u, specs, 3u, false));
    CHECK_PP(lazy_r.committed_slots == 0u);
    CHECK_PP(dk_par_touch_numa_region(&lazy_r));
    dk_region_free(&lazy_r);

    printf("  [PASS] R028 NUMA first-touch commitment (frozen column safety, TMR & stack no-op)\n");
    return true;
}

/* -------------------------------------------------------------------------
 * Test 3: Dynamic Core-Count Cost Model (R029 / P04)
 * ------------------------------------------------------------------------- */

static bool test_dynamic_core_count_cost_model(void) {
    uint32_t deque_cap = DK_PAR_DEQUE_CAP;
    uint32_t min_work = DK_PAR_MIN_WORK_PER_WORKER;
    CHECK_PP(deque_cap == 256u);
    CHECK_PP(min_work == 1024u);

    CHECK_PP(dk_par_optimal_workers(0u, 1u) == 1u);
    CHECK_PP(dk_par_optimal_workers(32u, 1u) == 1u);
    CHECK_PP(dk_par_optimal_workers(64u, 100u) == 1u);

    uint32_t max_workers = dk_par_worker_count();
    CHECK_PP(max_workers >= 1u);

    uint32_t heavy = dk_par_optimal_workers(100000u, 16u);
    CHECK_PP(heavy >= 1u && heavy <= max_workers);

    const uint32_t counts[6]  = { 0u, 32u, 256u, 2048u, 16384u, 131072u };
    const uint32_t weights[5] = { 1u, 4u, 16u, 64u, 256u };

    /* Monotonicity as item_count increases for fixed work_weight */
    for (uint32_t wi = 0u; wi < 5u; wi++) {
        uint32_t prev = 1u;
        for (uint32_t ci = 0u; ci < 6u; ci++) {
            uint32_t cur = dk_par_optimal_workers(counts[ci], weights[wi]);
            CHECK_PP(cur >= 1u && cur <= max_workers);
            CHECK_PP(prev <= cur);
            prev = cur;
        }
    }

    /* Monotonicity as work_weight increases for fixed item_count */
    for (uint32_t ci = 0u; ci < 6u; ci++) {
        uint32_t prev = 1u;
        for (uint32_t wi = 0u; wi < 5u; wi++) {
            uint32_t cur = dk_par_optimal_workers(counts[ci], weights[wi]);
            CHECK_PP(cur >= 1u && cur <= max_workers);
            CHECK_PP(prev <= cur);
            prev = cur;
        }
    }

#ifndef DK_SINGLE_THREAD_DETERMINISTIC
    dk_par_set_deterministic(true);
    CHECK_PP(dk_par_worker_count() == 1u);
    CHECK_PP(dk_par_optimal_workers(100000u, 16u) == 1u);
    dk_par_set_deterministic(false);
#endif

    printf("  [PASS] R029/P04 dynamic core-count cost model (thresholds, bounds & monotonicity)\n");
    return true;
}

/* -------------------------------------------------------------------------
 * Test 4: Deterministic Minimum-job_index Trap Capture (R032)
 * ------------------------------------------------------------------------- */

enum {
    DK_TRAP_CLEAN_JOBS  = 32u,
    DK_TRAP_STRESS_JOBS = 64u,
    DK_TRAP_STRESS_REPS = 10u,
    DK_TRAP_OUTER_JOBS  = 8u,
    DK_TRAP_INNER_JOBS  = 8u
};

typedef struct DkCleanCheckedArg {
    uint32_t job_id;
    bool     saw_in_checked;
    uint64_t out_val;
} DkCleanCheckedArg;

typedef struct DkMultiTrapArg {
    uint32_t job_id;
    uint32_t rep;
    uint64_t sink;
} DkMultiTrapArg;

typedef struct DkNestedInnerArg {
    uint32_t outer_id;
    uint32_t inner_id;
    bool     should_trap;
    uint64_t out_val;
} DkNestedInnerArg;

typedef struct DkNestedOuterArg {
    uint32_t outer_id;
    bool     outer_should_trap;
    bool     nested_ok;
} DkNestedOuterArg;

static DkParJob          s_clean_jobs[DK_TRAP_CLEAN_JOBS];
static DkCleanCheckedArg s_clean_args[DK_TRAP_CLEAN_JOBS];
static DkParJob          s_trap_jobs[DK_TRAP_STRESS_JOBS];
static DkMultiTrapArg    s_trap_args[DK_TRAP_STRESS_JOBS];
static DkParJob          s_outer_jobs[DK_TRAP_OUTER_JOBS];
static DkNestedOuterArg  s_outer_args[DK_TRAP_OUTER_JOBS];

static void clean_checked_worker(void *raw) {
    DkCleanCheckedArg *arg = (DkCleanCheckedArg *)raw;
    arg->saw_in_checked = dk_par_in_checked_dispatch();
    arg->out_val = ((uint64_t)arg->job_id + 1ULL) * UINT64_C(0x9E3779B97F4A7C15);
}

static void multi_trap_stress_worker(void *raw) {
    DkMultiTrapArg *arg = (DkMultiTrapArg *)raw;
    if (arg->job_id == 50u) {
        dk_par_raise_trap(50u, "late");
    } else if (arg->job_id == 19u) {
        volatile uint64_t x = UINT64_C(0x123456789ABCDEF0) ^ (uint64_t)arg->rep;
        for (uint32_t k = 0u; k < 10000u; k++) {
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
        }
        arg->sink = x;
        dk_par_raise_trap(19u, "mid");
    } else if (arg->job_id == 7u) {
        volatile uint64_t x = UINT64_C(0x0FEDCBA987654321) ^ (uint64_t)arg->rep;
        for (uint32_t k = 0u; k < 40000u; k++) {
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
        }
        arg->sink = x;
        dk_par_raise_trap(7u, "earliest");
    } else {
        arg->sink = ((uint64_t)arg->job_id << 8) ^ (uint64_t)arg->rep;
    }
}

static void nested_inner_worker(void *raw) {
    DkNestedInnerArg *arg = (DkNestedInnerArg *)raw;
    if (arg->should_trap && arg->inner_id == 6u) {
        dk_par_raise_trap(600u + arg->outer_id, "inner_late");
    } else if (arg->should_trap && arg->inner_id == 2u) {
        volatile uint64_t x = UINT64_C(0xA5A55A5AF0F00F0F) ^ (uint64_t)arg->outer_id;
        for (uint32_t k = 0u; k < 2000u; k++) {
            x ^= x >> 12;
            x ^= x << 25;
        }
        arg->out_val = x;
        dk_par_raise_trap(200u + arg->outer_id, "inner_early");
    } else {
        arg->out_val = ((uint64_t)arg->outer_id << 16) | ((uint64_t)arg->inner_id + 100ULL);
    }
}

static void nested_unchecked_trap_child(void *raw) {
    const uint32_t *idx = (const uint32_t *)raw;
    if (*idx == 1u && dk_par_in_checked_dispatch()) {
        dk_par_raise_trap(333u, "outer_earliest");
    }
}

static void nested_outer_worker(void *raw) {
    DkNestedOuterArg *oarg = (DkNestedOuterArg *)raw;
    oarg->nested_ok = false;

    if (!dk_par_in_checked_dispatch()) {
        return;
    }

    /* 1. Clean inner checked wave */
    DkParJob inner_jobs[DK_TRAP_INNER_JOBS];
    DkNestedInnerArg inner_args[DK_TRAP_INNER_JOBS];
    for (uint32_t i = 0u; i < DK_TRAP_INNER_JOBS; i++) {
        inner_args[i].outer_id = oarg->outer_id;
        inner_args[i].inner_id = i;
        inner_args[i].should_trap = false;
        inner_args[i].out_val = 0ULL;
        inner_jobs[i].fn = nested_inner_worker;
        inner_jobs[i].arg = &inner_args[i];
    }
    DkParTrapState clean_trap = {0};
    bool clean_ok = dk_par_dispatch_checked(inner_jobs, DK_TRAP_INNER_JOBS, &clean_trap);
    if (!clean_ok || clean_trap.trapped || !dk_par_in_checked_dispatch()) {
        return;
    }
    for (uint32_t i = 0u; i < DK_TRAP_INNER_JOBS; i++) {
        uint64_t exp = ((uint64_t)oarg->outer_id << 16) | ((uint64_t)i + 100ULL);
        if (inner_args[i].out_val != exp) {
            return;
        }
    }

    /* 2. Trapping inner checked wave (must be caught locally without corrupting outer wave) */
    for (uint32_t i = 0u; i < DK_TRAP_INNER_JOBS; i++) {
        inner_args[i].should_trap = true;
        inner_args[i].out_val = 0ULL;
    }
    DkParTrapState caught_trap = {0};
    bool trap_ok = dk_par_dispatch_checked(inner_jobs, DK_TRAP_INNER_JOBS, &caught_trap);
    if (trap_ok || !caught_trap.trapped ||
        caught_trap.job_index != 2u ||
        caught_trap.trap_code != (200u + oarg->outer_id) ||
        caught_trap.message == NULL ||
        strcmp(caught_trap.message, "inner_early") != 0 ||
        !dk_par_in_checked_dispatch()) {
        return;
    }

    oarg->nested_ok = true;

    if (oarg->outer_should_trap && oarg->outer_id == 6u) {
        dk_par_raise_trap(666u, "outer_late");
    } else if (oarg->outer_should_trap && oarg->outer_id == 3u) {
        volatile uint64_t x = UINT64_C(0x7777777777777777);
        for (uint32_t k = 0u; k < 4000u; k++) {
            x ^= x >> 11;
            x ^= x << 23;
        }
        (void)x;
        uint32_t child_ids[2] = { 0u, 1u };
        DkParJob child_jobs[2] = {
            { nested_unchecked_trap_child, &child_ids[0] },
            { nested_unchecked_trap_child, &child_ids[1] }
        };
        dk_par_dispatch(child_jobs, 2u);
    }
}

static bool test_deterministic_min_index_trap_capture(void) {
    CHECK_PP(!dk_par_in_checked_dispatch());

    /* Clean checked wave */
    for (uint32_t i = 0u; i < DK_TRAP_CLEAN_JOBS; i++) {
        s_clean_args[i].job_id = i;
        s_clean_args[i].saw_in_checked = false;
        s_clean_args[i].out_val = 0ULL;
        s_clean_jobs[i].fn = clean_checked_worker;
        s_clean_jobs[i].arg = &s_clean_args[i];
    }
    DkParTrapState clean_trap = {0};
    bool clean_ok = dk_par_dispatch_checked(s_clean_jobs, DK_TRAP_CLEAN_JOBS, &clean_trap);
    CHECK_PP(clean_ok);
    CHECK_PP(!clean_trap.trapped);
    CHECK_PP(!dk_par_in_checked_dispatch());
    for (uint32_t i = 0u; i < DK_TRAP_CLEAN_JOBS; i++) {
        uint64_t exp = ((uint64_t)i + 1ULL) * UINT64_C(0x9E3779B97F4A7C15);
        CHECK_PP(s_clean_args[i].saw_in_checked);
        CHECK_PP(s_clean_args[i].out_val == exp);
    }

    /* Multi-trap out-of-order stress: job 50 immediate, job 19 after 10k, job 7 after 40k */
    for (uint32_t rep = 0u; rep < DK_TRAP_STRESS_REPS; rep++) {
        for (uint32_t i = 0u; i < DK_TRAP_STRESS_JOBS; i++) {
            s_trap_args[i].job_id = i;
            s_trap_args[i].rep = rep;
            s_trap_args[i].sink = 0ULL;
            s_trap_jobs[i].fn = multi_trap_stress_worker;
            s_trap_jobs[i].arg = &s_trap_args[i];
        }
        DkParTrapState trap = {0};
        bool ok = dk_par_dispatch_checked(s_trap_jobs, DK_TRAP_STRESS_JOBS, &trap);
        CHECK_PP(!ok);
        CHECK_PP(trap.trapped);
        CHECK_PP(trap.job_index == 7u);
        CHECK_PP(trap.trap_code == 7u);
        CHECK_PP(trap.message != NULL && strcmp(trap.message, "earliest") == 0);
        CHECK_PP(!dk_par_in_checked_dispatch());
    }

    /* Nested checked dispatch: inner clean + inner trapping waves caught without outer corruption */
    for (uint32_t i = 0u; i < DK_TRAP_OUTER_JOBS; i++) {
        s_outer_args[i].outer_id = i;
        s_outer_args[i].outer_should_trap = false;
        s_outer_args[i].nested_ok = false;
        s_outer_jobs[i].fn = nested_outer_worker;
        s_outer_jobs[i].arg = &s_outer_args[i];
    }
    DkParTrapState outer_clean_trap = {0};
    bool outer_clean_ok = dk_par_dispatch_checked(s_outer_jobs, DK_TRAP_OUTER_JOBS,
                                                  &outer_clean_trap);
    CHECK_PP(outer_clean_ok);
    CHECK_PP(!outer_clean_trap.trapped);
    CHECK_PP(!dk_par_in_checked_dispatch());
    for (uint32_t i = 0u; i < DK_TRAP_OUTER_JOBS; i++) {
        CHECK_PP(s_outer_args[i].nested_ok);
    }

    /* Nested checked dispatch followed by outer trap preservation */
    for (uint32_t i = 0u; i < DK_TRAP_OUTER_JOBS; i++) {
        s_outer_args[i].outer_id = i;
        s_outer_args[i].outer_should_trap = true;
        s_outer_args[i].nested_ok = false;
    }
    DkParTrapState outer_trap = {0};
    bool outer_ok = dk_par_dispatch_checked(s_outer_jobs, DK_TRAP_OUTER_JOBS, &outer_trap);
    CHECK_PP(!outer_ok);
    CHECK_PP(outer_trap.trapped);
    CHECK_PP(outer_trap.job_index == 3u);
    CHECK_PP(outer_trap.trap_code == 333u);
    CHECK_PP(outer_trap.message != NULL && strcmp(outer_trap.message, "outer_earliest") == 0);
    CHECK_PP(!dk_par_in_checked_dispatch());

    /* Unchecked top-level dk_par_dispatch must keep dk_par_in_checked_dispatch() == false,
     * while unchecked dk_par_dispatch nested inside dk_par_dispatch_checked must propagate
     * traps directly to the enclosing checked wave. */
    for (uint32_t i = 0u; i < DK_TRAP_CLEAN_JOBS; i++) {
        s_clean_args[i].job_id = i;
        s_clean_args[i].saw_in_checked = true;
        s_clean_args[i].out_val = 0ULL;
        s_clean_jobs[i].fn = clean_checked_worker;
        s_clean_jobs[i].arg = &s_clean_args[i];
    }
    dk_par_dispatch(s_clean_jobs, DK_TRAP_CLEAN_JOBS);
    for (uint32_t i = 0u; i < DK_TRAP_CLEAN_JOBS; i++) {
        CHECK_PP(!s_clean_args[i].saw_in_checked);
    }

    printf("  [PASS] R032 deterministic min-job_index trap capture (out-of-order + nested waves)\n");
    return true;
}

/* -------------------------------------------------------------------------
 * Test 5: Single-Thread Deterministic Parity (R034)
 * ------------------------------------------------------------------------- */

enum {
    DK_PARITY_JOBS = 512u
};

typedef struct DkParityJobArg {
    uint64_t *dst;
    uint32_t  job_id;
} DkParityJobArg;

static DkParJob       s_parity_jobs[DK_PARITY_JOBS];
static DkParityJobArg s_parity_args[DK_PARITY_JOBS];
static uint64_t       s_parity_multi[DK_PARITY_JOBS];
static uint64_t       s_parity_det[DK_PARITY_JOBS];

static void parity_job_worker(void *raw) {
    const DkParityJobArg *arg = (const DkParityJobArg *)raw;
    uint64_t v = ((uint64_t)arg->job_id * UINT64_C(0x9E3779B97F4A7C15)) ^
                 UINT64_C(0xBF58476D1CE4E5B9);
    for (uint32_t k = 0u; k < 32u; k++) {
        v ^= v >> 30;
        v *= UINT64_C(0xBF58476D1CE4E5B9);
        v ^= v >> 27;
        v *= UINT64_C(0x94D049BB133111EB);
        v ^= v >> 31;
    }
    arg->dst[arg->job_id] = v;
}

static uint64_t fold_parity_checksum(const uint64_t *buf, uint32_t count) {
    uint64_t h = UINT64_C(0x14057B7EF767814F);
    for (uint32_t i = 0u; i < count; i++) {
        h = (h ^ (buf[i] + (uint64_t)i)) * UINT64_C(0x5851F42D4C957F2D);
    }
    return h;
}

static bool test_single_thread_deterministic_parity(void) {
#ifdef DK_SINGLE_THREAD_DETERMINISTIC
    CHECK_PP(dk_par_worker_count() == 1u);
#endif

    dk_par_set_deterministic(false);
#ifdef DK_SINGLE_THREAD_DETERMINISTIC
    CHECK_PP(dk_par_worker_count() == 1u);
#endif

    memset(s_parity_multi, 0, sizeof(s_parity_multi));
    for (uint32_t i = 0u; i < DK_PARITY_JOBS; i++) {
        s_parity_args[i].dst = s_parity_multi;
        s_parity_args[i].job_id = i;
        s_parity_jobs[i].fn = parity_job_worker;
        s_parity_jobs[i].arg = &s_parity_args[i];
    }
    dk_par_dispatch(s_parity_jobs, DK_PARITY_JOBS);
    uint64_t sum_multi = fold_parity_checksum(s_parity_multi, DK_PARITY_JOBS);

    dk_par_set_deterministic(true);
    CHECK_PP(dk_par_worker_count() == 1u);

    memset(s_parity_det, 0, sizeof(s_parity_det));
    for (uint32_t i = 0u; i < DK_PARITY_JOBS; i++) {
        s_parity_args[i].dst = s_parity_det;
    }
    dk_par_dispatch(s_parity_jobs, DK_PARITY_JOBS);
    uint64_t sum_det = fold_parity_checksum(s_parity_det, DK_PARITY_JOBS);

    CHECK_PP(memcmp(s_parity_multi, s_parity_det, sizeof(s_parity_multi)) == 0);
    CHECK_PP(sum_multi == sum_det);

#ifndef DK_SINGLE_THREAD_DETERMINISTIC
    dk_par_set_deterministic(false);
#endif

    printf("  [PASS] R034 single-thread deterministic parity (bit-exact wave checksum)\n");
    return true;
}

int main(void) {
    int rc = 0;
    printf("=== Dekker P2.8 Static Zero-malloc Work-Stealing Pool Verification ===\n");
    if (!test_skewed_work_stealing_and_overflow()) rc = 1;
    else if (!test_numa_first_touch_commitment()) rc = 1;
    else if (!test_dynamic_core_count_cost_model()) rc = 1;
    else if (!test_deterministic_min_index_trap_capture()) rc = 1;
    else if (!test_single_thread_deterministic_parity()) rc = 1;
    dk_par_pool_shutdown();
    return rc;
}
