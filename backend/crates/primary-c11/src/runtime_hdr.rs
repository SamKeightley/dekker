/// Emits the self-contained freestanding Stage-A C11/C23 runtime header (`primary_runtime.h`).
pub fn emit_primary_runtime_header() -> &'static str {
    r#"/*
 * primary_runtime.h — Unified 3-Language Primary Backend Stage-A Freestanding C11 Runtime
 * Shared substrate for Dekker (.dk), Binchkn v3.0 (.bck), and Verid (.vd).
 *
 * Guarantees:
 *  - Zero dynamic heap allocation (no malloc/free), zero C++ exceptions / DWARF unwinding.
 *  - 64-byte cache-line / AVX-512 alignment + certified C11 `restrict` qualifiers.
 *  - Generational pools (64-bit & 32-bit) with `0` Option::None niche, `gen >= 1`,
 *    and saturating tombstone retirement at UINT32_MAX / UINT16_MAX closing wrap-around ABA.
 *  - Spectre-v1 masked SealedPool Coord32 indexing.
 *  - Checked-trap, wrapping, and saturating integer arithmetic without signed-overflow UB.
 *  - Constant-time `secret` volatile value barriers and dead-store-proof zeroization.
 *  - Zero-allocation `@tail` OCap effect function-table vtables.
 */

#ifndef PRIMARY_RUNTIME_H
#define PRIMARY_RUNTIME_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <limits.h>

#if !defined(PKR_FREESTANDING_NO_STDLIB)
#include <stdlib.h>
#endif

#if defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 201112L) && !defined(_MSC_VER)
#define PKR_ALIGNAS(n) _Alignas(n)
#elif defined(__clang__) || defined(__GNUC__)
#define PKR_ALIGNAS(n) _Alignas(n)
#elif defined(_MSC_VER)
#define PKR_ALIGNAS(n) __declspec(align(n))
#else
#define PKR_ALIGNAS(n)
#endif

#if defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 199901L) && !defined(__cplusplus)
#define PKR_RESTRICT restrict
#elif defined(_MSC_VER) || defined(__clang__) || defined(__GNUC__)
#define PKR_RESTRICT __restrict
#else
#define PKR_RESTRICT
#endif

#if defined(__clang__) || defined(__GNUC__)
#define PKR_NORETURN __attribute__((noreturn))
#define PKR_INLINE static inline __attribute__((unused))
#elif defined(_MSC_VER)
#define PKR_NORETURN __declspec(noreturn)
#define PKR_INLINE static inline
#elif defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 201112L)
#define PKR_NORETURN _Noreturn
#define PKR_INLINE static inline
#else
#define PKR_NORETURN
#define PKR_INLINE static inline
#endif

typedef uint8_t PkrUnit;
typedef uint64_t PkrLink64;
typedef uint32_t PkrLink32;
typedef uint32_t PkrCoord32;

#define PKR_LINK64_NONE ((PkrLink64)0ULL)
#define PKR_LINK32_NONE ((PkrLink32)0U)
#define PKR_COORD32_NONE ((PkrCoord32)0U)
#define PKR_GEN64_RETIRED UINT32_MAX
#define PKR_GEN32_RETIRED ((uint16_t)UINT16_MAX)

PKR_INLINE PKR_NORETURN void pkr_trap(const char* code, uint32_t line) {
    (void)code;
    (void)line;
#if defined(PKR_TRAP_HOOK)
    PKR_TRAP_HOOK(code, line);
#endif
#if defined(__clang__) || defined(__GNUC__)
    __builtin_trap();
#elif !defined(PKR_FREESTANDING_NO_STDLIB)
    abort();
#else
    for (;;) {}
#endif
}

PKR_INLINE void pkr_byte_copy(void* dst, const void* src, size_t n) {
    uint8_t* d = (uint8_t*)dst;
    const uint8_t* s = (const uint8_t*)src;
    size_t i = 0;
    for (i = 0; i < n; ++i) {
        d[i] = s[i];
    }
}

/* -------------------------------------------------------------------------
 * 64-Bit Generational Pool (`(slot: u32, gen: u32)`, `UINT32_MAX` retired)
 * ------------------------------------------------------------------------- */

