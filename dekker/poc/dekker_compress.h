/*
 * dekker_compress.h — M16 In-RAM Columnar Delta/Frame-of-Reference `[Compressed]`
 * Blocks & M24 Sub-Word Bit-Packed Column Fusion (`P2.7`, `#32`)
 *
 * SPDX-License-Identifier: MIT
 *
 * Zero-`malloc`, fixed-block (64-element) SIMD-friendly columnar compression:
 *   - M16 (`DkForBlock64`): encodes 64 `uint64_t` values (or monotonically
 *     increasing delta streams like timestamps/IDs) using Frame-of-Reference
 *     (`base` + minimal `bit_width` in `0..=64` packed payload bytes),
 *     achieving 4x–16x RAM/L2 compression and branchless 64-element decoding.
 *   - M24 (`dk_subword_*`, `dk_pext_u64`, `dk_pdep_u64`): portable SWAR
 *     sub-word bit-extract/deposit and multi-field packed column helpers fusing
 *     multiple small fields (e.g., 4-bit tag + 12-bit health + 16-bit flags)
 *     into a single 32-bit or 64-bit SoA column word.
 */

#ifndef DEKKER_COMPRESS_H
#define DEKKER_COMPRESS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#if defined(__BMI2__) && (defined(__x86_64__) || defined(_M_X64))
#include <immintrin.h>
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * M16: 64-Element Frame-of-Reference (FoR) & Delta Block Compression
 * ------------------------------------------------------------------------- */

#define DK_FOR_BLOCK_ELEMS 64u
#define DK_FOR_MAX_PAYLOAD_BYTES (DK_FOR_BLOCK_ELEMS * sizeof(uint64_t))

typedef enum DkForMode {
    DK_FOR_RAW_FRAME = 0u, /* Stores `val[i] - base` in `bit_width` bits */
    DK_FOR_DELTA     = 1u  /* Stores `val[0] = base`, then deltas `val[i] - val[i-1]` */
} DkForMode;

typedef struct DkForBlock64 {
    uint64_t base;
    uint8_t  bit_width;  /* 0..=64 bits per residual */
    uint8_t  mode;       /* DkForMode */
    uint16_t payload_bytes;
    uint8_t  payload[DK_FOR_MAX_PAYLOAD_BYTES];
} DkForBlock64;

static inline uint8_t dk_bits_required_u64(uint64_t v) {
    if (v == 0ULL) return 0u;
#if defined(__GNUC__) || defined(__clang__)
    return (uint8_t)(64u - (uint32_t)__builtin_clzll(v));
#else
    uint8_t bits = 0u;
    while (v != 0ULL) {
        v >>= 1;
        bits++;
    }
    return bits;
#endif
}

static inline void dk_bitstream_write(uint8_t *buf, uint32_t bit_pos, uint8_t width, uint64_t val) {
    if (!buf || width == 0u || width > 64u) return;
    for (uint8_t b = 0u; b < width; b++) {
        if ((val >> b) & 1ULL) {
            uint32_t pos = bit_pos + (uint32_t)b;
            buf[pos >> 3] |= (uint8_t)(1u << (pos & 7u));
        }
    }
}

static inline uint64_t dk_bitstream_read(const uint8_t *buf, uint32_t bit_pos, uint8_t width) {
    if (!buf || width == 0u || width > 64u) return 0ULL;
    uint64_t out = 0ULL;
    for (uint8_t b = 0u; b < width; b++) {
        uint32_t pos = bit_pos + (uint32_t)b;
        uint64_t bit = (uint64_t)((buf[pos >> 3] >> (pos & 7u)) & 1u);
        out |= bit << b;
    }
    return out;
}

/* Compresses 64 arbitrary `uint64_t` values using Frame-of-Reference (`min` base). */
static inline void dk_for64_encode(const uint64_t in[DK_FOR_BLOCK_ELEMS], DkForBlock64 *out) {
    memset(out, 0, sizeof(*out));
    uint64_t lo = in[0];
    uint64_t hi = in[0];
    for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) {
        if (in[i] < lo) lo = in[i];
        if (in[i] > hi) hi = in[i];
    }
    uint64_t span = hi - lo;
    uint8_t bw = dk_bits_required_u64(span);
    out->base = lo;
    out->bit_width = bw;
    out->mode = (uint8_t)DK_FOR_RAW_FRAME;
    out->payload_bytes = (uint16_t)(((uint32_t)bw * DK_FOR_BLOCK_ELEMS + 7u) / 8u);
    if (bw == 0u) return;
    if (bw == 64u) {
        for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
            uint64_t d = in[i] - lo;
            memcpy(out->payload + (size_t)i * 8u, &d, 8u);
        }
        return;
    }
    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        dk_bitstream_write(out->payload, i * (uint32_t)bw, bw, in[i] - lo);
    }
}

