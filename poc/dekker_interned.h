/*
 * dekker_interned.h — M14 Content-Addressed Hash-Consed `[Interned]` Store &
 * M18 `[AppendDelta]` Immutable-Base / Write-Delta Slab Overlay (P2.6, #31)
 *
 * SPDX-License-Identifier: MIT
 *
 * Zero-`malloc`, caller-backed SoA runtime primitives:
 *   1. M14 (`DkInternTable`): content-addressed hash-consed store mapping
 *      immutable 64-bit rows (`key_a`, `key_b`) to canonical deduplicated
 *      slot indices. Identical rows always resolve to the exact same handle
 *      with O(1) expected lookup and zero dynamic allocation.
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
    DkDeltaSlot    *deltas;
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

static inline void dk_delta_discard(DkDeltaOverlayU64 *ov) {
    if (!ov || !ov->deltas) return;
    memset(ov->deltas, 0, (size_t)ov->delta_cap * sizeof(DkDeltaSlot));
    ov->delta_count = 0u;
}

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

/* -------------------------------------------------------------------------
 * 3. Generic VM-Backed M14 `[Interned]` Hash Index & M18 `[AppendDelta]`
 *    Multi-Column Overlay (zero `malloc`, attached to `DkRegion`)
 *
 * Available whenever `dekker_region.h` is included before `dekker_interned.h`.
 * ------------------------------------------------------------------------- */
#ifdef DEKKER_REGION_H

typedef struct DkRegionInternBucket {
    uint64_t hash;
    uint32_t slot;
    uint8_t  occupied;
    uint8_t  pad[3];
} DkRegionInternBucket;

typedef struct DkRegionInternIndex {
    void                 *vm_base;
    size_t                vm_bytes;
    DkRegionInternBucket *buckets;
    uint32_t              bucket_cap;
    uint32_t              bucket_mask;
} DkRegionInternIndex;

static inline uint32_t dk_intern_next_pow2(uint32_t v) {
    uint32_t p = 16u;
    while (p < v && p < (UINT32_C(1) << 30)) p <<= 1u;
    return p;
}

static inline uint64_t dk_intern_hash_init(void) {
    return UINT64_C(0xCBF29CE484222325);
}

static inline uint64_t dk_intern_hash_bytes(uint64_t h, const void *ptr, size_t len) {
    const uint8_t *b = (const uint8_t *)ptr;
    for (size_t i = 0u; i < len; i++) {
        h ^= (uint64_t)b[i];
        h *= UINT64_C(0x100000001B3);
    }
    h ^= h >> 33;
    h *= UINT64_C(0xFF51AFD7ED558CCD);
    h ^= h >> 33;
    return h;
}

static inline void dk_region_intern_free_opaque(void *state) {
    if (!state) return;
    DkRegionInternIndex *idx = (DkRegionInternIndex *)state;
    void *base = idx->vm_base;
    size_t bytes = idx->vm_bytes;
    if (base) dk_vm_release(base, bytes);
}

static inline bool dk_region_intern_init(DkRegion *p) {
    if (!p || !p->vm_base || p->capacity == 0u) return false;
    uint32_t want = (p->capacity <= (UINT32_C(1) << 29)) ? (p->capacity * 2u) : p->capacity;
    uint32_t bcap = dk_intern_next_pow2(want);
    size_t gran = dk_os_page_granularity();
    size_t hdr_bytes = dk_align_up(sizeof(DkRegionInternIndex), 64u);
    if ((size_t)bcap > (SIZE_MAX - hdr_bytes) / sizeof(DkRegionInternBucket)) return false;
    size_t total = hdr_bytes + (size_t)bcap * sizeof(DkRegionInternBucket);
    if (total > SIZE_MAX - (gran - 1u)) return false;
    size_t mapped = dk_align_up(total, gran);
    uint8_t *vm = (uint8_t *)dk_vm_reserve(mapped);
    if (!vm) return false;
    if (!dk_vm_commit(vm, mapped)) {
        dk_vm_release(vm, mapped);
        return false;
    }
    memset(vm, 0, mapped);
    DkRegionInternIndex *idx = (DkRegionInternIndex *)vm;
    idx->vm_base = vm;
    idx->vm_bytes = mapped;
    idx->buckets = (DkRegionInternBucket *)(vm + hdr_bytes);
    idx->bucket_cap = bcap;
    idx->bucket_mask = bcap - 1u;
    p->is_interned = true;
    p->intern_state = idx;
    p->intern_free_fn = dk_region_intern_free_opaque;
    return true;
}

