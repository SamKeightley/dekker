/*
 * test_hardening.c — Verification Suite for `poc/dekker_hardening.h` (P6.3)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_hardening.c -o poc/test_hardening
 *   ./poc/test_hardening
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_hardening.h"

#include <stdio.h>

#define CHECK_H(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

static bool test_secure_zero(void) {
    uint8_t key[64];
    for (size_t i = 0u; i < sizeof(key); i++) key[i] = (uint8_t)(0xA5u ^ i);
    dk_secure_zero(key, sizeof(key));
    for (size_t i = 0u; i < sizeof(key); i++) CHECK_H(key[i] == 0u);

    uint64_t s64 = 0xDEADBEEFCAFEBABEULL;
    uint32_t s32 = 0x12345678u;
    dk_secure_zero_u64(&s64);
    dk_secure_zero_u32(&s32);
    CHECK_H(s64 == 0ULL && s32 == 0u);

    /* Null / zero-length no-op safety */
    dk_secure_zero(NULL, 0u);
    dk_secure_zero(key, 0u);
    printf("  [PASS] DSE-proof volatile memory scrubbing (dk_secure_zero)\n");
    return true;
}

static bool test_constant_time_ops(void) {
    CHECK_H(dk_ct_is_zero_u64(0ULL) == 1ULL);
    CHECK_H(dk_ct_is_zero_u64(1ULL) == 0ULL);
    CHECK_H(dk_ct_is_zero_u64(UINT64_MAX) == 0ULL);
    CHECK_H(dk_ct_is_zero_u64(1ULL << 63) == 0ULL);

    CHECK_H(dk_ct_eq_u64(0ULL, 0ULL));
    CHECK_H(dk_ct_eq_u64(UINT64_MAX, UINT64_MAX));
    CHECK_H(!dk_ct_eq_u64(UINT64_MAX, UINT64_MAX - 1ULL));
    CHECK_H(!dk_ct_eq_u64(0ULL, 1ULL << 63));

    CHECK_H(dk_ct_lt_u64(0ULL, 1ULL));
    CHECK_H(!dk_ct_lt_u64(1ULL, 1ULL));
    CHECK_H(!dk_ct_lt_u64(1ULL, 0ULL));
    CHECK_H(dk_ct_lt_u64(0ULL, UINT64_MAX));
    CHECK_H(dk_ct_lt_u64((1ULL << 63) - 1ULL, 1ULL << 63));
    CHECK_H(!dk_ct_lt_u64(1ULL << 63, (1ULL << 63) - 1ULL));
    CHECK_H(!dk_ct_lt_u64(UINT64_MAX, 0ULL));

    CHECK_H(dk_ct_select_u64(1ULL, 0x1111ULL, 0x2222ULL) == 0x1111ULL);
    CHECK_H(dk_ct_select_u64(0ULL, 0x1111ULL, 0x2222ULL) == 0x2222ULL);
    CHECK_H(dk_ct_select_u64(999ULL, 0xAAAAULL, 0xBBBBULL) == 0xAAAAULL);
    CHECK_H(dk_ct_select_u32(1u, 10u, 20u) == 10u);
    CHECK_H(dk_ct_select_u32(0u, 10u, 20u) == 20u);
    CHECK_H(dk_ct_select_u8(1u, 0xFEu, 0x01u) == 0xFEu);
    CHECK_H(dk_ct_select_u8(0u, 0xFEu, 0x01u) == 0x01u);

    uint8_t a[32], b[32];
    for (size_t i = 0u; i < 32u; i++) { a[i] = (uint8_t)i; b[i] = (uint8_t)i; }
    CHECK_H(dk_ct_memeq(a, b, 32u));
    b[31] ^= 1u;
    CHECK_H(!dk_ct_memeq(a, b, 32u));
    b[31] ^= 1u;
    b[0] ^= 0x80u;
    CHECK_H(!dk_ct_memeq(a, b, 32u));

    uint8_t dst[16], src[16];
    for (size_t i = 0u; i < 16u; i++) { dst[i] = 0x11u; src[i] = (uint8_t)(0x80u + i); }
    dk_ct_cmov_bytes(dst, src, 16u, 0ULL);
    for (size_t i = 0u; i < 16u; i++) CHECK_H(dst[i] == 0x11u);
    dk_ct_cmov_bytes(dst, src, 16u, 1ULL);
    CHECK_H(dk_ct_memeq(dst, src, 16u));

    uint64_t tbl[8] = {10ULL, 20ULL, 30ULL, 40ULL, 50ULL, 60ULL, 70ULL, 80ULL};
    for (size_t i = 0u; i < 8u; i++) {
        CHECK_H(dk_ct_lookup_u64(tbl, 8u, i) == tbl[i]);
    }
    CHECK_H(dk_ct_lookup_u64(tbl, 8u, 99u) == 0ULL);

    printf("  [PASS] Constant-time secret<T> primitives (eq, lt, select, memeq, cmov, lookup)\n");
    return true;
}

static bool test_nospec_barriers(void) {
    dk_nospec_barrier();
    CHECK_H(dk_nospec_clamp_index(0u, 16u) == 0u);
    CHECK_H(dk_nospec_clamp_index(15u, 16u) == 15u);
    CHECK_H(dk_nospec_clamp_index(16u, 16u) == 0u);
    CHECK_H(dk_nospec_clamp_index(SIZE_MAX, 16u) == 0u);
    CHECK_H(dk_nospec_clamp_index(5u, 0u) == 0u);
    printf("  [PASS] Hardware [NoSpeculate] barriers & Spectre-v1 index masking\n");
    return true;
}

int main(void) {
    printf("=== Dekker Hardening Runtime Verification (P6.3) ===\n");
    if (!test_secure_zero()) return 1;
    if (!test_constant_time_ops()) return 1;
    if (!test_nospec_barriers()) return 1;
    return 0;
}