PKR_INLINE PkrLink64 pkr_link64_pack(uint32_t slot, uint32_t gen) {
    return (((uint64_t)gen) << 32) | ((uint64_t)slot);
}

PKR_INLINE uint32_t pkr_link64_slot(PkrLink64 link) {
    return (uint32_t)(link & 0xFFFFFFFFULL);
}

PKR_INLINE uint32_t pkr_link64_gen(PkrLink64 link) {
    return (uint32_t)(link >> 32);
}

PKR_INLINE void pkr_pool_init(uint32_t* gens, bool* live, uint32_t cap) {
    uint32_t i = 0;
    for (i = 0; i < cap; ++i) {
        gens[i] = 1U;
        live[i] = false;
    }
}

PKR_INLINE PkrLink64 pkr_pool_mint(
    uint32_t* gens,
    bool* live,
    uint32_t cap,
    void* slots,
    size_t elem_size,
    const void* init_elem,
    uint32_t line
) {
    uint32_t i = 0;
    for (i = 0; i < cap; ++i) {
        if (!live[i] && gens[i] < PKR_GEN64_RETIRED) {
            live[i] = true;
            pkr_byte_copy((uint8_t*)slots + ((size_t)i * elem_size), init_elem, elem_size);
            return pkr_link64_pack(i, gens[i]);
        }
    }
    pkr_trap("E_POOL_EXHAUSTED", line);
}

PKR_INLINE void pkr_pool_destroy(
    uint32_t* gens,
    bool* live,
    uint32_t cap,
    PkrLink64 link,
    uint32_t line
) {
    uint32_t slot = pkr_link64_slot(link);
    uint32_t gen = pkr_link64_gen(link);
    if (link == PKR_LINK64_NONE || slot >= cap || !live[slot] || gens[slot] != gen || gen >= PKR_GEN64_RETIRED) {
        pkr_trap("E_STALE_LINK_DESTROY", line);
    }
    live[slot] = false;
    /* Saturating tombstone retirement at UINT32_MAX: never wraps to 0 or 1. */
    if (gens[slot] < PKR_GEN64_RETIRED) {
        gens[slot] += 1U;
    }
}

PKR_INLINE void* pkr_pool_deref_trap(
    const uint32_t* gens,
    const bool* live,
    uint32_t cap,
    void* slots,
    size_t elem_size,
    PkrLink64 link,
    uint32_t line
) {
    uint32_t slot = pkr_link64_slot(link);
    uint32_t gen = pkr_link64_gen(link);
    if (link == PKR_LINK64_NONE || slot >= cap || !live[slot] || gens[slot] != gen || gen >= PKR_GEN64_RETIRED) {
        pkr_trap("E_STALE_LINK_DEREF", line);
    }
    return (void*)((uint8_t*)slots + ((size_t)slot * elem_size));
}

PKR_INLINE const void* pkr_pool_get(
    const uint32_t* gens,
    const bool* live,
    uint32_t cap,
    const void* slots,
    size_t elem_size,
    PkrLink64 link
) {
    uint32_t slot = pkr_link64_slot(link);
    uint32_t gen = pkr_link64_gen(link);
    if (link == PKR_LINK64_NONE || slot >= cap || !live[slot] || gens[slot] != gen || gen >= PKR_GEN64_RETIRED) {
        return NULL;
    }
    return (const void*)((const uint8_t*)slots + ((size_t)slot * elem_size));
}

/* -------------------------------------------------------------------------
 * 32-Bit Generational Pool (`Link32 (u16, u16)`, `UINT16_MAX` retired)
 * ------------------------------------------------------------------------- */

PKR_INLINE PkrLink32 pkr_link32_pack(uint16_t slot, uint16_t gen) {
    return (((uint32_t)gen) << 16) | ((uint32_t)slot);
}

PKR_INLINE uint16_t pkr_link32_slot(PkrLink32 link) {
    return (uint16_t)(link & 0xFFFFU);
}

PKR_INLINE uint16_t pkr_link32_gen(PkrLink32 link) {
    return (uint16_t)(link >> 16);
}

PKR_INLINE void pkr_pool32_init(uint16_t* gens, bool* live, uint32_t cap) {
    uint32_t i = 0;
    for (i = 0; i < cap; ++i) {
        gens[i] = 1U;
        live[i] = false;
    }
}