static inline void dk_region_intern_insert_slot(DkRegion *p, uint64_t hash, uint32_t slot) {
    if (!p || !p->intern_state) return;
    DkRegionInternIndex *idx = (DkRegionInternIndex *)p->intern_state;
    uint32_t pos = (uint32_t)hash & idx->bucket_mask;
    for (uint32_t probe = 0u; probe < idx->bucket_cap; probe++) {
        DkRegionInternBucket *b = &idx->buckets[(pos + probe) & idx->bucket_mask];
        if (!b->occupied) {
            b->hash = hash;
            b->slot = slot;
            b->occupied = 1u;
            return;
        }
    }
}

typedef struct DkRegionDeltaEntry {
    uint32_t col_idx;
    uint32_t row_slot;
    uint32_t value_slot;
    uint8_t  occupied;  /* 0 = empty, 1 = live, 2 = tombstone (purged on destroy) */
    uint8_t  pad[3];
} DkRegionDeltaEntry;

typedef struct DkRegionDeltaOverlay {
    void               *vm_base;
    size_t              vm_bytes;
    DkRegionDeltaEntry *entries;
    uint8_t            *values;
    size_t              elem_stride;
    uint32_t            bucket_cap;
    uint32_t            bucket_mask;
    uint32_t            max_deltas;
    uint32_t            delta_count;
    uint32_t            value_used;
    bool                base_frozen;
} DkRegionDeltaOverlay;

static inline uint32_t dk_region_delta_hash_key(uint32_t col_idx, uint32_t slot) {
    uint64_t k = ((uint64_t)col_idx << 32) | (uint64_t)slot;
    k ^= k >> 30;
    k *= UINT64_C(0xBF58476D1CE4E5B9);
    k ^= k >> 27;
    k *= UINT64_C(0x94D049BB133111EB);
    return (uint32_t)(k ^ (k >> 31));
}

static inline void dk_region_delta_free_opaque(void *state) {
    if (!state) return;
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)state;
    void *base = ov->vm_base;
    size_t bytes = ov->vm_bytes;
    if (base) dk_vm_release(base, bytes);
}

static inline void dk_region_delta_purge_slot(void *state, uint32_t slot) {
    if (!state) return;
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)state;
    if (ov->delta_count == 0u) return;
    for (uint32_t i = 0u; i < ov->bucket_cap; i++) {
        if (ov->entries[i].occupied == 1u && ov->entries[i].row_slot == slot) {
            ov->entries[i].occupied = 2u;
            if (ov->delta_count > 0u) ov->delta_count--;
        }
    }
}

static inline bool dk_region_delta_init(DkRegion *p, uint32_t delta_cap) {
    if (!p || !p->vm_base || p->col_count == 0u) return false;
    uint32_t max_d = (delta_cap > 0u) ? delta_cap : (p->capacity >= 256u ? 256u : p->capacity);
    if (max_d == 0u) max_d = 16u;
    uint32_t want_b = (max_d <= (UINT32_C(1) << 29)) ? (max_d * 2u) : max_d;
    uint32_t bcap = dk_intern_next_pow2(want_b);
    size_t max_elem = 8u;
    for (uint32_t c = 0u; c < p->col_count; c++) {
        if (p->cols[c].elem_size > max_elem) max_elem = p->cols[c].elem_size;
    }
    size_t stride = dk_align_up(max_elem, 8u);
    size_t gran = dk_os_page_granularity();
    size_t hdr_bytes = dk_align_up(sizeof(DkRegionDeltaOverlay), 64u);
    if ((size_t)bcap > (SIZE_MAX - hdr_bytes) / sizeof(DkRegionDeltaEntry)) return false;
    size_t ent_bytes = dk_align_up((size_t)bcap * sizeof(DkRegionDeltaEntry), 64u);
    if ((size_t)max_d > (SIZE_MAX - hdr_bytes - ent_bytes) / stride) return false;
    size_t total = hdr_bytes + ent_bytes + (size_t)max_d * stride;
    if (total > SIZE_MAX - (gran - 1u)) return false;
    size_t mapped = dk_align_up(total, gran);
    uint8_t *vm = (uint8_t *)dk_vm_reserve(mapped);
    if (!vm) return false;
    if (!dk_vm_commit(vm, mapped)) {
        dk_vm_release(vm, mapped);
        return false;
    }
    memset(vm, 0, mapped);
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)vm;
    ov->vm_base = vm;
    ov->vm_bytes = mapped;
    ov->entries = (DkRegionDeltaEntry *)(vm + hdr_bytes);
    ov->values = vm + hdr_bytes + ent_bytes;
    ov->elem_stride = stride;
    ov->bucket_cap = bcap;
    ov->bucket_mask = bcap - 1u;
    ov->max_deltas = max_d;
    ov->delta_count = 0u;
    ov->value_used = 0u;
    ov->base_frozen = false;
    p->is_append_delta = true;
    p->delta_state = ov;
    p->delta_free_fn = dk_region_delta_free_opaque;
    p->delta_on_destroy_fn = dk_region_delta_purge_slot;
    return true;
}

