/*
 * test_silicon.c — P2.7 Silicon & Layout Memory Engine Verification Suite
 * (M6, M7, M8, M9, M10, M16, M20, M21, M22, M23, U1, U7)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Wtype-limits -Werror -Ipoc poc/test_silicon.c -o poc/test_silicon
 *   ./poc/test_silicon
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_region.h"
#include "dekker_compress.h"
#include "dekker_silicon.h"

#include <stdio.h>

#define CHECK_SI(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

static bool test_m6_temporal_phases(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_NORMAL }
    };
    DkRegion r;
    CHECK_SI(dk_region_init(&r, 128u, specs, 2u, true));
    CHECK_SI(r.phase_state == (uint32_t)DK_PHASE_ACTIVE);

    DkId id0 = dk_region_try_spawn(&r);
    CHECK_SI(id0 != DK_ID_NONE);
    uint32_t s0 = dk_id_slot(id0);
    ((uint32_t *)dk_region_col_ptr(&r, 0u))[s0] = 0xDEADBEEFu;
    ((uint64_t *)dk_region_col_ptr(&r, 1u))[s0] = UINT64_C(0x1122334455667788);

    CHECK_SI(dk_region_phase_freeze(&r));
    CHECK_SI(r.phase_state == (uint32_t)DK_PHASE_FROZEN);
    CHECK_SI(r.frozen_col_mask == 3ULL);
    /* Idempotent freeze while already frozen */
    CHECK_SI(dk_region_phase_freeze(&r));
    /* Data remains readable while frozen */
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&r, 0u))[s0] == 0xDEADBEEFu);
    CHECK_SI(((const uint64_t *)dk_region_col_ptr(&r, 1u))[s0] == UINT64_C(0x1122334455667788));
    /* Frame reset rejected while frozen */
    CHECK_SI(!dk_region_frame_reset(&r));

    dk_region_phase_reclaim(&r);
    CHECK_SI(r.phase_state == (uint32_t)DK_PHASE_RECLAIMED);
    CHECK_SI(r.vm_base == NULL);
    /* Freeze rejected after reclaim */
    CHECK_SI(!dk_region_phase_freeze(&r));
    /* Reclaim is idempotent */
    dk_region_phase_reclaim(&r);
    CHECK_SI(r.phase_state == (uint32_t)DK_PHASE_RECLAIMED);

    printf("  [PASS] M6 temporal-phase transitions (Active -> Frozen -> Reclaimed)\n");
    return true;
}

static bool test_m7_mpk_and_mte(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint32_t), DK_COL_MPK },
        { sizeof(uint32_t), DK_COL_MPK }
    };
    DkRegion r;
    CHECK_SI(dk_region_init(&r, 128u, specs, 2u, true));
    (void)dk_mpk_supported();

    DkId id0 = dk_region_try_spawn(&r);
    CHECK_SI(id0 != DK_ID_NONE);
    uint32_t s0 = dk_id_slot(id0);
    ((uint32_t *)dk_region_col_ptr(&r, 0u))[s0] = 10u;
    ((uint32_t *)dk_region_col_ptr(&r, 1u))[s0] = 20u;

    CHECK_SI(dk_mpk_protect_region(&r));
    CHECK_SI(r.frozen_col_mask == 3ULL);

    /* Out-of-bounds column write mask rejected */
    DkMpkScope bad = dk_mpk_scope_enter(&r, UINT64_C(1) << 2);
    CHECK_SI(!bad.active);

    /* Enter MPK write scope for column 0 only */
    DkMpkScope sc = dk_mpk_scope_enter(&r, UINT64_C(1) << 0);
    CHECK_SI(sc.active);
    CHECK_SI((r.frozen_col_mask & (UINT64_C(1) << 0)) == 0ULL);
    CHECK_SI((r.frozen_col_mask & (UINT64_C(1) << 1)) != 0ULL);
    ((uint32_t *)dk_region_col_ptr(&r, 0u))[s0] = 42u;
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&r, 1u))[s0] == 20u);

    dk_mpk_scope_exit(&sc);
    CHECK_SI(!sc.active);
    CHECK_SI(r.frozen_col_mask == 3ULL);
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&r, 0u))[s0] == 42u);

    CHECK_SI(dk_mpk_unprotect_region(&r));
    CHECK_SI(r.frozen_col_mask == 0ULL && r.mpk_key_plus1 == 0u);

    /* Nested DkMpkScope exact WriteMask attenuation */
    const DkColSpec specs3[3] = {
        { sizeof(uint32_t), DK_COL_MPK },
        { sizeof(uint32_t), DK_COL_MPK },
        { sizeof(uint32_t), DK_COL_MPK }
    };
    DkRegion r3;
    CHECK_SI(dk_region_init(&r3, 64u, specs3, 3u, true));
    CHECK_SI(dk_mpk_protect_region(&r3));
    CHECK_SI(r3.frozen_col_mask == 7ULL);

    DkMpkScope outer = dk_mpk_scope_enter(&r3, 3ULL); /* cols 0 & 1 writable */
    CHECK_SI(outer.active && r3.frozen_col_mask == 4ULL);
    ((uint32_t *)dk_region_col_ptr(&r3, 0u))[0] = 11u;
    ((uint32_t *)dk_region_col_ptr(&r3, 1u))[0] = 22u;

    /* Inner scope attenuates to col 0 only -> must freeze col 1! */
    DkMpkScope inner = dk_mpk_scope_enter(&r3, 1ULL);
    CHECK_SI(inner.active && r3.frozen_col_mask == 6ULL);
    ((uint32_t *)dk_region_col_ptr(&r3, 0u))[0] = 33u;
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&r3, 1u))[0] == 22u);

    dk_mpk_scope_exit(&inner);
    CHECK_SI(!inner.active && r3.frozen_col_mask == 4ULL);
    ((uint32_t *)dk_region_col_ptr(&r3, 1u))[0] = 44u;

    dk_mpk_scope_exit(&outer);
    CHECK_SI(!outer.active && r3.frozen_col_mask == 7ULL);
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&r3, 0u))[0] == 33u);
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&r3, 1u))[0] == 44u);
    CHECK_SI(dk_mpk_unprotect_region(&r3));
    dk_region_free(&r3);

    /* MTE deterministic 4-bit slot tagging */
    r.mte_tag_seed = 0x5A3C91E7u;
    for (uint32_t s = 0u; s < 64u; s++) {
        uint8_t tag = dk_mte_tag_slot(r.mte_tag_seed, s);
        CHECK_SI(tag >= 1u && tag <= 15u);
        CHECK_SI(dk_mte_verify_slot(&r, s, tag));
        uint8_t wrong = (tag == 15u) ? 1u : (uint8_t)(tag + 1u);
        CHECK_SI(!dk_mte_verify_slot(&r, s, wrong));
    }
    CHECK_SI(!dk_mte_verify_slot(&r, 0u, 0u));
    CHECK_SI(!dk_mte_verify_slot(&r, 0u, 16u));
    CHECK_SI(!dk_mte_verify_slot(&r, r.capacity, dk_mte_tag_slot(r.mte_tag_seed, 0u)));

    dk_region_free(&r);
    printf("  [PASS] M7 MPK/PKU column scope isolation & deterministic 4-bit MTE tagging\n");
    return true;
}

