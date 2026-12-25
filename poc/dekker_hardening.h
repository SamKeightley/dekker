/*
 * dekker_hardening.h — Constant-Time `secret<T>`, Volatile Scrubbing
 * (`[ClearRegisters]` / `[Secret]`), and Speculation Barriers (`[NoSpeculate]`)
 *
 * SPDX-License-Identifier: MIT
 *
 * Phase 6 / Task P6.3 runtime primitives (`#61`):
 *   1. Guaranteed Dead-Store-Elimination-proof memory scrubbing
 *      (`dk_secure_zero`, `dk_secure_zero_u64`, `dk_secure_zero_u32`)
 *      using `SecureZeroMemory` on Windows, `memset_s` where available,
 *      or a volatile byte-write loop + compiler memory barrier.
 *   2. Branchless constant-time arithmetic & memory primitives for `secret<T>`
 *      (`dk_ct_is_zero_u64`, `dk_ct_eq_u64`, `dk_ct_lt_u64`, `dk_ct_mask_u64`,
 *      `dk_ct_select_u64`, `dk_ct_select_u32`, `dk_ct_select_u8`,
 *      `dk_ct_memeq`, `dk_ct_cmov_bytes`, `dk_ct_lookup_u64`) using bitwise
 *      masks and opaque value barriers to prevent compiler branch synthesis.
 *   3. Speculation & Spectre-v1 bounds-masking barriers (`dk_nospec_barrier`,
 *      `dk_nospec_index_mask`, `dk_nospec_clamp_index`) using x86 `_mm_lfence` /
 *      `lfence`, ARM64 `csdb` (`hint #20`), and branchless index masking.
 */

#ifndef DEKKER_HARDENING_H
#define DEKKER_HARDENING_H

#ifndef __STDC_WANT_LIB_EXT1__
#define __STDC_WANT_LIB_EXT1__ 1
#endif

#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif

#if defined(_MSC_VER) && (defined(_M_X64) || defined(_M_IX86))
#include <intrin.h>
#include <emmintrin.h>
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * 1. Compiler Optimization Barriers & Value Laundering
 * ------------------------------------------------------------------------- */

static inline void dk_compiler_barrier(void) {
#if defined(_MSC_VER)
    _ReadWriteBarrier();
#elif defined(__GNUC__) || defined(__clang__)
    __asm__ __volatile__("" : : : "memory");
#else
    volatile uint32_t dk_fence_dummy = 0u;
    (void)dk_fence_dummy;
#endif
}

/* Prevents the optimizer from reasoning about secret bit patterns or turning
 * bitwise masks back into data-dependent conditional branches. */
static inline uint64_t dk_ct_barrier_u64(uint64_t v) {
#if defined(__GNUC__) || defined(__clang__)
    __asm__ __volatile__("" : "+r"(v) : : );
    return v;
#else
    volatile uint64_t tmp = v;
    return tmp;
#endif
}

static inline uint32_t dk_ct_barrier_u32(uint32_t v) {
#if defined(__GNUC__) || defined(__clang__)
    __asm__ __volatile__("" : "+r"(v) : : );
    return v;
#else
    volatile uint32_t tmp = v;
    return tmp;
#endif
}

static inline uint8_t dk_ct_barrier_u8(uint8_t v) {
    return (uint8_t)dk_ct_barrier_u32((uint32_t)v);
}

/* -------------------------------------------------------------------------
 * 2. DSE-Proof Volatile Scrubbing (`[ClearRegisters]` / `[Secret]`)
 * ------------------------------------------------------------------------- */

static inline void dk_secure_zero(void *ptr, size_t len) {
    if (!ptr || len == 0u) return;
#if defined(_WIN32)
    SecureZeroMemory(ptr, len);
#elif defined(__STDC_LIB_EXT1__)
    (void)memset_s(ptr, len, 0, len);
#else
    volatile unsigned char *p = (volatile unsigned char *)ptr;
    for (size_t i = 0u; i < len; i++) {
        p[i] = 0u;
    }
    dk_compiler_barrier();
#endif
}

static inline void dk_secure_zero_u64(uint64_t *slot) {
    dk_secure_zero(slot, sizeof(*slot));
}

static inline void dk_secure_zero_u32(uint32_t *slot) {
    dk_secure_zero(slot, sizeof(*slot));
}

/* -------------------------------------------------------------------------
 * 3. Branchless Constant-Time `secret<T>` Operations
 * ------------------------------------------------------------------------- */

/* Returns 0xFFFFFFFFFFFFFFFF if `v != 0`, else 0. */
static inline uint64_t dk_ct_nonzero_mask_u64(uint64_t v) {
    uint64_t x = dk_ct_barrier_u64(v);
    uint64_t neg = (uint64_t)(0ULL - x);
    uint64_t msb = (x | neg) >> 63;
    return dk_ct_barrier_u64((uint64_t)(0ULL - msb));
}

/* Returns 0xFFFFFFFFFFFFFFFF if `v == 0`, else 0. */
static inline uint64_t dk_ct_zero_mask_u64(uint64_t v) {
    return ~dk_ct_nonzero_mask_u64(v);
}

/* Returns 1 if `v == 0`, else 0 (constant-time). */
static inline uint64_t dk_ct_is_zero_u64(uint64_t v) {
    return dk_ct_zero_mask_u64(v) & 1ULL;
}