static inline bool dk_region_delta_freeze_base(DkRegion *p) {
    if (!p || !p->delta_state) return false;
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)p->delta_state;
    if (ov->base_frozen) return true;
    if (!dk_region_freeze_all(p)) return false;
    ov->base_frozen = true;
    return true;
}

static inline uint32_t dk_region_delta_count(const DkRegion *p) {
    if (!p || !p->delta_state) return 0u;
    const DkRegionDeltaOverlay *ov = (const DkRegionDeltaOverlay *)p->delta_state;
    return ov->delta_count;
}

static inline bool dk_region_delta_is_frozen(const DkRegion *p) {
    if (!p || !p->delta_state) return false;
    const DkRegionDeltaOverlay *ov = (const DkRegionDeltaOverlay *)p->delta_state;
    return ov->base_frozen;
}

static inline bool dk_region_delta_write(DkRegion *p, uint32_t col_idx, uint32_t slot,
                                         const void *val_ptr, size_t val_size) {
    if (!p || !p->delta_state || !val_ptr || col_idx >= p->col_count ||
        slot >= p->committed_slots || val_size != p->cols[col_idx].elem_size) return false;
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)p->delta_state;
    if (!ov->base_frozen) {
        DkColMapping *col = &p->cols[col_idx];
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < banks; b++) {
            memcpy(col->banks[b] + (size_t)slot * val_size, val_ptr, val_size);
        }
        return true;
    }
    uint32_t pos = dk_region_delta_hash_key(col_idx, slot) & ov->bucket_mask;
    DkRegionDeltaEntry *first_tomb = NULL;
    for (uint32_t probe = 0u; probe < ov->bucket_cap; probe++) {
        DkRegionDeltaEntry *e = &ov->entries[(pos + probe) & ov->bucket_mask];
        if (e->occupied == 0u) {
            DkRegionDeltaEntry *dst = first_tomb ? first_tomb : e;
            uint32_t vs;
            if (dst->occupied == 2u) {
                vs = dst->value_slot;
            } else {
                if (ov->value_used >= ov->max_deltas) return false;
                vs = ov->value_used++;
            }
            dst->col_idx = col_idx;
            dst->row_slot = slot;
            dst->value_slot = vs;
            dst->occupied = 1u;
            ov->delta_count++;
            memcpy(ov->values + (size_t)vs * ov->elem_stride, val_ptr, val_size);
            return true;
        }
        if (e->occupied == 2u) {
            if (!first_tomb) first_tomb = e;
            continue;
        }
        if (e->col_idx == col_idx && e->row_slot == slot) {
            memcpy(ov->values + (size_t)e->value_slot * ov->elem_stride, val_ptr, val_size);
            return true;
        }
    }
    if (first_tomb) {
        first_tomb->col_idx = col_idx;
        first_tomb->row_slot = slot;
        first_tomb->occupied = 1u;
        ov->delta_count++;
        memcpy(ov->values + (size_t)first_tomb->value_slot * ov->elem_stride, val_ptr, val_size);
        return true;
    }
    return false;
}

static inline bool dk_region_delta_zero_slot(DkRegion *p, uint32_t col_idx, uint32_t slot) {
    if (!p || !p->delta_state || col_idx >= p->col_count || slot >= p->committed_slots) {
        return false;
    }
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)p->delta_state;
    size_t val_size = p->cols[col_idx].elem_size;
    if (!ov->base_frozen) {
        DkColMapping *col = &p->cols[col_idx];
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < banks; b++) {
            memset(col->banks[b] + (size_t)slot * val_size, 0, val_size);
        }
        return true;
    }
    uint32_t pos = dk_region_delta_hash_key(col_idx, slot) & ov->bucket_mask;
    DkRegionDeltaEntry *first_tomb = NULL;
    for (uint32_t probe = 0u; probe < ov->bucket_cap; probe++) {
        DkRegionDeltaEntry *e = &ov->entries[(pos + probe) & ov->bucket_mask];
        if (e->occupied == 0u) {
            DkRegionDeltaEntry *dst = first_tomb ? first_tomb : e;
            uint32_t vs;
            if (dst->occupied == 2u) {
                vs = dst->value_slot;
            } else {
                if (ov->value_used >= ov->max_deltas) return false;
                vs = ov->value_used++;
            }
            dst->col_idx = col_idx;
            dst->row_slot = slot;
            dst->value_slot = vs;
            dst->occupied = 1u;
            ov->delta_count++;
            memset(ov->values + (size_t)vs * ov->elem_stride, 0, val_size);
            return true;
        }
        if (e->occupied == 2u) {
            if (!first_tomb) first_tomb = e;
            continue;
        }
        if (e->col_idx == col_idx && e->row_slot == slot) {
            memset(ov->values + (size_t)e->value_slot * ov->elem_stride, 0, val_size);
            return true;
        }
    }
    if (first_tomb) {
        first_tomb->col_idx = col_idx;
        first_tomb->row_slot = slot;
        first_tomb->occupied = 1u;
        ov->delta_count++;
        memset(ov->values + (size_t)first_tomb->value_slot * ov->elem_stride, 0, val_size);
        return true;
    }
    return false;
}