static bool test_m8_overlay_binding(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_NORMAL }
    };
    DkRegion r;
    DkScratchOverlay ov;
    CHECK_SI(dk_region_init(&r, 128u, specs, 2u, true));
    size_t need = r.cols[0].bank_committed_bytes;
    CHECK_SI(dk_overlay_init(&ov, need * 2u));

    uint32_t *orig_c0 = (uint32_t *)dk_region_col_ptr(&r, 0u);
    orig_c0[0] = 111u;
    orig_c0[7] = 777u;

    uint8_t *slice = (uint8_t *)dk_overlay_alloc_aligned(&ov, need, DK_COL_ALIGN);
    CHECK_SI(slice != NULL);

    /* Undersized overlay rejected */
    DkOverlayBackup bak = { 0 };
    CHECK_SI(!dk_region_overlay_bind(&r, 0u, slice, need - 1u, &bak));
    CHECK_SI(!bak.active && r.overlaid_col_mask == 0ULL);

    /* Valid bind redirects col 0 writes into scratch overlay */
    CHECK_SI(dk_region_overlay_bind(&r, 0u, slice, need, &bak));
    CHECK_SI(bak.active && r.overlaid_col_mask == 1ULL);
    CHECK_SI(dk_region_col_ptr(&r, 0u) == (void *)slice);

    /* Double-bind on same column rejected */
    DkOverlayBackup dup = { 0 };
    CHECK_SI(!dk_region_overlay_bind(&r, 0u, slice, need, &dup));

    uint32_t *ov_c0 = (uint32_t *)dk_region_col_ptr(&r, 0u);
    ov_c0[0] = 999u;
    ov_c0[7] = 888u;
    /* Original bank untouched */
    CHECK_SI(orig_c0[0] == 111u && orig_c0[7] == 777u);

    dk_region_overlay_unbind(&r, &bak);
    CHECK_SI(!bak.active && r.overlaid_col_mask == 0ULL);
    CHECK_SI(dk_region_col_ptr(&r, 0u) == (void *)orig_c0);
    CHECK_SI(((uint32_t *)dk_region_col_ptr(&r, 0u))[0] == 111u);
    CHECK_SI(((uint32_t *)dk_region_col_ptr(&r, 0u))[7] == 777u);

    /* Double-free safety: free region while overlaid, then free scratch overlay */
    CHECK_SI(dk_region_overlay_bind(&r, 0u, slice, need, &bak));
    dk_region_free(&r);
    CHECK_SI(r.vm_base == NULL);
    dk_overlay_free(&ov);
    CHECK_SI(ov.vm_base == NULL);

    /* Reject TMR column overlay bind */
    const DkColSpec tmr_specs[1] = { { sizeof(uint32_t), DK_COL_TMR } };
    DkRegion rt;
    CHECK_SI(dk_region_init(&rt, 64u, tmr_specs, 1u, true));
    CHECK_SI(dk_overlay_init(&ov, rt.cols[0].bank_committed_bytes));
    uint8_t *tslice = (uint8_t *)dk_overlay_alloc_aligned(&ov, rt.cols[0].bank_committed_bytes, DK_COL_ALIGN);
    CHECK_SI(tslice != NULL);
    CHECK_SI(!dk_region_overlay_bind(&rt, 0u, tslice, rt.cols[0].bank_committed_bytes, &bak));
    dk_region_free(&rt);
    dk_overlay_free(&ov);

    /* Lazy-commit + overlay bind + spawn + grow reject + post-unbind read/write safety */
    const DkColSpec lazy_specs[2] = {
        { sizeof(uint32_t), DK_COL_PIN_L2 },
        { sizeof(uint32_t), DK_COL_NORMAL }
    };
    DkRegion rl;
    CHECK_SI(dk_region_init_resizable(&rl, 64u, 512u, lazy_specs, 2u, false, false, false));
    CHECK_SI(rl.committed_slots == 0u && rl.cols[0].bank_committed_bytes == 0u);
    CHECK_SI(dk_overlay_init(&ov, 131072u));
    size_t ov_bytes = 65536u;
    uint8_t *lslice = (uint8_t *)dk_overlay_alloc_aligned(&ov, ov_bytes, DK_COL_ALIGN);
    CHECK_SI(lslice != NULL);
    memset(lslice, 0xCC, ov_bytes);
    CHECK_SI(dk_region_overlay_bind(&rl, 0u, lslice, ov_bytes, &bak));
    /* Overlay bind zeroes buffer and resets color_offset temporarily */
    CHECK_SI(((uint32_t *)dk_region_col_ptr(&rl, 0u))[0] == 0u && rl.cols[0].color_offset == 0u);
    for (uint32_t i = 0u; i < 64u; i++) {
        DkId id = dk_region_try_spawn(&rl);
        CHECK_SI(id != DK_ID_NONE);
        ((uint32_t *)dk_region_col_ptr(&rl, 0u))[i] = 500u + i;
        ((uint32_t *)dk_region_col_ptr(&rl, 1u))[i] = 900u + i;
    }
    /* Resizable growth rejected while an overlay is bound */
    CHECK_SI(dk_region_try_spawn(&rl) == DK_ID_NONE);
    /* Unbind restores original colored bank and commits it up to committed_slots! */
    dk_region_overlay_unbind(&rl, &bak);
    CHECK_SI(rl.overlaid_col_mask == 0ULL && rl.cols[0].bank_committed_bytes > 0u);
    CHECK_SI(rl.cols[0].color_offset == dk_col_color_offset(0u, 3u, dk_os_page_size()));
    /* Post-unbind reads & writes to original bank succeed without PROT_NONE fault */
    uint32_t *post_c0 = (uint32_t *)dk_region_col_ptr(&rl, 0u);
    for (uint32_t i = 0u; i < 64u; i++) {
        CHECK_SI(post_c0[i] == 0u);
        post_c0[i] = 1234u + i;
    }
    CHECK_SI(post_c0[63] == 1297u);
    /* Now growth succeeds after unbind */
    CHECK_SI(dk_region_try_spawn(&rl) != DK_ID_NONE && rl.capacity > 64u);
    dk_region_free(&rl);
    dk_overlay_free(&ov);

    printf("  [PASS] M8 whole-pipeline physical page overlay bind/unbind, lazy-commit & safety\n");
    return true;
}