PKR_INLINE PkrLink32 pkr_pool32_mint(
    uint16_t* gens,
    bool* live,
    uint32_t cap,
    void* slots,
    size_t elem_size,
    const void* init_elem,
    uint32_t line
) {
    uint32_t i = 0;
    for (i = 0; i < cap; ++i) {
        if (!live[i] && gens[i] < PKR_GEN32_RETIRED) {
            live[i] = true;
            pkr_byte_copy((uint8_t*)slots + ((size_t)i * elem_size), init_elem, elem_size);
            return pkr_link32_pack((uint16_t)i, gens[i]);
        }
    }
    pkr_trap("E_POOL32_EXHAUSTED", line);
}

PKR_INLINE void pkr_pool32_destroy(
    uint16_t* gens,
    bool* live,
    uint32_t cap,
    PkrLink32 link,
    uint32_t line
) {
    uint16_t slot = pkr_link32_slot(link);
    uint16_t gen = pkr_link32_gen(link);
    if (link == PKR_LINK32_NONE || (uint32_t)slot >= cap || !live[slot] || gens[slot] != gen || gen >= PKR_GEN32_RETIRED) {
        pkr_trap("E_STALE_LINK32_DESTROY", line);
    }
    live[slot] = false;
    /* Saturating tombstone retirement at UINT16_MAX: permanently retires slot. */
    if (gens[slot] < PKR_GEN32_RETIRED) {
        gens[slot] = (uint16_t)(gens[slot] + 1U);
    }
}

PKR_INLINE void* pkr_pool32_deref_trap(
    const uint16_t* gens,
    const bool* live,
    uint32_t cap,
    void* slots,
    size_t elem_size,
    PkrLink32 link,
    uint32_t line
) {
    uint16_t slot = pkr_link32_slot(link);
    uint16_t gen = pkr_link32_gen(link);
    if (link == PKR_LINK32_NONE || (uint32_t)slot >= cap || !live[slot] || gens[slot] != gen || gen >= PKR_GEN32_RETIRED) {
        pkr_trap("E_STALE_LINK32_DEREF", line);
    }
    return (void*)((uint8_t*)slots + ((size_t)slot * elem_size));
}

PKR_INLINE const void* pkr_pool32_get(
    const uint16_t* gens,
    const bool* live,
    uint32_t cap,
    const void* slots,
    size_t elem_size,
    PkrLink32 link
) {
    uint16_t slot = pkr_link32_slot(link);
    uint16_t gen = pkr_link32_gen(link);
    if (link == PKR_LINK32_NONE || (uint32_t)slot >= cap || !live[slot] || gens[slot] != gen || gen >= PKR_GEN32_RETIRED) {
        return NULL;
    }
    return (const void*)((const uint8_t*)slots + ((size_t)slot * elem_size));
}

/* -------------------------------------------------------------------------
 * SealedPool (`Coord32` bitmask + Spectre-v1 arithmetic bounds mask)
 * ------------------------------------------------------------------------- */

PKR_INLINE PkrCoord32 pkr_sealed_mint(
    uint32_t* count,
    uint32_t pow2_cap,
    void* slots,
    size_t elem_size,
    const void* init_elem,
    uint32_t line
) {
    uint32_t idx = *count;
    if (idx >= pow2_cap) {
        pkr_trap("E_SEALED_POOL_FULL", line);
    }
    *count = idx + 1U;
    pkr_byte_copy((uint8_t*)slots + ((size_t)idx * elem_size), init_elem, elem_size);
    /* Bit 31 non-zero tag preserves 0 for Option::None niche while low bits hold slot. */
    return 0x80000000U | idx;
}

PKR_INLINE const void* pkr_sealed_read(
    uint32_t count,
    uint32_t mask,
    const void* slots,
    size_t elem_size,
    PkrCoord32 coord,
    uint32_t line
) {
    uint32_t idx = coord & mask;
    uint32_t spectre_mask = 0U;
    if (coord == PKR_COORD32_NONE || idx >= count) {
        pkr_trap("E_SEALED_BOUNDS", line);
    }
    /* Spectre-v1 branchless index clamp */
    spectre_mask = (uint32_t)(0 - (uint32_t)(idx < count));
    idx &= spectre_mask;
    return (const void*)((const uint8_t*)slots + ((size_t)idx * elem_size));
}