/* Compresses 64 non-decreasing `uint64_t` values (timestamps, sorted IDs) using
 * delta encoding; falls back to Frame-of-Reference if input is not monotonic. */
static inline void dk_for64_encode_delta(const uint64_t in[DK_FOR_BLOCK_ELEMS], DkForBlock64 *out) {
    uint64_t max_delta = 0ULL;
    for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) {
        if (in[i] < in[i - 1u]) {
            dk_for64_encode(in, out);
            return;
        }
        uint64_t d = in[i] - in[i - 1u];
        if (d > max_delta) max_delta = d;
    }
    memset(out, 0, sizeof(*out));
    uint8_t bw = dk_bits_required_u64(max_delta);
    out->base = in[0];
    out->bit_width = bw;
    out->mode = (uint8_t)DK_FOR_DELTA;
    out->payload_bytes = (uint16_t)(((uint32_t)bw * (DK_FOR_BLOCK_ELEMS - 1u) + 7u) / 8u);
    if (bw == 0u) return;
    if (bw == 64u) {
        for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) {
            uint64_t d = in[i] - in[i - 1u];
            memcpy(out->payload + (size_t)(i - 1u) * 8u, &d, 8u);
        }
        return;
    }
    for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) {
        dk_bitstream_write(out->payload, (i - 1u) * (uint32_t)bw, bw, in[i] - in[i - 1u]);
    }
}

/* Decodes a 64-element compressed block back into `out[64]`. */
static inline void dk_for64_decode(const DkForBlock64 *blk, uint64_t out[DK_FOR_BLOCK_ELEMS]) {
    if (!out) return;
    if (!blk || blk->bit_width > 64u) {
        memset(out, 0, DK_FOR_BLOCK_ELEMS * sizeof(uint64_t));
        return;
    }
    uint8_t bw = blk->bit_width;
    if (blk->mode == (uint8_t)DK_FOR_DELTA) {
        out[0] = blk->base;
        if (bw == 0u) {
            for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) out[i] = blk->base;
            return;
        }
        if (bw == 64u) {
            for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) {
                uint64_t d = 0ULL;
                memcpy(&d, blk->payload + (size_t)(i - 1u) * 8u, 8u);
                out[i] = out[i - 1u] + d;
            }
            return;
        }
        for (uint32_t i = 1u; i < DK_FOR_BLOCK_ELEMS; i++) {
            uint64_t d = dk_bitstream_read(blk->payload, (i - 1u) * (uint32_t)bw, bw);
            out[i] = out[i - 1u] + d;
        }
        return;
    }

    if (bw == 0u) {
        for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) out[i] = blk->base;
        return;
    }
    if (bw == 64u) {
        for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
            uint64_t d = 0ULL;
            memcpy(&d, blk->payload + (size_t)i * 8u, 8u);
            out[i] = blk->base + d;
        }
        return;
    }
    for (uint32_t i = 0u; i < DK_FOR_BLOCK_ELEMS; i++) {
        out[i] = blk->base + dk_bitstream_read(blk->payload, i * (uint32_t)bw, bw);
    }
}

static inline size_t dk_for64_compressed_bytes(const DkForBlock64 *blk) {
    return 12u + (size_t)blk->payload_bytes;
}

/* -------------------------------------------------------------------------
 * M16: Zero-`malloc` VM-Backed Compressed Column (`DkCompressedCol`)
 * ------------------------------------------------------------------------- */

#ifdef DEKKER_REGION_H

typedef struct DkCompressedCol {
    uint8_t      *vm_base;
    size_t        vm_bytes;
    DkForBlock64 *blocks;
    uint32_t      capacity;
    uint32_t      block_count;
    bool          prefer_delta;
} DkCompressedCol;

static inline bool dk_compcol_init(DkCompressedCol *col, uint32_t capacity, bool prefer_delta) {
    if (!col) return false;
    memset(col, 0, sizeof(*col));
    if (capacity == 0u || capacity > DK_MAX_SLOTS) return false;
    uint32_t cap = (uint32_t)dk_align_up((size_t)capacity, DK_FOR_BLOCK_ELEMS);
    if (cap > DK_MAX_SLOTS) return false;
    uint32_t n_blocks = cap / DK_FOR_BLOCK_ELEMS;
    size_t gran = dk_os_page_granularity();
    size_t nb = (size_t)n_blocks;
    if (nb > (SIZE_MAX - (gran - 1u)) / sizeof(DkForBlock64)) return false;
    size_t data_bytes = dk_align_up(nb * sizeof(DkForBlock64), gran);
    if (data_bytes > SIZE_MAX - 2u * gran) return false;
    size_t total_bytes = gran + data_bytes + gran;
    uint8_t *base = (uint8_t *)dk_vm_reserve(total_bytes);
    if (!base) return false;
    if (!dk_vm_commit(base + gran, data_bytes)) {
        dk_vm_release(base, total_bytes);
        return false;
    }
    col->vm_base      = base;
    col->vm_bytes     = total_bytes;
    col->blocks       = (DkForBlock64 *)(void *)(base + gran);
    col->capacity     = cap;
    col->block_count  = n_blocks;
    col->prefer_delta = prefer_delta;
    return true;
}