static bool test_m9_bitpacked_compact_and_packed_bits(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint8_t),  DK_COL_BITPACKED }
    };
    DkRegion r;
    CHECK_SI(dk_region_init(&r, 128u, specs, 2u, true));

    DkId ids[96];
    uint32_t *vals = (uint32_t *)dk_region_col_ptr(&r, 0u);
    uint64_t *bits = (uint64_t *)dk_region_col_ptr(&r, 1u);
    for (uint32_t i = 0u; i < 96u; i++) {
        ids[i] = dk_region_try_spawn(&r);
        CHECK_SI(ids[i] != DK_ID_NONE);
        uint32_t s = dk_id_slot(ids[i]);
        vals[s] = 1000u + i;
        dk_bitcol_set(bits, s, (i % 3u) == 0u);
    }
    /* Punch holes in every odd slot */
    for (uint32_t i = 1u; i < 96u; i += 2u) {
        CHECK_SI(dk_region_destroy(&r, ids[i]));
    }
    CHECK_SI(r.live_count == 48u);

    uint32_t remap[128];
    CHECK_SI(dk_region_compact(&r, NULL, 0u, remap, 128u));
    CHECK_SI(r.live_count == 48u);
    for (uint32_t k = 0u; k < 48u; k++) {
        uint32_t orig_i = k * 2u;
        CHECK_SI(vals[k] == 1000u + orig_i);
        CHECK_SI(dk_bitcol_get(bits, k) == ((orig_i % 3u) == 0u));
    }
    /* Trailing bits past live_count cleared */
    for (uint32_t k = 48u; k < 96u; k++) {
        CHECK_SI(!dk_bitcol_get(bits, k));
    }
    dk_region_free(&r);

    /* [PackedBits(7)] compaction integrity + trailing zeroing */
    const DkColSpec pb7_specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint8_t),  DK_COL_PACKED_BITS_W(7u) }
    };
    DkRegion p7r;
    CHECK_SI(dk_region_init(&p7r, 128u, pb7_specs, 2u, true));
    uint32_t *p7_vals  = (uint32_t *)dk_region_col_ptr(&p7r, 0u);
    uint64_t *p7_words = (uint64_t *)dk_region_col_ptr(&p7r, 1u);
    for (uint32_t i = 0u; i < 96u; i++) {
        ids[i] = dk_region_try_spawn(&p7r);
        CHECK_SI(ids[i] != DK_ID_NONE);
        uint32_t s = dk_id_slot(ids[i]);
        p7_vals[s] = 2000u + i;
        dk_packed_bits_set_u64(p7_words, s, 7u, (uint64_t)((i * 11u + 5u) & 0x7Fu));
    }
    for (uint32_t i = 0u; i < 96u; i += 3u) {
        CHECK_SI(dk_region_destroy(&p7r, ids[i]));
    }
    CHECK_SI(p7r.live_count == 64u);
    CHECK_SI(dk_region_compact(&p7r, NULL, 0u, remap, 128u));
    CHECK_SI(p7r.live_count == 64u);
    uint32_t k_idx = 0u;
    for (uint32_t i = 0u; i < 96u; i++) {
        if ((i % 3u) == 0u) continue;
        CHECK_SI(p7_vals[k_idx] == 2000u + i);
        CHECK_SI(dk_packed_bits_get_u64(p7_words, k_idx, 7u) ==
                 (uint64_t)((i * 11u + 5u) & 0x7Fu));
        k_idx++;
    }
    for (uint32_t k = 64u; k < 96u; k++) {
        CHECK_SI(dk_packed_bits_get_u64(p7_words, k, 7u) == 0ULL);
    }
    dk_region_free(&p7r);

    /* DK_COL_COMPRESSED 64-slot block sizing (no 64x blowup) & compact rejection */
    const DkColSpec comp_specs[1] = { { sizeof(DkForBlock64), DK_COL_COMPRESSED } };
    DkRegion cr;
    CHECK_SI(dk_region_init(&cr, 4096u, comp_specs, 1u, true));
    size_t expected_comp_bytes = dk_align_up((4096u / 64u) * sizeof(DkForBlock64), cr.granularity);
    CHECK_SI(cr.cols[0].bank_reserved_bytes == expected_comp_bytes);
    CHECK_SI(cr.cols[0].bank_reserved_bytes < (size_t)4096u * sizeof(DkForBlock64) / 8u);
    CHECK_SI(dk_region_try_spawn(&cr) != DK_ID_NONE);
    uint32_t big_remap[4096];
    CHECK_SI(!dk_region_compact(&cr, NULL, 0u, big_remap, 4096u));
    dk_region_free(&cr);

    /* VM-backed [PackedBits(W)] for W = 1, 7, 13, 64 */
    const DkColSpec pb_specs[1] = { { sizeof(uint64_t), DK_COL_NORMAL } };
    DkRegion pr;
    CHECK_SI(dk_region_init(&pr, 256u, pb_specs, 1u, true));
    uint64_t *pb_words = (uint64_t *)dk_region_col_ptr(&pr, 0u);
    const uint32_t widths[4] = { 1u, 7u, 13u, 64u };
    for (uint32_t wi = 0u; wi < 4u; wi++) {
        uint32_t w = widths[wi];
        memset(pb_words, 0, 256u * sizeof(uint64_t));
        uint64_t mask = (w == 64u) ? ~UINT64_C(0) : ((UINT64_C(1) << w) - UINT64_C(1));
        for (uint32_t s = 0u; s < 128u; s++) {
            uint64_t v = (s == 127u && w == 64u)
                ? UINT64_MAX
                : (((uint64_t)s * 1315423911ULL + 17ULL) & mask);
            dk_packed_bits_set_u64(pb_words, s, w, v);
        }
        for (uint32_t s = 0u; s < 128u; s++) {
            uint64_t exp = (s == 127u && w == 64u)
                ? UINT64_MAX
                : (((uint64_t)s * 1315423911ULL + 17ULL) & mask);
            CHECK_SI(dk_packed_bits_get_u64(pb_words, s, w) == exp);
        }
    }
    dk_region_free(&pr);

    /* AoSoA-16 helpers */
    CHECK_SI(DK_AOSOA16_TILE(17u) == 1u && DK_AOSOA16_LANE(17u) == 1u);
    CHECK_SI(dk_aosoa16_tile_count(65u) == 5u);

    printf("  [PASS] M9 bit-packed compaction, compressed reject, [PackedBits(1/7/13/64)] & AoSoA-16\n");
    return true;
}

