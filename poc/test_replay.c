/*
 * test_replay.c — Verification Suite for `poc/dekker_replay.h` (P6.6 / F4 & F13)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_replay.c -o poc/test_replay
 *   ./poc/test_replay
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_replay.h"

#include <stdio.h>

#define CHECK_RP(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

typedef struct SimLedger {
    uint64_t balances[8];
    uint64_t tx_count;
} SimLedger;

static bool apply_sim_event(const DkReplayEvent *ev, void *raw) {
    SimLedger *st = (SimLedger *)raw;
    if (ev->kind == DK_EV_INPUT) {
        uint32_t from = (uint32_t)(ev->target_slot & 7u);
        uint32_t to   = (uint32_t)(ev->arg0 & 7u);
        uint64_t amt  = ev->arg1;
        if (from != to && st->balances[from] >= amt) {
            st->balances[from] -= amt;
            st->balances[to] += amt;
            st->tx_count++;
        }
        return true;
    }
    return true;
}

static bool test_deterministic_rng_and_clock(void) {
    CHECK_RP(dk_splitmix64_step(NULL) == 0ULL);
    CHECK_RP(dk_sim_rng_next_u64(NULL) == 0ULL);

    uint64_t sm = UINT64_C(0xDECC372027000001);
    CHECK_RP(dk_splitmix64_step(&sm) == UINT64_C(0xA1CFDDB1A0312023));
    CHECK_RP(dk_splitmix64_step(&sm) == UINT64_C(0x9B57C77209D81E07));

    DkSimRng r1, r2;
    dk_sim_rng_seed(&r1, UINT64_C(0xDECC372027000001));
    dk_sim_rng_seed(&r2, UINT64_C(0xDECC372027000001));

    const uint64_t golden[4] = {
        UINT64_C(0x370785DD7EA39DA4),
        UINT64_C(0xC54A5CCF6850337E),
        UINT64_C(0xDCD990D3601FCE09),
        UINT64_C(0x1C19FEE822D8986A)
    };
    for (uint32_t i = 0u; i < 256u; i++) {
        uint64_t v1 = dk_sim_rng_next_u64(&r1);
        uint64_t v2 = dk_sim_rng_next_u64(&r2);
        CHECK_RP(v1 == v2);
        if (i < 4u) {
            CHECK_RP(v1 == golden[i]);
        }
    }
    CHECK_RP(r1.draws == 256ULL);

    DkSimClock clk;
    dk_sim_clock_init(&clk, 1000ULL);
    CHECK_RP(dk_sim_clock_advance(&clk, 250ULL) == 1250ULL);
    CHECK_RP(clk.tick == 1ULL);
    CHECK_RP(dk_sim_clock_advance(&clk, UINT64_MAX) == UINT64_MAX);
    printf("  [PASS] Deterministic PRNG (SplitMix64/Xoshiro256** golden vectors) & monotonic clock\n");
    return true;
}

static bool test_time_travel_replay_and_checkpoint(void) {
    DkReplayEvent backing[128];
    DkReplayLog log;
    CHECK_RP(dk_replay_log_init(&log, backing, 128u));

    DkSimClock clk;
    DkSimRng rng;
    dk_sim_clock_init(&clk, 0ULL);
    dk_sim_rng_seed(&rng, 424242ULL);

    SimLedger live;
    memset(&live, 0, sizeof(live));
    for (uint32_t i = 0u; i < 8u; i++) live.balances[i] = 1000ULL;

    SimLedger snap_at_30;
    DkSimCheckpoint cp30;
    memset(&snap_at_30, 0, sizeof(snap_at_30));
    memset(&cp30, 0, sizeof(cp30));

    for (uint32_t step = 1u; step <= 64u; step++) {
        dk_sim_clock_advance(&clk, 100ULL + dk_sim_rng_range(&rng, 50ULL));
        uint32_t from = (uint32_t)dk_sim_rng_range(&rng, 8u);
        uint32_t to   = (uint32_t)dk_sim_rng_range(&rng, 8u);
        uint64_t amt  = 1ULL + dk_sim_rng_range(&rng, 100ULL);
        CHECK_RP(dk_replay_log_record(&log, &clk, DK_EV_INPUT, from, to, amt));
        CHECK_RP(apply_sim_event(&log.events[log.count - 1u], &live));

        if (step == 30u) {
            snap_at_30 = live;
            cp30 = dk_sim_capture_checkpoint(&log, &clk, &rng, &live, sizeof(live));
        }
    }

    /* Canonical little-endian FNV-1a trace digest must match cross-platform golden vector */
    CHECK_RP(log.trace_digest == UINT64_C(0x55FD8A4900A96725));

    uint64_t final_hash = dk_replay_hash_bytes(0ULL, &live, sizeof(live));

    SimLedger full_replay;
    memset(&full_replay, 0, sizeof(full_replay));
    for (uint32_t i = 0u; i < 8u; i++) full_replay.balances[i] = 1000ULL;
    uint32_t applied = 0u;
    CHECK_RP(dk_replay_execute_range(&log, 0ULL, 64ULL, apply_sim_event, &full_replay, &applied));
    CHECK_RP(applied == 64u);
    CHECK_RP(memcmp(&live, &full_replay, sizeof(live)) == 0);
    CHECK_RP(dk_replay_hash_bytes(0ULL, &full_replay, sizeof(full_replay)) == final_hash);

    SimLedger partial_replay = snap_at_30;
    CHECK_RP(dk_replay_hash_bytes(0ULL, &partial_replay, sizeof(partial_replay)) == cp30.state_hash);
    CHECK_RP(dk_replay_execute_range(&log, cp30.event_seq, 64ULL, apply_sim_event, &partial_replay, &applied));
    CHECK_RP(applied == 34u);
    CHECK_RP(memcmp(&live, &partial_replay, sizeof(live)) == 0);

    uint64_t sum = 0ULL;
    for (uint32_t i = 0u; i < 8u; i++) sum += partial_replay.balances[i];
    CHECK_RP(sum == 8000ULL);

    printf("  [PASS] Time-travel event replay (full 64-step & checkpoint-30 -> 64-step, golden digest)\n");
    return true;
}

