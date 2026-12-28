/*
 * test_compress.c — Verification Suite for `poc/dekker_compress.h` (M16 & M24)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_compress.c -o poc/test_compress
 *   ./poc/test_compress
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_compress.h"

#include <stdio.h>

#define CHECK_CMP(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

static bool test_m16_for_and_delta(void) {
    uint64_t in[DK_FOR_BLOCK_ELEMS], out[DK_FOR_BLOCK_ELEMS];
    DkForBlock64 blk;

    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) in[i] = 0x123456789ABCDEF0ULL;
    dk_for64_encode(in, &blk);
    CHECK_CMP(blk.bit_width == 0u && blk.payload_bytes == 0u);
    dk_for64_decode(&blk, out);
    CHECK_CMP(memcmp(in, out, sizeof(in)) == 0);

    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) in[i] = 100000ULL + (uint64_t)((i * 7u) & 31u);
    dk_for64_encode(in, &blk);
    CHECK_CMP(blk.bit_width == 5u && dk_for64_compressed_bytes(&blk) == 52u);
    dk_for64_decode(&blk, out);
    CHECK_CMP(memcmp(in, out, sizeof(in)) == 0);

    uint64_t ts = 1766620800000000ULL;
    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        in[i] = ts;
        ts += 1ULL + (uint64_t)(i % 15u);
    }
    dk_for64_encode_delta(in, &blk);
    CHECK_CMP(blk.mode == DK_FOR_DELTA && blk.bit_width == 4u);
    CHECK_CMP(dk_for64_compressed_bytes(&blk) <= 44u);
    dk_for64_decode(&blk, out);
    CHECK_CMP(memcmp(in, out, sizeof(in)) == 0);

    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        in[i] = (i == 0u) ? 0ULL : (i == 63u ? UINT64_MAX : (uint64_t)i * 0x0101010101010101ULL);
    }
    dk_for64_encode(in, &blk);
    CHECK_CMP(blk.bit_width == 64u);
    dk_for64_decode(&blk, out);
    CHECK_CMP(memcmp(in, out, sizeof(in)) == 0);

    in[0] = 500ULL;
    for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) in[i] = 500ULL - (uint64_t)i;
    dk_for64_encode_delta(in, &blk);
    CHECK_CMP(blk.mode == DK_FOR_RAW_FRAME && blk.bit_width == 6u);
    dk_for64_decode(&blk, out);
    CHECK_CMP(memcmp(in, out, sizeof(in)) == 0);

    printf("  [PASS] M16 64-element FoR & Delta columnar compression (0/4/5/6/64-bit round-trips)\n");
    return true;
}

static bool test_m24_pext_pdep_and_subword(void) {
    uint64_t mask = 0x0F00F00F00FF00AAULL;
    uint64_t val  = 0xCAFEBABE12345678ULL;
    uint64_t ext  = dk_pext_u64(val, mask);
    uint64_t dep  = dk_pdep_u64(ext, mask);
    CHECK_CMP(dep == (val & mask));

    uint64_t packed = 0ULL;
    packed = dk_subword_set(packed, 0u,  4u,  0xBu);
    packed = dk_subword_set(packed, 4u,  12u, 2047u);
    packed = dk_subword_set(packed, 16u, 16u, 0xBEEFu);
    packed = dk_subword_set(packed, 32u, 32u, 0xDEAD1234u);

    CHECK_CMP(dk_subword_get(packed, 0u,  4u)  == 0xBu);
    CHECK_CMP(dk_subword_get(packed, 4u,  12u) == 2047u);
    CHECK_CMP(dk_subword_get(packed, 16u, 16u) == 0xBEEFu);
    CHECK_CMP(dk_subword_get(packed, 32u, 32u) == 0xDEAD1234u);

    printf("  [PASS] M24 PEXT/PDEP and sub-word column fusion\n");
    return true;
}

static bool test_negative_bounds_and_shift_guards(void) {
    uint64_t out[DK_FOR_BLOCK_ELEMS];
    uint64_t zeros[DK_FOR_BLOCK_ELEMS];
    memset(zeros, 0, sizeof(zeros));

    DkForBlock64 bad;
    memset(&bad, 0xFF, sizeof(bad));
    bad.base = 0x1234ULL;

    /* Invalid bit_width = 65 and 255 in both RAW_FRAME and DELTA modes */
    const uint8_t bad_widths[2] = { 65u, 255u };
    const uint8_t modes[2] = { (uint8_t)DK_FOR_RAW_FRAME, (uint8_t)DK_FOR_DELTA };
    for (uint32_t m = 0u; m < 2u; m++) {
        for (uint32_t w = 0u; w < 2u; w++) {
            bad.mode = modes[m];
            bad.bit_width = bad_widths[w];
            memset(out, 0xA5, sizeof(out));
            dk_for64_decode(&bad, out);
            CHECK_CMP(memcmp(out, zeros, sizeof(out)) == 0);
        }
    }

    /* NULL pointer safety on dk_for64_decode and dk_bitstream_read */
    memset(out, 0xA5, sizeof(out));
    dk_for64_decode(NULL, out);
    CHECK_CMP(memcmp(out, zeros, sizeof(out)) == 0);
    dk_for64_decode(&bad, NULL);

    uint8_t buf[16];
    memset(buf, 0xFF, sizeof(buf));
    CHECK_CMP(dk_bitstream_read(buf, 0u, 65u) == 0ULL);
    CHECK_CMP(dk_bitstream_read(buf, 0u, 255u) == 0ULL);
    CHECK_CMP(dk_bitstream_read(buf, 0u, 0u) == 0ULL);
    CHECK_CMP(dk_bitstream_read(NULL, 0u, 8u) == 0ULL);

    /* Shift-UB guards on dk_subword_set for offset >= 64 and width == 0 */
    const uint64_t sentinel = 0xCAFEBABE12345678ULL;
    CHECK_CMP(dk_subword_set(sentinel, 64u, 8u, 0xFFULL) == sentinel);
    CHECK_CMP(dk_subword_set(sentinel, 128u, 16u, 0xFFFFULL) == sentinel);
    CHECK_CMP(dk_subword_set(sentinel, 0u, 0u, 0xFFULL) == sentinel);
    CHECK_CMP(dk_subword_set(sentinel, 64u, 0u, 0xFFULL) == sentinel);

    printf("  [PASS] Negative bounds & shift-UB guards (bit_width=65/255, offset=64/128, width=0)\n");
    return true;
}

