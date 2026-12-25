/*
 * dekker_replay.h — Deterministic Simulator (`F4`) & Time-Travel Event Replay
 * Runtime (`F13`) (Phase 6 / Task P6.6, #64)
 *
 * SPDX-License-Identifier: MIT
 *
 * Zero-`malloc`, fixed-capacity deterministic simulation and replay primitives:
 *   1. `DkSimRng`: SplitMix64 + Xoshiro256** seeded PRNG with exact state
 *      checkpointing and restoration.
 *   2. `DkSimClock`: strictly monotonic virtual nanosecond clock (zero wall-clock
 *      jitter; reproducible across hosts and runs).
 *   3. `DkReplayLog`: caller-backed bounded event log (`DkReplayEvent`) recording
 *      timestamped domain inputs, fault injections, and state-hash checkpoints
 *      with FNV-1a 64-bit trace digests for bit-exact time-travel replay.
 */

#ifndef DEKKER_REPLAY_H
#define DEKKER_REPLAY_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * 1. Deterministic Seeded PRNG (SplitMix64 Seeder + Xoshiro256**)
 * ------------------------------------------------------------------------- */

typedef struct DkSimRng {
    uint64_t s[4];
    uint64_t draws;
} DkSimRng;

static inline uint64_t dk_splitmix64_step(uint64_t *state) {
    if (!state) return 0ULL;
    uint64_t z = (*state += UINT64_C(0x9E3779B97F4A7C15));
    z = (z ^ (z >> 30)) * UINT64_C(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)) * UINT64_C(0x94D049BB133111EB);
    return z ^ (z >> 31);
}

static inline uint64_t dk_rotl64(uint64_t x, int k) {
    return (x << k) | (x >> (64 - k));
}

static inline void dk_sim_rng_seed(DkSimRng *rng, uint64_t seed) {
    if (!rng) return;
    uint64_t sm = seed;
    rng->s[0] = dk_splitmix64_step(&sm);
    rng->s[1] = dk_splitmix64_step(&sm);
    rng->s[2] = dk_splitmix64_step(&sm);
    rng->s[3] = dk_splitmix64_step(&sm);
    rng->draws = 0ULL;
}

static inline uint64_t dk_sim_rng_next_u64(DkSimRng *rng) {
    if (!rng) return 0ULL;
    uint64_t result = dk_rotl64(rng->s[1] * 5ULL, 7) * 9ULL;
    uint64_t t = rng->s[1] << 17;
    rng->s[2] ^= rng->s[0];
    rng->s[3] ^= rng->s[1];
    rng->s[1] ^= rng->s[2];
    rng->s[0] ^= rng->s[3];
    rng->s[2] ^= t;
    rng->s[3] = dk_rotl64(rng->s[3], 45);
    rng->draws++;
    return result;
}

/* Unbiased bounded draw in `[0, bound)`. Returns 0 if `bound == 0`. */
static inline uint64_t dk_sim_rng_range(DkSimRng *rng, uint64_t bound) {
    if (!rng || bound == 0ULL) return 0ULL;
    uint64_t threshold = (uint64_t)(0ULL - bound) % bound;
    for (;;) {
        uint64_t r = dk_sim_rng_next_u64(rng);
        if (r >= threshold) return r % bound;
    }
}

/* -------------------------------------------------------------------------
 * 2. Monotonic Virtual Clock & Deterministic FNV-1a State Digest
 * ------------------------------------------------------------------------- */

typedef struct DkSimClock {
    uint64_t now_ns;
    uint64_t tick;
} DkSimClock;

static inline void dk_sim_clock_init(DkSimClock *clk, uint64_t start_ns) {
    if (!clk) return;
    clk->now_ns = start_ns;
    clk->tick = 0ULL;
}

static inline uint64_t dk_sim_clock_advance(DkSimClock *clk, uint64_t delta_ns) {
    if (!clk) return 0ULL;
    if (UINT64_MAX - clk->now_ns < delta_ns) {
        clk->now_ns = UINT64_MAX;
    } else {
        clk->now_ns += delta_ns;
    }
    clk->tick++;
    return clk->now_ns;
}

static inline uint64_t dk_replay_hash_bytes(uint64_t seed_hash, const void *data, size_t len) {
    uint64_t h = (seed_hash == 0ULL) ? UINT64_C(14695981039346656037) : seed_hash;
    if (!data || len == 0u) return h;
    const uint8_t *p = (const uint8_t *)data;
    for (size_t i = 0u; i < len; i++) {
        h ^= (uint64_t)p[i];
        h *= UINT64_C(1099511628211);
    }
    return h;
}

static inline void dk_replay_put_le32(uint8_t *dst, uint32_t v) {
    dst[0] = (uint8_t)(v & 0xFFu);
    dst[1] = (uint8_t)((v >> 8) & 0xFFu);
    dst[2] = (uint8_t)((v >> 16) & 0xFFu);
    dst[3] = (uint8_t)((v >> 24) & 0xFFu);
}