static bool test_m10_persistent_commit_and_shared(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_TMR }
    };
    const uint64_t schema_hash = UINT64_C(0x51C1C040A1B2C3D4);
    bool ok = false;
    DkRegion a = { 0 };
    DkRegion b = { 0 };
    bool created_a = false, created_b = false;

#ifdef _WIN32
    char dir[MAX_PATH], path[MAX_PATH];
    if (!GetTempPathA(MAX_PATH, dir) || !GetTempFileNameA(dir, "dks", 0, path)) return false;
#else
    char path[] = "/tmp/dekker-shared-XXXXXX";
    int fd = mkstemp(path);
    if (fd < 0) return false;
    close(fd);
#endif

#define CHECK_SH(cond) do { if (!(cond)) { \
    fprintf(stderr, "FAIL: M10 check at line %d: %s\n", __LINE__, #cond); \
    goto cleanup; \
} } while (0)

    CHECK_SH(dk_region_open_shared(&a, path, 128u, specs, 2u, schema_hash, &created_a));
    CHECK_SH(created_a && a.is_shared_mem && !a.is_persistent);

    DkId id0 = dk_region_try_spawn(&a);
    DkId id1 = dk_region_try_spawn(&a);
    CHECK_SH(id0 != DK_ID_NONE && id1 != DK_ID_NONE);
    ((uint32_t *)dk_region_col_ptr(&a, 0u))[0] = 0x12345678u;
    ((uint32_t *)dk_region_col_ptr(&a, 0u))[1] = 0x9ABCDEF0u;
    for (uint32_t bank = 0u; bank < 3u; bank++) {
        ((uint64_t *)dk_region_tmr_bank(&a, 1u, bank))[0] = UINT64_C(0xCAFEBABE00000001);
    }
    CHECK_SH(dk_region_persist_commit(&a));

    /* Schema mismatch rejected */
    CHECK_SH(!dk_region_open_shared(&b, path, 128u, specs, 2u, schema_hash ^ 1ULL, &created_b));

    /* Open second simultaneous shared view to the same backing file */
    CHECK_SH(dk_region_open_shared(&b, path, 128u, specs, 2u, schema_hash, &created_b));
    CHECK_SH(!created_b && b.is_shared_mem && b.live_count == 2u);
    CHECK_SH(((uint32_t *)dk_region_col_ptr(&b, 0u))[0] == 0x12345678u);
    CHECK_SH(((uint32_t *)dk_region_col_ptr(&b, 0u))[1] == 0x9ABCDEF0u);
    CHECK_SH(((uint64_t *)dk_region_tmr_bank(&b, 1u, 2u))[0] == UINT64_C(0xCAFEBABE00000001));

    /* Write through b -> visible immediately through a */
    ((uint32_t *)dk_region_col_ptr(&b, 0u))[1] = 0xCAFE1234u;
    CHECK_SH(((uint32_t *)dk_region_col_ptr(&a, 0u))[1] == 0xCAFE1234u);

    /* Close persistent rejects shared; close shared succeeds */
    CHECK_SH(!dk_region_close_persistent(&b));
    CHECK_SH(dk_region_close_shared(&b));
    CHECK_SH(dk_region_close_shared(&a));
    ok = true;
    printf("  [PASS] M10 atomic persistent commit & portable file-backed shared memory\n");
