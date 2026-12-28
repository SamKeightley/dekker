/*
 * dekker_trace.h — Zero-Overhead `[Trace]` Telemetry Probe & Bounded Ring
 * Runtime (`F25` / `P8.2e`, `#71`)
 *
 * SPDX-License-Identifier: MIT
 *
 * Provides a zero-`malloc`, lock-minimal telemetry ring for `[Trace]` spans:
 *   - Disabled probes execute a single predicted-not-taken branch check
 *     (`dk_trace_is_enabled`) with zero allocation and zero syscalls.
 *   - Enabled probes append fixed 32-byte `DkTraceRecord` entries (`span_id`,
 *     `parent_id`, `kind`, `timestamp_ns`, `arg0`) into a caller-backed
 *     power-of-two ring buffer (`DkTraceRing`), exportable as Chrome Trace
 *     JSON / collapsed flamegraph stacks via `tools/trace/dekker_trace.py`.
 */

#ifndef DEKKER_TRACE_H
#define DEKKER_TRACE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum DkTraceKind {
    DK_TRACE_BEGIN   = 1u,
    DK_TRACE_END     = 2u,
    DK_TRACE_INSTANT = 3u,
    DK_TRACE_COUNTER = 4u
} DkTraceKind;

typedef struct DkTraceRecord {
    uint64_t timestamp_ns;
    uint32_t probe_id;
    uint32_t thread_id;
    uint32_t kind;
    uint32_t pad;
    uint64_t value;
} DkTraceRecord;

typedef struct DkTraceRing {
    DkTraceRecord *records;
    uint32_t       capacity; /* Power of two >= 2 */
    uint32_t       mask;
    uint32_t       write_idx;
    uint64_t       total_recorded;
    uint64_t       dropped;
    bool           enabled;
} DkTraceRing;

static inline bool dk_trace_init(
    DkTraceRing *ring,
    DkTraceRecord *backing,
    uint32_t capacity_pow2,
    bool start_enabled
) {
    if (!ring || !backing) return false;
    if (capacity_pow2 < 2u || (capacity_pow2 & (capacity_pow2 - 1u)) != 0u) return false;
    memset(ring, 0, sizeof(*ring));
    memset(backing, 0, (size_t)capacity_pow2 * sizeof(DkTraceRecord));
    ring->records = backing;
    ring->capacity = capacity_pow2;
    ring->mask = capacity_pow2 - 1u;
    ring->enabled = start_enabled;
    return true;
}

static inline void dk_trace_set_enabled(DkTraceRing *ring, bool enabled) {
    if (ring) ring->enabled = enabled;
}

static inline bool dk_trace_is_enabled(const DkTraceRing *ring) {
    return ring && ring->enabled && ring->records != NULL;
}

static inline void dk_trace_emit(
    DkTraceRing *ring,
    uint64_t timestamp_ns,
    uint32_t probe_id,
    uint32_t thread_id,
    DkTraceKind kind,
    uint64_t value
) {
    if (!dk_trace_is_enabled(ring)) return;
    uint32_t idx = ring->write_idx & ring->mask;
    if (ring->total_recorded >= (uint64_t)ring->capacity) {
        ring->dropped++;
    }
    ring->records[idx].timestamp_ns = timestamp_ns;
    ring->records[idx].probe_id = probe_id;
    ring->records[idx].thread_id = thread_id;
    ring->records[idx].kind = (uint32_t)kind;
    ring->records[idx].pad = 0u;
    ring->records[idx].value = value;
    ring->write_idx++;
    ring->total_recorded++;
}

static inline uint32_t dk_trace_count(const DkTraceRing *ring) {
    if (!ring) return 0u;
    return (ring->total_recorded < (uint64_t)ring->capacity)
               ? (uint32_t)ring->total_recorded
               : ring->capacity;
}

/* Reads the `n`-th oldest retained record (`0 <= n < dk_trace_count(ring)`). */
static inline bool dk_trace_get_ordered(const DkTraceRing *ring, uint32_t n, DkTraceRecord *out) {
    if (!ring || !ring->records || !out) return false;
    uint32_t avail = dk_trace_count(ring);
    if (n >= avail) return false;
    uint32_t start = (ring->total_recorded < (uint64_t)ring->capacity)
                         ? 0u
                         : (ring->write_idx & ring->mask);
    *out = ring->records[(start + n) & ring->mask];
    return true;
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_TRACE_H */