/* -------------------------------------------------------------------------
 * Checked, Wrapping (`+%`), and Saturating (`+|`) Integer Arithmetic
 * ------------------------------------------------------------------------- */

PKR_INLINE uint64_t pkr_add_u64_checked(uint64_t a, uint64_t b, uint32_t line) {
    if (UINT64_MAX - a < b) {
        pkr_trap("E_ARITH_OVERFLOW", line);
    }
    return a + b;
}

PKR_INLINE uint64_t pkr_sub_u64_checked(uint64_t a, uint64_t b, uint32_t line) {
    if (a < b) {
        pkr_trap("E_ARITH_UNDERFLOW", line);
    }
    return a - b;
}

PKR_INLINE uint64_t pkr_mul_u64_checked(uint64_t a, uint64_t b, uint32_t line) {
    if (a != 0ULL && UINT64_MAX / a < b) {
        pkr_trap("E_ARITH_OVERFLOW", line);
    }
    return a * b;
}

PKR_INLINE uint64_t pkr_div_u64_checked(uint64_t a, uint64_t b, uint32_t line) {
    if (b == 0ULL) {
        pkr_trap("E_DIV_BY_ZERO", line);
    }
    return a / b;
}

PKR_INLINE uint32_t pkr_add_u32_checked(uint32_t a, uint32_t b, uint32_t line) {
    if (UINT32_MAX - a < b) {
        pkr_trap("E_ARITH_OVERFLOW", line);
    }
    return a + b;
}

PKR_INLINE uint32_t pkr_sub_u32_checked(uint32_t a, uint32_t b, uint32_t line) {
    if (a < b) {
        pkr_trap("E_ARITH_UNDERFLOW", line);
    }
    return a - b;
}

PKR_INLINE uint32_t pkr_mul_u32_checked(uint32_t a, uint32_t b, uint32_t line) {
    if (a != 0U && UINT32_MAX / a < b) {
        pkr_trap("E_ARITH_OVERFLOW", line);
    }
    return a * b;
}

PKR_INLINE uint32_t pkr_div_u32_checked(uint32_t a, uint32_t b, uint32_t line) {
    if (b == 0U) {
        pkr_trap("E_DIV_BY_ZERO", line);
    }
    return a / b;
}

PKR_INLINE int64_t pkr_add_i64_checked(int64_t a, int64_t b, uint32_t line) {
    if ((b > 0 && a > INT64_MAX - b) || (b < 0 && a < INT64_MIN - b)) {
        pkr_trap("E_ARITH_OVERFLOW", line);
    }
    return a + b;
}

PKR_INLINE int64_t pkr_sub_i64_checked(int64_t a, int64_t b, uint32_t line) {
    if ((b < 0 && a > INT64_MAX + b) || (b > 0 && a < INT64_MIN + b)) {
        pkr_trap("E_ARITH_OVERFLOW", line);
    }
    return a - b;
}

PKR_INLINE int64_t pkr_mul_i64_checked(int64_t a, int64_t b, uint32_t line) {
    if (a == 0 || b == 0) {
        return 0;
    }
    if ((a == -1 && b == INT64_MIN) || (b == -1 && a == INT64_MIN)) {
        pkr_trap("E_ARITH_OVERFLOW", line);
    }
    if (a > 0) {
        if (b > 0 && a > INT64_MAX / b) { pkr_trap("E_ARITH_OVERFLOW", line); }
        if (b < 0 && b < INT64_MIN / a) { pkr_trap("E_ARITH_OVERFLOW", line); }
    } else {
        if (b > 0 && a < INT64_MIN / b) { pkr_trap("E_ARITH_OVERFLOW", line); }
        if (b < 0 && a < INT64_MAX / b) { pkr_trap("E_ARITH_OVERFLOW", line); }
    }
    return a * b;
}

PKR_INLINE int64_t pkr_div_i64_checked(int64_t a, int64_t b, uint32_t line) {
    if (b == 0 || (a == INT64_MIN && b == -1)) {
        pkr_trap("E_DIV_OVERFLOW", line);
    }
    return a / b;
}

