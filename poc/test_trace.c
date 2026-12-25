/*
 * test_trace.c — Verification Suite for `poc/dekker_trace.h` (F25 / P8.2e)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_trace.c -o poc/test_trace
 *   ./poc/test_trace
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_trace.h"

#include <stdio.h>

#define CHECK_TR(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

int main(void) {
    printf("=== Dekker [Trace] Zero-Overhead Ring Verification (F25 / P8.2e) ===\n");
    DkTraceRecord backing[8];
    DkTraceRing ring;
    CHECK_TR(!dk_trace_init(&ring, backing, 5u, false));
    CHECK_TR(dk_trace_init(&ring, backing, 8u, false));

    dk_trace_emit(&ring, 100ULL, 1u, 0u, DK_TRACE_BEGIN, 0ULL);
    CHECK_TR(dk_trace_count(&ring) == 0u && ring.total_recorded == 0ULL);

    dk_trace_set_enabled(&ring, true);
    for (uint32_t i = 0u; i < 10u; i++) {
        dk_trace_emit(&ring, (uint64_t)(1000u + i * 50u), i + 1u, 1u,
                      (i % 2u == 0u) ? DK_TRACE_BEGIN : DK_TRACE_END, (uint64_t)i);
    }
    CHECK_TR(dk_trace_count(&ring) == 8u);
    CHECK_TR(ring.total_recorded == 10ULL && ring.dropped == 2ULL);

    DkTraceRecord rec;
    CHECK_TR(dk_trace_get_ordered(&ring, 0u, &rec));
    CHECK_TR(rec.timestamp_ns == 1100ULL && rec.probe_id == 3u && rec.value == 2ULL);
    CHECK_TR(dk_trace_get_ordered(&ring, 7u, &rec));
    CHECK_TR(rec.timestamp_ns == 1450ULL && rec.probe_id == 10u && rec.value == 9ULL);
    CHECK_TR(!dk_trace_get_ordered(&ring, 8u, &rec));

    printf("  [PASS] Disabled zero-cost skip, wrap-around retention, and ordered readout\n");
    return 0;
}