static inline void dk_replay_put_le64(uint8_t *dst, uint64_t v) {
    dst[0] = (uint8_t)(v & 0xFFu);
    dst[1] = (uint8_t)((v >> 8) & 0xFFu);
    dst[2] = (uint8_t)((v >> 16) & 0xFFu);
    dst[3] = (uint8_t)((v >> 24) & 0xFFu);
    dst[4] = (uint8_t)((v >> 32) & 0xFFu);
    dst[5] = (uint8_t)((v >> 40) & 0xFFu);
    dst[6] = (uint8_t)((v >> 48) & 0xFFu);
    dst[7] = (uint8_t)((v >> 56) & 0xFFu);
}

/* -------------------------------------------------------------------------
 * 3. Bounded Zero-`malloc` Event Log & Time-Travel Replay Engine (`F13`)
 * ------------------------------------------------------------------------- */

typedef enum DkReplayEventKind {
    DK_EV_INPUT      = 1u,
    DK_EV_TIMER      = 2u,
    DK_EV_FAULT      = 3u,
    DK_EV_CHECKPOINT = 4u
} DkReplayEventKind;

typedef struct DkReplayEvent {
    uint64_t seq;
    uint64_t timestamp_ns;
    uint32_t kind;
    uint32_t target_slot;
    uint64_t arg0;
    uint64_t arg1;
} DkReplayEvent;

typedef struct DkSimCheckpoint {
    uint64_t   event_seq;
    DkSimClock clock;
    DkSimRng   rng;
    uint64_t   state_hash;
} DkSimCheckpoint;

typedef struct DkReplayLog {
    DkReplayEvent *events;
    uint32_t       capacity;
    uint32_t       count;
    uint64_t       next_seq;
    uint64_t       trace_digest;
} DkReplayLog;

static inline bool dk_replay_log_init(DkReplayLog *log, DkReplayEvent *backing, uint32_t capacity) {
    if (!log || !backing || capacity == 0u) return false;
    log->events = backing;
    log->capacity = capacity;
    log->count = 0u;
    log->next_seq = 1ULL;
    log->trace_digest = UINT64_C(14695981039346656037);
    return true;
}

static inline void dk_replay_encode_event_le(const DkReplayEvent *ev, uint8_t out[40]) {
    dk_replay_put_le64(out + 0u,  ev->seq);
    dk_replay_put_le64(out + 8u,  ev->timestamp_ns);
    dk_replay_put_le32(out + 16u, ev->kind);
    dk_replay_put_le32(out + 20u, ev->target_slot);
    dk_replay_put_le64(out + 24u, ev->arg0);
    dk_replay_put_le64(out + 32u, ev->arg1);
}

static inline bool dk_replay_log_record(
    DkReplayLog *log,
    const DkSimClock *clk,
    uint32_t kind,
    uint32_t target_slot,
    uint64_t arg0,
    uint64_t arg1
) {
    if (!log || !clk || !log->events || log->count >= log->capacity) return false;
    DkReplayEvent ev;
    ev.seq = log->next_seq++;
    ev.timestamp_ns = clk->now_ns;
    ev.kind = kind;
    ev.target_slot = target_slot;
    ev.arg0 = arg0;
    ev.arg1 = arg1;
    log->events[log->count++] = ev;
    uint8_t encoded[40];
    dk_replay_encode_event_le(&ev, encoded);
    log->trace_digest = dk_replay_hash_bytes(log->trace_digest, encoded, sizeof(encoded));
    return true;
}

static inline DkSimCheckpoint dk_sim_capture_checkpoint(
    const DkReplayLog *log,
    const DkSimClock *clk,
    const DkSimRng *rng,
    const void *state_bytes,
    size_t state_len
) {
    DkSimCheckpoint cp;
    memset(&cp, 0, sizeof(cp));
    cp.event_seq = log ? (log->next_seq - 1ULL) : 0ULL;
    if (clk) cp.clock = *clk;
    if (rng) cp.rng = *rng;
    cp.state_hash = dk_replay_hash_bytes(0ULL, state_bytes, state_len);
    return cp;
}

typedef bool (*DkReplayApplyFn)(const DkReplayEvent *ev, void *user_state);

static inline bool dk_replay_execute_range(
    const DkReplayLog *log,
    uint64_t from_seq_exclusive,
    uint64_t to_seq_inclusive,
    DkReplayApplyFn apply_fn,
    void *user_state,
    uint32_t *out_applied
) {
    if (!log || !log->events || !apply_fn) return false;
    uint32_t applied = 0u;
    uint64_t prev_seq = 0ULL;
    for (uint32_t i = 0u; i < log->count; i++) {
        const DkReplayEvent *ev = &log->events[i];
        if (ev->seq <= prev_seq) return false;
        prev_seq = ev->seq;
        if (ev->seq <= from_seq_exclusive) continue;
        if (ev->seq > to_seq_inclusive) break;
        if (!apply_fn(ev, user_state)) return false;
        applied++;
    }
    if (out_applied) *out_applied = applied;
    return true;
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_REPLAY_H */