/* Returns 0xFFFFFFFFFFFFFFFF if `a == b`, else 0 (constant-time). */
static inline uint64_t dk_ct_eq_mask_u64(uint64_t a, uint64_t b) {
    return dk_ct_zero_mask_u64(a ^ b);
}

/* Returns true if `a == b` without data-dependent branches. */
static inline bool dk_ct_eq_u64(uint64_t a, uint64_t b) {
    return (dk_ct_eq_mask_u64(a, b) & 1ULL) != 0ULL;
}

/* Constant-time unsigned less-than mask: 0xFFFFFFFFFFFFFFFF if `a < b`, else 0. */
static inline uint64_t dk_ct_lt_mask_u64(uint64_t a, uint64_t b) {
    uint64_t xa = dk_ct_barrier_u64(a);
    uint64_t xb = dk_ct_barrier_u64(b);
    uint64_t diff = xa - xb;
    uint64_t borrow = ((~xa & xb) | (~(xa ^ xb) & diff)) >> 63;
    return dk_ct_barrier_u64((uint64_t)(0ULL - borrow));
}

static inline bool dk_ct_lt_u64(uint64_t a, uint64_t b) {
    return (dk_ct_lt_mask_u64(a, b) & 1ULL) != 0ULL;
}

/* Converts a 0/1 boolean flag into an all-0s or all-1s 64-bit mask. */
static inline uint64_t dk_ct_mask_u64(uint64_t cond) {
    return dk_ct_nonzero_mask_u64(cond);
}

/* Constant-time select: returns `when_true` if `cond != 0`, else `when_false`. */
static inline uint64_t dk_ct_select_u64(uint64_t cond, uint64_t when_true, uint64_t when_false) {
    uint64_t mask = dk_ct_mask_u64(cond);
    return (when_true & mask) | (when_false & ~mask);
}

static inline uint32_t dk_ct_select_u32(uint32_t cond, uint32_t when_true, uint32_t when_false) {
    uint32_t mask = (uint32_t)dk_ct_mask_u64((uint64_t)cond);
    return (when_true & mask) | (when_false & ~mask);
}

static inline uint8_t dk_ct_select_u8(uint8_t cond, uint8_t when_true, uint8_t when_false) {
    uint8_t mask = (uint8_t)dk_ct_mask_u64((uint64_t)cond);
    return (uint8_t)((when_true & mask) | (when_false & (uint8_t)(~mask)));
}

/* Constant-time byte-slice equality (scans all `len` bytes without early exit). */
static inline bool dk_ct_memeq(const void *a, const void *b, size_t len) {
    if (len == 0u) return true;
    if (!a || !b) return false;
    const uint8_t *pa = (const uint8_t *)a;
    const uint8_t *pb = (const uint8_t *)b;
    uint8_t diff = 0u;
    for (size_t i = 0u; i < len; i++) {
        diff |= (uint8_t)(pa[i] ^ pb[i]);
    }
    return dk_ct_is_zero_u64((uint64_t)dk_ct_barrier_u8(diff)) != 0ULL;
}

/* Constant-time conditional byte copy: if `cond != 0`, copies `src` into `dst`. */
static inline void dk_ct_cmov_bytes(void *dst, const void *src, size_t len, uint64_t cond) {
    if (!dst || !src || len == 0u) return;
    uint8_t mask = (uint8_t)dk_ct_mask_u64(cond);
    uint8_t nmask = (uint8_t)(~mask);
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    for (size_t i = 0u; i < len; i++) {
        d[i] = (uint8_t)((s[i] & mask) | (d[i] & nmask));
    }
}

/* Constant-time table lookup across all `count` entries (no secret-indexed cache timing). */
static inline uint64_t dk_ct_lookup_u64(const uint64_t *table, size_t count, size_t secret_idx) {
    if (!table || count == 0u) return 0ULL;
    uint64_t acc = 0ULL;
    for (size_t i = 0u; i < count; i++) {
        uint64_t match = dk_ct_eq_mask_u64((uint64_t)i, (uint64_t)secret_idx);
        acc |= table[i] & match;
    }
    return acc;
}

/* -------------------------------------------------------------------------
 * 4. Hardware Speculation Barriers & Spectre-v1 Index Masking (`[NoSpeculate]`)
 * ------------------------------------------------------------------------- */

static inline void dk_nospec_barrier(void) {
#if defined(_MSC_VER) && (defined(_M_X64) || defined(_M_IX86))
    _mm_lfence();
#elif (defined(__GNUC__) || defined(__clang__)) && (defined(__x86_64__) || defined(__i386__))
    __asm__ __volatile__("lfence" : : : "memory");
#elif (defined(__GNUC__) || defined(__clang__)) && defined(__aarch64__)
    __asm__ __volatile__("hint #20" : : : "memory"); /* CSDB */
#else
    dk_compiler_barrier();
#endif
}

/* Returns all-1s mask if `idx < bound`, else 0 — immune to Spectre-v1 branch misprediction. */
static inline size_t dk_nospec_index_mask(size_t idx, size_t bound) {
    uint64_t m = dk_ct_lt_mask_u64((uint64_t)idx, (uint64_t)bound);
    dk_nospec_barrier();
    return (size_t)m;
}

/* Clamps `idx` to `0` on out-of-bounds under speculative execution. */
static inline size_t dk_nospec_clamp_index(size_t idx, size_t bound) {
    if (bound == 0u) return 0u;
    return idx & dk_nospec_index_mask(idx, bound);
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_HARDENING_H */