cleanup:
    if (b.vm_base) (void)dk_region_close_shared(&b);
    if (a.vm_base) (void)dk_region_close_shared(&a);
    (void)remove(path);
#undef CHECK_SH
    return ok;
}

static bool test_m16_compressed_col(void) {
    DkCompressedCol col_for, col_delta;
    CHECK_SI(!dk_compcol_init(&col_for, 0u, false));
    CHECK_SI(dk_compcol_init(&col_for, 128u, false));
    CHECK_SI(dk_compcol_init(&col_delta, 128u, true));

    uint64_t blk_in[DK_FOR_BLOCK_ELEMS], blk_out[DK_FOR_BLOCK_ELEMS];
    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        blk_in[i] = 500000ULL + (uint64_t)((i * 5u) & 15u);
    }
    CHECK_SI(dk_compcol_encode_block(&col_for, 0u, blk_in));
    CHECK_SI(dk_compcol_decode_block(&col_for, 0u, blk_out));
    CHECK_SI(memcmp(blk_in, blk_out, sizeof(blk_in)) == 0);
    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        CHECK_SI(dk_compcol_get_u64(&col_for, i) == blk_in[i]);
    }

    /* Random-access mutation via dk_compcol_set_u64 */
    CHECK_SI(dk_compcol_set_u64(&col_for, 17u, 500099ULL));
    CHECK_SI(dk_compcol_get_u64(&col_for, 17u) == 500099ULL);
    CHECK_SI(dk_compcol_get_u64(&col_for, 16u) == blk_in[16]);

    /* Monotonic timestamp delta block */
    uint64_t ts = 1766620800000000ULL;
    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        blk_in[i] = ts;
        ts += 10ULL + (uint64_t)(i & 7u);
    }
    CHECK_SI(dk_compcol_encode_block(&col_delta, 1u, blk_in));
    CHECK_SI(col_delta.blocks[1].mode == (uint8_t)DK_FOR_DELTA);
    CHECK_SI(dk_compcol_compressed_bytes(&col_delta) < 128u * sizeof(uint64_t));
    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        CHECK_SI(dk_compcol_get_u64(&col_delta, 64u + i) == blk_in[i]);
    }

    /* Out-of-bounds guards */
    CHECK_SI(!dk_compcol_set_u64(&col_for, 128u, 1ULL));
    CHECK_SI(dk_compcol_get_u64(&col_for, 128u) == 0ULL);

    dk_compcol_free(&col_delta);
    dk_compcol_free(&col_for);
    printf("  [PASS] M16 zero-malloc VM-backed DkCompressedCol (FoR + Delta + random set/get)\n");
    return true;
}

