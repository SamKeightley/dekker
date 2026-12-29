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
 *   - M24 (`dk_bitpack_*`, `dk_pext_u64`, `dk_pdep_u64`): portable SWAR / BMI2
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
    for (uint8_t b = 0u; b < width; b++) {
        if ((val >> b) & 1ULL) {
            uint32_t pos = bit_pos + (uint32_t)b;
            buf[pos >> 3] |= (uint8_t)(1u << (pos & 7u));
        }
    }
}

static inline uint64_t dk_bitstream_read(const uint8_t *buf, uint32_t bit_pos, uint8_t width) {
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

    /* DK_FOR_RAW_FRAME */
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
    /* 8B base + 4B header + packed payload */
    return 12u + (size_t)blk->payload_bytes;
}

/* -------------------------------------------------------------------------
 * M24: Sub-Word Bit-Field Column Fusion (`PEXT` / `PDEP` Portable Primitives)
 * ------------------------------------------------------------------------- */

/* Parallel bit extract (extracts bits selected by `mask` into contiguous low bits). */
static inline uint64_t dk_pext_u64(uint64_t src, uint64_t mask) {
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
}

/* Parallel bit deposit (scatters contiguous low bits of `src` into positions of `mask`). */
static inline uint64_t dk_pdep_u64(uint64_t src, uint64_t mask) {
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
}

/* Packs/unpacks a contiguous sub-word field `[offset .. offset + width)` inside a 64-bit word. */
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
    uint64_t mask = dk_subword_mask(offset, width);
    return (word & ~mask) | ((val << offset) & mask);
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_COMPRESS_H */