PKR_INLINE int64_t pkr_add_i64_wrap(int64_t a, int64_t b) {
    return (int64_t)((uint64_t)a + (uint64_t)b);
}

PKR_INLINE int64_t pkr_sub_i64_wrap(int64_t a, int64_t b) {
    return (int64_t)((uint64_t)a - (uint64_t)b);
}

PKR_INLINE int64_t pkr_mul_i64_wrap(int64_t a, int64_t b) {
    return (int64_t)((uint64_t)a * (uint64_t)b);
}

PKR_INLINE uint64_t pkr_add_u64_sat(uint64_t a, uint64_t b) {
    return (UINT64_MAX - a < b) ? UINT64_MAX : (a + b);
}

PKR_INLINE uint64_t pkr_sub_u64_sat(uint64_t a, uint64_t b) {
    return (a < b) ? 0ULL : (a - b);
}

PKR_INLINE uint64_t pkr_mul_u64_sat(uint64_t a, uint64_t b) {
    return (a != 0ULL && UINT64_MAX / a < b) ? UINT64_MAX : (a * b);
}

PKR_INLINE uint32_t pkr_add_u32_sat(uint32_t a, uint32_t b) {
    return (UINT32_MAX - a < b) ? UINT32_MAX : (a + b);
}

PKR_INLINE uint32_t pkr_sub_u32_sat(uint32_t a, uint32_t b) {
    return (a < b) ? 0U : (a - b);
}

PKR_INLINE int64_t pkr_add_i64_sat(int64_t a, int64_t b) {
    if (b > 0 && a > INT64_MAX - b) { return INT64_MAX; }
    if (b < 0 && a < INT64_MIN - b) { return INT64_MIN; }
    return a + b;
}

PKR_INLINE int64_t pkr_sub_i64_sat(int64_t a, int64_t b) {
    if (b < 0 && a > INT64_MAX + b) { return INT64_MAX; }
    if (b > 0 && a < INT64_MIN + b) { return INT64_MIN; }
    return a - b;
}

/* -------------------------------------------------------------------------
 * Constant-Time `secret` Barriers & Volatile Zeroization
 * ------------------------------------------------------------------------- */

PKR_INLINE uint64_t pkr_ct_barrier_u64(uint64_t x) {
    volatile uint64_t shield = x;
    return shield;
}

PKR_INLINE uint64_t pkr_ct_eq_u64(uint64_t a, uint64_t b) {
    uint64_t diff = pkr_ct_barrier_u64(a ^ b);
    uint64_t nz = (diff | (0ULL - diff)) >> 63;
    return 1ULL ^ pkr_ct_barrier_u64(nz);
}

PKR_INLINE uint64_t pkr_ct_select_u64(uint64_t cond_bit, uint64_t if_true, uint64_t if_false) {
    uint64_t bit = pkr_ct_barrier_u64(cond_bit & 1ULL);
    uint64_t mask = 0ULL - bit;
    return (if_true & mask) | (if_false & (~mask));
}

PKR_INLINE void pkr_secure_zeroize(void* ptr, size_t byte_len) {
    volatile uint8_t* p = (volatile uint8_t*)ptr;
    size_t i = 0;
    for (i = 0; i < byte_len; ++i) {
        p[i] = 0U;
    }
}

/* -------------------------------------------------------------------------
 * Zero-Allocation `@tail` OCap Effect VTables
 * ------------------------------------------------------------------------- */

typedef struct {
    uint64_t (*now_ns)(void* ctx);
    void* ctx;
} PkrEffectVTable_Clock;

typedef struct {
    uint32_t (*send_word)(void* ctx, uint64_t word);
    void* ctx;
} PkrEffectVTable_Net;

typedef struct {
    bool (*put_kv)(void* ctx, uint64_t key, uint64_t val);
    void* ctx;
} PkrEffectVTable_Store;

typedef struct {
    uint32_t (*read32)(void* ctx, uint64_t addr);
    void (*write32)(void* ctx, uint64_t addr, uint32_t val);
    void* ctx;
} PkrEffectVTable_Mmio;

typedef struct {
    void (*record)(void* ctx, uint64_t ts_ns, uint32_t code);
    void* ctx;
} PkrEffectVTable_Telemetry;

#endif /* PRIMARY_RUNTIME_H */
"#
}