static bool test_m9_aosoa16_and_packed_bits(void) {
    CHECK_CMP(DK_AOSOA16_TILE(0u) == 0u && DK_AOSOA16_LANE(0u) == 0u);
    CHECK_CMP(DK_AOSOA16_TILE(15u) == 0u && DK_AOSOA16_LANE(15u) == 15u);
    CHECK_CMP(DK_AOSOA16_TILE(16u) == 1u && DK_AOSOA16_LANE(16u) == 0u);
    CHECK_CMP(DK_AOSOA16_TILE(35u) == 2u && DK_AOSOA16_LANE(35u) == 3u);
    CHECK_CMP(dk_aosoa16_tile_count(0u) == 0u);
    CHECK_CMP(dk_aosoa16_tile_count(1u) == 1u);
    CHECK_CMP(dk_aosoa16_tile_count(16u) == 1u);
    CHECK_CMP(dk_aosoa16_tile_count(17u) == 2u);
    CHECK_CMP(dk_aosoa16_tile_count(UINT32_MAX) == 268435456u);

    const uint32_t widths[] = { 1u, 5u, 7u, 13u, 31u, 63u, 64u };
    uint64_t words[256];
    for (size_t wi = 0u; wi < sizeof(widths) / sizeof(widths[0]); wi++) {
        uint32_t w = widths[wi];
        uint32_t slots = 128u;
        uint64_t needed = dk_packed_bits_words(slots, w);
        CHECK_CMP(needed > 0ULL && needed <= 256ULL);
        memset(words, 0, sizeof(words));
        uint64_t mask = (w == 64u) ? ~UINT64_C(0) : ((UINT64_C(1) << w) - UINT64_C(1));
        for (uint32_t s = 0u; s < slots; s++) {
            uint64_t v = ((uint64_t)(s + 1u) * UINT64_C(0x9E3779B97F4A7C15)) & mask;
            dk_packed_bits_set_u64(words, s, w, v);
        }
        for (uint32_t s = 0u; s < slots; s++) {
            uint64_t expected = ((uint64_t)(s + 1u) * UINT64_C(0x9E3779B97F4A7C15)) & mask;
            uint64_t got = dk_packed_bits_get_u64(words, s, w);
            CHECK_CMP(got == expected);
        }
    }

    /* Invalid widths & NULL guards */
    CHECK_CMP(dk_packed_bits_words(0u, 8u) == 0ULL);
    CHECK_CMP(dk_packed_bits_words(64u, 0u) == 0ULL);
    CHECK_CMP(dk_packed_bits_words(64u, 65u) == 0ULL);
    CHECK_CMP(dk_packed_bits_get_u64(NULL, 0u, 8u) == 0ULL);
    CHECK_CMP(dk_packed_bits_get_u64(words, 0u, 0u) == 0ULL);
    CHECK_CMP(dk_packed_bits_get_u64(words, 0u, 65u) == 0ULL);
    dk_packed_bits_set_u64(NULL, 0u, 8u, 1ULL);
    dk_packed_bits_set_u64(words, 0u, 0u, 1ULL);
    dk_packed_bits_set_u64(words, 0u, 65u, 1ULL);

    printf("  [PASS] M9 AoSoA-16 tile helpers & arbitrary-width [PackedBits(1..64)] bitstream\n");
    return true;
}

int main(void) {
    printf("=== Dekker M16/M24 Compression & Sub-Word Fusion Verification ===\n");
    if (!test_m16_for_and_delta()) return 1;
    if (!test_m24_pext_pdep_and_subword()) return 1;
    if (!test_negative_bounds_and_shift_guards()) return 1;
    if (!test_m9_aosoa16_and_packed_bits()) return 1;
    return 0;
}
