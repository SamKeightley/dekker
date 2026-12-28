/*
 * test_interned.c — Verification Suite for `poc/dekker_region.h` & `poc/dekker_interned.h`
 *                   (M3, M5, M14 & M18 Relational Memory Primitives)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Wtype-limits -Werror -pthread -Ipoc poc/test_interned.c -o poc/test_interned
 *   ./poc/test_interned
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_region.h"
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

static bool test_m5_slice_builder(void) {
    DkSliceBuilder sb;
    CHECK_IN(!dk_slice_builder_init(NULL, 8u));
    CHECK_IN(!dk_slice_builder_init(&sb, 0u));
    CHECK_IN(!dk_slice_builder_init(&sb, DK_MAX_SLOTS + 1u));
    CHECK_IN(dk_slice_builder_init(&sb, 4u));
    CHECK_IN(sb.items != NULL && sb.capacity == 4u && sb.len == 0u);

    const DkId id0 = dk_id_pack(0u, 1u);
    const DkId id1 = dk_id_pack(1u, 2u);
    const DkId id2 = dk_id_pack(2u, 1u);
    const DkId id3 = dk_id_pack(3u, 3u);

    CHECK_IN(dk_slice_builder_push(&sb, id0));
    CHECK_IN(dk_slice_builder_push(&sb, id1));
    CHECK_IN(dk_slice_builder_push(&sb, id2));
    CHECK_IN(dk_slice_builder_push(&sb, id3));
    CHECK_IN(sb.len == 4u);
    CHECK_IN(!dk_slice_builder_push(&sb, dk_id_pack(4u, 1u)));

    DkId out = DK_ID_NONE;
    CHECK_IN(dk_slice_builder_get(&sb, 0u, &out) && out == id0);
    CHECK_IN(dk_slice_builder_get(&sb, 1u, &out) && out == id1);
    CHECK_IN(dk_slice_builder_get(&sb, 2u, &out) && out == id2);
    CHECK_IN(dk_slice_builder_get(&sb, 3u, &out) && out == id3);
    CHECK_IN(!dk_slice_builder_get(&sb, 4u, &out));

    dk_slice_builder_reset(&sb);
    CHECK_IN(sb.len == 0u);
    CHECK_IN(!dk_slice_builder_get(&sb, 0u, &out));
    CHECK_IN(dk_slice_builder_push(&sb, id2));
    CHECK_IN(sb.len == 1u);
    CHECK_IN(dk_slice_builder_get(&sb, 0u, &out) && out == id2);

    dk_slice_builder_free(&sb);
    CHECK_IN(sb.items == NULL && sb.capacity == 0u && sb.len == 0u && sb.vm_bytes == 0u);

    printf("  [PASS] M5 DkSliceBuilder VM-backed push, get, reset & free\n");
    return true;
}

static bool test_m14_region_intern_index(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint64_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_NORMAL },
    };
    DkRegion r;
    CHECK_IN(dk_region_init_monotonic(&r, 64u, specs, 2u, true));
    CHECK_IN(dk_region_intern_init(&r));
    CHECK_IN(r.is_interned && r.intern_state != NULL && r.intern_free_fn != NULL);

    const DkId id0 = dk_region_spawn_monotonic(&r);
    const DkId id1 = dk_region_spawn_monotonic(&r);
    CHECK_IN(id0 != DK_ID_NONE && id1 != DK_ID_NONE);
    const uint32_t s0 = dk_id_slot_monotonic(id0);
    const uint32_t s1 = dk_id_slot_monotonic(id1);

    uint64_t *col_a = (uint64_t *)dk_region_col_ptr(&r, 0u);
    uint64_t *col_b = (uint64_t *)dk_region_col_ptr(&r, 1u);
    const uint64_t a0 = 100ULL, b0 = 200ULL;
    const uint64_t a1 = 300ULL, b1 = 400ULL;
    col_a[s0] = a0;
    col_b[s0] = b0;
    col_a[s1] = a1;
    col_b[s1] = b1;

    uint64_t h0 = dk_intern_hash_init();
    h0 = dk_intern_hash_bytes(h0, &a0, sizeof(a0));
    h0 = dk_intern_hash_bytes(h0, &b0, sizeof(b0));
    uint64_t h1 = dk_intern_hash_init();
    h1 = dk_intern_hash_bytes(h1, &a1, sizeof(a1));
    h1 = dk_intern_hash_bytes(h1, &b1, sizeof(b1));

    dk_region_intern_insert_slot(&r, h0, s0);
    dk_region_intern_insert_slot(&r, h1, s1);

    const DkRegionInternIndex *idx = (const DkRegionInternIndex *)r.intern_state;
    CHECK_IN(idx->bucket_cap >= 128u);

    bool found0 = false;
    uint32_t pos0 = (uint32_t)h0 & idx->bucket_mask;
    for (uint32_t probe = 0u; probe < idx->bucket_cap; probe++) {
        const DkRegionInternBucket *b = &idx->buckets[(pos0 + probe) & idx->bucket_mask];
        if (!b->occupied) break;
        if (b->hash == h0 && b->slot == s0) {
            found0 = true;
            break;
        }
    }
    bool found1 = false;
    uint32_t pos1 = (uint32_t)h1 & idx->bucket_mask;
    for (uint32_t probe = 0u; probe < idx->bucket_cap; probe++) {
        const DkRegionInternBucket *b = &idx->buckets[(pos1 + probe) & idx->bucket_mask];
        if (!b->occupied) break;
        if (b->hash == h1 && b->slot == s1) {
            found1 = true;
            break;
        }
    }
    CHECK_IN(found0 && found1);

    dk_region_free(&r);
    CHECK_IN(r.vm_base == NULL && r.intern_state == NULL && r.intern_free_fn == NULL);

    printf("  [PASS] M14 DkRegionInternIndex VM-backed hash index & dk_region_free cleanup\n");
    return true;
}

static bool test_m18_region_delta_overlay(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint64_t), DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_NORMAL },
    };
    DkRegion r;
    CHECK_IN(dk_region_init(&r, 64u, specs, 2u, true));
    CHECK_IN(dk_region_delta_init(&r, 16u));
    CHECK_IN(r.is_append_delta && r.delta_state != NULL && !dk_region_delta_is_frozen(&r));
    CHECK_IN(dk_region_delta_count(&r) == 0u);

    const DkId id0 = dk_region_spawn(&r);
    const DkId id1 = dk_region_spawn(&r);
    CHECK_IN(id0 != DK_ID_NONE && id1 != DK_ID_NONE);
    uint32_t s0 = 0u, s1 = 0u;
    CHECK_IN(dk_region_try_get(&r, id0, &s0));
    CHECK_IN(dk_region_try_get(&r, id1, &s1));

    const uint64_t base_v0 = 100ULL;
    const uint64_t base_v1 = 200ULL;
    const uint32_t base_f0 = 7u;
    const uint32_t base_f1 = 9u;
    CHECK_IN(dk_region_delta_write(&r, 0u, s0, &base_v0, sizeof(base_v0)));
    CHECK_IN(dk_region_delta_write(&r, 0u, s1, &base_v1, sizeof(base_v1)));
    CHECK_IN(dk_region_delta_write(&r, 1u, s0, &base_f0, sizeof(base_f0)));
    CHECK_IN(dk_region_delta_write(&r, 1u, s1, &base_f1, sizeof(base_f1)));
    CHECK_IN(dk_region_delta_count(&r) == 0u);

    CHECK_IN(dk_region_delta_freeze_base(&r));
    CHECK_IN(dk_region_delta_is_frozen(&r));

    const uint64_t ov_v0_first = 555ULL;
    const uint64_t ov_v0_second = 777ULL;
    const uint32_t ov_f1 = 42u;
    CHECK_IN(dk_region_delta_write(&r, 0u, s0, &ov_v0_first, sizeof(ov_v0_first)));
    CHECK_IN(dk_region_delta_write(&r, 1u, s1, &ov_f1, sizeof(ov_f1)));
    CHECK_IN(dk_region_delta_write(&r, 0u, s0, &ov_v0_second, sizeof(ov_v0_second)));
    CHECK_IN(!dk_region_delta_write(&r, 0u, s0, &ov_f1, sizeof(ov_f1)));
    CHECK_IN(dk_region_delta_count(&r) == 2u);

    uint64_t read_u64 = 0ULL;
    uint32_t read_u32 = 0u;
    CHECK_IN(dk_region_delta_read(&r, 0u, s0, &read_u64, sizeof(read_u64)) && read_u64 == 777ULL);
    CHECK_IN(dk_region_delta_read(&r, 0u, s1, &read_u64, sizeof(read_u64)) && read_u64 == 200ULL);
    CHECK_IN(dk_region_delta_read(&r, 1u, s0, &read_u32, sizeof(read_u32)) && read_u32 == 7u);
    CHECK_IN(dk_region_delta_read(&r, 1u, s1, &read_u32, sizeof(read_u32)) && read_u32 == 42u);

    dk_region_delta_discard(&r);
    CHECK_IN(dk_region_delta_count(&r) == 0u);
    CHECK_IN(dk_region_delta_read(&r, 0u, s0, &read_u64, sizeof(read_u64)) && read_u64 == 100ULL);
    CHECK_IN(dk_region_delta_read(&r, 1u, s1, &read_u32, sizeof(read_u32)) && read_u32 == 9u);

    const uint64_t flush_v0 = 888ULL;
    const uint32_t flush_f0 = 99u;
    CHECK_IN(dk_region_delta_write(&r, 0u, s0, &flush_v0, sizeof(flush_v0)));
    CHECK_IN(dk_region_delta_write(&r, 1u, s0, &flush_f0, sizeof(flush_f0)));
    CHECK_IN(dk_region_delta_count(&r) == 2u);
    CHECK_IN(dk_region_delta_flush(&r) == 2u);
    CHECK_IN(dk_region_delta_count(&r) == 0u);
    CHECK_IN(dk_region_delta_is_frozen(&r));
    CHECK_IN(dk_region_delta_read(&r, 0u, s0, &read_u64, sizeof(read_u64)) && read_u64 == 888ULL);
    CHECK_IN(dk_region_delta_read(&r, 1u, s0, &read_u32, sizeof(read_u32)) && read_u32 == 99u);
    CHECK_IN(((const uint64_t *)dk_region_col_ptr(&r, 0u))[s0] == 888ULL);
    CHECK_IN(((const uint32_t *)dk_region_col_ptr(&r, 1u))[s0] == 99u);

    dk_region_free(&r);
    CHECK_IN(r.vm_base == NULL && r.delta_state == NULL && r.delta_free_fn == NULL);

    printf("  [PASS] M18 DkRegionDeltaOverlay VM-backed freeze, write, read, discard, flush & cleanup\n");
    return true;
}

static bool test_m3_cascade_sweep_monotonic_parent(void) {
    const DkColSpec parent_spec[1] = {
        { sizeof(uint64_t), DK_COL_NORMAL },
    };
    const DkColSpec child_specs[2] = {
        { sizeof(DkId), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_NORMAL },
    };
    DkRegion parent;
    DkRegion child;
    CHECK_IN(dk_region_init_monotonic(&parent, 64u, parent_spec, 1u, true));
    CHECK_IN(dk_region_init(&child, 64u, child_specs, 2u, true));

    const DkId p0 = dk_region_spawn_monotonic(&parent);
    const DkId p1 = dk_region_spawn_monotonic(&parent);
    CHECK_IN(p0 != DK_ID_NONE && p1 != DK_ID_NONE);

    const DkId c0 = dk_region_spawn(&child);
    const DkId c1 = dk_region_spawn(&child);
    const DkId c2 = dk_region_spawn(&child);
    const DkId c3 = dk_region_spawn(&child);
    CHECK_IN(c0 != DK_ID_NONE && c1 != DK_ID_NONE && c2 != DK_ID_NONE && c3 != DK_ID_NONE);

    uint32_t cs0 = 0u, cs1 = 0u, cs2 = 0u, cs3 = 0u;
    CHECK_IN(dk_region_try_get(&child, c0, &cs0));
    CHECK_IN(dk_region_try_get(&child, c1, &cs1));
    CHECK_IN(dk_region_try_get(&child, c2, &cs2));
    CHECK_IN(dk_region_try_get(&child, c3, &cs3));

    DkId *fk_col = (DkId *)dk_region_col_ptr(&child, 0u);
    fk_col[cs0] = p0;
    fk_col[cs1] = p1;
    fk_col[cs2] = DK_ID_NONE;
    fk_col[cs3] = dk_id_pack_monotonic(9u);

    CHECK_IN(dk_region_cascade_sweep(&child, 99u, &parent) == 0u);
    const uint32_t swept = dk_region_cascade_sweep(&child, 0u, &parent);
    CHECK_IN(swept == 2u);
    CHECK_IN(dk_region_live_count(&child) == 2u);

    uint32_t slot = 0u;
    CHECK_IN(dk_region_try_get(&child, c0, &slot));
    CHECK_IN(dk_region_try_get(&child, c1, &slot));
    CHECK_IN(!dk_region_try_get(&child, c2, &slot));
    CHECK_IN(!dk_region_try_get(&child, c3, &slot));
    CHECK_IN(dk_region_cascade_sweep(&child, 0u, &parent) == 0u);

    dk_region_free(&child);
    dk_region_free(&parent);

    printf("  [PASS] M3 dk_region_cascade_sweep with [Monotonic] parent\n");
    return true;
}

int main(void) {
    printf("=== Dekker M3/M5/M14/M18 Relational Memory Runtime Verification ===\n");
    if (!test_m14_interned_store()) return 1;
    if (!test_m18_append_delta_overlay()) return 1;
    if (!test_m5_slice_builder()) return 1;
    if (!test_m14_region_intern_index()) return 1;
    if (!test_m18_region_delta_overlay()) return 1;
    if (!test_m3_cascade_sweep_monotonic_parent()) return 1;
    return 0;
}