static bool test_m20_prime_cache_coloring(void) {
    DkColSpec specs[16];
    for (uint32_t c = 0u; c < 16u; c++) {
        specs[c].elem_size = sizeof(uint64_t);
        specs[c].flags = (c & 1u) ? DK_COL_TCM : DK_COL_PIN_L2;
    }
    DkRegion r;
    CHECK_SI(dk_region_init(&r, 1024u, specs, 16u, true));
    CHECK_SI(r.cache_color_stride == 3u * (uint32_t)DK_COL_ALIGN);

    size_t page = dk_os_page_size();
    size_t seen[16];
    for (uint32_t c = 0u; c < 16u; c++) {
        uintptr_t alloc_base = (uintptr_t)r.cols[c].bank_alloc_base[0];
        uintptr_t data_base  = (uintptr_t)r.cols[c].banks[0];
        size_t coff          = r.cols[c].color_offset;
        CHECK_SI((alloc_base % page) == 0u);
        CHECK_SI((data_base % DK_COL_ALIGN) == 0u);
        CHECK_SI(data_base == alloc_base + coff);
        CHECK_SI(coff < page);
        if (page >= 4096u) {
            CHECK_SI(coff == (((size_t)c * 3u + 1u) & 63u) * DK_COL_ALIGN);
        }
        seen[c] = coff;
        for (uint32_t j = 0u; j < c; j++) {
            CHECK_SI(seen[j] != coff);
        }
        /* Verify entire column capacity is writable without touching guard page */
        uint64_t *col_data = (uint64_t *)dk_region_col_ptr(&r, c);
        col_data[0]    = UINT64_C(0xA000) + c;
        col_data[1023] = UINT64_C(0xB000) + c;
    }
    /* Verify freeze/unfreeze succeeds on colored columns (uses page-aligned bank_alloc_base) */
    CHECK_SI(dk_region_freeze_all(&r));
    for (uint32_t c = 0u; c < 16u; c++) {
        const uint64_t *col_data = (const uint64_t *)dk_region_col_ptr(&r, c);
        CHECK_SI(col_data[0] == UINT64_C(0xA000) + c);
        CHECK_SI(col_data[1023] == UINT64_C(0xB000) + c);
        CHECK_SI(dk_region_unfreeze_col(&r, c));
    }

    dk_region_free(&r);

    /* Custom [CacheColor(5)] stride verification */
    DkColSpec cc5_specs[8];
    for (uint32_t c = 0u; c < 8u; c++) {
        cc5_specs[c].elem_size = sizeof(uint64_t);
        cc5_specs[c].flags = DK_COL_COLOR_STRIDE(5u);
    }
    DkRegion r5;
    CHECK_SI(dk_region_init(&r5, 256u, cc5_specs, 8u, true));
    CHECK_SI(r5.cache_color_stride == 5u * (uint32_t)DK_COL_ALIGN);
    size_t lines_per_page = page / DK_COL_ALIGN;
    for (uint32_t c = 0u; c < 8u; c++) {
        size_t expected_off = (((size_t)c * 5u + 1u) % lines_per_page) * DK_COL_ALIGN;
        CHECK_SI(r5.cols[c].color_offset == expected_off);
        CHECK_SI((uintptr_t)r5.cols[c].banks[0] ==
                 (uintptr_t)r5.cols[c].bank_alloc_base[0] + expected_off);
    }
    dk_region_free(&r5);

    printf("  [PASS] M20 prime cache-set coloring (default + custom [CacheColor(5)] stride)\n");
    return true;
}

static bool test_m21_cold_advise(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_COLD }
    };
    DkRegion r;
    CHECK_SI(dk_region_init(&r, 128u, specs, 2u, true));
    uint64_t *cold = (uint64_t *)dk_region_col_ptr(&r, 1u);
    for (uint32_t i = 0u; i < 128u; i++) {
        cold[i] = UINT64_C(0xF00DCAFE00000000) + i;
    }
    CHECK_SI(dk_region_advise_cold(&r, 1u));
    CHECK_SI(!dk_region_advise_cold(&r, 2u));
    /* Live data MUST be preserved after MADV_COLD */
    for (uint32_t i = 0u; i < 128u; i++) {
        CHECK_SI(cold[i] == UINT64_C(0xF00DCAFE00000000) + i);
    }
    dk_region_free(&r);
    printf("  [PASS] M21 cold-column demand advise (live data preserved)\n");
    return true;
}