static inline void dk_compcol_free(DkCompressedCol *col) {
    if (!col) return;
    if (col->vm_base) {
        dk_vm_release(col->vm_base, col->vm_bytes);
    }
    memset(col, 0, sizeof(*col));
}

static inline bool dk_compcol_encode_block(
    DkCompressedCol *col,
    uint32_t block_idx,
    const uint64_t in[DK_FOR_BLOCK_ELEMS]
) {
    if (!col || !col->blocks || !in || block_idx >= col->block_count) return false;
    if (col->prefer_delta) {
        dk_for64_encode_delta(in, &col->blocks[block_idx]);
    } else {
        dk_for64_encode(in, &col->blocks[block_idx]);
    }
    return true;
}

static inline bool dk_compcol_decode_block(
    const DkCompressedCol *col,
    uint32_t block_idx,
    uint64_t out[DK_FOR_BLOCK_ELEMS]
) {
    if (!col || !col->blocks || !out || block_idx >= col->block_count) return false;
    dk_for64_decode(&col->blocks[block_idx], out);
    return true;
}

static inline uint64_t dk_compcol_get_u64(const DkCompressedCol *col, uint32_t slot) {
    if (!col || !col->blocks || slot >= col->capacity) return 0ULL;
    uint32_t blk_idx = slot / DK_FOR_BLOCK_ELEMS;
    uint32_t lane    = slot & (DK_FOR_BLOCK_ELEMS - 1u);
    const DkForBlock64 *blk = &col->blocks[blk_idx];
    if (blk->bit_width > 64u) return 0ULL;
    if (blk->mode == (uint8_t)DK_FOR_RAW_FRAME) {
        if (blk->bit_width == 0u) return blk->base;
        if (blk->bit_width == 64u) {
            uint64_t d = 0ULL;
            memcpy(&d, blk->payload + (size_t)lane * 8u, 8u);
            return blk->base + d;
        }
        return blk->base + dk_bitstream_read(blk->payload, lane * (uint32_t)blk->bit_width,
                                             blk->bit_width);
    }
    uint64_t tmp[DK_FOR_BLOCK_ELEMS];
    dk_for64_decode(blk, tmp);
    return tmp[lane];
}

static inline bool dk_compcol_set_u64(DkCompressedCol *col, uint32_t slot, uint64_t val) {
    if (!col || !col->blocks || slot >= col->capacity) return false;
    uint32_t blk_idx = slot / DK_FOR_BLOCK_ELEMS;
    uint32_t lane    = slot & (DK_FOR_BLOCK_ELEMS - 1u);
    uint64_t tmp[DK_FOR_BLOCK_ELEMS];
    dk_for64_decode(&col->blocks[blk_idx], tmp);
    tmp[lane] = val;
    return dk_compcol_encode_block(col, blk_idx, tmp);
}

static inline size_t dk_compcol_compressed_bytes(const DkCompressedCol *col) {
    if (!col || !col->blocks) return 0u;
    size_t total = 0u;
    for (uint32_t i = 0u; i < col->block_count; i++) {
        total += dk_for64_compressed_bytes(&col->blocks[i]);
    }
    return total;
}

#endif /* DEKKER_REGION_H */

/* -------------------------------------------------------------------------
 * M9: AoSoA-16 Tile Helpers & Arbitrary-Width `[PackedBits(W)]` (1..=64)
 * ------------------------------------------------------------------------- */

#define DK_AOSOA16_WIDTH      16u
#define DK_AOSOA16_TILE(slot) ((uint32_t)(slot) >> 4)
#define DK_AOSOA16_LANE(slot) ((uint32_t)(slot) & 15u)

static inline uint32_t dk_aosoa16_tile_count(uint32_t cap) {
    return (cap / DK_AOSOA16_WIDTH) + ((cap % DK_AOSOA16_WIDTH) != 0u ? 1u : 0u);
}

static inline uint64_t dk_packed_bits_words(uint32_t cap, uint32_t width) {
    if (cap == 0u || width == 0u || width > 64u) return 0ULL;
    uint64_t total_bits = (uint64_t)cap * (uint64_t)width;
    return (total_bits / 64ULL) + ((total_bits % 64ULL) != 0ULL ? 1ULL : 0ULL);
}

