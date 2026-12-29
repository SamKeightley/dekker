/*
 * dekker_interned.h — M14 Content-Addressed Hash-Consed `[Interned]` Store &
 * M18 `[AppendDelta]` Immutable-Base / Write-Delta Slab Overlay (P2.6, #31)
 *
 * SPDX-License-Identifier: MIT
 *
 * Zero-`malloc`, caller-backed / guard-friendly SoA runtime primitives:
 *   1. M14 (`DkInternTable64`): content-addressed hash-consed store mapping
 *      immutable 64-bit rows (`key_a`, `key_b`) to canonical deduplicated
 *      slot indices (`DkInternId`). Identical rows always resolve to the exact
 *      same handle with O(1) expected lookup and zero dynamic allocation.
 *   2. M18 (`DkDeltaOverlayU64`): immutable base column + bounded append-only
 *      delta overlay (`slot -> new_value`) supporting O(1) reads with overlay
 *      shadowing, clean rollback (`dk_delta_discard`), and atomic flush into
 *      a writable base (`dk_delta_flush`).
 */

#ifndef DEKKER_INTERNED_H
#define DEKKER_INTERNED_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * 1. M14: Content-Addressed Hash-Consed `[Interned]` Row Store
 * ------------------------------------------------------------------------- */

#define DK_INTERN_INVALID UINT32_MAX

typedef struct DkInternEntry {
    uint64_t key_a;
    uint64_t key_b;
    uint32_t slot_id;
    uint8_t  occupied;
    uint8_t  pad[3];
} DkInternEntry;

typedef struct DkInternTable {
    DkInternEntry *buckets;      /* Power-of-two open-addressed hash table */
    uint32_t       bucket_cap;   /* Must be power of two >= 2 */
    uint32_t       bucket_mask;
    uint64_t      *col_a;        /* Contiguous canonical SoA column A */
    uint64_t      *col_b;        /* Contiguous canonical SoA column B */
    uint32_t       row_cap;
    uint32_t       row_count;
} DkInternTable;

static inline uint64_t dk_intern_hash_pair(uint64_t a, uint64_t b) {
    uint64_t h = a ^ (b * UINT64_C(0x9E3779B97F4A7C15));
    h ^= h >> 30;
    h *= UINT64_C(0xBF58476D1CE4E5B9);
    h ^= h >> 27;
    h *= UINT64_C(0x94D049BB133111EB);
    return h ^ (h >> 31);
}

static inline bool dk_intern_init(
    DkInternTable *tbl,
    DkInternEntry *buckets,
    uint32_t bucket_cap_pow2,
    uint64_t *col_a,
    uint64_t *col_b,
    uint32_t row_cap
) {
    if (!tbl || !buckets || !col_a || !col_b || row_cap == 0u) return false;
    if (bucket_cap_pow2 < 2u || (bucket_cap_pow2 & (bucket_cap_pow2 - 1u)) != 0u) return false;
    if (bucket_cap_pow2 < row_cap) return false;
    memset(buckets, 0, (size_t)bucket_cap_pow2 * sizeof(DkInternEntry));
    tbl->buckets = buckets;
    tbl->bucket_cap = bucket_cap_pow2;
    tbl->bucket_mask = bucket_cap_pow2 - 1u;
    tbl->col_a = col_a;
    tbl->col_b = col_b;
    tbl->row_cap = row_cap;
    tbl->row_count = 0u;
    return true;
}

/* Looks up `(key_a, key_b)` without mutating the table. Returns DK_INTERN_INVALID if absent. */
static inline uint32_t dk_intern_find(const DkInternTable *tbl, uint64_t key_a, uint64_t key_b) {
    if (!tbl || !tbl->buckets) return DK_INTERN_INVALID;
    uint32_t idx = (uint32_t)dk_intern_hash_pair(key_a, key_b) & tbl->bucket_mask;
    for (uint32_t probe = 0u; probe < tbl->bucket_cap; probe++) {
        const DkInternEntry *e = &tbl->buckets[(idx + probe) & tbl->bucket_mask];
        if (!e->occupied) return DK_INTERN_INVALID;
        if (e->key_a == key_a && e->key_b == key_b) return e->slot_id;
    }
    return DK_INTERN_INVALID;
}

/* Interns `(key_a, key_b)`: returns existing canonical slot if already present,
 * or allocates a new immutable row and returns its slot (DK_INTERN_INVALID if full). */
static inline uint32_t dk_intern_get_or_insert(
    DkInternTable *tbl,
    uint64_t key_a,
    uint64_t key_b,
    bool *inserted_out
) {
    if (inserted_out) *inserted_out = false;
    if (!tbl || !tbl->buckets) return DK_INTERN_INVALID;
    uint32_t idx = (uint32_t)dk_intern_hash_pair(key_a, key_b) & tbl->bucket_mask;
    for (uint32_t probe = 0u; probe < tbl->bucket_cap; probe++) {
        DkInternEntry *e = &tbl->buckets[(idx + probe) & tbl->bucket_mask];
        if (!e->occupied) {
            if (tbl->row_count >= tbl->row_cap) return DK_INTERN_INVALID;
            uint32_t slot = tbl->row_count++;
            tbl->col_a[slot] = key_a;
            tbl->col_b[slot] = key_b;
            e->key_a = key_a;
            e->key_b = key_b;
            e->slot_id = slot;
            e->occupied = 1u;
            if (inserted_out) *inserted_out = true;
            return slot;
        }
        if (e->key_a == key_a && e->key_b == key_b) {
            return e->slot_id;
        }
    }
    return DK_INTERN_INVALID;
}