static bool test_m22_shared_cap(void) {
    const DkColSpec specs[3] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint32_t), DK_COL_NORMAL }
    };
    DkRegion src, view, sub_view;
    CHECK_SI(dk_region_init(&src, 64u, specs, 3u, true));
    ((uint32_t *)dk_region_col_ptr(&src, 0u))[0] = 100u;
    ((uint32_t *)dk_region_col_ptr(&src, 1u))[0] = 200u;
    ((uint32_t *)dk_region_col_ptr(&src, 2u))[0] = 300u;

    /* Grant: read cols {0, 1}, write col {0}, deny col {2} */
    DkSharedCapGrant grant;
    CHECK_SI(dk_shared_cap_export(&src, 0x3ULL, 0x1ULL, &grant));
    CHECK_SI(grant.valid);

    /* Tampered schema hash rejected */
    DkSharedCapGrant tampered = grant;
    tampered.schema_hash ^= 1ULL;
    CHECK_SI(!dk_shared_cap_attach(&view, &tampered));

    CHECK_SI(dk_shared_cap_attach(&view, &grant));
    CHECK_SI(view.is_shared_cap);
    CHECK_SI(dk_shared_cap_can_read(&view, 0u) && dk_shared_cap_can_write(&view, 0u));
    CHECK_SI(dk_shared_cap_can_read(&view, 1u) && !dk_shared_cap_can_write(&view, 1u));
    CHECK_SI(!dk_shared_cap_can_read(&view, 2u) && !dk_shared_cap_can_write(&view, 2u));
    CHECK_SI(view.cols[2].banks[0] == NULL);

    /* Mutate col 0 via view; read col 1 via view */
    ((uint32_t *)dk_region_col_ptr(&view, 0u))[0] = 555u;
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&view, 1u))[0] == 200u);
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&src, 0u))[0] == 555u);

    /* Attenuation enforcement: cannot escalate write to col 1 or read to col 2 */
    DkSharedCapGrant bad_grant, sub_grant;
    CHECK_SI(!dk_shared_cap_export(&view, 0x3ULL, 0x2ULL, &bad_grant));
    CHECK_SI(!dk_shared_cap_export(&view, 0x7ULL, 0x1ULL, &bad_grant));
    CHECK_SI(dk_shared_cap_export(&view, 0x1ULL, 0x1ULL, &sub_grant));
    CHECK_SI(dk_shared_cap_attach(&sub_view, &sub_grant));
    CHECK_SI(dk_shared_cap_can_read(&sub_view, 0u) && dk_shared_cap_can_write(&sub_view, 0u));
    CHECK_SI(!dk_shared_cap_can_read(&sub_view, 1u));
    dk_shared_cap_detach(&sub_view);

    /* Detach view: must NOT free src, and restores src column permissions */
    dk_shared_cap_detach(&view);
    CHECK_SI(view.vm_base == NULL && src.vm_base != NULL);
    ((uint32_t *)dk_region_col_ptr(&src, 1u))[0] = 222u;
    ((uint32_t *)dk_region_col_ptr(&src, 2u))[0] = 333u;
    CHECK_SI(((uint32_t *)dk_region_col_ptr(&src, 1u))[0] == 222u);
    CHECK_SI(((uint32_t *)dk_region_col_ptr(&src, 2u))[0] == 333u);

    /* Frozen src column preservation across attach -> detach / dk_region_free */
    CHECK_SI(dk_region_freeze_col(&src, 1u));
    CHECK_SI(src.frozen_col_mask == (UINT64_C(1) << 1));
    /* Exporting write on frozen col 1 MUST fail */
    CHECK_SI(!dk_shared_cap_export(&src, 0x3ULL, 0x2ULL, &bad_grant));
    /* Export denying col 1 (PROT_NONE during view), allowing col 0 RW */
    DkSharedCapGrant frozen_grant;
    CHECK_SI(dk_shared_cap_export(&src, 0x1ULL, 0x1ULL, &frozen_grant));
    CHECK_SI(dk_shared_cap_attach(&view, &frozen_grant));
    CHECK_SI(view.cap_orig_frozen_mask == (UINT64_C(1) << 1));
    /* Detach via dk_region_free restores col 1 to PROT_READ (not RW, not PROT_NONE) */
    dk_region_free(&view);
    CHECK_SI(view.vm_base == NULL && src.vm_base != NULL);
    /* Col 1 is readable again (no PROT_NONE left stranded!) */
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&src, 1u))[0] == 222u);
#ifdef _WIN32
    {
        MEMORY_BASIC_INFORMATION mbi;
        CHECK_SI(VirtualQuery(dk_col_vm_base(&src.cols[1], 0u), &mbi, sizeof(mbi)) != 0);
        CHECK_SI(mbi.Protect == PAGE_READONLY);
    }
#endif
    /* Col 2 (was unfrozen on src) is writable again */
    ((uint32_t *)dk_region_col_ptr(&src, 2u))[0] = 444u;
    CHECK_SI(((const uint32_t *)dk_region_col_ptr(&src, 2u))[0] == 444u);

    dk_region_free(&src);
    printf("  [PASS] M22 [SharedCap] export/attach/attenuation/detach & frozen src preservation\n");
    return true;
}