static inline bool dk_region_delta_read(const DkRegion *p, uint32_t col_idx, uint32_t slot,
                                        void *out_ptr, size_t val_size) {
    if (!p || !out_ptr || col_idx >= p->col_count ||
        slot >= p->committed_slots || val_size != p->cols[col_idx].elem_size) return false;
    if (p->delta_state) {
        const DkRegionDeltaOverlay *ov = (const DkRegionDeltaOverlay *)p->delta_state;
        if (ov->delta_count > 0u) {
            uint32_t pos = dk_region_delta_hash_key(col_idx, slot) & ov->bucket_mask;
            for (uint32_t probe = 0u; probe < ov->bucket_cap; probe++) {
                const DkRegionDeltaEntry *e = &ov->entries[(pos + probe) & ov->bucket_mask];
                if (e->occupied == 0u) break;
                if (e->occupied == 1u && e->col_idx == col_idx && e->row_slot == slot) {
                    memcpy(out_ptr, ov->values + (size_t)e->value_slot * ov->elem_stride, val_size);
                    return true;
                }
            }
        }
    }
    const DkColMapping *col = &p->cols[col_idx];
    size_t off = (size_t)slot * val_size;
    if (col->flags & DK_COL_TMR) {
        uint8_t *dst = (uint8_t *)out_ptr;
        const uint8_t *b0 = col->banks[0] + off;
        const uint8_t *b1 = col->banks[1] + off;
        const uint8_t *b2 = col->banks[2] + off;
        for (size_t i = 0u; i < val_size; i++) {
            dst[i] = (uint8_t)((b0[i] & b1[i]) | (b1[i] & b2[i]) | (b0[i] & b2[i]));
        }
    } else {
        memcpy(out_ptr, col->banks[0] + off, val_size);
    }
    return true;
}

static inline void dk_region_delta_discard(DkRegion *p) {
    if (!p || !p->delta_state) return;
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)p->delta_state;
    memset(ov->entries, 0, (size_t)ov->bucket_cap * sizeof(DkRegionDeltaEntry));
    ov->delta_count = 0u;
    ov->value_used = 0u;
}

static inline uint32_t dk_region_delta_flush(DkRegion *p) {
    if (!p || !p->delta_state) return 0u;
    DkRegionDeltaOverlay *ov = (DkRegionDeltaOverlay *)p->delta_state;
    if (ov->delta_count == 0u) return 0u;
    bool was_frozen = ov->base_frozen;
    if (was_frozen) {
        for (uint32_t c = 0u; c < p->col_count; c++) {
            if (!dk_region_unfreeze_col(p, c)) return 0u;
        }
        ov->base_frozen = false;
    }
    uint32_t flushed = 0u;
    for (uint32_t i = 0u; i < ov->bucket_cap; i++) {
        const DkRegionDeltaEntry *e = &ov->entries[i];
        if (e->occupied != 1u || e->col_idx >= p->col_count || e->row_slot >= p->committed_slots) {
            continue;
        }
        DkColMapping *col = &p->cols[e->col_idx];
        size_t sz = col->elem_size;
        const uint8_t *src = ov->values + (size_t)e->value_slot * ov->elem_stride;
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < banks; b++) {
            memcpy(col->banks[b] + (size_t)e->row_slot * sz, src, sz);
        }
        flushed++;
    }
    dk_region_delta_discard(p);
    if (was_frozen) {
        (void)dk_region_delta_freeze_base(p);
    }
    return flushed;
}

#endif /* DEKKER_REGION_H */

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_INTERNED_H */
