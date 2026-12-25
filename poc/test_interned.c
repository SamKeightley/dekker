/*
 * test_interned.c — Verification Suite for `poc/dekker_interned.h` (M14 & M18)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_interned.c -o poc/test_interned
 *   ./poc/test_interned
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_interned.h"

#include <stdio.h>

#define CHECK_IN(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

static bool test_m14_interned_store(void) {
    DkInternEntry buckets[128];
    uint64_t col_a[64], col_b[64];
    DkInternTable tbl;

    CHECK_IN(!dk_intern_init(&tbl, buckets, 100u, col_a, col_b, 64u));
    CHECK_IN(dk_intern_init(&tbl, buckets, 128u, col_a, col_b, 64u));

    bool inserted = false;
    uint32_t s0 = dk_intern_get_or_insert(&tbl, 10ULL, 20ULL, &inserted);
    CHECK_IN(s0 == 0u && inserted);

    uint32_t s1 = dk_intern_get_or_insert(&tbl, 30ULL, 40ULL, &inserted);
    CHECK_IN(s1 == 1u && inserted);

    uint32_t s0_dup = dk_intern_get_or_insert(&tbl, 10ULL, 20ULL, &inserted);
    CHECK_IN(s0_dup == s0 && !inserted && tbl.row_count == 2u);
    CHECK_IN(dk_intern_find(&tbl, 30ULL, 40ULL) == s1);
    CHECK_IN(dk_intern_find(&tbl, 99ULL, 99ULL) == DK_INTERN_INVALID);

    for (uint32_t i = 2u; i < 64u; i++) {
        uint32_t s = dk_intern_get_or_insert(&tbl, (uint64_t)i * 100ULL, (uint64_t)i, &inserted);
        CHECK_IN(s == i && inserted);
    }
    CHECK_IN(dk_intern_get_or_insert(&tbl, 999999ULL, 1ULL, &inserted) == DK_INTERN_INVALID);
    CHECK_IN(dk_intern_get_or_insert(&tbl, 10ULL, 20ULL, &inserted) == 0u && !inserted);

    printf("  [PASS] M14 [Interned] hash-consed deduplication & capacity bounds\n");
    return true;
}

static bool test_m18_append_delta_overlay(void) {
    uint64_t base[64];
    for (uint32_t i = 0u; i < 64u; i++) base[i] = 1000ULL + i;

    DkDeltaSlot deltas[32];
    DkDeltaOverlayU64 ov;
    CHECK_IN(dk_delta_init(&ov, base, 64u, deltas, 32u));

    CHECK_IN(dk_delta_write(&ov, 5u, 5555ULL));
    CHECK_IN(dk_delta_write(&ov, 17u, 7777ULL));
    CHECK_IN(dk_delta_write(&ov, 5u, 5559ULL));
    CHECK_IN(ov.delta_count == 2u);
    CHECK_IN(base[5] == 1005ULL && base[17] == 1017ULL);

    uint64_t v = 0ULL;
    CHECK_IN(dk_delta_read(&ov, 5u, &v) && v == 5559ULL);
    CHECK_IN(dk_delta_read(&ov, 17u, &v) && v == 7777ULL);
    CHECK_IN(dk_delta_read(&ov, 10u, &v) && v == 1010ULL);
    CHECK_IN(!dk_delta_read(&ov, 64u, &v));

    dk_delta_discard(&ov);
    CHECK_IN(ov.delta_count == 0u);
    CHECK_IN(dk_delta_read(&ov, 5u, &v) && v == 1005ULL);

    CHECK_IN(dk_delta_write(&ov, 3u, 3333ULL));
    CHECK_IN(dk_delta_write(&ov, 63u, 6363ULL));
    CHECK_IN(dk_delta_flush(&ov, base) == 2u);
    CHECK_IN(ov.delta_count == 0u);
    CHECK_IN(base[3] == 3333ULL && base[63] == 6363ULL && base[0] == 1000ULL);

    printf("  [PASS] M18 [AppendDelta] immutable-base overlay, rollback & atomic flush\n");
    return true;
}

int main(void) {
    printf("=== Dekker M14/M18 Interned & AppendDelta Runtime Verification ===\n");
    if (!test_m14_interned_store()) return 1;
    if (!test_m18_append_delta_overlay()) return 1;
    return 0;
}