static inline uint64_t dk_packed_bits_get_u64(
    const uint64_t *words,
    uint32_t slot,
    uint32_t width
) {
    if (!words || width == 0u || width > 64u) return 0ULL;
    if (width == 64u) return words[slot];
    uint64_t bit_pos  = (uint64_t)slot * (uint64_t)width;
    size_t   word_idx = (size_t)(bit_pos >> 6);
    uint32_t bit_off  = (uint32_t)(bit_pos & 63ULL);
    uint64_t mask     = (UINT64_C(1) << width) - UINT64_C(1);
    uint64_t lo       = words[word_idx] >> bit_off;
    if (bit_off + width <= 64u) {
        return lo & mask;
    }
    uint32_t lo_bits = 64u - bit_off;
    uint64_t hi      = words[word_idx + 1u] << lo_bits;
    return (lo | hi) & mask;
}

static inline void dk_packed_bits_set_u64(
    uint64_t *words,
    uint32_t slot,
    uint32_t width,
    uint64_t val
) {
    if (!words || width == 0u || width > 64u) return;
    if (width == 64u) {
        words[slot] = val;
        return;
    }
    uint64_t bit_pos  = (uint64_t)slot * (uint64_t)width;
    size_t   word_idx = (size_t)(bit_pos >> 6);
    uint32_t bit_off  = (uint32_t)(bit_pos & 63ULL);
    uint64_t mask     = (UINT64_C(1) << width) - UINT64_C(1);
    uint64_t v        = val & mask;
    if (bit_off + width <= 64u) {
        words[word_idx] = (words[word_idx] & ~(mask << bit_off)) | (v << bit_off);
        return;
    }
    uint32_t lo_bits = 64u - bit_off;
    uint32_t hi_bits = width - lo_bits;
    uint64_t lo_mask = ((UINT64_C(1) << lo_bits) - UINT64_C(1)) << bit_off;
    uint64_t hi_mask = (UINT64_C(1) << hi_bits) - UINT64_C(1);
    words[word_idx]      = (words[word_idx] & ~lo_mask) | (v << bit_off);
    words[word_idx + 1u] = (words[word_idx + 1u] & ~hi_mask) | (v >> lo_bits);
}

/* -------------------------------------------------------------------------
 * M24: Sub-Word Bit-Field Column Fusion (`PEXT` / `PDEP` BMI2 + SWAR)
 * ------------------------------------------------------------------------- */

static inline uint64_t dk_pext_u64(uint64_t src, uint64_t mask) {
#if defined(__BMI2__) && (defined(__x86_64__) || defined(_M_X64))
    return (uint64_t)_pext_u64((unsigned long long)src, (unsigned long long)mask);
#else
    uint64_t res = 0ULL;
    uint64_t out_bit = 1ULL;
    while (mask != 0ULL) {
        uint64_t lsb = mask & (uint64_t)(0ULL - mask);
        if (src & lsb) {
            res |= out_bit;
        }
        mask ^= lsb;
        out_bit <<= 1;
    }
    return res;
#endif
}

static inline uint64_t dk_pdep_u64(uint64_t src, uint64_t mask) {
#if defined(__BMI2__) && (defined(__x86_64__) || defined(_M_X64))
    return (uint64_t)_pdep_u64((unsigned long long)src, (unsigned long long)mask);
#else
    uint64_t res = 0ULL;
    uint64_t in_bit = 1ULL;
    while (mask != 0ULL) {
        uint64_t lsb = mask & (uint64_t)(0ULL - mask);
        if (src & in_bit) {
            res |= lsb;
        }
        mask ^= lsb;
        in_bit <<= 1;
    }
    return res;
#endif
}

static inline uint64_t dk_subword_mask(uint32_t offset, uint32_t width) {
    if (width == 0u || offset >= 64u) return 0ULL;
    if (width >= 64u) return ~0ULL << offset;
    return ((1ULL << width) - 1ULL) << offset;
}

static inline uint64_t dk_subword_get(uint64_t word, uint32_t offset, uint32_t width) {
    if (width == 0u || offset >= 64u) return 0ULL;
    uint64_t shifted = word >> offset;
    if (width >= 64u) return shifted;
    return shifted & ((1ULL << width) - 1ULL);
}

static inline uint64_t dk_subword_set(uint64_t word, uint32_t offset, uint32_t width, uint64_t val) {
    if (offset >= 64u || width == 0u) {
        return word;
    }
    uint64_t mask = dk_subword_mask(offset, width);
    return (word & ~mask) | ((val << offset) & mask);
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_COMPRESS_H */