/* -------------------------------------------------------------------------
 * 2. M18: `[AppendDelta]` Immutable-Base / Write-Delta Slab Overlay
 * ------------------------------------------------------------------------- */

typedef struct DkDeltaSlot {
    uint32_t row_slot;
    uint8_t  occupied;
    uint8_t  pad[3];
    uint64_t value;
} DkDeltaSlot;

typedef struct DkDeltaOverlayU64 {
    const uint64_t *base_col;
    uint32_t        base_len;
    DkDeltaSlot    *deltas;       /* Power-of-two open-addressed overlay table */
    uint32_t        delta_cap;
    uint32_t        delta_mask;
    uint32_t        delta_count;
} DkDeltaOverlayU64;

static inline uint32_t dk_delta_hash_slot(uint32_t slot) {
    uint32_t x = slot;
    x ^= x >> 16;
    x *= UINT32_C(0x7FEB352D);
    x ^= x >> 15;
    x *= UINT32_C(0x846CA68B);
    return x ^ (x >> 16);
}

static inline bool dk_delta_init(
    DkDeltaOverlayU64 *ov,
    const uint64_t *base_col,
    uint32_t base_len,
    DkDeltaSlot *delta_backing,
    uint32_t delta_cap_pow2
) {
    if (!ov || !base_col || !delta_backing || base_len == 0u) return false;
    if (delta_cap_pow2 < 2u || (delta_cap_pow2 & (delta_cap_pow2 - 1u)) != 0u) return false;
    memset(delta_backing, 0, (size_t)delta_cap_pow2 * sizeof(DkDeltaSlot));
    ov->base_col = base_col;
    ov->base_len = base_len;
    ov->deltas = delta_backing;
    ov->delta_cap = delta_cap_pow2;
    ov->delta_mask = delta_cap_pow2 - 1u;
    ov->delta_count = 0u;
    return true;
}

/* Writes `val` to the delta overlay without mutating `base_col`. */
static inline bool dk_delta_write(DkDeltaOverlayU64 *ov, uint32_t row_slot, uint64_t val) {
    if (!ov || !ov->deltas || row_slot >= ov->base_len) return false;
    uint32_t idx = dk_delta_hash_slot(row_slot) & ov->delta_mask;
    for (uint32_t probe = 0u; probe < ov->delta_cap; probe++) {
        DkDeltaSlot *d = &ov->deltas[(idx + probe) & ov->delta_mask];
        if (!d->occupied) {
            d->row_slot = row_slot;
            d->value = val;
            d->occupied = 1u;
            ov->delta_count++;
            return true;
        }
        if (d->row_slot == row_slot) {
            d->value = val;
            return true;
        }
    }
    return false;
}

/* Reads overlaid value if modified in delta, else falls through to immutable `base_col`. */
static inline bool dk_delta_read(const DkDeltaOverlayU64 *ov, uint32_t row_slot, uint64_t *out_val) {
    if (!ov || !ov->base_col || !out_val || row_slot >= ov->base_len) return false;
    if (ov->delta_count > 0u) {
        uint32_t idx = dk_delta_hash_slot(row_slot) & ov->delta_mask;
        for (uint32_t probe = 0u; probe < ov->delta_cap; probe++) {
            const DkDeltaSlot *d = &ov->deltas[(idx + probe) & ov->delta_mask];
            if (!d->occupied) break;
            if (d->row_slot == row_slot) {
                *out_val = d->value;
                return true;
            }
        }
    }
    *out_val = ov->base_col[row_slot];
    return true;
}

/* Discards all uncommitted delta writes (O(delta_cap) reset). */
static inline void dk_delta_discard(DkDeltaOverlayU64 *ov) {
    if (!ov || !ov->deltas) return;
    memset(ov->deltas, 0, (size_t)ov->delta_cap * sizeof(DkDeltaSlot));
    ov->delta_count = 0u;
}

/* Flushes all delta writes into a writable `dst_base` matching `base_len`, then clears overlay. */
static inline uint32_t dk_delta_flush(DkDeltaOverlayU64 *ov, uint64_t *dst_base) {
    if (!ov || !ov->deltas || !dst_base) return 0u;
    uint32_t flushed = 0u;
    for (uint32_t i = 0u; i < ov->delta_cap; i++) {
        if (ov->deltas[i].occupied && ov->deltas[i].row_slot < ov->base_len) {
            dst_base[ov->deltas[i].row_slot] = ov->deltas[i].value;
            flushed++;
        }
    }
    dk_delta_discard(ov);
    return flushed;
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_INTERNED_H */