static bool test_negative_replay_guards(void) {
    /* Capacity exhaustion fails closed without mutating count or trace_digest */
    DkReplayEvent small_backing[2];
    DkReplayLog log;
    CHECK_RP(!dk_replay_log_init(&log, small_backing, 0u));
    CHECK_RP(dk_replay_log_init(&log, small_backing, 2u));

    DkSimClock clk;
    dk_sim_clock_init(&clk, 10ULL);
    CHECK_RP(dk_replay_log_record(&log, &clk, DK_EV_INPUT, 0u, 1u, 5u));
    dk_sim_clock_advance(&clk, 10ULL);
    CHECK_RP(dk_replay_log_record(&log, &clk, DK_EV_INPUT, 1u, 2u, 7u));
    uint64_t digest_at_full = log.trace_digest;

    dk_sim_clock_advance(&clk, 10ULL);
    CHECK_RP(!dk_replay_log_record(&log, &clk, DK_EV_INPUT, 2u, 3u, 9u));
    CHECK_RP(log.count == 2u);
    CHECK_RP(log.trace_digest == digest_at_full);

    SimLedger st;
    memset(&st, 0, sizeof(st));
    uint32_t applied = 0u;

    /* Duplicate seq (1, 1) must be rejected */
    small_backing[0].seq = 1ULL;
    small_backing[1].seq = 1ULL;
    CHECK_RP(!dk_replay_execute_range(&log, 0ULL, 10ULL, apply_sim_event, &st, &applied));

    /* Decreasing seq (2, 1) must be rejected */
    small_backing[0].seq = 2ULL;
    small_backing[1].seq = 1ULL;
    CHECK_RP(!dk_replay_execute_range(&log, 0ULL, 10ULL, apply_sim_event, &st, &applied));

    /* Zero seq (0, 1) must be rejected */
    small_backing[0].seq = 0ULL;
    small_backing[1].seq = 1ULL;
    CHECK_RP(!dk_replay_execute_range(&log, 0ULL, 10ULL, apply_sim_event, &st, &applied));

    printf("  [PASS] Negative replay guards (capacity exhaustion & non-monotonic seq rejection)\n");
    return true;
}

int main(void) {
    printf("=== Dekker Deterministic Simulator & Time-Travel Replay Verification (P6.6) ===\n");
    if (!test_deterministic_rng_and_clock()) return 1;
    if (!test_time_travel_replay_and_checkpoint()) return 1;
    if (!test_negative_replay_guards()) return 1;
    return 0;
}