static bool test_m23_layout_variants(void) {
    const DkColSpec specs[2] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_TMR }
    };

    /* Linear deterministic layouts match exactly */
    DkRegion la, lb;
    CHECK_SI(dk_region_init_linear_layout(&la, 64u, 256u, specs, 2u, true, false, true,
                                          DK_REGION_DETERMINISTIC));
    CHECK_SI(dk_region_init_linear_layout(&lb, 64u, 256u, specs, 2u, true, false, true,
                                          DK_REGION_DETERMINISTIC));
    CHECK_SI((la.cols[0].banks[0] - la.vm_base) == (lb.cols[0].banks[0] - lb.vm_base));
    CHECK_SI((la.cols[1].banks[2] - la.vm_base) == (lb.cols[1].banks[2] - lb.vm_base));
    dk_region_free(&lb);

    /* Linear hardened layout randomizes offsets while preserving >= granularity guard gaps */
    bool lin_diff = false;
    for (uint32_t t = 0u; t < 6u; t++) {
        DkRegion lh;
        CHECK_SI(dk_region_init_linear_layout(&lh, 64u, 256u, specs, 2u, true, true, false,
                                              DK_REGION_HARDENED));
        if ((lh.cols[0].banks[0] - lh.vm_base) != (la.cols[0].banks[0] - la.vm_base) ||
            (lh.cols[1].banks[0] - lh.vm_base) != (la.cols[1].banks[0] - la.vm_base)) {
            lin_diff = true;
        }
        CHECK_SI((lh.cols[0].banks[0] - lh.vm_base) >= (ptrdiff_t)lh.granularity);
        dk_region_free(&lh);
    }
    CHECK_SI(lin_diff);
    dk_region_free(&la);

    /* Resizable epoch hardened layout grows smoothly past initial_capacity */
    DkRegion ra, rb;
    CHECK_SI(dk_region_init_resizable_layout(&ra, 64u, 512u, specs, 2u, false, false, false,
                                             DK_REGION_DETERMINISTIC));
    bool res_diff = false;
    for (uint32_t t = 0u; t < 6u; t++) {
        CHECK_SI(dk_region_init_resizable_layout(&rb, 64u, 512u, specs, 2u, false, false, false,
                                                 DK_REGION_HARDENED));
        if ((rb.cols[0].banks[0] - rb.vm_base) != (ra.cols[0].banks[0] - ra.vm_base)) {
            res_diff = true;
        }
        if (t == 0u) {
            for (uint32_t i = 0u; i < 192u; i++) {
                DkId id = dk_region_try_spawn(&rb);
                CHECK_SI(id != DK_ID_NONE);
                ((uint32_t *)dk_region_col_ptr(&rb, 0u))[dk_id_slot(id)] = i + 1u;
            }
            CHECK_SI(rb.capacity >= 192u && rb.live_count == 192u);
        }
        dk_region_free(&rb);
    }
    CHECK_SI(res_diff);
    dk_region_free(&ra);

    printf("  [PASS] M23 linear & resizable deterministic/hardened guard-gap layout variants\n");
    return true;
}

static bool test_u1_streaming_stores_and_u7_numa(void) {
    const DkColSpec specs[4] = {
        { sizeof(uint32_t), DK_COL_NORMAL },
        { sizeof(uint64_t), DK_COL_NORMAL },
        { sizeof(float),    DK_COL_NORMAL },
        { sizeof(double),   DK_COL_NORMAL }
    };
    DkRegion r;
    CHECK_SI(dk_region_init(&r, 256u, specs, 4u, true));

    /* U7: Hugepages hint & NUMA first-touch over disjoint word ranges */
    CHECK_SI(dk_region_advise_hugepages(&r));
    CHECK_SI(r.is_huge_pages);
    dk_region_touch_numa_range(&r, 0u, 2u);
    dk_region_touch_numa_range(&r, 2u, 4u);
    dk_region_touch_numa_range(&r, 4u, 4u); /* empty range no-op */
    dk_region_touch_numa_range(&r, 100u, 200u); /* out-of-range safe no-op */

    /* U1: Non-temporal streaming stores + fence */
    uint32_t *c_u32 = (uint32_t *)dk_region_col_ptr(&r, 0u);
    uint64_t *c_u64 = (uint64_t *)dk_region_col_ptr(&r, 1u);
    float    *c_f32 = (float    *)dk_region_col_ptr(&r, 2u);
    double   *c_f64 = (double   *)dk_region_col_ptr(&r, 3u);

    for (uint32_t i = 0u; i < 64u; i++) {
        dk_stream_store_u32(&c_u32[i], 0xA0000000u + i);
        dk_stream_store_u64(&c_u64[i], (i == 63u) ? UINT64_MAX : (UINT64_C(0x1020304050607000) + i));
        dk_stream_store_f32(&c_f32[i], -12.5f + (float)i * 0.25f);
        dk_stream_store_f64(&c_f64[i], 3.141592653589793 * (double)(i + 1u));
    }
    dk_stream_fence();

    for (uint32_t i = 0u; i < 64u; i++) {
        CHECK_SI(c_u32[i] == 0xA0000000u + i);
        CHECK_SI(c_u64[i] == ((i == 63u) ? UINT64_MAX : (UINT64_C(0x1020304050607000) + i)));
        float ef32 = -12.5f + (float)i * 0.25f;
        double ef64 = 3.141592653589793 * (double)(i + 1u);
        CHECK_SI(memcmp(&c_f32[i], &ef32, sizeof(ef32)) == 0);
        CHECK_SI(memcmp(&c_f64[i], &ef64, sizeof(ef64)) == 0);
    }

    /* NUMA first-touch after data write preserves all existing data */
    dk_region_touch_numa_range(&r, 0u, 4u);
    CHECK_SI(c_u32[0] == 0xA0000000u && c_u64[63] == UINT64_MAX);

    dk_region_free(&r);
    printf("  [PASS] U1 non-temporal streaming stores/fence & U7 NUMA first-touch/hugepages\n");
    return true;
}

int main(void) {
    printf("=== Dekker P2.7 Silicon & Layout Runtime Verification ===\n");
    if (!test_m6_temporal_phases()) return 1;
    if (!test_m7_mpk_and_mte()) return 1;
    if (!test_m8_overlay_binding()) return 1;
    if (!test_m9_bitpacked_compact_and_packed_bits()) return 1;
    if (!test_m10_persistent_commit_and_shared()) return 1;
    if (!test_m16_compressed_col()) return 1;
    if (!test_m20_prime_cache_coloring()) return 1;
    if (!test_m21_cold_advise()) return 1;
    if (!test_m22_shared_cap()) return 1;
    if (!test_m23_layout_variants()) return 1;
    if (!test_u1_streaming_stores_and_u7_numa()) return 1;
    return 0;
}
