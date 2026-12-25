/*
 * test_pageflip.c — Verification Suite for `poc/dekker_pageflip.h` (M17 & M8)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_pageflip.c -o poc/test_pageflip
 *   ./poc/test_pageflip
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_pageflip.h"

#include <stdio.h>

#define CHECK_PF(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

static bool test_m17_pageflip_ring(void) {
    DkPageFlipRing ring;
    CHECK_PF(!dk_pageflip_init(&ring, 3u, 4096u));
    CHECK_PF(dk_pageflip_init(&ring, 4u, 65536u));
    CHECK_PF(ring.page_bytes >= 65536u);

    DkPageToken wtoks[4];
    uint8_t *orig_ptrs[4];
    for (uint32_t i = 0u; i < 4u; i++) {
        CHECK_PF(dk_pageflip_acquire_write(&ring, &wtoks[i]));
        CHECK_PF(((uintptr_t)wtoks[i].ptr & 4095u) == 0u);
        orig_ptrs[i] = wtoks[i].ptr;
        memset(wtoks[i].ptr, (int)(0x10u + i), 1024u);
    }
    DkPageToken extra;
    CHECK_PF(!dk_pageflip_acquire_write(&ring, &extra));

    for (uint32_t i = 0u; i < 4u; i++) {
        DkPageToken stale_copy = wtoks[i];
        CHECK_PF(dk_pageflip_publish(&ring, &wtoks[i], 1024u));
        CHECK_PF(wtoks[i].ptr == NULL);
        CHECK_PF(!dk_pageflip_publish(&ring, &stale_copy, 1024u));
    }
    CHECK_PF(ring.flips_completed == 4ULL);

    for (uint32_t i = 0u; i < 4u; i++) {
        DkPageToken rtok;
        CHECK_PF(dk_pageflip_acquire_read(&ring, &rtok));
        CHECK_PF(rtok.ptr == orig_ptrs[i] && rtok.payload_bytes == 1024u);
        CHECK_PF(rtok.ptr[0] == (uint8_t)(0x10u + i) && rtok.ptr[1023] == (uint8_t)(0x10u + i));
        DkPageToken stale_r = rtok;
        CHECK_PF(dk_pageflip_release(&ring, &rtok));
        CHECK_PF(!dk_pageflip_release(&ring, &stale_r));
    }

    DkPageToken reused;
    CHECK_PF(dk_pageflip_acquire_write(&ring, &reused));
    CHECK_PF(reused.slot == 0u && reused.epoch == 2u);

    dk_pageflip_free(&ring);
    printf("  [PASS] M17 [PageFlip] zero-copy affine ring ownership & epoch rejection\n");
    return true;
}

static bool test_m8_scratch_overlay(void) {
    DkScratchOverlay ov;
    CHECK_PF(dk_overlay_init(&ov, 131072u));

    void *p1 = dk_overlay_alloc_aligned(&ov, 100u, 64u);
    CHECK_PF(p1 != NULL && ((uintptr_t)p1 & 63u) == 0u);
    size_t m = dk_overlay_mark(&ov);
    void *p2 = dk_overlay_alloc_aligned(&ov, 4096u, 256u);
    CHECK_PF(p2 != NULL && ((uintptr_t)p2 & 255u) == 0u);
    CHECK_PF(dk_overlay_restore(&ov, m) && ov.used_bytes == m);
    CHECK_PF(!dk_overlay_restore(&ov, ov.used_bytes + 64u));

    CHECK_PF(dk_overlay_alloc_aligned(&ov, ov.capacity_bytes + 1u, 64u) == NULL);

    dk_overlay_reset(&ov);
    CHECK_PF(ov.used_bytes == 0u && ov.reset_count == 1ULL && ov.high_water_bytes >= 4096u);
    dk_overlay_free(&ov);
    printf("  [PASS] M8 guard-paged scratch overlay (aligned bump, mark/restore, O(1) reset)\n");
    return true;
}

int main(void) {
    printf("=== Dekker M17 PageFlip & M8 Scratch Overlay Verification (P2.7b) ===\n");
    if (!test_m17_pageflip_ring()) return 1;
    if (!test_m8_scratch_overlay()) return 1;
    return 0;
}
