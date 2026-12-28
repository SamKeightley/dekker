/*
 * dekker_region.h — Dekker v0.1 Virtual-Memory Guard-Paged Memory Region Runtime (PoC)
 *
 * SPDX-License-Identifier: MIT
 *
 * Implements Dekker Spec v0.1.2 Section 4 (The Memory Region Model):
 *   - Contiguous virtual reservation with permanent 64 KiB PROT_NONE / PAGE_NOACCESS
 *     guard gaps isolating metadata and every SoA column (and every TMR bank).
 *   - Lazy physical page commitment in OS page-granularity chunks (zero copy on growth).
 *   - 32-bit packed Id<P> handles: 22-bit slot index (up to 4,194,304 slots) +
 *     10-bit generation epoch (epoch 0 reserved as DK_ID_NONE null niche).
 *   - 2-Level Summary Mask + Liveness Bitset for O(1) TZCNT/CTZ compacting allocation.
 *   - Dual-path iteration: 1-cycle zero-word skip, unmasked SIMD dense 64-slot fast path,
 *     and hardware TZCNT+BLSR sparse iteration.
 *   - [Tmr] Triple Modular Redundancy columns: 3 spatially separated, guard-paged banks
 *     with branchless 3-cycle bitwise majority voting and deterministic SEU scrubbing.
 *
 * Also serves as the Tier-2 C23 runtime header linked by the Stage 0 (dekker0) compiler.
 */

#ifndef DEKKER_REGION_H
#define DEKKER_REGION_H

#if !defined(_WIN32)
#ifndef _DEFAULT_SOURCE
#define _DEFAULT_SOURCE
#endif
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE
#endif
#endif

#if defined(_WIN32) && !defined(_CRT_SECURE_NO_WARNINGS)
#define _CRT_SECURE_NO_WARNINGS
#endif

#include <setjmp.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#if defined(__SSE2__) || defined(_M_X64)
#include <emmintrin.h>
#endif
#if !defined(_WIN32) && (defined(__x86_64__) || defined(__i386__))
#include <immintrin.h>
#endif

#ifdef __cplusplus
#include <atomic>
#define DK_ALIGNAS(n) alignas(n)
#define DK_RESTRICT __restrict
#define DK_TLS thread_local
#define DK_STATIC_ALIGNAS(n) alignas(n) static
#elif defined(_WIN32)
#define DK_ALIGNAS(n) __declspec(align(n))
#define DK_RESTRICT __restrict
#define DK_TLS __declspec(thread)
#define DK_STATIC_ALIGNAS(n) __declspec(align(n)) static
#else
#include <stdatomic.h>
#define DK_ALIGNAS(n) _Alignas(n)
#define DK_RESTRICT restrict
#define DK_TLS _Thread_local
#define DK_STATIC_ALIGNAS(n) static _Alignas(n)
#endif

#if !defined(__STDC_VERSION__) || (__STDC_VERSION__ < 202311L)
#include <assert.h>
#include <stdbool.h>
#include <stdalign.h>
#endif

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <intrin.h>
#else
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#include <pthread.h>
#if defined(__linux__) && (!defined(__GLIBC__) || defined(__USE_MISC))
#include <errno.h>
#include <linux/futex.h>
#include <sys/syscall.h>
#endif
#if !defined(MAP_ANONYMOUS) && defined(MAP_ANON)
#define MAP_ANONYMOUS MAP_ANON
#endif
#endif

#if defined(__linux__) && defined(__x86_64__) && \
    (defined(_GNU_SOURCE) || defined(_DEFAULT_SOURCE) || defined(__USE_MISC)) && \
    defined(SYS_pkey_alloc) && defined(SYS_pkey_mprotect) && defined(SYS_pkey_free) && \
    (defined(__GNUC__) || defined(__clang__))
#define DK_HAVE_LINUX_MPK 1

static inline uint32_t dk_x86_rdpkru(void) {
    uint32_t eax = 0u;
    uint32_t edx = 0u;
    uint32_t ecx = 0u;
    __asm__ __volatile__(".byte 0x0f, 0x01, 0xee" : "=a"(eax), "=d"(edx) : "c"(ecx));
    (void)edx;
    return eax;
}

static inline void dk_x86_wrpkru(uint32_t pkru) {
    uint32_t ecx = 0u;
    uint32_t edx = 0u;
    __asm__ __volatile__(".byte 0x0f, 0x01, 0xef" : : "a"(pkru), "c"(ecx), "d"(edx) : "memory");
}
#else
#define DK_HAVE_LINUX_MPK 0
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * Constants & 32-bit Handle Layout (Spec Section 4.3)
 * ------------------------------------------------------------------------- */

#define DK_SLOT_BITS       22u
#define DK_EPOCH_BITS      10u
#define DK_MAX_SLOTS       (1u << DK_SLOT_BITS)          /* 4,194,304 slots */
#define DK_MONOTONIC_MAX_SLOTS (UINT32_MAX - 1u)         /* Full 32-bit epoch-free slots */
#define DK_SLOT_MASK       (DK_MAX_SLOTS - 1u)           /* 0x003FFFFFu */
#define DK_EPOCH_MASK      ((1u << DK_EPOCH_BITS) - 1u)  /* 0x3FFu */
#define DK_ID_NONE         ((DkId)0u)

#define DK_MAX_COLUMNS     64u
#define DK_MIN_GUARD_GAP   ((size_t)65536u)              /* >= 64 KiB guard gap */
#define DK_COL_ALIGN       ((size_t)64u)                 /* 64-byte cache-line / AVX-512 */

typedef uint32_t DkId;

static inline DkId dk_id_pack(uint32_t slot, uint16_t epoch) {
    return (DkId)(((uint32_t)(epoch & DK_EPOCH_MASK) << DK_SLOT_BITS) | (slot & DK_SLOT_MASK));
}

static inline uint32_t dk_id_slot(DkId id) {
    return (uint32_t)(id & DK_SLOT_MASK);
}

static inline uint16_t dk_id_epoch(DkId id) {
    return (uint16_t)((id >> DK_SLOT_BITS) & DK_EPOCH_MASK);
}

static inline DkId dk_id_pack_monotonic(uint32_t slot) {
    return (DkId)(slot + 1u);
}

static inline uint32_t dk_id_slot_monotonic(DkId id) {
    if (id == DK_ID_NONE) abort();
    return (uint32_t)(id - 1u);
}

/* -------------------------------------------------------------------------
 * Hardware Bit-Scanning Intrinsics (TZCNT / RBIT+CLZ / _BitScanForward64)
 * ------------------------------------------------------------------------- */

static inline uint32_t dk_ctz64(uint64_t x) {
#if defined(_MSC_VER) && defined(_M_X64)
    unsigned long idx = 0;
    _BitScanForward64(&idx, x);
    return (uint32_t)idx;
#elif defined(__GNUC__) || defined(__clang__)
    return (uint32_t)__builtin_ctzll(x);
#else
    uint32_t n = 0;
    while ((x & 1ULL) == 0ULL) {
        x >>= 1;
        n++;
    }
    return n;
#endif
}

static inline size_t dk_align_up(size_t val, size_t align) {
    return (val + align - 1u) & ~(align - 1u);
}

/* Copy has memcpy semantics. Fill counts are numbers of elements, not bytes.
 * Destinations may be unaligned; streaming stores are fenced before return. */
static inline void dk_stream_copy(void *dst, const void *src, size_t bytes) {
#if defined(__SSE2__) || defined(_M_X64)
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    bool streamed = false;
    while (bytes && ((uintptr_t)d & 15u)) {
        *d++ = *s++;
        --bytes;
    }
    while (bytes >= 16u) {
        __m128i v = _mm_loadu_si128((const __m128i *)(const void *)s);
        _mm_stream_si128((__m128i *)(void *)d, v);
        d += 16u;
        s += 16u;
        bytes -= 16u;
        streamed = true;
    }
    if (streamed) _mm_sfence();
    if (bytes) memcpy(d, s, bytes);
#else
    if (bytes) memcpy(dst, src, bytes);
#endif
}

static inline void dk_stream_fill_u32(void *dst, uint32_t value, size_t count) {
    uint8_t *d = (uint8_t *)dst;
#if defined(__SSE2__) || defined(_M_X64)
    if (((uintptr_t)d & 15u) == 0u && count >= 4u) {
        __m128i v;
        uint32_t values[4] = {value, value, value, value};
        memcpy(&v, values, sizeof(v));
        do {
            _mm_stream_si128((__m128i *)(void *)d, v);
            d += 16u;
            count -= 4u;
        } while (count >= 4u);
        _mm_sfence();
    }
#endif
    while (count--) {
        memcpy(d, &value, sizeof(value));
        d += sizeof(value);
    }
}

static inline void dk_stream_fill_u64(void *dst, uint64_t value, size_t count) {
    uint8_t *d = (uint8_t *)dst;
#if defined(__SSE2__) || defined(_M_X64)
    if (((uintptr_t)d & 15u) == 0u && count >= 2u) {
        __m128i v;
        uint64_t values[2] = {value, value};
        memcpy(&v, values, sizeof(v));
        do {
            _mm_stream_si128((__m128i *)(void *)d, v);
            d += 16u;
            count -= 2u;
        } while (count >= 2u);
        _mm_sfence();
    }
#endif
    while (count--) {
        memcpy(d, &value, sizeof(value));
        d += sizeof(value);
    }
}

/* U1: Non-temporal streaming stores & store fence (strict-aliasing compliant). */
static inline void dk_stream_fence(void) {
#if defined(__SSE2__) || defined(_M_X64)
    _mm_sfence();
#elif defined(__aarch64__) || defined(_M_ARM64)
#if defined(_MSC_VER)
    __dmb(_ARM64_BARRIER_ST);
#else
    __asm__ __volatile__("dmb ishst" : : : "memory");
#endif
#elif defined(__cplusplus)
    std::atomic_thread_fence(std::memory_order_release);
#elif !defined(_WIN32)
    atomic_thread_fence(memory_order_release);
#else
    MemoryBarrier();
#endif
}

static inline void dk_stream_store_u32(uint32_t *dst, uint32_t val) {
    if (!dst) return;
#if defined(__SSE2__) || defined(_M_X64)
    int bits = 0;
    memcpy(&bits, &val, sizeof(bits));
    _mm_stream_si32((int *)(void *)dst, bits);
#else
    *dst = val;
#endif
}

static inline void dk_stream_store_u64(uint64_t *dst, uint64_t val) {
    if (!dst) return;
#if (defined(__x86_64__) && defined(__SSE2__)) || defined(_M_X64)
    long long bits = 0;
    memcpy(&bits, &val, sizeof(bits));
    _mm_stream_si64((long long *)(void *)dst, bits);
#else
    *dst = val;
#endif
}

static inline void dk_stream_store_f32(float *dst, float val) {
    if (!dst) return;
#if defined(__SSE2__) || defined(_M_X64)
    int bits = 0;
    memcpy(&bits, &val, sizeof(bits));
    _mm_stream_si32((int *)(void *)dst, bits);
#else
    *dst = val;
#endif
}

static inline void dk_stream_store_f64(double *dst, double val) {
    if (!dst) return;
#if (defined(__x86_64__) && defined(__SSE2__)) || defined(_M_X64)
    long long bits = 0;
    memcpy(&bits, &val, sizeof(bits));
    _mm_stream_si64((long long *)(void *)dst, bits);
#else
    *dst = val;
#endif
}

static inline size_t dk_os_page_granularity(void) {
#ifdef _WIN32
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    size_t g = (size_t)si.dwAllocationGranularity;
    return g >= DK_MIN_GUARD_GAP ? g : DK_MIN_GUARD_GAP;
#else
    long ps = sysconf(_SC_PAGESIZE);
    size_t page = (ps > 0) ? (size_t)ps : 4096u;
    return page >= DK_MIN_GUARD_GAP ? page : DK_MIN_GUARD_GAP;
#endif
}

static inline size_t dk_os_page_size(void) {
#ifdef _WIN32
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    return (size_t)si.dwPageSize;
#else
    long ps = sysconf(_SC_PAGESIZE);
    return ps > 0 ? (size_t)ps : 4096u;
#endif
}

/* -------------------------------------------------------------------------
 * OS Virtual Memory Primitives (Reserve PROT_NONE, Commit RW, Release)
 * ------------------------------------------------------------------------- */

static inline void *dk_vm_reserve(size_t bytes) {
#ifdef _WIN32
    return VirtualAlloc(NULL, bytes, MEM_RESERVE, PAGE_NOACCESS);
#else
    void *p = mmap(NULL, bytes, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    return (p == MAP_FAILED) ? NULL : p;
#endif
}

static inline bool dk_vm_commit(void *addr, size_t bytes) {
    if (bytes == 0u) return true;
#ifdef _WIN32
    return VirtualAlloc(addr, bytes, MEM_COMMIT, PAGE_READWRITE) != NULL;
#else
    return mprotect(addr, bytes, PROT_READ | PROT_WRITE) == 0;
#endif
}

static inline bool dk_vm_protect_ro(void *addr, size_t bytes) {
    if (!bytes) return true;
#ifdef _WIN32
    DWORD old;
    return VirtualProtect(addr, bytes, PAGE_READONLY, &old) != 0;
#else
    return mprotect(addr, bytes, PROT_READ) == 0;
#endif
}

static inline bool dk_vm_protect_rw(void *addr, size_t bytes) {
    if (!bytes) return true;
#ifdef _WIN32
    DWORD old;
    return VirtualProtect(addr, bytes, PAGE_READWRITE, &old) != 0;
#else
    return mprotect(addr, bytes, PROT_READ | PROT_WRITE) == 0;
#endif
}

static inline bool dk_vm_protect_none(void *addr, size_t bytes) {
    if (!bytes) return true;
#ifdef _WIN32
    DWORD old;
    return VirtualProtect(addr, bytes, PAGE_NOACCESS, &old) != 0;
#else
    return mprotect(addr, bytes, PROT_NONE) == 0;
#endif
}

static inline void dk_vm_release(void *base, size_t total_bytes) {
    if (!base) return;
#ifdef _WIN32
    (void)total_bytes;
    VirtualFree(base, 0, MEM_RELEASE);
#else
    munmap(base, total_bytes);
#endif
}

/* -------------------------------------------------------------------------
 * Column & Plane Descriptors
 * ------------------------------------------------------------------------- */

typedef enum DkColFlags {
    DK_COL_NORMAL      = 0u,
    DK_COL_TMR         = 1u << 0,  /* [Tmr] Triple Modular Redundancy (3 guard-isolated banks) */
    DK_COL_BITPACKED   = 1u << 1,  /* M9: 1-bit packed boolean column */
    DK_COL_COLD        = 1u << 2,  /* M21: Cold column eligible for MADV_COLD demand advise */
    DK_COL_PIN_L2      = 1u << 3,  /* M20: Pin/prefer L2 cache residency / prime cache coloring */
    DK_COL_TCM         = 1u << 4,  /* M20: Tightly-coupled memory / cache-colored hot slab */
    DK_COL_MPK         = 1u << 5,  /* M7: Hardware MPK/PKU protection-key column */
    DK_COL_COMPRESSED  = 1u << 6,  /* M16: Frame-of-Reference / delta compressed column */
    DK_COL_AOSOA16     = 1u << 7,  /* M9: 16-lane AoSoA tiled column */
    DK_COL_FUSED_BITS  = 1u << 8,  /* M24: Sub-word fused bit-field column */
    DK_COL_PACKED_BITS = 1u << 11, /* M9: Arbitrary-width [PackedBits(W)] column */
    DK_COL_CACHE_COLOR = 1u << 12  /* M20: Explicit [CacheColor(N)] stride */
} DkColFlags;

#define DK_COL_PACKED_BITS_W(w) ((uint32_t)DK_COL_PACKED_BITS | (((uint32_t)(w) & 0x7Fu) << 16))
#define DK_COL_PACKED_WIDTH(f)  (((uint32_t)(f) >> 16) & 0x7Fu)
#define DK_COL_COLOR_STRIDE(n)  ((uint32_t)DK_COL_CACHE_COLOR | (((uint32_t)(n) & 0x7Fu) << 24))
#define DK_COL_COLOR_LINES(f)   (((uint32_t)(f) >> 24) & 0x7Fu)

static inline size_t dk_col_data_bytes(uint32_t slots, size_t elem_size, uint32_t flags) {
    if ((flags & (uint32_t)DK_COL_BITPACKED) != 0u) {
        return (((size_t)slots + 63u) / 64u) * sizeof(uint64_t);
    }
    if ((flags & (uint32_t)DK_COL_PACKED_BITS) != 0u) {
        uint32_t w = DK_COL_PACKED_WIDTH(flags);
        if (w == 0u || w > 64u) w = 64u;
        uint64_t total_bits = (uint64_t)slots * (uint64_t)w;
        return (size_t)(((total_bits + 63ULL) / 64ULL) * sizeof(uint64_t));
    }
    if ((flags & (uint32_t)DK_COL_COMPRESSED) != 0u) {
        return (((size_t)slots + 63u) / 64u) * elem_size;
    }
    return (size_t)slots * elem_size;
}

static inline bool dk_col_data_bytes_checked(
    uint32_t slots,
    size_t elem_size,
    uint32_t flags,
    size_t align,
    size_t *out_bytes
) {
    if (!out_bytes || elem_size == 0u || align == 0u) return false;
    size_t limit = SIZE_MAX - (align - 1u);
    if ((flags & (uint32_t)DK_COL_BITPACKED) != 0u) {
        uint64_t words = ((uint64_t)slots + 63ULL) / 64ULL;
        if (words > (uint64_t)(limit / sizeof(uint64_t))) return false;
        *out_bytes = (size_t)words * sizeof(uint64_t);
        return true;
    }
    if ((flags & (uint32_t)DK_COL_PACKED_BITS) != 0u) {
        uint32_t w = DK_COL_PACKED_WIDTH(flags);
        if (w == 0u || w > 64u) w = 64u;
        uint64_t total_bits = (uint64_t)slots * (uint64_t)w;
        uint64_t words = (total_bits + 63ULL) / 64ULL;
        if (words > (uint64_t)(limit / sizeof(uint64_t))) return false;
        *out_bytes = (size_t)words * sizeof(uint64_t);
        return true;
    }
    if ((flags & (uint32_t)DK_COL_COMPRESSED) != 0u) {
        uint64_t blocks = ((uint64_t)slots + 63ULL) / 64ULL;
        if (blocks > (uint64_t)(limit / elem_size)) return false;
        *out_bytes = (size_t)blocks * elem_size;
        return true;
    }
    if (slots != 0u && elem_size > limit / (size_t)slots) return false;
    *out_bytes = (size_t)slots * elem_size;
    return true;
}

typedef struct DkColSpec {
    size_t   elem_size;
    uint32_t flags;
} DkColSpec;

typedef struct DkPersistHeader {
    uint64_t magic;
    uint32_t version;
    uint64_t schema_hash;
    uint32_t capacity, live_count, retired_count, high_water_word;
    uint32_t col_count, reserved;
    DkColSpec cols[DK_MAX_COLUMNS];
} DkPersistHeader;

typedef struct DkColMapping {
    size_t   elem_size;
    uint32_t flags;
    size_t   bank_reserved_bytes;   /* Page-aligned reserved size of one bank */
    size_t   bank_committed_bytes;  /* Currently committed bytes per bank */
    uint8_t *banks[3];              /* banks[0] for NORMAL; banks[0..2] for TMR */
    uint8_t *bank_alloc_base[3];    /* Page-aligned base for mprotect/VirtualProtect/madvise (M20) */
    size_t   color_offset;          /* Prime cache-line offset inside bank (M20), < page_size */
} DkColMapping;

static inline uint8_t *dk_col_vm_base(const DkColMapping *col, uint32_t bank) {
    return col->bank_alloc_base[bank] ? col->bank_alloc_base[bank] : col->banks[bank];
}

static inline size_t dk_col_color_offset(uint32_t col_idx, uint32_t stride_lines, size_t page_size) {
    if (page_size <= DK_COL_ALIGN) return 0u;
    if (stride_lines == 0u) stride_lines = 3u;
    size_t lines_per_page = page_size / DK_COL_ALIGN;
    size_t line = ((size_t)col_idx * (size_t)stride_lines + 1u) % lines_per_page;
    return line * DK_COL_ALIGN;
}

#if defined(_MSC_VER) && !defined(__clang__)
#pragma warning(push)
#pragma warning(disable: 4324)
#endif
typedef struct DkRegion {
    DK_ALIGNAS(64) uint8_t *vm_base;
    size_t       vm_total_bytes;
    size_t       granularity;       /* >= 64 KiB guard & commit alignment */

    uint32_t     capacity;          /* Active slot capacity (aligned to 64 unless max) */
    uint32_t     virtual_capacity;  /* Reserved VA slot ceiling (>= capacity for [Resizable]) */
    uint32_t     committed_slots;   /* High-water committed capacity across columns */
    uint32_t     meta_committed_slots; /* Committed metadata slots for [Resizable] epoch regions */
    DK_ALIGNAS(64) uint32_t live_count;
    uint32_t     retired_count;
    uint32_t     high_water_word;   /* One past highest liveness word ever touched */
    uint64_t     frame_epoch;      /* In-memory reset counter; not persisted */

    uint32_t     liveness_words;    /* capacity / 64 */
    uint32_t     summary_l1_words;  /* ceil(liveness_words / 64) */
    uint32_t     summary_l2_words;  /* ceil(summary_l1_words / 64) */

    DK_ALIGNAS(64) uint64_t *summary_l2; /* Bit set => corresponding L1 word is non-zero */
    uint64_t    *summary_l1;        /* Bit set => corresponding liveness word has a free slot */
    DK_ALIGNAS(64) uint64_t *liveness;   /* Bit set => slot is live */
    uint64_t    *retired;           /* Bit set => epoch exhausted */
    uint16_t    *generations;       /* 10-bit epoch per slot (1..1023, 0 reserved) */

    uint32_t     col_count;
    uint64_t     frozen_col_mask;
    bool         is_persistent;
    bool         is_stack_backed;
    bool         is_monotonic;      /* Epoch-free append-only 32-bit slot mode */
    bool         is_frame;          /* Epoch-free transient slab reset via dk_region_frame_flip */
    bool         is_resizable;      /* VA-bounded physical page growth up to virtual_capacity */
    bool         is_page_flip;      /* [PageFlip] zero-copy VM ownership transfer slab (M17) */
    bool         is_snapshot;       /* [Snapshot] transactional columnar CoW slab (M4) */
    bool         is_interned;       /* [Interned] hash-consed immutable SoA slab (M14) */
    bool         is_append_delta;   /* [AppendDelta] immutable-base + delta overlay slab (M18) */
    void        *intern_state;      /* Optional M14 DkRegionInternIndex* owned by region */
    void       (*intern_free_fn)(void *);
    void        *delta_state;       /* Optional M18 DkRegionDeltaOverlay* owned by region */
    void       (*delta_free_fn)(void *);
    void       (*delta_on_destroy_fn)(void *, uint32_t);
#ifdef _WIN32
    HANDLE       persist_file;
    HANDLE       persist_mapping;
#else
    int          persist_fd;
#endif
    DkColMapping cols[DK_MAX_COLUMNS];
    /* P2.7 Silicon & Layout trailing fields (all zero-init safe) */
    uint32_t     phase_state;       /* 0 = Active, 1 = Frozen, 2 = Reclaimed (M6) */
    uint32_t     mpk_key_plus1;     /* 0 = disabled, k + 1 = pkey k (M7) */
    uint32_t     mte_tag_seed;      /* Deterministic 4-bit MTE slot tag seed (M7) */
    uint32_t     cache_color_stride;/* Cache-set coloring stride in bytes (M20) */
    bool         is_shared_mem;     /* File-backed MAP_SHARED / CreateFileMapping (M10) */
    bool         is_shared_cap;     /* Non-owning capability-delegated view (M22) */
    bool         is_huge_pages;     /* Transparent hugepage hint requested (U7) */
    uint64_t     cap_read_mask;     /* Allowed readable column bitmask (M22) */
    uint64_t     cap_write_mask;    /* Allowed writable column bitmask (M22) */
    uint64_t     cap_orig_frozen_mask; /* Source frozen_col_mask snapshot at attach (M22) */
    uint64_t     overlaid_col_mask; /* Columns rebound to external DkScratchOverlay (M8) */
} DkRegion;
#if defined(_MSC_VER) && !defined(__clang__)
#pragma warning(pop)
#endif

static inline bool dk_region_set_col_frozen(DkRegion *p, uint32_t c, bool frozen) {
    if (!p || !p->vm_base || c >= p->col_count || (frozen && p->is_stack_backed)) return false;
    uint64_t bit = UINT64_C(1) << c;
    if (((p->frozen_col_mask & bit) != 0u) == frozen) return true;
    DkColMapping *col = &p->cols[c];
    uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
    uint32_t b = 0u;
    for (; b < banks; b++) {
        uint8_t *base = dk_col_vm_base(col, b);
        bool ok = frozen ? dk_vm_protect_ro(base, col->bank_committed_bytes)
                         : dk_vm_protect_rw(base, col->bank_committed_bytes);
        if (!ok) {
            while (b > 0u) {
                --b;
                uint8_t *prev = dk_col_vm_base(col, b);
                if (frozen) (void)dk_vm_protect_rw(prev, col->bank_committed_bytes);
                else (void)dk_vm_protect_ro(prev, col->bank_committed_bytes);
            }
            return false;
        }
    }
    if (frozen) p->frozen_col_mask |= bit;
    else p->frozen_col_mask &= ~bit;
    return true;
}

static inline bool dk_region_freeze_col(DkRegion *p, uint32_t col_idx) {
    return dk_region_set_col_frozen(p, col_idx, true);
}

static inline bool dk_region_unfreeze_col(DkRegion *p, uint32_t col_idx) {
    return dk_region_set_col_frozen(p, col_idx, false);
}

static inline bool dk_region_freeze_all(DkRegion *p) {
    if (!p || !p->vm_base) return false;
    uint64_t before = p->frozen_col_mask;
    for (uint32_t c = 0; c < p->col_count; c++) {
        if (!dk_region_freeze_col(p, c)) {
            for (uint32_t j = 0; j < c; j++)
                if (!(before & (UINT64_C(1) << j))) (void)dk_region_unfreeze_col(p, j);
            return false;
        }
    }
    return true;
}

/* -------------------------------------------------------------------------
 * Plane Lifecycle: Init, Lazy Commit, Destroy
 * ------------------------------------------------------------------------- */

static inline bool dk_region_commit_slots(DkRegion *p, uint32_t target_slots) {
    if (target_slots > p->capacity) target_slots = p->capacity;
    if (target_slots <= p->committed_slots) return true;

    /* Align commit count up to 64-slot boundary for clean SIMD vector chunks */
    uint32_t aligned_slots = p->capacity;
    if (target_slots <= UINT32_MAX - 63u) {
        uint32_t aligned = (target_slots + 63u) & ~63u;
        if (aligned < p->capacity) aligned_slots = aligned;
    }

    for (uint32_t c = 0u; c < p->col_count; c++) {
        DkColMapping *col = &p->cols[c];
        size_t data_need = dk_col_data_bytes(aligned_slots, col->elem_size, col->flags);
        if ((p->overlaid_col_mask & (UINT64_C(1) << c)) != 0ULL) {
            if (data_need > col->bank_committed_bytes) return false;
            continue;
        }
        size_t need = dk_align_up(col->color_offset + data_need, p->granularity);
        if (need > col->bank_reserved_bytes) need = col->bank_reserved_bytes;

        if (need > col->bank_committed_bytes) {
            size_t delta = need - col->bank_committed_bytes;
            uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
            bool frozen = (p->frozen_col_mask & (UINT64_C(1) << c)) != 0ULL;
            for (uint32_t b = 0u; b < n_banks; b++) {
                uint8_t *base = dk_col_vm_base(col, b);
                if (!dk_vm_commit(base + col->bank_committed_bytes, delta)) {
                    return false;
                }
#if DK_HAVE_LINUX_MPK
                if (p->mpk_key_plus1 != 0u) {
                    int prot = frozen ? PROT_READ : (PROT_READ | PROT_WRITE);
                    if (syscall(SYS_pkey_mprotect, base + col->bank_committed_bytes, delta,
                                prot, (int)(p->mpk_key_plus1 - 1u)) != 0) {
                        return false;
                    }
                } else
#endif
                if (frozen && !dk_vm_protect_ro(base + col->bank_committed_bytes, delta)) {
                    return false;
                }
#if defined(__linux__) && defined(MADV_HUGEPAGE) && \
    (defined(_GNU_SOURCE) || defined(_DEFAULT_SOURCE) || defined(__USE_MISC))
                if (p->is_huge_pages || need >= 2u * 1024u * 1024u)
                    (void)madvise(base, need, MADV_HUGEPAGE);
#endif
            }
            col->bank_committed_bytes = need;
        }
    }

    p->committed_slots = aligned_slots;
    return true;
}

typedef enum DkRegionLayout {
    DK_REGION_DETERMINISTIC,
    DK_REGION_HARDENED
} DkRegionLayout;

static inline bool dk_guard_random_byte(uint8_t *out) {
#ifdef _WIN32
    HMODULE lib = LoadLibraryA("advapi32.dll");
    if (!lib) return false;
    typedef BOOLEAN (WINAPI *DkRandomFn)(PVOID, ULONG);
    FARPROC proc = GetProcAddress(lib, "SystemFunction036");
    DkRandomFn random_fn = NULL;
    memcpy(&random_fn, &proc, sizeof(random_fn));
    bool ok = random_fn && random_fn(out, 1u);
    FreeLibrary(lib);
    return ok;
#else
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) return false;
    ssize_t n = read(fd, out, 1u);
    close(fd);
    return n == 1;
#endif
}

static inline bool dk_region_init_layout(
    DkRegion *p,
    uint32_t requested_capacity,
    const DkColSpec *specs,
    uint32_t col_count,
    bool eager_commit,
    DkRegionLayout layout
) {
    if (!p) return false;
    memset(p, 0, sizeof(*p));
    if (!specs || requested_capacity == 0u || requested_capacity > DK_MAX_SLOTS ||
        col_count == 0u || col_count > DK_MAX_COLUMNS ||
        (layout != DK_REGION_DETERMINISTIC && layout != DK_REGION_HARDENED)) {
        return false;
    }

    uint32_t cap = (uint32_t)dk_align_up((size_t)requested_capacity, 64u);
    if (cap > DK_MAX_SLOTS) return false;

    const size_t gran = dk_os_page_granularity();
    const uint32_t liv_w = cap / 64u;
    const uint32_t l1_w  = (liv_w + 63u) / 64u;
    const uint32_t l2_w  = (l1_w + 63u) / 64u;

    /* Metadata layout (64-byte aligned sub-arrays) */
    size_t off_l2   = 0u;
    size_t off_l1   = dk_align_up(off_l2 + (size_t)l2_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t off_liv  = dk_align_up(off_l1 + (size_t)l1_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t off_ret  = dk_align_up(off_liv + (size_t)liv_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t off_gen  = dk_align_up(off_ret + (size_t)liv_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t meta_sz  = dk_align_up(off_gen + (size_t)cap * sizeof(uint16_t), gran);

    /* Virtual address budget:
     * [ Guard ][ Metadata ][ Guard ][ Col0 Bank0 ][ Guard ] ... [ ColN BankK ][ Guard ] */
    size_t cursor = gran + meta_sz + gran;
    size_t col_offsets[DK_MAX_COLUMNS][3];
    size_t col_sizes[DK_MAX_COLUMNS];
    size_t col_colors[DK_MAX_COLUMNS];
    const size_t page_size = dk_os_page_size();
    bool has_prime_color = false;
    uint32_t region_color_stride_lines = 0u;

    for (uint32_t c = 0u; c < col_count; c++) {
        size_t raw_sz = 0u;
        if (!dk_col_data_bytes_checked(cap, specs[c].elem_size, specs[c].flags, gran, &raw_sz)) {
            return false;
        }
        size_t bank_sz = dk_align_up(raw_sz, gran);
        if (bank_sz == 0u) bank_sz = gran;
        bool is_colored = (specs[c].flags &
            ((uint32_t)DK_COL_PIN_L2 | (uint32_t)DK_COL_TCM | (uint32_t)DK_COL_CACHE_COLOR)) != 0u;
        size_t alloc_sz = bank_sz;
        size_t guard_pad = gran;
        if (is_colored) {
            if (alloc_sz > SIZE_MAX - page_size || guard_pad > SIZE_MAX - page_size) return false;
            alloc_sz += page_size;
            guard_pad += page_size;
            uint32_t stride_lines = DK_COL_COLOR_LINES(specs[c].flags);
            if (stride_lines == 0u) stride_lines = 3u;
            col_colors[c] = dk_col_color_offset(c, stride_lines, page_size);
            if (!has_prime_color || (specs[c].flags & (uint32_t)DK_COL_CACHE_COLOR) != 0u) {
                if (region_color_stride_lines == 0u ||
                    (specs[c].flags & (uint32_t)DK_COL_CACHE_COLOR) != 0u) {
                    region_color_stride_lines = stride_lines;
                }
            }
            has_prime_color = true;
        } else {
            col_colors[c] = 0u;
        }
        col_sizes[c] = alloc_sz;
        uint32_t n_banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            uint8_t random = 0u;
            if (layout == DK_REGION_HARDENED && !dk_guard_random_byte(&random)) return false;
            size_t extra = (size_t)c * page_size + (size_t)random * gran;
            if (cursor > SIZE_MAX - extra ||
                cursor + extra > SIZE_MAX - alloc_sz ||
                cursor + extra + alloc_sz > SIZE_MAX - guard_pad ||
                cursor + extra + alloc_sz + guard_pad > SIZE_MAX - (gran - 1u)) return false;
            col_offsets[c][b] = cursor + extra;
            cursor = dk_align_up(col_offsets[c][b] + alloc_sz + guard_pad, gran);
        }
    }

    uint8_t *base = (uint8_t *)dk_vm_reserve(cursor);
    if (!base) return false;

    uint8_t *meta_base = base + gran;
    if (!dk_vm_commit(meta_base, meta_sz)) {
        dk_vm_release(base, cursor);
        return false;
    }

    p->vm_base          = base;
    p->vm_total_bytes   = cursor;
    p->granularity      = gran;
    p->capacity         = cap;
    p->virtual_capacity = cap;
    p->meta_committed_slots = cap;
    p->liveness_words   = liv_w;
    p->summary_l1_words = l1_w;
    p->summary_l2_words = l2_w;
    p->summary_l2       = (uint64_t *)(meta_base + off_l2);
    p->summary_l1       = (uint64_t *)(meta_base + off_l1);
    p->liveness         = (uint64_t *)(meta_base + off_liv);
    p->retired          = (uint64_t *)(meta_base + off_ret);
    p->generations      = (uint16_t *)(meta_base + off_gen);
    p->col_count        = col_count;
    p->cache_color_stride = has_prime_color
        ? (region_color_stride_lines * (uint32_t)DK_COL_ALIGN)
        : (uint32_t)page_size;

    /* Initialize summary masks: every valid liveness word starts free */
    for (uint32_t w = 0u; w < liv_w; w++) {
        p->summary_l1[w >> 6] |= (1ULL << (w & 63u));
    }
    for (uint32_t w1 = 0u; w1 < l1_w; w1++) {
        p->summary_l2[w1 >> 6] |= (1ULL << (w1 & 63u));
    }
    /* Epoch 0 is reserved as DK_ID_NONE niche; initialize all slots to epoch 1 */
    for (uint32_t i = 0u; i < cap; i++) {
        p->generations[i] = 1u;
    }

    for (uint32_t c = 0u; c < col_count; c++) {
        p->cols[c].elem_size            = specs[c].elem_size;
        p->cols[c].flags                = specs[c].flags;
        p->cols[c].bank_reserved_bytes  = col_sizes[c];
        p->cols[c].bank_committed_bytes = 0u;
        p->cols[c].color_offset         = col_colors[c];
        uint32_t n_banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            p->cols[c].bank_alloc_base[b] = base + col_offsets[c][b];
            p->cols[c].banks[b]           = p->cols[c].bank_alloc_base[b] + col_colors[c];
        }
    }

    if (eager_commit) {
        if (!dk_region_commit_slots(p, cap)) {
            dk_vm_release(base, cursor);
            memset(p, 0, sizeof(*p));
            return false;
        }
    }

    return true;
}

static inline bool dk_region_init(DkRegion *p, uint32_t requested_capacity,
                                 const DkColSpec *specs, uint32_t col_count,
                                 bool eager_commit) {
    return dk_region_init_layout(p, requested_capacity, specs, col_count, eager_commit,
                                DK_REGION_DETERMINISTIC);
}

/* Returns 0 for an invalid schema or an unrepresentable layout. Small
 * capacities round up to one 64-slot word, as in dk_region_init. */
static inline size_t dk_region_stack_bytes_needed(uint32_t cap, const DkColSpec *specs,
                                                  uint32_t col_count) {
    if (!cap || cap > 64u || !specs || !col_count || col_count > DK_MAX_COLUMNS)
        return 0u;
    size_t cursor = 4u * DK_COL_ALIGN + 64u * sizeof(uint16_t);
    for (uint32_t c = 0u; c < col_count; c++) {
        size_t raw = 0u;
        if (!dk_col_data_bytes_checked(64u, specs[c].elem_size, specs[c].flags,
                                       DK_COL_ALIGN, &raw)) return 0u;
        uint32_t banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        size_t bank = dk_align_up(raw, DK_COL_ALIGN);
        if (bank == 0u) bank = DK_COL_ALIGN;
        if (bank > (SIZE_MAX - cursor) / banks) return 0u;
        cursor += bank * banks;
    }
    return cursor;
}

/* The buffer must outlive the plane and must not overlap p or specs. */
static inline bool dk_region_init_stack(DkRegion *p, uint32_t capacity,
                                       const DkColSpec *specs, uint32_t col_count,
                                       void *backing_buf, size_t backing_bytes) {
    if (!p) return false;
    memset(p, 0, sizeof(*p));
    size_t needed = dk_region_stack_bytes_needed(capacity, specs, col_count);
    if (!needed || !backing_buf || ((uintptr_t)backing_buf & (DK_COL_ALIGN - 1u)) ||
        backing_bytes < needed) return false;
    uint8_t *base = (uint8_t *)backing_buf;
    memset(base, 0, needed);
    p->vm_base = base;
    p->vm_total_bytes = needed;
    p->granularity = DK_COL_ALIGN;
    p->capacity = p->virtual_capacity = p->committed_slots = p->meta_committed_slots = 64u;
    p->liveness_words = p->summary_l1_words = p->summary_l2_words = 1u;
    p->summary_l2 = (uint64_t *)(void *)base;
    p->summary_l1 = (uint64_t *)(void *)(base + DK_COL_ALIGN);
    p->liveness = (uint64_t *)(void *)(base + 2u * DK_COL_ALIGN);
    p->retired = (uint64_t *)(void *)(base + 3u * DK_COL_ALIGN);
    p->generations = (uint16_t *)(void *)(base + 4u * DK_COL_ALIGN);
    p->summary_l1[0] = p->summary_l2[0] = 1u;
    for (uint32_t s = 0u; s < 64u; s++) p->generations[s] = 1u;
    p->col_count = col_count;
    p->is_stack_backed = true;
    size_t cursor = 4u * DK_COL_ALIGN + 64u * sizeof(uint16_t);
    for (uint32_t c = 0u; c < col_count; c++) {
        DkColMapping *col = &p->cols[c];
        col->elem_size = specs[c].elem_size;
        col->flags = specs[c].flags;
        size_t bank = dk_align_up(dk_col_data_bytes(64u, col->elem_size, col->flags), DK_COL_ALIGN);
        if (bank == 0u) bank = DK_COL_ALIGN;
        col->bank_reserved_bytes = col->bank_committed_bytes = bank;
        col->color_offset = 0u;
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < banks; b++) {
            col->bank_alloc_base[b] = base + cursor;
            col->banks[b] = base + cursor;
            cursor += col->bank_reserved_bytes;
        }
    }
    return true;
}

/* Epoch-free linear stack-backed micro-region (M13 for [Monotonic]/[Frame] <= 64 slots). */
static inline size_t dk_region_stack_bytes_needed_linear(uint32_t cap, const DkColSpec *specs,
                                                         uint32_t col_count) {
    if (!cap || cap > 64u || !specs || !col_count || col_count > DK_MAX_COLUMNS)
        return 0u;
    size_t cursor = 0u;
    for (uint32_t c = 0u; c < col_count; c++) {
        size_t raw = 0u;
        if (!dk_col_data_bytes_checked(cap, specs[c].elem_size, specs[c].flags,
                                       DK_COL_ALIGN, &raw)) return 0u;
        uint32_t banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        size_t bank = dk_align_up(raw, DK_COL_ALIGN);
        if (bank == 0u) bank = DK_COL_ALIGN;
        if (bank > (SIZE_MAX - cursor) / banks) return 0u;
        cursor += bank * banks;
    }
    return cursor;
}

static inline bool dk_region_init_stack_linear(DkRegion *p, uint32_t cap,
                                               const DkColSpec *specs, uint32_t col_count,
                                               void *backing_buf, size_t backing_bytes,
                                               bool is_frame) {
    if (!p) return false;
    memset(p, 0, sizeof(*p));
    size_t needed = dk_region_stack_bytes_needed_linear(cap, specs, col_count);
    if (!needed || !backing_buf || ((uintptr_t)backing_buf & (DK_COL_ALIGN - 1u)) ||
        backing_bytes < needed) return false;
    uint8_t *base = (uint8_t *)backing_buf;
    memset(base, 0, needed);
    p->vm_base = base;
    p->vm_total_bytes = needed;
    p->granularity = DK_COL_ALIGN;
    p->capacity = p->virtual_capacity = p->committed_slots = cap;
    p->col_count = col_count;
    p->is_stack_backed = true;
    p->is_monotonic = !is_frame;
    p->is_frame = is_frame;
    size_t cursor = 0u;
    for (uint32_t c = 0u; c < col_count; c++) {
        DkColMapping *col = &p->cols[c];
        col->elem_size = specs[c].elem_size;
        col->flags = specs[c].flags;
        size_t bank = dk_align_up(dk_col_data_bytes(cap, col->elem_size, col->flags), DK_COL_ALIGN);
        if (bank == 0u) bank = DK_COL_ALIGN;
        col->bank_reserved_bytes = col->bank_committed_bytes = bank;
        col->color_offset = 0u;
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < banks; b++) {
            col->bank_alloc_base[b] = base + cursor;
            col->banks[b] = base + cursor;
            cursor += col->bank_reserved_bytes;
        }
    }
    return true;
}

/* Epoch-free guard-paged monotonic or [Frame] slab with M23 layout variant. */
static inline bool dk_region_init_linear_layout(
    DkRegion *p,
    uint32_t initial_capacity,
    uint32_t max_virtual_capacity,
    const DkColSpec *specs,
    uint32_t col_count,
    bool eager_commit,
    bool is_frame,
    bool is_resizable,
    DkRegionLayout layout
) {
    if (!p) return false;
    memset(p, 0, sizeof(*p));
    if (!specs || initial_capacity == 0u || initial_capacity > DK_MONOTONIC_MAX_SLOTS ||
        col_count == 0u || col_count > DK_MAX_COLUMNS ||
        (layout != DK_REGION_DETERMINISTIC && layout != DK_REGION_HARDENED)) {
        return false;
    }
    if (max_virtual_capacity < initial_capacity) max_virtual_capacity = initial_capacity;
    if (max_virtual_capacity > DK_MONOTONIC_MAX_SLOTS) max_virtual_capacity = DK_MONOTONIC_MAX_SLOTS;

    uint32_t init_cap = initial_capacity <= (DK_MONOTONIC_MAX_SLOTS - 63u)
        ? (uint32_t)dk_align_up((size_t)initial_capacity, 64u)
        : initial_capacity;
    uint32_t max_cap = max_virtual_capacity <= (DK_MONOTONIC_MAX_SLOTS - 63u)
        ? (uint32_t)dk_align_up((size_t)max_virtual_capacity, 64u)
        : max_virtual_capacity;
    if (max_cap < init_cap) max_cap = init_cap;

    const size_t gran = dk_os_page_granularity();
    const size_t page_size = dk_os_page_size();
    size_t cursor = gran;
    size_t col_offsets[DK_MAX_COLUMNS][3];
    size_t col_sizes[DK_MAX_COLUMNS];
    size_t col_colors[DK_MAX_COLUMNS];
    bool has_prime_color = false;
    uint32_t region_color_stride_lines = 0u;

    for (uint32_t c = 0u; c < col_count; c++) {
        size_t raw_sz = 0u;
        if (!dk_col_data_bytes_checked(max_cap, specs[c].elem_size, specs[c].flags, gran, &raw_sz)) {
            return false;
        }
        size_t bank_sz = dk_align_up(raw_sz, gran);
        if (bank_sz == 0u) bank_sz = gran;
        bool is_colored = (specs[c].flags &
            ((uint32_t)DK_COL_PIN_L2 | (uint32_t)DK_COL_TCM | (uint32_t)DK_COL_CACHE_COLOR)) != 0u;
        size_t alloc_sz = bank_sz;
        size_t guard_pad = gran;
        if (is_colored) {
            if (alloc_sz > SIZE_MAX - page_size || guard_pad > SIZE_MAX - page_size) return false;
            alloc_sz += page_size;
            guard_pad += page_size;
            uint32_t stride_lines = DK_COL_COLOR_LINES(specs[c].flags);
            if (stride_lines == 0u) stride_lines = 3u;
            col_colors[c] = dk_col_color_offset(c, stride_lines, page_size);
            if (region_color_stride_lines == 0u ||
                (specs[c].flags & (uint32_t)DK_COL_CACHE_COLOR) != 0u) {
                region_color_stride_lines = stride_lines;
            }
            has_prime_color = true;
        } else {
            col_colors[c] = 0u;
        }
        col_sizes[c] = alloc_sz;
        uint32_t n_banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            uint8_t random = 0u;
            if (layout == DK_REGION_HARDENED && !dk_guard_random_byte(&random)) return false;
            size_t extra = (size_t)c * page_size + (size_t)random * gran;
            if (cursor > SIZE_MAX - extra ||
                cursor + extra > SIZE_MAX - alloc_sz ||
                cursor + extra + alloc_sz > SIZE_MAX - guard_pad ||
                cursor + extra + alloc_sz + guard_pad > SIZE_MAX - (gran - 1u)) {
                return false;
            }
            col_offsets[c][b] = cursor + extra;
            cursor = dk_align_up(col_offsets[c][b] + alloc_sz + guard_pad, gran);
        }
    }

    uint8_t *base = (uint8_t *)dk_vm_reserve(cursor);
    if (!base) return false;

    p->vm_base          = base;
    p->vm_total_bytes   = cursor;
    p->granularity      = gran;
    p->capacity         = init_cap;
    p->virtual_capacity = max_cap;
    p->col_count        = col_count;
    p->is_monotonic     = !is_frame;
    p->is_frame         = is_frame;
    p->is_resizable     = is_resizable;
    p->cache_color_stride = has_prime_color
        ? (region_color_stride_lines * (uint32_t)DK_COL_ALIGN)
        : (uint32_t)page_size;

    for (uint32_t c = 0u; c < col_count; c++) {
        p->cols[c].elem_size            = specs[c].elem_size;
        p->cols[c].flags                = specs[c].flags;
        p->cols[c].bank_reserved_bytes  = col_sizes[c];
        p->cols[c].bank_committed_bytes = 0u;
        p->cols[c].color_offset         = col_colors[c];
        uint32_t n_banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            p->cols[c].bank_alloc_base[b] = base + col_offsets[c][b];
            p->cols[c].banks[b]           = p->cols[c].bank_alloc_base[b] + col_colors[c];
        }
    }

    if (eager_commit) {
        if (!dk_region_commit_slots(p, init_cap)) {
            dk_vm_release(base, cursor);
            memset(p, 0, sizeof(*p));
            return false;
        }
    }
    return true;
}

static inline bool dk_region_init_monotonic(DkRegion *p, uint32_t requested_capacity,
                                            const DkColSpec *specs, uint32_t col_count,
                                            bool eager_commit) {
    return dk_region_init_linear_layout(p, requested_capacity, requested_capacity, specs,
                                        col_count, eager_commit, false, false,
                                        DK_REGION_DETERMINISTIC);
}

static inline bool dk_region_init_frame(DkRegion *p, uint32_t requested_capacity,
                                        const DkColSpec *specs, uint32_t col_count,
                                        bool eager_commit) {
    return dk_region_init_linear_layout(p, requested_capacity, requested_capacity, specs,
                                        col_count, eager_commit, true, false,
                                        DK_REGION_DETERMINISTIC);
}

static inline bool dk_region_commit_epoch_meta(DkRegion *p, uint32_t target_cap) {
    if (target_cap > p->virtual_capacity) target_cap = p->virtual_capacity;
    if (target_cap <= p->meta_committed_slots) return true;
    const size_t gran = p->granularity;
    uint32_t old_slots = p->meta_committed_slots;

    size_t old_bm = old_slots == 0u ? 0u : dk_align_up((size_t)(old_slots / 64u) * sizeof(uint64_t), gran);
    size_t new_bm = dk_align_up((size_t)(target_cap / 64u) * sizeof(uint64_t), gran);
    if (new_bm > old_bm) {
        if (!dk_vm_commit((uint8_t *)p->liveness + old_bm, new_bm - old_bm)) return false;
        if (!dk_vm_commit((uint8_t *)p->retired + old_bm, new_bm - old_bm)) return false;
    }

    size_t old_gen = old_slots == 0u ? 0u : dk_align_up((size_t)old_slots * sizeof(uint16_t), gran);
    size_t new_gen = dk_align_up((size_t)target_cap * sizeof(uint16_t), gran);
    if (new_gen > old_gen) {
        if (!dk_vm_commit((uint8_t *)p->generations + old_gen, new_gen - old_gen)) return false;
    }

    for (uint32_t i = old_slots; i < target_cap; i++) {
        p->generations[i] = 1u;
    }
    uint32_t old_w = old_slots / 64u;
    uint32_t new_w = target_cap / 64u;
    for (uint32_t w = old_w; w < new_w; w++) {
        p->summary_l1[w >> 6] |= (1ULL << (w & 63u));
        uint32_t w1 = w >> 6;
        p->summary_l2[w1 >> 6] |= (1ULL << (w1 & 63u));
    }

    p->meta_committed_slots = target_cap;
    p->capacity             = target_cap;
    p->liveness_words       = new_w;
    p->summary_l1_words     = (new_w + 63u) / 64u;
    p->summary_l2_words     = (p->summary_l1_words + 63u) / 64u;
    return true;
}

static inline bool dk_region_init_resizable_layout(
    DkRegion *p,
    uint32_t initial_capacity,
    uint32_t max_virtual_capacity,
    const DkColSpec *specs,
    uint32_t col_count,
    bool eager_commit,
    bool is_monotonic,
    bool is_frame,
    DkRegionLayout layout
) {
    if (layout != DK_REGION_DETERMINISTIC && layout != DK_REGION_HARDENED) {
        return false;
    }
    if (is_monotonic || is_frame) {
        if (max_virtual_capacity == 0u) {
            uint64_t scaled = (uint64_t)initial_capacity * 16u;
            if (scaled < 65536u) scaled = 65536u;
            if (scaled > (uint64_t)DK_MONOTONIC_MAX_SLOTS) scaled = (uint64_t)DK_MONOTONIC_MAX_SLOTS;
            max_virtual_capacity = (uint32_t)scaled;
        }
        return dk_region_init_linear_layout(p, initial_capacity, max_virtual_capacity, specs,
                                            col_count, eager_commit, is_frame, true, layout);
    }

    if (!p) return false;
    memset(p, 0, sizeof(*p));
    if (!specs || initial_capacity == 0u || initial_capacity > DK_MAX_SLOTS ||
        col_count == 0u || col_count > DK_MAX_COLUMNS) {
        return false;
    }
    if (max_virtual_capacity == 0u) {
        uint64_t scaled = (uint64_t)initial_capacity * 16u;
        if (scaled < 65536u) scaled = 65536u;
        if (scaled > (uint64_t)DK_MAX_SLOTS) scaled = (uint64_t)DK_MAX_SLOTS;
        max_virtual_capacity = (uint32_t)scaled;
    }
    if (max_virtual_capacity < initial_capacity) max_virtual_capacity = initial_capacity;
    if (max_virtual_capacity > DK_MAX_SLOTS) max_virtual_capacity = DK_MAX_SLOTS;

    uint32_t init_cap = (uint32_t)dk_align_up((size_t)initial_capacity, 64u);
    uint32_t max_cap  = (uint32_t)dk_align_up((size_t)max_virtual_capacity, 64u);
    if (init_cap > DK_MAX_SLOTS) init_cap = DK_MAX_SLOTS;
    if (max_cap > DK_MAX_SLOTS) max_cap = DK_MAX_SLOTS;
    if (max_cap < init_cap) max_cap = init_cap;

    const size_t gran = dk_os_page_granularity();
    const size_t page_size = dk_os_page_size();
    const uint32_t max_liv_w = max_cap / 64u;
    const uint32_t max_l1_w  = (max_liv_w + 63u) / 64u;
    const uint32_t max_l2_w  = (max_l1_w + 63u) / 64u;

    size_t sum_sz = dk_align_up(
        dk_align_up((size_t)max_l2_w * sizeof(uint64_t), DK_COL_ALIGN) +
        (size_t)max_l1_w * sizeof(uint64_t),
        gran
    );
    size_t bm_sz  = dk_align_up((size_t)max_liv_w * sizeof(uint64_t), gran);
    size_t gen_sz = dk_align_up((size_t)max_cap * sizeof(uint16_t), gran);

    size_t off_sum = gran;
    size_t off_liv = off_sum + sum_sz;
    size_t off_ret = off_liv + bm_sz;
    size_t off_gen = off_ret + bm_sz;
    size_t cursor  = off_gen + gen_sz + gran;

    size_t col_offsets[DK_MAX_COLUMNS][3];
    size_t col_sizes[DK_MAX_COLUMNS];
    size_t col_colors[DK_MAX_COLUMNS];
    bool has_prime_color = false;
    uint32_t region_color_stride_lines = 0u;
    for (uint32_t c = 0u; c < col_count; c++) {
        size_t raw_sz = 0u;
        if (!dk_col_data_bytes_checked(max_cap, specs[c].elem_size, specs[c].flags, gran, &raw_sz)) {
            return false;
        }
        size_t bank_sz = dk_align_up(raw_sz, gran);
        if (bank_sz == 0u) bank_sz = gran;
        bool is_colored = (specs[c].flags &
            ((uint32_t)DK_COL_PIN_L2 | (uint32_t)DK_COL_TCM | (uint32_t)DK_COL_CACHE_COLOR)) != 0u;
        size_t alloc_sz = bank_sz;
        size_t guard_pad = gran;
        if (is_colored) {
            if (alloc_sz > SIZE_MAX - page_size || guard_pad > SIZE_MAX - page_size) return false;
            alloc_sz += page_size;
            guard_pad += page_size;
            uint32_t stride_lines = DK_COL_COLOR_LINES(specs[c].flags);
            if (stride_lines == 0u) stride_lines = 3u;
            col_colors[c] = dk_col_color_offset(c, stride_lines, page_size);
            if (region_color_stride_lines == 0u ||
                (specs[c].flags & (uint32_t)DK_COL_CACHE_COLOR) != 0u) {
                region_color_stride_lines = stride_lines;
            }
            has_prime_color = true;
        } else {
            col_colors[c] = 0u;
        }
        col_sizes[c] = alloc_sz;
        uint32_t n_banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            uint8_t random = 0u;
            if (layout == DK_REGION_HARDENED && !dk_guard_random_byte(&random)) return false;
            size_t extra = (size_t)c * page_size + (size_t)random * gran;
            if (cursor > SIZE_MAX - extra ||
                cursor + extra > SIZE_MAX - alloc_sz ||
                cursor + extra + alloc_sz > SIZE_MAX - guard_pad ||
                cursor + extra + alloc_sz + guard_pad > SIZE_MAX - (gran - 1u)) {
                return false;
            }
            col_offsets[c][b] = cursor + extra;
            cursor = dk_align_up(col_offsets[c][b] + alloc_sz + guard_pad, gran);
        }
    }

    uint8_t *base = (uint8_t *)dk_vm_reserve(cursor);
    if (!base) return false;
    if (!dk_vm_commit(base + off_sum, sum_sz)) {
        dk_vm_release(base, cursor);
        return false;
    }

    p->vm_base          = base;
    p->vm_total_bytes   = cursor;
    p->granularity      = gran;
    p->capacity         = 0u;
    p->virtual_capacity = max_cap;
    p->meta_committed_slots = 0u;
    p->summary_l2       = (uint64_t *)(base + off_sum);
    p->summary_l1       = (uint64_t *)(base + off_sum +
                           dk_align_up((size_t)max_l2_w * sizeof(uint64_t), DK_COL_ALIGN));
    p->liveness         = (uint64_t *)(base + off_liv);
    p->retired          = (uint64_t *)(base + off_ret);
    p->generations      = (uint16_t *)(base + off_gen);
    p->col_count        = col_count;
    p->is_resizable     = true;
    p->cache_color_stride = has_prime_color
        ? (region_color_stride_lines * (uint32_t)DK_COL_ALIGN)
        : (uint32_t)page_size;

    for (uint32_t c = 0u; c < col_count; c++) {
        p->cols[c].elem_size            = specs[c].elem_size;
        p->cols[c].flags                = specs[c].flags;
        p->cols[c].bank_reserved_bytes  = col_sizes[c];
        p->cols[c].bank_committed_bytes = 0u;
        p->cols[c].color_offset         = col_colors[c];
        uint32_t n_banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            p->cols[c].bank_alloc_base[b] = base + col_offsets[c][b];
            p->cols[c].banks[b]           = p->cols[c].bank_alloc_base[b] + col_colors[c];
        }
    }

    if (!dk_region_commit_epoch_meta(p, init_cap)) {
        dk_vm_release(base, cursor);
        memset(p, 0, sizeof(*p));
        return false;
    }

    if (eager_commit) {
        if (!dk_region_commit_slots(p, init_cap)) {
            dk_vm_release(base, cursor);
            memset(p, 0, sizeof(*p));
            return false;
        }
    }
    return true;
}

static inline bool dk_region_init_resizable(
    DkRegion *p,
    uint32_t initial_capacity,
    uint32_t max_virtual_capacity,
    const DkColSpec *specs,
    uint32_t col_count,
    bool eager_commit,
    bool is_monotonic,
    bool is_frame
) {
    return dk_region_init_resizable_layout(p, initial_capacity, max_virtual_capacity, specs,
                                           col_count, eager_commit, is_monotonic, is_frame,
                                           DK_REGION_DETERMINISTIC);
}

static inline bool dk_region_grow_linear(DkRegion *p) {
    if (!p || !p->is_resizable || p->overlaid_col_mask != 0ULL ||
        p->capacity >= p->virtual_capacity) return false;
    uint32_t next = (p->capacity <= p->virtual_capacity / 2u)
        ? (p->capacity * 2u)
        : p->virtual_capacity;
    if (next <= p->capacity) next = p->virtual_capacity;
    p->capacity = next;
    return true;
}

static inline bool dk_region_grow_epoch_capacity(DkRegion *p) {
    if (!p || !p->is_resizable || p->overlaid_col_mask != 0ULL ||
        p->capacity >= p->virtual_capacity) return false;
    uint32_t next = (p->capacity <= p->virtual_capacity / 2u)
        ? (p->capacity * 2u)
        : p->virtual_capacity;
    if (next <= p->capacity) next = p->virtual_capacity;
    next = (uint32_t)dk_align_up((size_t)next, 64u);
    if (next > p->virtual_capacity) next = p->virtual_capacity;
    return dk_region_commit_epoch_meta(p, next);
}

static inline void dk_region_persist_counts(DkRegion *p) {
    if ((p->is_persistent || p->is_shared_mem) && p->vm_base) {
        DkPersistHeader *h = (DkPersistHeader *)p->vm_base;
        h->live_count = p->live_count;
        h->retired_count = p->retired_count;
        h->high_water_word = p->high_water_word;
    }
}

/* Quiescence requires discarding all external handles and snapshots. */
static inline bool dk_region_frame_reset(DkRegion *p) {
    if (!p || !p->vm_base || p->frozen_col_mask) return false;
    if (p->is_monotonic || p->is_frame || !p->liveness) {
        p->live_count = 0u;
        p->retired_count = 0u;
        p->high_water_word = 0u;
        p->frame_epoch++;
        dk_region_persist_counts(p);
        return true;
    }
    for (uint32_t w = 0u; w < p->high_water_word; w++) {
        p->liveness[w] = p->retired[w] = 0u;
        p->summary_l1[w >> 6] |= UINT64_C(1) << (w & 63u);
        p->summary_l2[w >> 12] |= UINT64_C(1) << ((w >> 6) & 63u);
        for (uint32_t s = w * 64u; s < (w + 1u) * 64u; s++)
            p->generations[s] = 1u;
    }
    p->live_count = p->retired_count = p->high_water_word = 0u;
    p->frame_epoch++;
    dk_region_persist_counts(p);
    return true;
}

static inline bool dk_region_sync_persistent(DkRegion *p) {
    if (!p || (!p->is_persistent && !p->is_shared_mem) || !p->vm_base) return false;
    dk_region_persist_counts(p);
#ifdef _WIN32
    return FlushViewOfFile(p->vm_base, p->vm_total_bytes) != 0 &&
           FlushFileBuffers(p->persist_file) != 0;
#else
    return msync(p->vm_base, p->vm_total_bytes, MS_SYNC) == 0;
#endif
}

/* M10: Atomic persistent commit (updates header counts + syncs mapping & file buffers). */
static inline bool dk_region_persist_commit(DkRegion *p) {
    if (!p || (!p->is_persistent && !p->is_shared_mem) || !p->vm_base) return false;
    dk_region_persist_counts(p);
#ifdef _WIN32
    return FlushViewOfFile(p->vm_base, p->vm_total_bytes) != 0 &&
           FlushFileBuffers(p->persist_file) != 0;
#else
    return msync(p->vm_base, p->vm_total_bytes, MS_SYNC) == 0 &&
           fsync(p->persist_fd) == 0;
#endif
}

/* Internal shared helper for persistent & M10 file-backed shared-memory regions. */
static inline bool dk_region_open_mapped_internal(DkRegion *p, const char *path,
                                                  uint64_t schema_hash, uint32_t capacity,
                                                  const DkColSpec *specs, uint32_t col_count,
                                                  bool *created_out, bool shared_mode) {
    if (created_out) *created_out = false;
    if (!p) return false;
    memset(p, 0, sizeof(*p));
    if (!path || !specs || !capacity || capacity > DK_MAX_SLOTS ||
        !col_count || col_count > DK_MAX_COLUMNS) return false;
    uint32_t cap = (uint32_t)dk_align_up(capacity, 64u);
    size_t gran = dk_os_page_granularity();
    uint32_t liv_w = cap / 64u, l1_w = (liv_w + 63u) / 64u;
    uint32_t l2_w = (l1_w + 63u) / 64u;
    size_t off_l2 = 0u;
    size_t off_l1 = dk_align_up((size_t)l2_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t off_liv = dk_align_up(off_l1 + (size_t)l1_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t off_ret = dk_align_up(off_liv + (size_t)liv_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t off_gen = dk_align_up(off_ret + (size_t)liv_w * sizeof(uint64_t), DK_COL_ALIGN);
    size_t meta = dk_align_up(off_gen + (size_t)cap * sizeof(uint16_t), gran);
    size_t meta_off = dk_align_up(sizeof(DkPersistHeader), gran);
    size_t cursor = meta_off + meta + gran;
    size_t offsets[DK_MAX_COLUMNS][3], sizes[DK_MAX_COLUMNS];
    for (uint32_t c = 0; c < col_count; c++) {
        size_t raw_sz = 0u;
        if (!dk_col_data_bytes_checked(cap, specs[c].elem_size, specs[c].flags, gran, &raw_sz)) {
            return false;
        }
        sizes[c] = dk_align_up(raw_sz, gran);
        if (sizes[c] == 0u) sizes[c] = gran;
        uint32_t banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0; b < banks; b++) {
            if (cursor > SIZE_MAX - sizes[c] || cursor + sizes[c] > SIZE_MAX - gran)
                return false;
            offsets[c][b] = cursor;
            cursor += sizes[c] + gran;
        }
    }
    if ((uint64_t)gran > (uint64_t)UINT32_MAX) return false;
    bool created;
    uint8_t *base = NULL;
    DkPersistHeader *h = NULL;
#ifdef _WIN32
    DWORD share_flags = shared_mode ? (FILE_SHARE_READ | FILE_SHARE_WRITE) : FILE_SHARE_READ;
    HANDLE file = CreateFileA(path, GENERIC_READ | GENERIC_WRITE, share_flags,
                              NULL, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) return false;
    HANDLE mapping = NULL;
    LARGE_INTEGER length;
    if (!GetFileSizeEx(file, &length) || length.QuadPart < 0) goto fail;
    created = length.QuadPart == 0;
    if (cursor > INT64_MAX || (!created && (uint64_t)length.QuadPart != (uint64_t)cursor))
        goto fail;
    if (created) {
        length.QuadPart = (LONGLONG)cursor;
        if (!SetFilePointerEx(file, length, NULL, FILE_BEGIN) || !SetEndOfFile(file)) goto fail;
    }
    mapping = CreateFileMappingA(file, NULL, PAGE_READWRITE, 0, 0, NULL);
    if (!mapping) goto fail;
    base = (uint8_t *)MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, 0);
    if (!base) goto fail;
#else
    (void)shared_mode;
    int fd = open(path, O_RDWR | O_CREAT, 0600);
    if (fd < 0) return false;
    struct stat st;
    if (fstat(fd, &st) != 0 || st.st_size < 0) goto fail;
    created = st.st_size == 0;
    if ((off_t)cursor < 0 || (uintmax_t)(off_t)cursor != (uintmax_t)cursor ||
        (!created && (uintmax_t)st.st_size != (uintmax_t)cursor)) goto fail;
    if (created && ftruncate(fd, (off_t)cursor) != 0) goto fail;
    base = (uint8_t *)mmap(NULL, cursor, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (base == MAP_FAILED) {
        base = NULL;
        goto fail;
    }
#endif
    h = (DkPersistHeader *)base;
    if (!created) {
        if (h->magic != UINT64_C(0x444B504C52454731) || h->version != 1u ||
            h->schema_hash != schema_hash || h->capacity != capacity ||
            h->col_count != col_count || h->reserved != (uint32_t)gran ||
            h->live_count > cap || h->retired_count > cap - h->live_count ||
            h->high_water_word > liv_w) goto fail;
        for (uint32_t c = 0; c < col_count; c++)
            if (h->cols[c].elem_size != specs[c].elem_size ||
                h->cols[c].flags != specs[c].flags) goto fail;
    }
    /* Protect every gap in the shared mapping, including the final gap. */
    for (uint32_t c = 0; c < col_count; c++) {
        uint32_t banks = (specs[c].flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0; b < banks; b++) {
            uint8_t *gap = base + offsets[c][b] - gran;
#ifdef _WIN32
            DWORD old;
            if (!VirtualProtect(gap, gran, PAGE_NOACCESS, &old)) goto fail;
#else
            if (mprotect(gap, gran, PROT_NONE) != 0) goto fail;
#endif
        }
    }
#ifdef _WIN32
    {
        DWORD old;
        if (!VirtualProtect(base + cursor - gran, gran, PAGE_NOACCESS, &old)) goto fail;
    }
#else
    if (mprotect(base + cursor - gran, gran, PROT_NONE) != 0) goto fail;
#endif
    p->vm_base = base;
    p->vm_total_bytes = cursor;
    p->granularity = gran;
    p->capacity = cap;
    p->virtual_capacity = cap;
    p->committed_slots = cap;
    p->meta_committed_slots = cap;
    p->liveness_words = liv_w;
    p->summary_l1_words = l1_w;
    p->summary_l2_words = l2_w;
    p->summary_l2 = (uint64_t *)(base + meta_off + off_l2);
    p->summary_l1 = (uint64_t *)(base + meta_off + off_l1);
    p->liveness = (uint64_t *)(base + meta_off + off_liv);
    p->retired = (uint64_t *)(base + meta_off + off_ret);
    p->generations = (uint16_t *)(base + meta_off + off_gen);
    p->col_count = col_count;
    p->is_persistent = !shared_mode;
    p->is_shared_mem = shared_mode;
#ifdef _WIN32
    p->persist_file = file;
    p->persist_mapping = mapping;
#else
    p->persist_fd = fd;
#endif
    for (uint32_t c = 0; c < col_count; c++) {
        DkColMapping *col = &p->cols[c];
        col->elem_size = specs[c].elem_size;
        col->flags = specs[c].flags;
        col->bank_reserved_bytes = col->bank_committed_bytes = sizes[c];
        col->color_offset = 0u;
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0; b < banks; b++) {
            col->bank_alloc_base[b] = base + offsets[c][b];
            col->banks[b] = base + offsets[c][b];
        }
    }
    if (created) {
        h->version = 1u;
        h->schema_hash = schema_hash;
        h->capacity = capacity;
        h->col_count = col_count;
        h->reserved = (uint32_t)gran;
        for (uint32_t c = 0; c < col_count; c++) {
            h->cols[c].elem_size = specs[c].elem_size;
            h->cols[c].flags = specs[c].flags;
        }
        for (uint32_t w = 0; w < liv_w; w++) p->summary_l1[w >> 6] |= UINT64_C(1) << (w & 63u);
        for (uint32_t w = 0; w < l1_w; w++) p->summary_l2[w >> 6] |= UINT64_C(1) << (w & 63u);
        for (uint32_t s = 0; s < cap; s++) p->generations[s] = 1u;
        h->magic = UINT64_C(0x444B504C52454731);
    } else {
        p->live_count = h->live_count;
        p->retired_count = h->retired_count;
        p->high_water_word = h->high_water_word;
    }
    if (created_out) *created_out = created;
    return true;
fail:
#ifdef _WIN32
    if (base) UnmapViewOfFile(base);
    if (mapping) CloseHandle(mapping);
    CloseHandle(file);
#else
    if (base) munmap(base, cursor);
    close(fd);
#endif
    return false;
}

/* Exclusive access is required, including against file truncation. Sync/close
 * flushes the mapping but does not make multi-field updates crash-atomic.
 * Files are native-ABI and require matching page granularity and schema. */
static inline bool dk_region_open_persistent(DkRegion *p, const char *path,
                                             uint64_t schema_hash, uint32_t capacity,
                                             const DkColSpec *specs, uint32_t col_count,
                                             bool *created_out) {
    return dk_region_open_mapped_internal(p, path, schema_hash, capacity, specs, col_count,
                                          created_out, false);
}

static inline void dk_region_release_mpk_key(DkRegion *p) {
    if (!p || p->mpk_key_plus1 == 0u || p->is_shared_cap) return;
#if DK_HAVE_LINUX_MPK
    uint32_t pkey = p->mpk_key_plus1 - 1u;
    if (pkey < 16u) {
        uint32_t pkru = dk_x86_rdpkru();
        pkru &= ~(UINT32_C(3) << (2u * pkey));
        dk_x86_wrpkru(pkru);
        (void)syscall(SYS_pkey_free, (long)pkey);
    }
#endif
    p->mpk_key_plus1 = 0u;
}

static inline void dk_region_restore_shared_cap_prot(DkRegion *view) {
    if (!view || !view->is_shared_cap) return;
    if (!view->is_stack_backed) {
        for (uint32_t c = 0u; c < view->col_count; c++) {
            uint64_t bit = UINT64_C(1) << c;
            if ((view->cap_write_mask & bit) != 0ULL) continue;
            const DkColMapping *col = &view->cols[c];
            if (col->bank_committed_bytes == 0u) continue;
            bool orig_frozen = (view->cap_orig_frozen_mask & bit) != 0ULL;
            uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
            for (uint32_t b = 0u; b < n_banks; b++) {
                uint8_t *base = dk_col_vm_base(col, b);
                if (!base) continue;
                if (orig_frozen) (void)dk_vm_protect_ro(base, col->bank_committed_bytes);
                else (void)dk_vm_protect_rw(base, col->bank_committed_bytes);
            }
        }
    }
}

static inline bool dk_region_close_persistent(DkRegion *p) {
    if (!p || !p->is_persistent || !p->vm_base) return false;
    bool ok = dk_region_sync_persistent(p);
    dk_region_release_mpk_key(p);
#ifdef _WIN32
    if (!UnmapViewOfFile(p->vm_base)) ok = false;
    if (!CloseHandle(p->persist_mapping)) ok = false;
    if (!CloseHandle(p->persist_file)) ok = false;
#else
    if (munmap(p->vm_base, p->vm_total_bytes) != 0) ok = false;
    if (close(p->persist_fd) != 0) ok = false;
#endif
    memset(p, 0, sizeof(*p));
    return ok;
}

/* M10: Portable file-backed shared-memory region (zero extra -lrt linker flags). */
static inline bool dk_region_open_shared(DkRegion *p, const char *path_or_name, uint32_t cap,
                                         const DkColSpec *specs, uint32_t col_count,
                                         uint64_t schema_hash, bool *created_out) {
    return dk_region_open_mapped_internal(p, path_or_name, schema_hash, cap, specs, col_count,
                                          created_out, true);
}

static inline bool dk_region_close_shared(DkRegion *p) {
    if (!p || !p->is_shared_mem || !p->vm_base) return false;
    bool ok = dk_region_persist_commit(p);
    dk_region_release_mpk_key(p);
#ifdef _WIN32
    if (!UnmapViewOfFile(p->vm_base)) ok = false;
    if (!CloseHandle(p->persist_mapping)) ok = false;
    if (!CloseHandle(p->persist_file)) ok = false;
#else
    if (munmap(p->vm_base, p->vm_total_bytes) != 0) ok = false;
    if (close(p->persist_fd) != 0) ok = false;
#endif
    memset(p, 0, sizeof(*p));
    return ok;
}

static inline void dk_region_free(DkRegion *p) {
    if (!p) return;
    if (p->is_shared_cap) {
        dk_region_restore_shared_cap_prot(p);
        memset(p, 0, sizeof(*p));
        return;
    }
    if (p->intern_state && p->intern_free_fn) {
        p->intern_free_fn(p->intern_state);
        p->intern_state = NULL;
        p->intern_free_fn = NULL;
    }
    if (p->delta_state && p->delta_free_fn) {
        p->delta_free_fn(p->delta_state);
        p->delta_state = NULL;
        p->delta_free_fn = NULL;
        p->delta_on_destroy_fn = NULL;
    }
    if (p->vm_base) {
        if (p->is_shared_mem) {
            (void)dk_region_close_shared(p);
            return;
        }
        if (p->is_persistent) {
            (void)dk_region_close_persistent(p);
            return;
        }
        dk_region_release_mpk_key(p);
        if (!p->is_stack_backed) dk_vm_release(p->vm_base, p->vm_total_bytes);
        memset(p, 0, sizeof(*p));
    }
}

/* M6: Temporal-phase lifecycle transitions (Active -> Frozen -> Reclaimed). */
typedef enum DkRegionPhase {
    DK_PHASE_ACTIVE    = 0u,
    DK_PHASE_FROZEN    = 1u,
    DK_PHASE_RECLAIMED = 2u
} DkRegionPhase;

static inline bool dk_region_phase_freeze(DkRegion *p) {
    if (!p || !p->vm_base || p->phase_state == (uint32_t)DK_PHASE_RECLAIMED) return false;
    if (p->phase_state == (uint32_t)DK_PHASE_FROZEN) return true;
    if (!dk_region_freeze_all(p)) return false;
    p->phase_state = (uint32_t)DK_PHASE_FROZEN;
    return true;
}

static inline void dk_region_phase_reclaim(DkRegion *p) {
    if (!p) return;
    dk_region_free(p);
    p->phase_state = (uint32_t)DK_PHASE_RECLAIMED;
}

/* M21: Cold-column demand advise (MADV_COLD on Linux; live data is always preserved). */
static inline bool dk_region_advise_cold(DkRegion *p, uint32_t col_idx) {
    if (!p || !p->vm_base || col_idx >= p->col_count) return false;
    if (p->is_stack_backed) return true;
    const DkColMapping *col = &p->cols[col_idx];
    if (col->bank_committed_bytes == 0u) return true;
#if defined(__linux__) && defined(MADV_COLD) && \
    (defined(_GNU_SOURCE) || defined(_DEFAULT_SOURCE) || defined(__USE_MISC))
    uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
    for (uint32_t b = 0u; b < n_banks; b++) {
        uint8_t *base = dk_col_vm_base(col, b);
        if (!base) continue;
        (void)madvise(base, col->bank_committed_bytes, MADV_COLD);
    }
#endif
    return true;
}

/* U7: First-touch NUMA page placement over liveness words [word_lo, word_hi). */
static inline void dk_region_touch_numa_range(DkRegion *p, uint32_t word_lo, uint32_t word_hi) {
    if (!p || !p->vm_base || word_lo >= word_hi || p->committed_slots == 0u) return;
    uint32_t max_words = p->committed_slots / 64u;
    if (word_lo >= max_words) return;
    if (word_hi > max_words) word_hi = max_words;
    size_t page = dk_os_page_size();
    if (page == 0u) page = 4096u;
    uint32_t slot_lo = word_lo << 6;
    uint32_t slot_hi = word_hi << 6;
    if (slot_hi > p->committed_slots) slot_hi = p->committed_slots;
    for (uint32_t c = 0u; c < p->col_count; c++) {
        const DkColMapping *col = &p->cols[c];
        if (col->bank_committed_bytes == 0u || col->elem_size == 0u) continue;
        uint64_t bit = UINT64_C(1) << c;
        bool writable = (p->frozen_col_mask & bit) == 0ULL &&
                        (!p->is_shared_cap || (p->cap_write_mask & bit) != 0ULL);
        if (p->is_shared_cap && (p->cap_read_mask & bit) == 0ULL && !writable) continue;
        size_t byte_lo = dk_col_data_bytes(slot_lo, col->elem_size, col->flags);
        size_t byte_hi = dk_col_data_bytes(slot_hi, col->elem_size, col->flags);
        size_t max_data = col->bank_committed_bytes > col->color_offset
            ? (col->bank_committed_bytes - col->color_offset)
            : 0u;
        if (byte_hi > max_data) byte_hi = max_data;
        uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            volatile uint8_t *ptr = (volatile uint8_t *)col->banks[b];
            if (!ptr) continue;
            for (size_t off = byte_lo; off < byte_hi; off += page) {
                uint8_t v = ptr[off];
                if (writable) ptr[off] = v;
            }
        }
    }
}

/* U7: Best-effort transparent huge-page hint across committed column banks. */
static inline bool dk_region_advise_hugepages(DkRegion *p) {
    if (!p || !p->vm_base) return false;
    p->is_huge_pages = true;
    if (p->is_stack_backed) return true;
#if defined(__linux__) && defined(MADV_HUGEPAGE) && \
    (defined(_GNU_SOURCE) || defined(_DEFAULT_SOURCE) || defined(__USE_MISC))
    for (uint32_t c = 0u; c < p->col_count; c++) {
        const DkColMapping *col = &p->cols[c];
        if (col->bank_committed_bytes == 0u) continue;
        uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < n_banks; b++) {
            uint8_t *base = dk_col_vm_base(col, b);
            if (base) (void)madvise(base, col->bank_committed_bytes, MADV_HUGEPAGE);
        }
    }
#endif
    return true;
}

/* M11: O(1) zero-copy affine move of an OwnedRegion slab; leaves `src` empty/inert. */
static inline DkRegion dk_region_move(DkRegion *src) {
    DkRegion out;
    memset(&out, 0, sizeof(out));
    if (!src || src->is_stack_backed) return out;
    out = *src;
    memset(src, 0, sizeof(*src));
    return out;
}

/* M17: O(1) zero-copy guard-paged VM ownership transfer (`dst.PageFlip(move src)`). */
static inline bool dk_region_page_flip_transfer(DkRegion *dst, DkRegion *src) {
    if (!dst || !src || dst == src || !src->vm_base ||
        src->is_stack_backed || dst->is_stack_backed ||
        src->is_persistent || dst->is_persistent ||
        src->is_shared_mem || dst->is_shared_mem ||
        src->is_shared_cap || dst->is_shared_cap) {
        return false;
    }
    if (dst->vm_base) {
        if (dst->col_count != src->col_count) {
            return false;
        }
        for (uint32_t i = 0u; i < src->col_count; i++) {
            if (dst->cols[i].elem_size != src->cols[i].elem_size ||
                dst->cols[i].flags != src->cols[i].flags) {
                return false;
            }
        }
        dk_region_free(dst);
    }
    *dst = *src;
    memset(src, 0, sizeof(*src));
    return true;
}

/* M17: O(1) zero-copy ping-pong VM ownership swap between two guard-paged slabs. */
static inline bool dk_region_page_flip_swap(DkRegion *a, DkRegion *b) {
    if (!a || !b || a == b || !a->vm_base || !b->vm_base ||
        a->is_stack_backed || b->is_stack_backed ||
        a->is_persistent || b->is_persistent ||
        a->is_shared_mem || b->is_shared_mem ||
        a->is_shared_cap || b->is_shared_cap ||
        a->col_count != b->col_count) {
        return false;
    }
    for (uint32_t i = 0u; i < a->col_count; i++) {
        if (a->cols[i].elem_size != b->cols[i].elem_size ||
            a->cols[i].flags != b->cols[i].flags) {
            return false;
        }
    }
    DkRegion tmp = *a;
    *a = *b;
    *b = tmp;
    return true;
}

/* -------------------------------------------------------------------------
 * O(1) Compacting Spawn, Destroy & Verified TryGet
 * ------------------------------------------------------------------------- */

static inline DkId dk_region_try_spawn_monotonic(DkRegion *p) {
    if (!p || !p->vm_base) return DK_ID_NONE;
    if (p->live_count >= p->capacity) {
        if (!dk_region_grow_linear(p)) return DK_ID_NONE;
    }
    uint32_t slot = p->live_count;
    if (slot >= p->committed_slots) {
        uint32_t next_commit = (p->capacity >= 4096u && slot <= p->capacity - 4096u)
            ? (slot + 4096u)
            : p->capacity;
        if (next_commit <= slot) next_commit = p->capacity;
        if (!dk_region_commit_slots(p, next_commit)) {
            return DK_ID_NONE;
        }
    }
    p->live_count = slot + 1u;
    uint32_t w = slot >> 6;
    if (w + 1u > p->high_water_word) p->high_water_word = w + 1u;
    dk_region_persist_counts(p);
    return dk_id_pack_monotonic(slot);
}

static inline DkId dk_region_spawn_monotonic(DkRegion *p) {
    return dk_region_try_spawn_monotonic(p);
}

static inline bool dk_region_try_get_monotonic(const DkRegion *p, DkId id, uint32_t *out_slot) {
    if (!p || id == DK_ID_NONE) return false;
    uint32_t slot = dk_id_slot_monotonic(id);
    if (slot >= p->live_count) return false;
    *out_slot = slot;
    return true;
}

static inline DkId dk_region_frame_spawn(DkRegion *p) {
    return dk_region_try_spawn_monotonic(p);
}

static inline DkId dk_region_try_spawn_frame(DkRegion *p) {
    return dk_region_try_spawn_monotonic(p);
}

/* M19: 1-instruction transient frame slab reset (caller enforces no cross-frame handle leaks). */
static inline void dk_region_frame_flip(DkRegion *p) {
    if (!p) return;
    p->live_count = 0u;
    p->high_water_word = 0u;
    p->frame_epoch++;
}

#define DK_REGION_FOREACH_LINEAR(PLANE_PTR, IDX_VAR, BODY) \
    do { \
        const DkRegion *_dk_lin_p = (PLANE_PTR); \
        uint32_t _dk_lin_n = _dk_lin_p->live_count; \
        for (uint32_t IDX_VAR = 0u; IDX_VAR < _dk_lin_n; IDX_VAR++) { \
            BODY \
        } \
    } while (0)

static inline DkId dk_region_try_spawn(DkRegion *p) {
    if (!p) return DK_ID_NONE;
    if (p->is_monotonic || p->is_frame) return dk_region_try_spawn_monotonic(p);
    for (int _attempt = 0; _attempt < 2; _attempt++) {
        for (uint32_t w2 = 0u; w2 < p->summary_l2_words; w2++) {
            uint64_t m2 = p->summary_l2[w2];
            if (m2 == 0ULL) continue;

            uint32_t b2   = dk_ctz64(m2);
            uint32_t w1   = (w2 << 6) | b2;
            if (w1 >= p->summary_l1_words || !p->summary_l1[w1]) return DK_ID_NONE;
            uint32_t b1   = dk_ctz64(p->summary_l1[w1]);
            uint32_t w    = (w1 << 6) | b1;
            if (w >= p->liveness_words) return DK_ID_NONE;
            uint64_t free_bits = ~(p->liveness[w] | p->retired[w]);
            if (!free_bits || p->live_count >= p->capacity) return DK_ID_NONE;
            uint32_t b0   = dk_ctz64(free_bits);
            uint32_t slot = (w << 6) | b0;
            if (!p->generations[slot] || p->generations[slot] > DK_EPOCH_MASK)
                return DK_ID_NONE;

            if (slot >= p->committed_slots) {
                /* Lazily commit in 4096-slot increments to amortize syscalls */
                uint32_t next_commit = (p->capacity >= 4096u && slot <= p->capacity - 4096u)
                    ? (slot + 4096u)
                    : p->capacity;
                if (!dk_region_commit_slots(p, next_commit)) {
                    return DK_ID_NONE;
                }
            }

            p->liveness[w] |= (1ULL << b0);
            if ((p->liveness[w] | p->retired[w]) == ~0ULL) {
                p->summary_l1[w1] &= ~(1ULL << b1);
                if (p->summary_l1[w1] == 0ULL) {
                    p->summary_l2[w2] &= ~(1ULL << b2);
                }
            }

            p->live_count++;
            if (w + 1u > p->high_water_word) {
                p->high_water_word = w + 1u;
            }

            dk_region_persist_counts(p);
            return dk_id_pack(slot, p->generations[slot]);
        }
        if (!p->is_resizable || !dk_region_grow_epoch_capacity(p)) break;
    }
    return DK_ID_NONE;
}

static inline DkId dk_region_spawn(DkRegion *p) {
    return dk_region_try_spawn(p);
}

static inline uint32_t dk_region_live_count(const DkRegion *p) {
    return p->live_count;
}

static inline uint32_t dk_region_retired_count(const DkRegion *p) {
    return p->retired_count;
}

static inline bool dk_region_try_get(const DkRegion *p, DkId id, uint32_t *out_slot) {
    if (!p || id == DK_ID_NONE) return false;
    if (p->is_monotonic || p->is_frame) return dk_region_try_get_monotonic(p, id, out_slot);
    uint32_t slot  = dk_id_slot(id);
    uint16_t epoch = dk_id_epoch(id);
    if (slot >= p->capacity) return false;

    uint64_t live_bit = (p->liveness[slot >> 6] >> (slot & 63u)) & 1ULL;
    if (!live_bit || p->generations[slot] != epoch) return false;

    *out_slot = slot;
    return true;
}

static inline bool dk_region_destroy(DkRegion *p, DkId id) {
    if (!p || p->is_monotonic || p->is_frame) return false;
    uint32_t slot = 0u;
    if (!p->live_count || !dk_region_try_get(p, id, &slot)) return false;
    if (p->delta_state && p->delta_on_destroy_fn) {
        p->delta_on_destroy_fn(p->delta_state, slot);
    }

    uint32_t w  = slot >> 6;
    uint32_t b0 = slot & 63u;
    uint32_t w1 = w >> 6;
    uint32_t b1 = w & 63u;
    uint32_t w2 = w1 >> 6;
    uint32_t b2 = w1 & 63u;

    p->liveness[w]     &= ~(1ULL << b0);
    if (p->generations[slot] == DK_EPOCH_MASK) {
        p->retired[w] |= (1ULL << b0);
        p->retired_count++;
    } else {
        p->generations[slot]++;
        p->summary_l1[w1] |= (1ULL << b1);
        p->summary_l2[w2] |= (1ULL << b2);
    }

    p->live_count--;
    dk_region_persist_counts(p);
    return true;
}

static inline uint32_t dk_bitcol_words(uint32_t cap) {
    return cap / 64u + (cap % 64u != 0u);
}

static inline bool dk_bitcol_get(const uint64_t *bits, uint32_t slot) {
    return ((bits[slot >> 6] >> (slot & 63u)) & UINT64_C(1)) != 0u;
}

static inline void dk_bitcol_set(uint64_t *bits, uint32_t slot, bool value) {
    uint64_t mask = UINT64_C(1) << (slot & 63u);
    if (value) bits[slot >> 6] |= mask;
    else bits[slot >> 6] &= ~mask;
}

static inline uint32_t dk_bitcol_popcount(const uint64_t *bits, uint32_t words) {
    uint32_t count = 0u;
    for (uint32_t i = 0u; i < words; i++) {
        uint64_t x = bits[i];
        x -= (x >> 1) & UINT64_C(0x5555555555555555);
        x = (x & UINT64_C(0x3333333333333333)) +
            ((x >> 2) & UINT64_C(0x3333333333333333));
        x = (x + (x >> 4)) & UINT64_C(0x0f0f0f0f0f0f0f0f);
        count += (uint32_t)((x * UINT64_C(0x0101010101010101)) >> 56);
    }
    return count;
}

static inline void dk_bitcol_and_words(uint64_t *dst, const uint64_t *a,
                                       const uint64_t *b, uint32_t words) {
    for (uint32_t i = 0u; i < words; i++) dst[i] = a[i] & b[i];
}

static inline void dk_bitcol_andnot_words(uint64_t *dst, const uint64_t *a,
                                          const uint64_t *b, uint32_t words) {
    for (uint32_t i = 0u; i < words; i++) dst[i] = a[i] & ~b[i];
}

/* M9: Portable arbitrary-width [PackedBits(1..64)] bit-field helpers for compaction. */
static inline uint64_t dk_region_packed_get_u64(const uint64_t *words, uint32_t slot, uint32_t width) {
    if (!words || width == 0u || width > 64u) return 0ULL;
    if (width == 64u) return words[slot];
    uint64_t bit_pos  = (uint64_t)slot * (uint64_t)width;
    size_t   word_idx = (size_t)(bit_pos >> 6);
    uint32_t bit_off  = (uint32_t)(bit_pos & 63ULL);
    uint64_t mask     = (UINT64_C(1) << width) - UINT64_C(1);
    uint64_t lo       = words[word_idx] >> bit_off;
    if (bit_off + width <= 64u) return lo & mask;
    uint32_t lo_bits  = 64u - bit_off;
    uint64_t hi       = words[word_idx + 1u] << lo_bits;
    return (lo | hi) & mask;
}

static inline void dk_region_packed_set_u64(uint64_t *words, uint32_t slot, uint32_t width, uint64_t val) {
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
    uint32_t lo_bits  = 64u - bit_off;
    uint32_t hi_bits  = width - lo_bits;
    uint64_t lo_mask  = ((UINT64_C(1) << lo_bits) - UINT64_C(1)) << bit_off;
    uint64_t hi_mask  = (UINT64_C(1) << hi_bits) - UINT64_C(1);
    words[word_idx]      = (words[word_idx] & ~lo_mask) | (v << bit_off);
    words[word_idx + 1u] = (words[word_idx + 1u] & ~hi_mask) | (v >> lo_bits);
}

typedef struct DkFkColRef {
    DkRegion *plane;
    uint32_t col_idx;
} DkFkColRef;

/* Requires quiescence: all external handles must be discarded and every FK
 * column must be listed exactly once. Scratch must not alias plane storage. */
static inline bool dk_region_compact(DkRegion *p, const DkFkColRef *fk_cols,
                                    uint32_t fk_count, uint32_t *scratch_remap,
                                    uint32_t scratch_cap) {
    if (!p || !p->vm_base || p->is_monotonic || p->is_frame || p->is_append_delta || !p->liveness ||
        p->frozen_col_mask || !scratch_remap || scratch_cap < p->capacity ||
        (fk_count && !fk_cols)) return false;
    for (uint32_t c = 0u; c < p->col_count; c++) {
        if (p->cols[c].flags & DK_COL_COMPRESSED) return false;
    }
    for (uint32_t k = 0u; k < fk_count; k++) {
        DkRegion *owner = fk_cols[k].plane;
        uint32_t c = fk_cols[k].col_idx;
        if (!owner || !owner->vm_base || c >= owner->col_count ||
            (owner->frozen_col_mask & (UINT64_C(1) << c)) ||
            (owner->cols[c].flags &
             ((uint32_t)DK_COL_BITPACKED | (uint32_t)DK_COL_PACKED_BITS |
              (uint32_t)DK_COL_COMPRESSED)) != 0u ||
            owner->cols[c].elem_size != sizeof(DkId)) return false;
        for (uint32_t j = 0u; j < k; j++) {
            if (fk_cols[j].plane == owner && fk_cols[j].col_idx == c) return false;
        }
    }

    uint32_t count = 0u;
    for (uint32_t s = 0u; s < p->capacity; s++) {
        scratch_remap[s] = (p->liveness[s >> 6] & (1ULL << (s & 63u)))
            ? count++ : UINT32_MAX;
    }

    for (uint32_t k = 0u; k < fk_count; k++) {
        DkRegion *owner = fk_cols[k].plane;
        DkColMapping *col = &owner->cols[fk_cols[k].col_idx];
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        for (uint32_t b = 0u; b < banks; b++) {
            if (owner->is_monotonic || owner->is_frame || !owner->liveness) {
                for (uint32_t slot = 0u; slot < owner->live_count; slot++) {
                    uint8_t *cell = col->banks[b] + (size_t)slot * sizeof(DkId);
                    DkId id;
                    memcpy(&id, cell, sizeof(id));
                    uint32_t old = dk_id_slot(id);
                    if (id != DK_ID_NONE && old < p->capacity &&
                        scratch_remap[old] != UINT32_MAX &&
                        dk_id_epoch(id) == p->generations[old]) {
                        id = dk_id_pack(scratch_remap[old], 1u);
                    } else {
                        id = DK_ID_NONE;
                    }
                    memcpy(cell, &id, sizeof(id));
                }
                continue;
            }
            for (uint32_t w = 0u; w < owner->high_water_word; w++) {
                uint64_t live = owner->liveness[w];
                while (live) {
                    uint32_t slot = (w << 6) | dk_ctz64(live);
                    live &= live - 1u;
                    uint8_t *cell = col->banks[b] + (size_t)slot * sizeof(DkId);
                    DkId id;
                    memcpy(&id, cell, sizeof(id));
                    uint32_t old = dk_id_slot(id);
                    if (id != DK_ID_NONE && old < p->capacity &&
                        scratch_remap[old] != UINT32_MAX &&
                        dk_id_epoch(id) == p->generations[old]) {
                        id = dk_id_pack(scratch_remap[old], 1u);
                    } else {
                        id = DK_ID_NONE;
                    }
                    memcpy(cell, &id, sizeof(id));
                }
            }
        }
    }

    for (uint32_t old = 0u; old < p->capacity; old++) {
        uint32_t dest = scratch_remap[old];
        if (dest == UINT32_MAX || dest == old) continue;
        for (uint32_t c = 0u; c < p->col_count; c++) {
            DkColMapping *col = &p->cols[c];
            uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
            if ((col->flags & (uint32_t)DK_COL_BITPACKED) != 0u) {
                for (uint32_t b = 0u; b < banks; b++) {
                    uint64_t *bits = (uint64_t *)(void *)col->banks[b];
                    bool bit_val = dk_bitcol_get(bits, old);
                    dk_bitcol_set(bits, dest, bit_val);
                }
            } else if ((col->flags & (uint32_t)DK_COL_PACKED_BITS) != 0u) {
                uint32_t w = DK_COL_PACKED_WIDTH(col->flags);
                if (w == 0u || w > 64u) w = 64u;
                for (uint32_t b = 0u; b < banks; b++) {
                    uint64_t *words = (uint64_t *)(void *)col->banks[b];
                    uint64_t pv = dk_region_packed_get_u64(words, old, w);
                    dk_region_packed_set_u64(words, dest, w, pv);
                }
            } else {
                for (uint32_t b = 0u; b < banks; b++) {
                    memmove(col->banks[b] + (size_t)dest * col->elem_size,
                            col->banks[b] + (size_t)old * col->elem_size, col->elem_size);
                }
            }
        }
    }
    uint32_t clear_limit = p->high_water_word * 64u;
    if (clear_limit > p->committed_slots) clear_limit = p->committed_slots;
    for (uint32_t c = 0u; c < p->col_count; c++) {
        DkColMapping *col = &p->cols[c];
        if (col->bank_committed_bytes == 0u) continue;
        uint32_t banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
        if ((col->flags & (uint32_t)DK_COL_BITPACKED) != 0u) {
            for (uint32_t b = 0u; b < banks; b++) {
                uint64_t *bits = (uint64_t *)(void *)col->banks[b];
                for (uint32_t s = count; s < clear_limit; s++) {
                    dk_bitcol_set(bits, s, false);
                }
            }
        } else if ((col->flags & (uint32_t)DK_COL_PACKED_BITS) != 0u) {
            uint32_t w = DK_COL_PACKED_WIDTH(col->flags);
            if (w == 0u || w > 64u) w = 64u;
            for (uint32_t b = 0u; b < banks; b++) {
                uint64_t *words = (uint64_t *)(void *)col->banks[b];
                for (uint32_t s = count; s < clear_limit; s++) {
                    dk_region_packed_set_u64(words, s, w, 0ULL);
                }
            }
        }
    }
    memset(p->liveness, 0, (size_t)p->liveness_words * sizeof(uint64_t));
    memset(p->retired, 0, (size_t)p->liveness_words * sizeof(uint64_t));
    memset(p->summary_l1, 0, (size_t)p->summary_l1_words * sizeof(uint64_t));
    memset(p->summary_l2, 0, (size_t)p->summary_l2_words * sizeof(uint64_t));
    for (uint32_t s = 0u; s < p->capacity; s++) p->generations[s] = 1u;
    for (uint32_t w = 0u; w < p->liveness_words; w++) {
        uint32_t base = w << 6;
        if (count >= base + 64u) p->liveness[w] = ~0ULL;
        else if (count > base) p->liveness[w] = (1ULL << (count - base)) - 1u;
        if (p->liveness[w] != ~0ULL) p->summary_l1[w >> 6] |= 1ULL << (w & 63u);
    }
    for (uint32_t w = 0u; w < p->summary_l1_words; w++) {
        if (p->summary_l1[w]) p->summary_l2[w >> 6] |= 1ULL << (w & 63u);
    }
    p->live_count = count;
    p->retired_count = 0u;
    p->high_water_word = (count + 63u) / 64u;
    dk_region_persist_counts(p);
    return true;
}

/* Zero-malloc quiescent compaction helper: uses a 4 KiB stack remap table for
 * capacities <= 1024 slots, and a transient OS VM reservation for larger slabs. */
static inline bool dk_region_compact_auto(DkRegion *p, const DkFkColRef *fk_cols,
                                          uint32_t fk_count) {
    if (!p || !p->vm_base || p->capacity == 0u) return false;
    if (p->capacity <= 1024u) {
        uint32_t stack_remap[1024];
        return dk_region_compact(p, fk_cols, fk_count, stack_remap, 1024u);
    }
    if (p->capacity > DK_MAX_SLOTS) return false;
    size_t raw_bytes = (size_t)p->capacity * sizeof(uint32_t);
    size_t gran = dk_os_page_granularity();
    size_t bytes = dk_align_up(raw_bytes, gran);
    uint32_t *remap = (uint32_t *)dk_vm_reserve(bytes);
    if (!remap) return false;
    if (!dk_vm_commit(remap, bytes)) {
        dk_vm_release(remap, bytes);
        return false;
    }
    bool ok = dk_region_compact(p, fk_cols, fk_count, remap, p->capacity);
    dk_vm_release(remap, bytes);
    return ok;
}

/* -------------------------------------------------------------------------
 * Column Pointer Accessors (Guaranteed Non-Aliasing SoA Arrays)
 * ------------------------------------------------------------------------- */

static inline void *dk_region_col_ptr(const DkRegion *p, uint32_t col_idx) {
    return (void *)p->cols[col_idx].banks[0];
}

static inline void *dk_region_tmr_bank(const DkRegion *p, uint32_t col_idx, uint32_t bank) {
    return (void *)p->cols[col_idx].banks[bank];
}

/* Chunk ranges own their chains; do not mutate a range during iteration. */
#define DK_CHUNK_SLOTS 8u

typedef struct DkChunkNode {
    DK_ALIGNAS(64) uint32_t items[DK_CHUNK_SLOTS];
    uint32_t count;
    DkId next;
    uint32_t pad[6];
} DkChunkNode;

typedef struct DkChunkRange {
    DkId head, tail;
    uint32_t len;
} DkChunkRange;

typedef struct DkChunkPool {
    DkRegion plane;
    uint32_t max_chunks;
} DkChunkPool;

static_assert(sizeof(DkChunkNode) == 64u, "chunk must occupy one cache line");

static inline bool dk_chunk_pool_init(DkChunkPool *pool, uint32_t max_chunks) {
    if (!pool) return false;
    pool->max_chunks = 0u;
    const DkColSpec spec = {sizeof(DkChunkNode), DK_COL_NORMAL};
    if (!dk_region_init(&pool->plane, max_chunks, &spec, 1u, false)) return false;
    pool->max_chunks = max_chunks;
    return true;
}

static inline void dk_chunk_pool_free(DkChunkPool *pool) {
    if (!pool) return;
    dk_region_free(&pool->plane);
    pool->max_chunks = 0u;
}

static inline bool dk_chunk_push(DkChunkPool *pool, DkChunkRange *range, uint32_t item) {
    if (!pool || !range || range->len == UINT32_MAX) return false;
    DkChunkNode *nodes = (DkChunkNode *)dk_region_col_ptr(&pool->plane, 0u);
    DkChunkNode *tail = NULL;
    if (range->tail != DK_ID_NONE) {
        uint32_t slot;
        if (!dk_region_try_get(&pool->plane, range->tail, &slot)) return false;
        tail = &nodes[slot];
    }
    if (!tail || tail->count == DK_CHUNK_SLOTS) {
        if (pool->plane.live_count >= pool->max_chunks) return false;
        DkId id = dk_region_try_spawn(&pool->plane);
        if (id == DK_ID_NONE) return false;
        DkChunkNode *node = &nodes[dk_id_slot(id)];
        node->count = 0u;
        node->next = DK_ID_NONE;
        if (tail) tail->next = id;
        else range->head = id;
        range->tail = id;
        tail = node;
    }
    tail->items[tail->count++] = item;
    range->len++;
    return true;
}

static inline bool dk_chunk_get(const DkChunkPool *pool, const DkChunkRange *range,
                                uint32_t index, uint32_t *out_item) {
    if (!pool || !range || !out_item || index >= range->len) return false;
    const DkChunkNode *nodes = (const DkChunkNode *)dk_region_col_ptr(&pool->plane, 0u);
    DkId id = range->head;
    while (id != DK_ID_NONE) {
        uint32_t slot;
        if (!dk_region_try_get(&pool->plane, id, &slot)) return false;
        const DkChunkNode *node = &nodes[slot];
        if (index < node->count) {
            *out_item = node->items[index];
            return true;
        }
        index -= node->count;
        id = node->next;
    }
    return false;
}

static inline void dk_chunk_clear(DkChunkPool *pool, DkChunkRange *range) {
    if (!pool || !range) return;
    DkChunkNode *nodes = (DkChunkNode *)dk_region_col_ptr(&pool->plane, 0u);
    DkId id = range->head;
    while (id != DK_ID_NONE) {
        uint32_t slot;
        if (!dk_region_try_get(&pool->plane, id, &slot)) break;
        DkId next = nodes[slot].next;
        (void)dk_region_destroy(&pool->plane, id);
        id = next;
    }
    range->head = range->tail = DK_ID_NONE;
    range->len = 0u;
}

#define DK_CHUNK_FOREACH(POOL_PTR, RANGE_PTR, ITEM_VAR, BODY)                   \
    do {                                                                        \
        const DkChunkPool *dk_pool__ = (POOL_PTR);                              \
        const DkChunkRange *dk_range__ = (RANGE_PTR);                           \
        const DkChunkNode *dk_nodes__ =                                        \
            (const DkChunkNode *)dk_region_col_ptr(&dk_pool__->plane, 0u);       \
        for (DkId dk_id__ = dk_range__->head; dk_id__ != DK_ID_NONE; ) {       \
            const DkChunkNode *dk_node__ = &dk_nodes__[dk_id_slot(dk_id__)];    \
            for (uint32_t dk_i__ = 0u; dk_i__ < dk_node__->count; dk_i__++) {  \
                uint32_t ITEM_VAR = dk_node__->items[dk_i__];                   \
                BODY                                                            \
            }                                                                   \
            dk_id__ = dk_node__->next;                                         \
        }                                                                       \
    } while (0)

/* M5: Zero-malloc guard-paged staging builder for contiguous SliceRange<R> handles. */
typedef struct DkSliceBuilder {
    DkId    *items;
    size_t   vm_bytes;
    uint32_t capacity;
    uint32_t len;
} DkSliceBuilder;

static inline bool dk_slice_builder_init(DkSliceBuilder *sb, uint32_t capacity) {
    if (!sb || capacity == 0u || capacity > DK_MAX_SLOTS) return false;
    memset(sb, 0, sizeof(*sb));
    size_t gran = dk_os_page_granularity();
    size_t data_bytes = (size_t)capacity * sizeof(DkId);
    if (data_bytes > SIZE_MAX - (gran - 1u)) return false;
    size_t mapped = dk_align_up(data_bytes, gran);
    void *vm = dk_vm_reserve(mapped);
    if (!vm) return false;
    if (!dk_vm_commit(vm, mapped)) {
        dk_vm_release(vm, mapped);
        return false;
    }
    sb->items = (DkId *)vm;
    sb->vm_bytes = mapped;
    sb->capacity = capacity;
    sb->len = 0u;
    return true;
}

static inline void dk_slice_builder_free(DkSliceBuilder *sb) {
    if (!sb) return;
    if (sb->items) {
        dk_vm_release(sb->items, sb->vm_bytes);
    }
    memset(sb, 0, sizeof(*sb));
}

static inline bool dk_slice_builder_push(DkSliceBuilder *sb, DkId item) {
    if (!sb || !sb->items || sb->len >= sb->capacity) return false;
    sb->items[sb->len++] = item;
    return true;
}

static inline bool dk_slice_builder_get(const DkSliceBuilder *sb, uint32_t index, DkId *out_item) {
    if (!sb || !sb->items || !out_item || index >= sb->len) return false;
    *out_item = sb->items[index];
    return true;
}

static inline void dk_slice_builder_reset(DkSliceBuilder *sb) {
    if (!sb) return;
    sb->len = 0u;
}

/* -------------------------------------------------------------------------
 * [Tmr] Branchless 3-Cycle Majority Voting & Deterministic SEU Scrubbing
 * ------------------------------------------------------------------------- */

static inline uint32_t dk_tmr_vote_u32(uint32_t a, uint32_t b, uint32_t c) {
    return (a & b) | (b & c) | (a & c);
}

static inline uint32_t dk_region_cascade_sweep(DkRegion *child, uint32_t fk_col_idx,
                                               const DkRegion *parent) {
    if (!child || !child->vm_base || child->is_monotonic || child->is_frame || !child->liveness ||
        !parent || !parent->vm_base ||
        fk_col_idx >= child->col_count ||
        child->cols[fk_col_idx].elem_size != sizeof(DkId)) return 0u;
    DkColMapping *col = &child->cols[fk_col_idx];
    uint32_t reclaimed = 0u;
    for (uint32_t w = 0u; w < child->high_water_word; w++) {
        uint64_t live = child->liveness[w];
        while (live) {
            uint32_t slot = (w << 6) | dk_ctz64(live);
            live &= live - 1u;
            DkId ids[3];
            memcpy(&ids[0], col->banks[0] + (size_t)slot * sizeof(DkId), sizeof(DkId));
            if (col->flags & DK_COL_TMR) {
                memcpy(&ids[1], col->banks[1] + (size_t)slot * sizeof(DkId), sizeof(DkId));
                memcpy(&ids[2], col->banks[2] + (size_t)slot * sizeof(DkId), sizeof(DkId));
                ids[0] = dk_tmr_vote_u32(ids[0], ids[1], ids[2]);
            }
            uint32_t ignored;
            bool parent_alive = (parent->is_monotonic || parent->is_frame)
                ? dk_region_try_get_monotonic(parent, ids[0], &ignored)
                : dk_region_try_get(parent, ids[0], &ignored);
            if (!parent_alive &&
                dk_region_destroy(child, dk_id_pack(slot, child->generations[slot])))
                reclaimed++;
        }
    }
    return reclaimed;
}

typedef struct DkRegionSnapshot {
    DkRegion *target;
    uint64_t write_mask;
    uint32_t saved_live_count;
    uint32_t saved_retired_count;
    uint32_t saved_high_water;
    uint32_t saved_committed_slots;
    uint8_t *shadow_vm;
    size_t shadow_bytes;
} DkRegionSnapshot;

static inline bool dk_region_snapshot_is_active(const DkRegionSnapshot *snap) {
    return snap && snap->shadow_vm != NULL;
}

/* Exclusive access is required until commit/rollback. The caller must include
 * every modified column in the mask, discard handles created during a rollback,
 * and not free the plane or start another snapshot before finishing this one.
 * Rollback retains any physical pages committed during the snapshot for reuse. */
static inline bool dk_region_snapshot_begin(DkRegion *p, uint64_t write_col_mask,
                                            DkRegionSnapshot *snap) {
    if (!p || !p->vm_base || p->is_monotonic || p->is_frame || p->is_resizable ||
        !p->liveness || !snap ||
        (p->col_count < 64u && (write_col_mask >> p->col_count))) return false;
    memset(snap, 0, sizeof(*snap));
    size_t gran = dk_os_page_granularity();
    size_t words = p->committed_slots / 64u;
    size_t bytes = ((size_t)p->summary_l1_words + p->summary_l2_words +
                    2u * words) * sizeof(uint64_t) +
                   (size_t)p->committed_slots * sizeof(uint16_t);
    for (uint32_t c = 0u; c < p->col_count; c++) {
        if (!(write_col_mask & (UINT64_C(1) << c))) continue;
        size_t banks = (p->cols[c].flags & DK_COL_TMR) ? 3u : 1u;
        size_t col_bytes = dk_col_data_bytes(p->committed_slots, p->cols[c].elem_size,
                                             p->cols[c].flags);
        if (col_bytes > (SIZE_MAX - bytes) / banks) return false;
        bytes += col_bytes * banks;
    }
    if (bytes == 0u) bytes = gran;
    if (bytes > SIZE_MAX - (gran - 1u)) return false;
    size_t mapped = dk_align_up(bytes, gran);
    uint8_t *shadow = (uint8_t *)dk_vm_reserve(mapped);
    if (!shadow) return false;
    if (!dk_vm_commit(shadow, mapped)) {
        dk_vm_release(shadow, mapped);
        return false;
    }
    snap->target = p;
    snap->write_mask = write_col_mask;
    snap->saved_live_count = p->live_count;
    snap->saved_retired_count = p->retired_count;
    snap->saved_high_water = p->high_water_word;
    snap->saved_committed_slots = p->committed_slots;
    snap->shadow_vm = shadow;
    snap->shadow_bytes = mapped;

    size_t off = 0u;
#define DK_SNAPSHOT_SAVE(src, len) do { size_t n_ = (len); \
    memcpy(shadow + off, (src), n_); off += n_; } while (0)
    DK_SNAPSHOT_SAVE(p->summary_l2, (size_t)p->summary_l2_words * sizeof(uint64_t));
    DK_SNAPSHOT_SAVE(p->summary_l1, (size_t)p->summary_l1_words * sizeof(uint64_t));
    DK_SNAPSHOT_SAVE(p->liveness, words * sizeof(uint64_t));
    DK_SNAPSHOT_SAVE(p->retired, words * sizeof(uint64_t));
    DK_SNAPSHOT_SAVE(p->generations, (size_t)p->committed_slots * sizeof(uint16_t));
    for (uint32_t c = 0u; c < p->col_count; c++) {
        if (!(write_col_mask & (UINT64_C(1) << c))) continue;
        uint32_t banks = (p->cols[c].flags & DK_COL_TMR) ? 3u : 1u;
        size_t col_bytes = dk_col_data_bytes(p->committed_slots, p->cols[c].elem_size,
                                             p->cols[c].flags);
        for (uint32_t b = 0u; b < banks; b++)
            DK_SNAPSHOT_SAVE(p->cols[c].banks[b], col_bytes);
    }
#undef DK_SNAPSHOT_SAVE
    return true;
}

static inline void dk_region_snapshot_commit(DkRegionSnapshot *snap) {
    if (!snap || !snap->shadow_vm) return;
    dk_vm_release(snap->shadow_vm, snap->shadow_bytes);
    memset(snap, 0, sizeof(*snap));
}

/* Restore region metadata & WriteMask columns from shadow WITHOUT releasing shadow_vm,
 * so repeated `r.Rollback()` calls or subsequent error exits remain active until scope exit. */
static inline bool dk_region_snapshot_restore(DkRegionSnapshot *snap) {
    if (!snap || !snap->shadow_vm) return false;
    DkRegion *p = snap->target;
    if (p->frozen_col_mask & snap->write_mask) return false;
    size_t words = snap->saved_committed_slots / 64u;
    size_t off = 0u;
#define DK_SNAPSHOT_RESTORE(dst, len) do { size_t n_ = (len); \
    memcpy((dst), snap->shadow_vm + off, n_); off += n_; } while (0)
    DK_SNAPSHOT_RESTORE(p->summary_l2, (size_t)p->summary_l2_words * sizeof(uint64_t));
    DK_SNAPSHOT_RESTORE(p->summary_l1, (size_t)p->summary_l1_words * sizeof(uint64_t));
    DK_SNAPSHOT_RESTORE(p->liveness, words * sizeof(uint64_t));
    DK_SNAPSHOT_RESTORE(p->retired, words * sizeof(uint64_t));
    DK_SNAPSHOT_RESTORE(p->generations, (size_t)snap->saved_committed_slots * sizeof(uint16_t));
    for (uint32_t w = (uint32_t)words; w < p->committed_slots / 64u; w++) {
        p->liveness[w] = 0u;
        p->retired[w] = 0u;
    }
    for (uint32_t s = snap->saved_committed_slots; s < p->committed_slots; s++)
        p->generations[s] = 1u;
    for (uint32_t c = 0u; c < p->col_count; c++) {
        if (!(snap->write_mask & (UINT64_C(1) << c))) continue;
        uint32_t banks = (p->cols[c].flags & DK_COL_TMR) ? 3u : 1u;
        size_t col_bytes = dk_col_data_bytes(snap->saved_committed_slots, p->cols[c].elem_size,
                                             p->cols[c].flags);
        for (uint32_t b = 0u; b < banks; b++)
            DK_SNAPSHOT_RESTORE(p->cols[c].banks[b], col_bytes);
    }
#undef DK_SNAPSHOT_RESTORE
    p->live_count = snap->saved_live_count;
    p->retired_count = snap->saved_retired_count;
    p->high_water_word = snap->saved_high_water;
    p->committed_slots = snap->saved_committed_slots;
    dk_region_persist_counts(p);
    return true;
}

static inline bool dk_region_snapshot_rollback(DkRegionSnapshot *snap) {
    if (!dk_region_snapshot_restore(snap)) return false;
    dk_region_snapshot_commit(snap);
    return true;
}

static inline uint64_t dk_tmr_vote_u64(uint64_t a, uint64_t b, uint64_t c) {
    return (a & b) | (b & c) | (a & c);
}

static inline float dk_tmr_read_f32(
    const uint32_t * DK_RESTRICT bank_a,
    const uint32_t * DK_RESTRICT bank_b,
    const uint32_t * DK_RESTRICT bank_c,
    uint32_t slot
) {
    uint32_t voted = dk_tmr_vote_u32(bank_a[slot], bank_b[slot], bank_c[slot]);
    float out;
    memcpy(&out, &voted, sizeof(out));
    return out;
}

static inline void dk_tmr_write_f32(
    uint32_t * DK_RESTRICT bank_a,
    uint32_t * DK_RESTRICT bank_b,
    uint32_t * DK_RESTRICT bank_c,
    uint32_t slot,
    float val
) {
    uint32_t bits;
    memcpy(&bits, &val, sizeof(bits));
    bank_a[slot] = bits;
    bank_b[slot] = bits;
    bank_c[slot] = bits;
}

/* Deterministic scrub sweep across live slots; heals any single-bank SEU bit-flip. */
static inline uint32_t dk_tmr_scrub_col_u32(DkRegion *p, uint32_t col_idx) {
    uint32_t * DK_RESTRICT a = (uint32_t *)p->cols[col_idx].banks[0];
    uint32_t * DK_RESTRICT b = (uint32_t *)p->cols[col_idx].banks[1];
    uint32_t * DK_RESTRICT c = (uint32_t *)p->cols[col_idx].banks[2];
    uint32_t repairs = 0u;

    if (p->is_monotonic || p->is_frame || !p->liveness) {
        const uint32_t n = p->live_count;
        for (uint32_t idx = 0u; idx < n; idx++) {
            uint32_t va = a[idx], vb = b[idx], vc = c[idx];
            if ((va ^ vb) | (vb ^ vc)) {
                uint32_t maj = dk_tmr_vote_u32(va, vb, vc);
                a[idx] = maj;
                b[idx] = maj;
                c[idx] = maj;
                repairs++;
            }
        }
        return repairs;
    }

    const uint64_t * DK_RESTRICT liv = p->liveness;
    const uint32_t max_w = p->high_water_word;

    for (uint32_t w = 0u; w < max_w; w++) {
        uint64_t word = liv[w];
        if (word == 0ULL) continue;
        uint32_t base = w << 6;
        if (word == ~0ULL) {
            for (uint32_t i = 0u; i < 64u; i++) {
                uint32_t idx = base + i;
                uint32_t va = a[idx], vb = b[idx], vc = c[idx];
                if ((va ^ vb) | (vb ^ vc)) {
                    uint32_t maj = dk_tmr_vote_u32(va, vb, vc);
                    a[idx] = maj;
                    b[idx] = maj;
                    c[idx] = maj;
                    repairs++;
                }
            }
        } else {
            while (word != 0ULL) {
                uint32_t idx = base + dk_ctz64(word);
                word &= (word - 1ULL);
                uint32_t va = a[idx], vb = b[idx], vc = c[idx];
                if ((va ^ vb) | (vb ^ vc)) {
                    uint32_t maj = dk_tmr_vote_u32(va, vb, vc);
                    a[idx] = maj;
                    b[idx] = maj;
                    c[idx] = maj;
                    repairs++;
                }
            }
        }
    }
    return repairs;
}

/* -------------------------------------------------------------------------
 * Dual-Path TZCNT + Dense Unmasked SIMD Iteration Macro (Spec Section 4.4)
 *
 * Usage:
 *   DK_REGION_FOREACH_BLOCK(plane_ptr, w, base, word, {
 *       // Dense 64-slot fast path: slots [base .. base + 64) are ALL live!
 *       for (uint32_t i = 0; i < 64; i++) { ... }
 *   }, {
 *       // Sparse TZCNT+BLSR path: `idx` is each live slot index
 *       uint32_t idx = base + bit; ...
 *   });
 * ------------------------------------------------------------------------- */

#define DK_REGION_FOREACH_BLOCK(PLANE_PTR, W_VAR, BASE_VAR, WORD_VAR, DENSE_BODY, SPARSE_SLOT_BODY) \
    do {                                                                                           \
        const uint64_t * DK_RESTRICT dk_liv__ = (PLANE_PTR)->liveness;                             \
        const uint32_t dk_max_w__ = (PLANE_PTR)->high_water_word;                                  \
        for (uint32_t W_VAR = 0u; W_VAR < dk_max_w__; W_VAR++) {                                   \
            uint64_t WORD_VAR = dk_liv__[W_VAR];                                                   \
            if (WORD_VAR == 0ULL) continue;                                                        \
            const uint32_t BASE_VAR = W_VAR << 6;                                                  \
            if (WORD_VAR == ~0ULL) {                                                               \
                DENSE_BODY                                                                         \
            } else {                                                                               \
                while (WORD_VAR != 0ULL) {                                                         \
                    const uint32_t bit = dk_ctz64(WORD_VAR);                                       \
                    WORD_VAR &= (WORD_VAR - 1ULL);                                                 \
                    SPARSE_SLOT_BODY                                                               \
                }                                                                                  \
            }                                                                                      \
        }                                                                                          \
    } while (0)

/* -------------------------------------------------------------------------
 * Fixed-storage work-stealing worker pool for `parallel` / Kahn pipeline waves.
 *
 * A dispatch is synchronous: `jobs` and each argument may be stack-owned and
 * remain valid until `dk_par_dispatch` / `dk_par_dispatch_checked` returns.
 * Worker records, bounded Chase-Lev deques, and synchronization state are
 * static; the pool itself performs zero heap allocation (`malloc`-free).
 * Since this is a header-only static pool, every translation unit owns a
 * distinct pool; place pool calls in one implementation translation unit when
 * process-wide sharing is required. `dk_par_touch_numa_region` provides opt-in
 * parallel first-touch page commitment across active pool workers.
 * ------------------------------------------------------------------------- */

typedef void (*DkParFn)(void *arg);
typedef struct DkParJob { DkParFn fn; void *arg; } DkParJob;

#define DK_PAR_HAVE_WORK_STEALING   1
#define DK_PAR_HAVE_OPTIMAL_WORKERS 1
#define DK_PAR_HAVE_TRAP_CAPTURE    1
#ifndef DK_PAR_DEQUE_CAP
#define DK_PAR_DEQUE_CAP 256u
#endif
#define DK_PAR_DEQUE_MASK ((DK_PAR_DEQUE_CAP) - 1u)
#ifndef DK_PAR_SPIN_ITERS
#define DK_PAR_SPIN_ITERS 256u
#endif
#ifndef DK_PAR_MIN_WORK_PER_WORKER
#define DK_PAR_MIN_WORK_PER_WORKER 1024u
#endif
#if (DK_PAR_DEQUE_CAP < 16u) || (((DK_PAR_DEQUE_CAP) & ((DK_PAR_DEQUE_CAP) - 1u)) != 0u)
#error "DK_PAR_DEQUE_CAP must be a power of two >= 16"
#endif

#ifndef DK_PAR_MAX_WORKERS
#define DK_PAR_MAX_WORKERS 64u
#endif
#if DK_PAR_MAX_WORKERS < 1
#error "DK_PAR_MAX_WORKERS must include the dispatching thread"
#endif
#define DK_PAR_POOL_THREAD_CAP ((DK_PAR_MAX_WORKERS) > 1 ? (DK_PAR_MAX_WORKERS) - 1 : 0)

static inline void dk_cpu_pause(void) {
#if defined(__x86_64__) || defined(__i386__) || defined(_M_X64) || defined(_M_IX86)
    _mm_pause();
#elif defined(_MSC_VER) && defined(_M_ARM64)
    __yield();
#elif defined(__aarch64__)
    __asm__ __volatile__("yield" : : : "memory");
#else
    (void)0;
#endif
}

#if defined(__cplusplus)
#define DK_PAR_ATOMIC_U32 std::atomic<uint32_t>
#define DK_PAR_ATOMIC_I64 std::atomic<int64_t>
#define DK_PAR_ATOMIC_INIT(v) { v }
#elif defined(_WIN32)
#define DK_PAR_ATOMIC_U32 volatile LONG
#define DK_PAR_ATOMIC_I64 volatile LONG64
#define DK_PAR_ATOMIC_INIT(v) (v)
#else
#define DK_PAR_ATOMIC_U32 _Atomic(uint32_t)
#define DK_PAR_ATOMIC_I64 _Atomic(int64_t)
#define DK_PAR_ATOMIC_INIT(v) (v)
#endif

static inline void dk_par_trap(void) { abort(); }
static inline void dk_par_shutdown(void);
static inline void dk_par_pool_shutdown(void);

#ifdef __cplusplus
static inline uint32_t dk_par_atomic_load(DK_PAR_ATOMIC_U32 *p) {
    return p->load(std::memory_order_acquire);
}
static inline void dk_par_atomic_store(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    p->store(v, std::memory_order_release);
}
static inline uint32_t dk_par_atomic_fetch_add(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return p->fetch_add(v, std::memory_order_relaxed);
}
static inline bool dk_par_atomic_is_lock_free(DK_PAR_ATOMIC_U32 *p) {
    return p->is_lock_free();
}
static inline bool dk_par_atomic_i64_is_lock_free(DK_PAR_ATOMIC_I64 *p) {
    return p->is_lock_free();
}
static inline bool dk_par_atomic_cas(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return p->compare_exchange_weak(*expected, desired,
                                    std::memory_order_relaxed, std::memory_order_relaxed);
}

static inline uint32_t dk_par_u32_load_rlx(DK_PAR_ATOMIC_U32 *p) {
    return p->load(std::memory_order_relaxed);
}
static inline uint32_t dk_par_u32_load_acq(DK_PAR_ATOMIC_U32 *p) {
    return p->load(std::memory_order_acquire);
}
static inline uint32_t dk_par_u32_load_seq(DK_PAR_ATOMIC_U32 *p) {
    return p->load(std::memory_order_seq_cst);
}
static inline void dk_par_u32_store_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    p->store(v, std::memory_order_relaxed);
}
static inline void dk_par_u32_store_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    p->store(v, std::memory_order_release);
}
static inline void dk_par_u32_store_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    p->store(v, std::memory_order_seq_cst);
}
static inline bool dk_par_u32_cas_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return p->compare_exchange_strong(*expected, desired,
                                      std::memory_order_relaxed, std::memory_order_relaxed);
}
static inline bool dk_par_u32_cas_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return p->compare_exchange_strong(*expected, desired,
                                      std::memory_order_acq_rel, std::memory_order_acquire);
}
static inline bool dk_par_u32_cas_seq(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return p->compare_exchange_strong(*expected, desired,
                                      std::memory_order_seq_cst, std::memory_order_seq_cst);
}
static inline uint32_t dk_par_u32_fetch_add_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return p->fetch_add(v, std::memory_order_relaxed);
}
static inline uint32_t dk_par_u32_fetch_add_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return p->fetch_add(v, std::memory_order_acq_rel);
}
static inline uint32_t dk_par_u32_fetch_add_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return p->fetch_add(v, std::memory_order_seq_cst);
}
static inline uint32_t dk_par_u32_fetch_sub_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return p->fetch_sub(v, std::memory_order_relaxed);
}
static inline uint32_t dk_par_u32_fetch_sub_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return p->fetch_sub(v, std::memory_order_acq_rel);
}
static inline uint32_t dk_par_u32_fetch_sub_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return p->fetch_sub(v, std::memory_order_seq_cst);
}

static inline int64_t dk_par_i64_load_rlx(DK_PAR_ATOMIC_I64 *p) {
    return p->load(std::memory_order_relaxed);
}
static inline int64_t dk_par_i64_load_acq(DK_PAR_ATOMIC_I64 *p) {
    return p->load(std::memory_order_acquire);
}
static inline int64_t dk_par_i64_load_seq(DK_PAR_ATOMIC_I64 *p) {
    return p->load(std::memory_order_seq_cst);
}
static inline void dk_par_i64_store_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    p->store(v, std::memory_order_relaxed);
}
static inline void dk_par_i64_store_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    p->store(v, std::memory_order_release);
}
static inline void dk_par_i64_store_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    p->store(v, std::memory_order_seq_cst);
}
static inline bool dk_par_i64_cas_rlx(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return p->compare_exchange_strong(*expected, desired,
                                      std::memory_order_relaxed, std::memory_order_relaxed);
}
static inline bool dk_par_i64_cas_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return p->compare_exchange_strong(*expected, desired,
                                      std::memory_order_acq_rel, std::memory_order_acquire);
}
static inline bool dk_par_i64_cas_seq(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return p->compare_exchange_strong(*expected, desired,
                                      std::memory_order_seq_cst, std::memory_order_seq_cst);
}
static inline int64_t dk_par_i64_fetch_add_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return p->fetch_add(v, std::memory_order_relaxed);
}
static inline int64_t dk_par_i64_fetch_add_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return p->fetch_add(v, std::memory_order_acq_rel);
}
static inline int64_t dk_par_i64_fetch_add_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return p->fetch_add(v, std::memory_order_seq_cst);
}
static inline int64_t dk_par_i64_fetch_sub_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return p->fetch_sub(v, std::memory_order_relaxed);
}
static inline int64_t dk_par_i64_fetch_sub_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return p->fetch_sub(v, std::memory_order_acq_rel);
}
static inline int64_t dk_par_i64_fetch_sub_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return p->fetch_sub(v, std::memory_order_seq_cst);
}
#elif defined(_WIN32)
static inline uint32_t dk_par_atomic_load(DK_PAR_ATOMIC_U32 *p) {
    return (uint32_t)InterlockedCompareExchange(p, 0, 0);
}
static inline void dk_par_atomic_store(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    (void)InterlockedExchange(p, (LONG)v);
}
static inline uint32_t dk_par_atomic_fetch_add(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return (uint32_t)InterlockedExchangeAdd(p, (LONG)v);
}
static inline bool dk_par_atomic_is_lock_free(DK_PAR_ATOMIC_U32 *p) {
    (void)p;
    return true;
}
static inline bool dk_par_atomic_i64_is_lock_free(DK_PAR_ATOMIC_I64 *p) {
    (void)p;
    return true;
}
static inline bool dk_par_atomic_cas(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    LONG previous = InterlockedCompareExchange(p, (LONG)desired, (LONG)*expected);
    if ((uint32_t)previous == *expected) return true;
    *expected = (uint32_t)previous;
    return false;
}

static inline uint32_t dk_par_u32_load_rlx(DK_PAR_ATOMIC_U32 *p) {
    return (uint32_t)InterlockedCompareExchange(p, 0, 0);
}
static inline uint32_t dk_par_u32_load_acq(DK_PAR_ATOMIC_U32 *p) {
    return (uint32_t)InterlockedCompareExchange(p, 0, 0);
}
static inline uint32_t dk_par_u32_load_seq(DK_PAR_ATOMIC_U32 *p) {
    return (uint32_t)InterlockedCompareExchange(p, 0, 0);
}
static inline void dk_par_u32_store_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    (void)InterlockedExchange(p, (LONG)v);
}
static inline void dk_par_u32_store_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    (void)InterlockedExchange(p, (LONG)v);
}
static inline void dk_par_u32_store_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    (void)InterlockedExchange(p, (LONG)v);
}
static inline bool dk_par_u32_cas_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return dk_par_atomic_cas(p, expected, desired);
}
static inline bool dk_par_u32_cas_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return dk_par_atomic_cas(p, expected, desired);
}
static inline bool dk_par_u32_cas_seq(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return dk_par_atomic_cas(p, expected, desired);
}
static inline uint32_t dk_par_u32_fetch_add_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return (uint32_t)InterlockedExchangeAdd(p, (LONG)v);
}
static inline uint32_t dk_par_u32_fetch_add_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return (uint32_t)InterlockedExchangeAdd(p, (LONG)v);
}
static inline uint32_t dk_par_u32_fetch_add_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return (uint32_t)InterlockedExchangeAdd(p, (LONG)v);
}
static inline uint32_t dk_par_u32_fetch_sub_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    uint32_t neg_u = 0u - v;
    LONG neg_l = 0;
    memcpy(&neg_l, &neg_u, sizeof(neg_l));
    return (uint32_t)InterlockedExchangeAdd(p, neg_l);
}
static inline uint32_t dk_par_u32_fetch_sub_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return dk_par_u32_fetch_sub_seq(p, v);
}
static inline uint32_t dk_par_u32_fetch_sub_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return dk_par_u32_fetch_sub_seq(p, v);
}

static inline int64_t dk_par_i64_load_seq(DK_PAR_ATOMIC_I64 *p) {
    return (int64_t)InterlockedCompareExchange64(p, 0, 0);
}
static inline int64_t dk_par_i64_load_rlx(DK_PAR_ATOMIC_I64 *p) {
    return dk_par_i64_load_seq(p);
}
static inline int64_t dk_par_i64_load_acq(DK_PAR_ATOMIC_I64 *p) {
    return dk_par_i64_load_seq(p);
}
static inline void dk_par_i64_store_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
#if defined(_M_X64) || defined(_M_ARM64)
    (void)InterlockedExchange64(p, (LONG64)v);
#else
    LONG64 cur = *p;
    for (;;) {
        LONG64 prev = InterlockedCompareExchange64(p, (LONG64)v, cur);
        if (prev == cur) break;
        cur = prev;
    }
#endif
}
static inline void dk_par_i64_store_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    dk_par_i64_store_seq(p, v);
}
static inline void dk_par_i64_store_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    dk_par_i64_store_seq(p, v);
}
static inline bool dk_par_i64_cas_seq(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    LONG64 previous = InterlockedCompareExchange64(p, (LONG64)desired, (LONG64)*expected);
    if ((int64_t)previous == *expected) return true;
    *expected = (int64_t)previous;
    return false;
}
static inline bool dk_par_i64_cas_rlx(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return dk_par_i64_cas_seq(p, expected, desired);
}
static inline bool dk_par_i64_cas_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return dk_par_i64_cas_seq(p, expected, desired);
}
static inline int64_t dk_par_i64_fetch_add_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
#if defined(_M_X64) || defined(_M_ARM64)
    return (int64_t)InterlockedExchangeAdd64(p, (LONG64)v);
#else
    LONG64 cur = *p;
    for (;;) {
        uint64_t sum_u = (uint64_t)cur + (uint64_t)v;
        LONG64 next = 0;
        memcpy(&next, &sum_u, sizeof(next));
        LONG64 prev = InterlockedCompareExchange64(p, next, cur);
        if (prev == cur) return (int64_t)prev;
        cur = prev;
    }
#endif
}
static inline int64_t dk_par_i64_fetch_add_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return dk_par_i64_fetch_add_seq(p, v);
}
static inline int64_t dk_par_i64_fetch_add_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return dk_par_i64_fetch_add_seq(p, v);
}
static inline int64_t dk_par_i64_fetch_sub_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    uint64_t neg_u = 0ULL - (uint64_t)v;
    int64_t neg_i = 0;
    memcpy(&neg_i, &neg_u, sizeof(neg_i));
    return dk_par_i64_fetch_add_seq(p, neg_i);
}
static inline int64_t dk_par_i64_fetch_sub_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return dk_par_i64_fetch_sub_seq(p, v);
}
static inline int64_t dk_par_i64_fetch_sub_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return dk_par_i64_fetch_sub_seq(p, v);
}
#else
static inline uint32_t dk_par_atomic_load(DK_PAR_ATOMIC_U32 *p) {
    return atomic_load_explicit(p, memory_order_acquire);
}
static inline void dk_par_atomic_store(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    atomic_store_explicit(p, v, memory_order_release);
}
static inline uint32_t dk_par_atomic_fetch_add(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return atomic_fetch_add_explicit(p, v, memory_order_relaxed);
}
static inline bool dk_par_atomic_is_lock_free(DK_PAR_ATOMIC_U32 *p) {
    return atomic_is_lock_free(p);
}
static inline bool dk_par_atomic_i64_is_lock_free(DK_PAR_ATOMIC_I64 *p) {
    return atomic_is_lock_free(p);
}
static inline bool dk_par_atomic_cas(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return atomic_compare_exchange_weak_explicit(p, expected, desired,
                                                 memory_order_relaxed, memory_order_relaxed);
}

static inline uint32_t dk_par_u32_load_rlx(DK_PAR_ATOMIC_U32 *p) {
    return atomic_load_explicit(p, memory_order_relaxed);
}
static inline uint32_t dk_par_u32_load_acq(DK_PAR_ATOMIC_U32 *p) {
    return atomic_load_explicit(p, memory_order_acquire);
}
static inline uint32_t dk_par_u32_load_seq(DK_PAR_ATOMIC_U32 *p) {
    return atomic_load_explicit(p, memory_order_seq_cst);
}
static inline void dk_par_u32_store_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    atomic_store_explicit(p, v, memory_order_relaxed);
}
static inline void dk_par_u32_store_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    atomic_store_explicit(p, v, memory_order_release);
}
static inline void dk_par_u32_store_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    atomic_store_explicit(p, v, memory_order_seq_cst);
}
static inline bool dk_par_u32_cas_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return atomic_compare_exchange_strong_explicit(p, expected, desired,
                                                   memory_order_relaxed, memory_order_relaxed);
}
static inline bool dk_par_u32_cas_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return atomic_compare_exchange_strong_explicit(p, expected, desired,
                                                   memory_order_acq_rel, memory_order_acquire);
}
static inline bool dk_par_u32_cas_seq(DK_PAR_ATOMIC_U32 *p, uint32_t *expected, uint32_t desired) {
    return atomic_compare_exchange_strong_explicit(p, expected, desired,
                                                   memory_order_seq_cst, memory_order_seq_cst);
}
static inline uint32_t dk_par_u32_fetch_add_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return atomic_fetch_add_explicit(p, v, memory_order_relaxed);
}
static inline uint32_t dk_par_u32_fetch_add_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return atomic_fetch_add_explicit(p, v, memory_order_acq_rel);
}
static inline uint32_t dk_par_u32_fetch_add_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return atomic_fetch_add_explicit(p, v, memory_order_seq_cst);
}
static inline uint32_t dk_par_u32_fetch_sub_rlx(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return atomic_fetch_sub_explicit(p, v, memory_order_relaxed);
}
static inline uint32_t dk_par_u32_fetch_sub_acq_rel(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return atomic_fetch_sub_explicit(p, v, memory_order_acq_rel);
}
static inline uint32_t dk_par_u32_fetch_sub_seq(DK_PAR_ATOMIC_U32 *p, uint32_t v) {
    return atomic_fetch_sub_explicit(p, v, memory_order_seq_cst);
}

static inline int64_t dk_par_i64_load_rlx(DK_PAR_ATOMIC_I64 *p) {
    return atomic_load_explicit(p, memory_order_relaxed);
}
static inline int64_t dk_par_i64_load_acq(DK_PAR_ATOMIC_I64 *p) {
    return atomic_load_explicit(p, memory_order_acquire);
}
static inline int64_t dk_par_i64_load_seq(DK_PAR_ATOMIC_I64 *p) {
    return atomic_load_explicit(p, memory_order_seq_cst);
}
static inline void dk_par_i64_store_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    atomic_store_explicit(p, v, memory_order_relaxed);
}
static inline void dk_par_i64_store_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    atomic_store_explicit(p, v, memory_order_release);
}
static inline void dk_par_i64_store_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    atomic_store_explicit(p, v, memory_order_seq_cst);
}
static inline bool dk_par_i64_cas_rlx(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return atomic_compare_exchange_strong_explicit(p, expected, desired,
                                                   memory_order_relaxed, memory_order_relaxed);
}
static inline bool dk_par_i64_cas_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return atomic_compare_exchange_strong_explicit(p, expected, desired,
                                                   memory_order_acq_rel, memory_order_acquire);
}
static inline bool dk_par_i64_cas_seq(DK_PAR_ATOMIC_I64 *p, int64_t *expected, int64_t desired) {
    return atomic_compare_exchange_strong_explicit(p, expected, desired,
                                                   memory_order_seq_cst, memory_order_seq_cst);
}
static inline int64_t dk_par_i64_fetch_add_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return atomic_fetch_add_explicit(p, v, memory_order_relaxed);
}
static inline int64_t dk_par_i64_fetch_add_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return atomic_fetch_add_explicit(p, v, memory_order_acq_rel);
}
static inline int64_t dk_par_i64_fetch_add_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return atomic_fetch_add_explicit(p, v, memory_order_seq_cst);
}
static inline int64_t dk_par_i64_fetch_sub_rlx(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return atomic_fetch_sub_explicit(p, v, memory_order_relaxed);
}
static inline int64_t dk_par_i64_fetch_sub_acq_rel(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return atomic_fetch_sub_explicit(p, v, memory_order_acq_rel);
}
static inline int64_t dk_par_i64_fetch_sub_seq(DK_PAR_ATOMIC_I64 *p, int64_t v) {
    return atomic_fetch_sub_explicit(p, v, memory_order_seq_cst);
}
#endif

#if !defined(_WIN32) && defined(__linux__) && \
    (!defined(__GLIBC__) || defined(__USE_MISC)) && \
    defined(SYS_futex) && defined(FUTEX_WAIT_PRIVATE) && defined(FUTEX_WAKE_PRIVATE)
#define DK_PAR_USE_LINUX_FUTEX 1
#else
#define DK_PAR_USE_LINUX_FUTEX 0
#endif

#ifdef _WIN32
typedef HANDLE DkThread;
typedef BOOL (WINAPI *DkWaitOnAddressFn)(volatile VOID *, PVOID, SIZE_T, DWORD);
typedef VOID (WINAPI *DkWakeByAddressSingleFn)(PVOID);
typedef VOID (WINAPI *DkWakeByAddressAllFn)(PVOID);

static SRWLOCK                 dk_par_gate = SRWLOCK_INIT;
static SRWLOCK                 dk_par_dispatch_lock = SRWLOCK_INIT;
static SRWLOCK                 dk_par_futex_lock = SRWLOCK_INIT;
static CONDITION_VARIABLE      dk_par_futex_cv = CONDITION_VARIABLE_INIT;
static HMODULE                 dk_par_win_synch_mod;
static DkWaitOnAddressFn       dk_par_fn_wait_on_addr;
static DkWakeByAddressSingleFn dk_par_fn_wake_single;
static DkWakeByAddressAllFn    dk_par_fn_wake_all;
static bool                    dk_par_win_synch_probed;
static bool                    dk_par_win_have_woa;
static HANDLE                  dk_par_threads[DK_PAR_POOL_THREAD_CAP ? DK_PAR_POOL_THREAD_CAP : 1];
#define DK_PAR_TLS DK_TLS
#else
typedef pthread_t DkThread;
static pthread_mutex_t dk_par_gate = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t dk_par_dispatch_lock = PTHREAD_MUTEX_INITIALIZER;
#if !DK_PAR_USE_LINUX_FUTEX
static pthread_mutex_t dk_par_futex_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t  dk_par_futex_cv = PTHREAD_COND_INITIALIZER;
#endif
static pthread_t dk_par_threads[DK_PAR_POOL_THREAD_CAP ? DK_PAR_POOL_THREAD_CAP : 1];
#define DK_PAR_TLS DK_TLS
#endif

#if defined(_MSC_VER) && !defined(__clang__)
#pragma warning(push)
#pragma warning(disable: 4324)
#endif
typedef struct DkParWorkerSlot {
    DK_ALIGNAS(64) DK_PAR_ATOMIC_U32 wake_epoch;
    DK_PAR_ATOMIC_U32 sleeping;
    uint32_t          worker_id;            /* 1..DK_PAR_POOL_THREAD_CAP (0 = caller) */
    uint32_t          observed_generation;  /* preserves existing diagnostic field */
} DkParWorkerSlot;

typedef struct DkParDeque {
    DK_ALIGNAS(64) DK_PAR_ATOMIC_I64 top;
    DK_ALIGNAS(64) DK_PAR_ATOMIC_I64 bottom;
    DK_ALIGNAS(64) DK_PAR_ATOMIC_U32 ring[DK_PAR_DEQUE_CAP];
} DkParDeque;
#if defined(_MSC_VER) && !defined(__clang__)
#pragma warning(pop)
#endif

typedef struct DkParTrapState {
    bool        trapped;
    uint32_t    job_index;
    uint32_t    trap_code;
    const char *message;
} DkParTrapState;

typedef struct DkParCatchFrame {
    jmp_buf              env;
    volatile uint32_t    trap_code;
    const char *volatile trap_message;
} DkParCatchFrame;

static DkParWorkerSlot dk_par_worker_slots[DK_PAR_POOL_THREAD_CAP ? DK_PAR_POOL_THREAD_CAP : 1];
static DkParDeque      dk_par_deques[DK_PAR_MAX_WORKERS];
static DK_PAR_TLS bool dk_par_in_callback;
static DK_PAR_TLS DkParCatchFrame *dk_par_tls_catch_frame;
static bool dk_par_started;
#if (defined(DK_SINGLE_THREAD_DETERMINISTIC) && DK_SINGLE_THREAD_DETERMINISTIC) || \
    (defined(DK_PAR_DETERMINISTIC) && DK_PAR_DETERMINISTIC)
#define DK_PAR_FORCE_DETERMINISTIC 1
static bool dk_par_deterministic = true;
#else
#define DK_PAR_FORCE_DETERMINISTIC 0
static bool dk_par_deterministic;
#endif
static bool dk_par_config_loaded;
static bool dk_par_exit_registered;
static uint32_t dk_par_thread_count;
static uint32_t dk_par_worker_limit = DK_PAR_MAX_WORKERS;

DK_STATIC_ALIGNAS(64) DK_PAR_ATOMIC_U32 dk_par_stopping_flag = DK_PAR_ATOMIC_INIT(0);
DK_STATIC_ALIGNAS(64) DK_PAR_ATOMIC_U32 dk_par_pending       = DK_PAR_ATOMIC_INIT(0);
DK_STATIC_ALIGNAS(64) DK_PAR_ATOMIC_U32 dk_par_done_sleeping = DK_PAR_ATOMIC_INIT(0);
DK_STATIC_ALIGNAS(64) DK_PAR_ATOMIC_U32 dk_par_overflow_next = DK_PAR_ATOMIC_INIT(0);
DK_STATIC_ALIGNAS(64) DK_PAR_ATOMIC_U32 dk_par_trap_min_index = DK_PAR_ATOMIC_INIT(UINT32_MAX);

DK_STATIC_ALIGNAS(64) DkParJob *dk_par_jobs;
static uint32_t    dk_par_job_count;
static uint32_t    dk_par_active_workers;
static bool        dk_par_capture_traps;
static uint32_t    dk_par_trap_code;
static const char *dk_par_trap_message;

#if DK_HAVE_LINUX_MPK
static bool dk_par_mpk_enabled;
DK_STATIC_ALIGNAS(64) uint32_t dk_par_dispatch_pkru;
#endif

#ifdef _WIN32
static inline void dk_par_gate_lock(void) { AcquireSRWLockExclusive(&dk_par_gate); }
static inline void dk_par_gate_unlock(void) { ReleaseSRWLockExclusive(&dk_par_gate); }
static inline void dk_par_dispatch_lock_acquire(void) { AcquireSRWLockExclusive(&dk_par_dispatch_lock); }
static inline void dk_par_dispatch_lock_release(void) { ReleaseSRWLockExclusive(&dk_par_dispatch_lock); }

static inline void dk_par_init_win_synch(void) {
    if (dk_par_win_synch_probed) return;
    dk_par_win_synch_probed = true;
    HMODULE mod = LoadLibraryA("api-ms-win-core-synch-l1-2-0.dll");
    if (!mod) return;
    FARPROC p_wait = GetProcAddress(mod, "WaitOnAddress");
    FARPROC p_one  = GetProcAddress(mod, "WakeByAddressSingle");
    FARPROC p_all  = GetProcAddress(mod, "WakeByAddressAll");
    if (p_wait && p_one && p_all &&
        sizeof(p_wait) == sizeof(dk_par_fn_wait_on_addr) &&
        sizeof(p_one) == sizeof(dk_par_fn_wake_single) &&
        sizeof(p_all) == sizeof(dk_par_fn_wake_all)) {
        if (!dk_par_win_synch_mod) {
            dk_par_win_synch_mod = mod;
        }
        memcpy(&dk_par_fn_wait_on_addr, &p_wait, sizeof(dk_par_fn_wait_on_addr));
        memcpy(&dk_par_fn_wake_single, &p_one, sizeof(dk_par_fn_wake_single));
        memcpy(&dk_par_fn_wake_all, &p_all, sizeof(dk_par_fn_wake_all));
        dk_par_win_have_woa = true;
    } else {
        (void)FreeLibrary(mod);
    }
}

static inline void dk_par_futex_wait(DK_PAR_ATOMIC_U32 *addr, uint32_t expected) {
    if (dk_par_win_have_woa) {
        uint32_t cmp = expected;
        (void)dk_par_fn_wait_on_addr((volatile VOID *)addr, (PVOID)&cmp, sizeof(uint32_t), INFINITE);
        return;
    }
    AcquireSRWLockExclusive(&dk_par_futex_lock);
    if (dk_par_u32_load_seq(addr) == expected) {
        if (!SleepConditionVariableSRW(&dk_par_futex_cv, &dk_par_futex_lock, INFINITE, 0)) {
            ReleaseSRWLockExclusive(&dk_par_futex_lock);
            dk_par_trap();
        }
    }
    ReleaseSRWLockExclusive(&dk_par_futex_lock);
}

static inline void dk_par_futex_wake_one(DK_PAR_ATOMIC_U32 *addr) {
    if (dk_par_win_have_woa) {
        dk_par_fn_wake_single((PVOID)(void *)(uintptr_t)addr);
        return;
    }
    AcquireSRWLockExclusive(&dk_par_futex_lock);
    ReleaseSRWLockExclusive(&dk_par_futex_lock);
    WakeAllConditionVariable(&dk_par_futex_cv);
}

static inline void dk_par_futex_wake_all(DK_PAR_ATOMIC_U32 *addr) {
    if (dk_par_win_have_woa) {
        dk_par_fn_wake_all((PVOID)(void *)(uintptr_t)addr);
        return;
    }
    AcquireSRWLockExclusive(&dk_par_futex_lock);
    ReleaseSRWLockExclusive(&dk_par_futex_lock);
    WakeAllConditionVariable(&dk_par_futex_cv);
}
#else
static inline void dk_par_gate_lock(void) {
    if (pthread_mutex_lock(&dk_par_gate) != 0) dk_par_trap();
}
static inline void dk_par_gate_unlock(void) {
    if (pthread_mutex_unlock(&dk_par_gate) != 0) dk_par_trap();
}
static inline void dk_par_dispatch_lock_acquire(void) {
    if (pthread_mutex_lock(&dk_par_dispatch_lock) != 0) dk_par_trap();
}
static inline void dk_par_dispatch_lock_release(void) {
    if (pthread_mutex_unlock(&dk_par_dispatch_lock) != 0) dk_par_trap();
}

static inline void dk_par_futex_wait(DK_PAR_ATOMIC_U32 *addr, uint32_t expected) {
#if DK_PAR_USE_LINUX_FUTEX
    (void)syscall(SYS_futex, (uint32_t *)(void *)(uintptr_t)addr,
                  (int)FUTEX_WAIT_PRIVATE, (uint32_t)expected,
                  (const void *)NULL, (uint32_t *)NULL, 0);
#else
    if (pthread_mutex_lock(&dk_par_futex_lock) != 0) dk_par_trap();
    if (dk_par_u32_load_seq(addr) == expected) {
        if (pthread_cond_wait(&dk_par_futex_cv, &dk_par_futex_lock) != 0) {
            (void)pthread_mutex_unlock(&dk_par_futex_lock);
            dk_par_trap();
        }
    }
    if (pthread_mutex_unlock(&dk_par_futex_lock) != 0) dk_par_trap();
#endif
}

static inline void dk_par_futex_wake_one(DK_PAR_ATOMIC_U32 *addr) {
#if DK_PAR_USE_LINUX_FUTEX
    (void)syscall(SYS_futex, (uint32_t *)(void *)(uintptr_t)addr,
                  (int)FUTEX_WAKE_PRIVATE, 1,
                  (const void *)NULL, (uint32_t *)NULL, 0);
#else
    (void)addr;
    if (pthread_mutex_lock(&dk_par_futex_lock) != 0) dk_par_trap();
    if (pthread_cond_broadcast(&dk_par_futex_cv) != 0) dk_par_trap();
    if (pthread_mutex_unlock(&dk_par_futex_lock) != 0) dk_par_trap();
#endif
}

static inline void dk_par_futex_wake_all(DK_PAR_ATOMIC_U32 *addr) {
#if DK_PAR_USE_LINUX_FUTEX
    (void)syscall(SYS_futex, (uint32_t *)(void *)(uintptr_t)addr,
                  (int)FUTEX_WAKE_PRIVATE, (int)INT32_MAX,
                  (const void *)NULL, (uint32_t *)NULL, 0);
#else
    (void)addr;
    if (pthread_mutex_lock(&dk_par_futex_lock) != 0) dk_par_trap();
    if (pthread_cond_broadcast(&dk_par_futex_cv) != 0) dk_par_trap();
    if (pthread_mutex_unlock(&dk_par_futex_lock) != 0) dk_par_trap();
#endif
}
#endif

static inline bool dk_par_in_checked_dispatch(void) {
    return dk_par_tls_catch_frame != NULL;
}

static inline void dk_par_raise_trap(uint32_t code, const char *message) {
    uint32_t norm_code = (code == 0u) ? 1u : code;
    DkParCatchFrame *frame = dk_par_tls_catch_frame;
    if (frame != NULL) {
        frame->trap_code = norm_code;
        frame->trap_message = message;
        longjmp(frame->env, 1);
    }
    dk_par_trap();
}

static inline void dk_par_invoke(DkParJob *job) {
    bool was_inside = dk_par_in_callback;
    dk_par_in_callback = true;
    job->fn(job->arg);
    dk_par_in_callback = was_inside;
}

static inline bool dk_par_invoke_checked_one(
    const DkParJob *job,
    uint32_t *out_code,
    const char **out_msg
) {
    DkParCatchFrame frame;
    DkParCatchFrame *volatile prev_frame = dk_par_tls_catch_frame;
    volatile bool prev_in_cb = dk_par_in_callback;
    const DkParJob *volatile vjob = job;
    uint32_t *volatile v_out_code = out_code;
    const char **volatile v_out_msg = out_msg;
#if DK_HAVE_LINUX_MPK
    volatile uint32_t saved_job_pkru = dk_par_mpk_enabled ? dk_x86_rdpkru() : 0u;
#endif

    frame.trap_code = 0u;
    frame.trap_message = NULL;
    dk_par_tls_catch_frame = &frame;
    dk_par_in_callback = true;

    if (setjmp(frame.env) == 0) {
        vjob->fn(vjob->arg);
        dk_par_tls_catch_frame = prev_frame;
        dk_par_in_callback = prev_in_cb;
        return true;
    }

#if DK_HAVE_LINUX_MPK
    if (dk_par_mpk_enabled) {
        dk_x86_wrpkru(saved_job_pkru);
    }
#endif
    dk_par_tls_catch_frame = prev_frame;
    dk_par_in_callback = prev_in_cb;
    if (v_out_code != NULL) {
        *v_out_code = (frame.trap_code == 0u) ? 1u : frame.trap_code;
    }
    if (v_out_msg != NULL) {
        *v_out_msg = frame.trap_message;
    }
    return false;
}

/* -------------------------------------------------------------------------
 * Chase-Lev Bounded Static Work-Stealing Deque Operations (R025)
 * ------------------------------------------------------------------------- */

typedef enum DkParStealResult {
    DK_PAR_STEAL_EMPTY = 0,
    DK_PAR_STEAL_OK    = 1,
    DK_PAR_STEAL_ABORT = 2
} DkParStealResult;

static inline bool dk_par_deque_push_bottom(DkParDeque *dq, uint32_t job_idx) {
    int64_t b = dk_par_i64_load_rlx(&dq->bottom);
    int64_t t = dk_par_i64_load_acq(&dq->top);
    if (b - t >= (int64_t)DK_PAR_DEQUE_CAP) {
        return false;
    }
    dk_par_u32_store_rlx(&dq->ring[(uint64_t)b & (uint64_t)DK_PAR_DEQUE_MASK], job_idx);
    dk_par_i64_store_seq(&dq->bottom, b + 1);
    return true;
}

static inline bool dk_par_deque_pop_bottom(DkParDeque *dq, uint32_t *out_idx) {
    int64_t b = dk_par_i64_load_rlx(&dq->bottom) - 1;
    dk_par_i64_store_seq(&dq->bottom, b);
    int64_t t = dk_par_i64_load_seq(&dq->top);
    if (t < b) {
        *out_idx = dk_par_u32_load_rlx(&dq->ring[(uint64_t)b & (uint64_t)DK_PAR_DEQUE_MASK]);
        return true;
    }
    if (t == b) {
        uint32_t item = dk_par_u32_load_rlx(&dq->ring[(uint64_t)b & (uint64_t)DK_PAR_DEQUE_MASK]);
        int64_t expected_t = t;
        bool won = dk_par_i64_cas_seq(&dq->top, &expected_t, t + 1);
        dk_par_i64_store_seq(&dq->bottom, t + 1);
        if (won) {
            *out_idx = item;
            return true;
        }
        return false;
    }
    dk_par_i64_store_seq(&dq->bottom, t);
    return false;
}

static inline DkParStealResult dk_par_deque_steal(DkParDeque *dq, uint32_t *out_idx) {
    int64_t t = dk_par_i64_load_seq(&dq->top);
    int64_t b = dk_par_i64_load_seq(&dq->bottom);
    if (t >= b) {
        return DK_PAR_STEAL_EMPTY;
    }
    uint32_t item = dk_par_u32_load_rlx(&dq->ring[(uint64_t)t & (uint64_t)DK_PAR_DEQUE_MASK]);
    int64_t expected_t = t;
    if (!dk_par_i64_cas_seq(&dq->top, &expected_t, t + 1)) {
        return DK_PAR_STEAL_ABORT;
    }
    *out_idx = item;
    return DK_PAR_STEAL_OK;
}

static inline void dk_par_execute_wave_job(uint32_t job_idx) {
    if (!dk_par_capture_traps) {
        dk_par_invoke(&dk_par_jobs[job_idx]);
        return;
    }
    uint32_t cur_min = dk_par_u32_load_acq(&dk_par_trap_min_index);
    if (job_idx >= cur_min) {
        return;
    }
    uint32_t code = 0u;
    const char *msg = NULL;
    if (!dk_par_invoke_checked_one(&dk_par_jobs[job_idx], &code, &msg)) {
        dk_par_gate_lock();
        uint32_t locked_min = dk_par_u32_load_rlx(&dk_par_trap_min_index);
        if (job_idx < locked_min) {
            dk_par_trap_code = (code == 0u) ? 1u : code;
            dk_par_trap_message = msg;
            dk_par_u32_store_rel(&dk_par_trap_min_index, job_idx);
        }
        dk_par_gate_unlock();
    }
}

static inline void dk_par_run_worker(uint32_t worker_id) {
    DkParDeque *my_dq = &dk_par_deques[worker_id];
    const uint32_t total_jobs = dk_par_job_count;
    const uint32_t n_active = dk_par_active_workers;
    const bool capture = dk_par_capture_traps;

    for (;;) {
        uint32_t job_idx = 0u;

        /* 1. LIFO owner pop from local Chase-Lev deque */
        if (dk_par_deque_pop_bottom(my_dq, &job_idx)) {
            dk_par_execute_wave_job(job_idx);
            continue;
        }

        /* 2. Claim overflow batch (up to 16) when wave exceeds seeded deques */
        uint32_t ov = dk_par_u32_load_acq(&dk_par_overflow_next);
        if (ov < total_jobs) {
            bool claimed = false;
            while (ov < total_jobs) {
                if (capture) {
                    uint32_t cur_min = dk_par_u32_load_acq(&dk_par_trap_min_index);
                    if (ov >= cur_min) {
                        if (dk_par_u32_cas_seq(&dk_par_overflow_next, &ov, total_jobs)) {
                            ov = total_jobs;
                            break;
                        }
                        continue;
                    }
                }
                uint32_t rem = total_jobs - ov;
                uint32_t batch = (rem > 16u) ? 16u : rem;
                if (dk_par_u32_cas_seq(&dk_par_overflow_next, &ov, ov + batch)) {
                    for (uint32_t j = ov + 1u; j < ov + batch; j++) {
                        if (!dk_par_deque_push_bottom(my_dq, j)) {
                            dk_par_execute_wave_job(j);
                        }
                    }
                    job_idx = ov;
                    claimed = true;
                    break;
                }
            }
            if (claimed) {
                dk_par_execute_wave_job(job_idx);
                continue;
            }
        }

        /* 3. FIFO steal from victims (worker_id + 1 + step) % active_workers */
        bool stole = false;
        if (n_active > 1u) {
            for (uint32_t step = 0u; step < n_active - 1u; ) {
                uint32_t victim = (worker_id + 1u + step) % n_active;
                DkParStealResult sr = dk_par_deque_steal(&dk_par_deques[victim], &job_idx);
                if (sr == DK_PAR_STEAL_OK) {
                    stole = true;
                    break;
                }
                if (sr == DK_PAR_STEAL_ABORT) {
                    dk_cpu_pause();
                    continue;
                }
                step++;
            }
        }
        if (stole) {
            dk_par_execute_wave_job(job_idx);
            continue;
        }

        if (dk_par_u32_load_seq(&dk_par_overflow_next) >= total_jobs) {
            break;
        }
    }
}

static inline uint32_t dk_par_cpu_count(void) {
#ifdef _WIN32
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    return si.dwNumberOfProcessors ? (uint32_t)si.dwNumberOfProcessors : 1u;
#else
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    return n > 0 ? (uint32_t)n : 1u;
#endif
}

static inline void dk_par_load_config(void) {
    dk_par_gate_lock();
    if (!dk_par_config_loaded) {
        dk_par_config_loaded = true;
#ifdef _WIN32
        dk_par_init_win_synch();
#endif
#if !DK_PAR_FORCE_DETERMINISTIC
        const char *single = getenv("DEKKER_SINGLE_THREAD");
        if (single && single[0] != '\0') {
            dk_par_deterministic =
                strcmp(single, "1") == 0 || strcmp(single, "true") == 0 ||
                strcmp(single, "yes") == 0 || strcmp(single, "on") == 0;
        }
#endif
        const char *workers = getenv("DK_PAR_WORKERS");
        if (workers && workers[0] != '\0') {
            char *end = NULL;
            unsigned long value = strtoul(workers, &end, 10);
            if (end != workers && *end == '\0' && value >= 1u &&
                value <= (unsigned long)DK_PAR_MAX_WORKERS) {
                dk_par_worker_limit = (uint32_t)value;
            }
        }
#if DK_HAVE_LINUX_MPK
        {
            long pk = syscall(SYS_pkey_alloc, 0UL, 0UL);
            if (pk >= 0) {
                (void)syscall(SYS_pkey_free, pk);
                dk_par_mpk_enabled = true;
            }
        }
#endif
    }
    dk_par_gate_unlock();
}

#ifdef _WIN32
static DWORD WINAPI dk_par_pool_entry(LPVOID raw) {
#else
static void *dk_par_pool_entry(void *raw) {
#endif
    DkParWorkerSlot *slot = (DkParWorkerSlot *)raw;
    uint32_t seen = 0u;
    slot->observed_generation = seen;

    for (;;) {
        uint32_t cur_epoch = dk_par_u32_load_acq(&slot->wake_epoch);
        if (cur_epoch == seen && dk_par_u32_load_acq(&dk_par_stopping_flag) == 0u) {
            uint32_t spin_budget = (uint32_t)(DK_PAR_SPIN_ITERS);
            for (uint32_t spin = 0u; spin < spin_budget; spin++) {
                dk_cpu_pause();
                cur_epoch = dk_par_u32_load_acq(&slot->wake_epoch);
                if (cur_epoch != seen || dk_par_u32_load_acq(&dk_par_stopping_flag) != 0u) {
                    break;
                }
            }
            while (cur_epoch == seen && dk_par_u32_load_acq(&dk_par_stopping_flag) == 0u) {
                dk_par_u32_store_seq(&slot->sleeping, 1u);
                cur_epoch = dk_par_u32_load_seq(&slot->wake_epoch);
                if (cur_epoch == seen && dk_par_u32_load_seq(&dk_par_stopping_flag) == 0u) {
                    dk_par_futex_wait(&slot->wake_epoch, seen);
                }
                dk_par_u32_store_rlx(&slot->sleeping, 0u);
                cur_epoch = dk_par_u32_load_acq(&slot->wake_epoch);
            }
        }

        if (dk_par_u32_load_acq(&dk_par_stopping_flag) != 0u) {
#ifdef _WIN32
            return 0;
#else
            return NULL;
#endif
        }

        seen = cur_epoch;
        slot->observed_generation = seen;

#if DK_HAVE_LINUX_MPK
        uint32_t saved_worker_pkru = 0u;
        bool use_mpk = dk_par_mpk_enabled;
        if (use_mpk) {
            saved_worker_pkru = dk_x86_rdpkru();
            dk_x86_wrpkru(dk_par_dispatch_pkru);
        }
#endif
        dk_par_run_worker(slot->worker_id);
#if DK_HAVE_LINUX_MPK
        if (use_mpk) {
            dk_x86_wrpkru(saved_worker_pkru);
        }
#endif

        if (dk_par_u32_fetch_sub_seq(&dk_par_pending, 1u) == 1u) {
            if (dk_par_u32_load_seq(&dk_par_done_sleeping) != 0u) {
                dk_par_futex_wake_one(&dk_par_pending);
            }
        }
    }
}

static inline void dk_par_atexit_shutdown(void) {
    if (!dk_par_in_callback) dk_par_shutdown();
}

static inline void dk_par_ensure_started(void) {
    if (dk_par_started) return;
    if (!dk_par_atomic_is_lock_free(&dk_par_pending) ||
        !dk_par_atomic_is_lock_free(&dk_par_overflow_next) ||
        !dk_par_atomic_i64_is_lock_free(&dk_par_deques[0].top)) {
        dk_par_trap();
    }
    uint32_t cpus = dk_par_cpu_count();
    uint32_t n = cpus > 1u ? cpus - 1u : 0u;
    uint32_t pool_cap = (uint32_t)(DK_PAR_POOL_THREAD_CAP);
    if (n > pool_cap) n = pool_cap;
    if (n >= dk_par_worker_limit) n = dk_par_worker_limit - 1u;

    dk_par_u32_store_seq(&dk_par_stopping_flag, 0u);
    dk_par_u32_store_rlx(&dk_par_pending, 0u);
    dk_par_u32_store_rlx(&dk_par_done_sleeping, 0u);
    dk_par_u32_store_rlx(&dk_par_overflow_next, 0u);

    if (!dk_par_exit_registered) {
        if (atexit(dk_par_atexit_shutdown) != 0) dk_par_trap();
        dk_par_exit_registered = true;
    }

    uint32_t spawned = 0u;
    for (uint32_t i = 0u; i < n; i++) {
        dk_par_u32_store_rlx(&dk_par_worker_slots[i].wake_epoch, 0u);
        dk_par_u32_store_rlx(&dk_par_worker_slots[i].sleeping, 0u);
        dk_par_worker_slots[i].worker_id = i + 1u;
        dk_par_worker_slots[i].observed_generation = 0u;
#ifdef _WIN32
        dk_par_threads[i] = CreateThread(NULL, 0, dk_par_pool_entry,
                                         &dk_par_worker_slots[i], 0, NULL);
        if (!dk_par_threads[i]) dk_par_trap();
#else
        if (pthread_create(&dk_par_threads[i], NULL, dk_par_pool_entry,
                           &dk_par_worker_slots[i]) != 0)
            dk_par_trap();
#endif
        spawned++;
    }
    dk_par_gate_lock();
    dk_par_thread_count = spawned;
    dk_par_started = true;
    dk_par_gate_unlock();
}

static inline bool dk_par_run_inline_checked(
    DkParJob *jobs,
    uint32_t count,
    DkParTrapState *out_trap
) {
    for (uint32_t i = 0u; i < count; i++) {
        uint32_t code = 0u;
        const char *msg = NULL;
        if (!dk_par_invoke_checked_one(&jobs[i], &code, &msg)) {
            if (out_trap != NULL) {
                out_trap->trapped   = true;
                out_trap->job_index = i;
                out_trap->trap_code = code;
                out_trap->message   = msg;
            }
            return false;
        }
    }
    return true;
}

static inline void dk_par_run_inline_unchecked(DkParJob *jobs, uint32_t count) {
    for (uint32_t i = 0u; i < count; i++) {
        dk_par_invoke(&jobs[i]);
    }
}

static inline bool dk_par_dispatch_impl(
    DkParJob *jobs,
    uint32_t count,
    bool capture_traps,
    DkParTrapState *out_trap
) {
    if (out_trap != NULL) {
        out_trap->trapped   = false;
        out_trap->job_index = 0u;
        out_trap->trap_code = 0u;
        out_trap->message   = NULL;
    }

    dk_par_load_config();
    if (count == 0u) return true;
    if (jobs == NULL) {
        if (!capture_traps) {
            dk_par_trap();
        }
        if (out_trap != NULL) {
            out_trap->trapped   = true;
            out_trap->job_index = 0u;
            out_trap->trap_code = 1u;
            out_trap->message   = "dk_par_dispatch_checked: NULL jobs array";
        }
        return false;
    }
    for (uint32_t i = 0u; i < count; i++) {
        if (!jobs[i].fn) {
            if (!capture_traps) {
                dk_par_trap();
            }
            if (out_trap != NULL) {
                out_trap->trapped   = true;
                out_trap->job_index = i;
                out_trap->trap_code = 1u;
                out_trap->message   = "dk_par_dispatch_checked: NULL job function";
            }
            return false;
        }
    }

    if (dk_par_in_callback) {
        if (!capture_traps) {
            dk_par_run_inline_unchecked(jobs, count);
            return true;
        }
        return dk_par_run_inline_checked(jobs, count, out_trap);
    }

    dk_par_dispatch_lock_acquire();
    dk_par_gate_lock();
    bool deterministic = dk_par_deterministic;
    dk_par_gate_unlock();

    if (deterministic) {
        bool ok = true;
        if (capture_traps) {
            ok = dk_par_run_inline_checked(jobs, count, out_trap);
        } else {
            dk_par_run_inline_unchecked(jobs, count);
        }
        dk_par_dispatch_lock_release();
        return ok;
    }

    dk_par_ensure_started();
    uint32_t total_workers = dk_par_thread_count + 1u;
    uint32_t active_workers = (count < total_workers) ? count : total_workers;

    if (active_workers <= 1u) {
        bool ok = true;
        if (capture_traps) {
            ok = dk_par_run_inline_checked(jobs, count, out_trap);
        } else {
            dk_par_run_inline_unchecked(jobs, count);
        }
        dk_par_dispatch_lock_release();
        return ok;
    }

    dk_par_jobs = jobs;
    dk_par_job_count = count;
    dk_par_active_workers = active_workers;
    dk_par_capture_traps = capture_traps;
    dk_par_u32_store_rlx(&dk_par_trap_min_index, UINT32_MAX);
    dk_par_trap_code = 0u;
    dk_par_trap_message = NULL;

    uint64_t max_seeded = (uint64_t)active_workers * (uint64_t)(DK_PAR_DEQUE_CAP);
    uint32_t seeded = ((uint64_t)count < max_seeded) ? count : (uint32_t)max_seeded;
    for (uint32_t w = 0u; w < active_workers; w++) {
        uint32_t lo = (uint32_t)(((uint64_t)seeded * (uint64_t)w) / (uint64_t)active_workers);
        uint32_t hi = (uint32_t)(((uint64_t)seeded * (uint64_t)(w + 1u)) / (uint64_t)active_workers);
        DkParDeque *dq = &dk_par_deques[w];
        uint32_t len = hi - lo;
        for (uint32_t k = 0u; k < len; k++) {
            dk_par_u32_store_rlx(&dq->ring[k], lo + k);
        }
        dk_par_i64_store_rlx(&dq->top, 0);
        dk_par_i64_store_seq(&dq->bottom, (int64_t)len);
    }
    dk_par_u32_store_seq(&dk_par_overflow_next, seeded);

#if DK_HAVE_LINUX_MPK
    if (dk_par_mpk_enabled) {
        dk_par_dispatch_pkru = dk_x86_rdpkru();
    }
#endif

    uint32_t active_pool_threads = active_workers - 1u;
    dk_par_u32_store_rlx(&dk_par_done_sleeping, 0u);
    dk_par_u32_store_seq(&dk_par_pending, active_pool_threads);

    for (uint32_t i = 0u; i < active_pool_threads; i++) {
        DkParWorkerSlot *slot = &dk_par_worker_slots[i];
        (void)dk_par_u32_fetch_add_seq(&slot->wake_epoch, 1u);
        if (dk_par_u32_load_seq(&slot->sleeping) != 0u) {
            dk_par_futex_wake_one(&slot->wake_epoch);
        }
    }

    dk_par_run_worker(0u);

    uint32_t rem = dk_par_u32_load_seq(&dk_par_pending);
    if (rem != 0u) {
        uint32_t spin_budget = (uint32_t)(DK_PAR_SPIN_ITERS);
        for (uint32_t spin = 0u; spin < spin_budget; spin++) {
            dk_cpu_pause();
            rem = dk_par_u32_load_seq(&dk_par_pending);
            if (rem == 0u) break;
        }
        while (rem != 0u) {
            dk_par_u32_store_seq(&dk_par_done_sleeping, 1u);
            rem = dk_par_u32_load_seq(&dk_par_pending);
            if (rem != 0u) {
                dk_par_futex_wait(&dk_par_pending, rem);
            }
            dk_par_u32_store_rlx(&dk_par_done_sleeping, 0u);
            rem = dk_par_u32_load_seq(&dk_par_pending);
        }
    }

    dk_par_jobs = NULL;
    dk_par_job_count = 0u;
    dk_par_active_workers = 0u;
    dk_par_capture_traps = false;

    if (!capture_traps) {
        dk_par_dispatch_lock_release();
        return true;
    }

    dk_par_gate_lock();
    uint32_t trapped_idx = dk_par_u32_load_acq(&dk_par_trap_min_index);
    uint32_t trapped_code = dk_par_trap_code;
    const char *trapped_msg = dk_par_trap_message;
    dk_par_gate_unlock();

    dk_par_dispatch_lock_release();

    if (trapped_idx != UINT32_MAX) {
        if (out_trap != NULL) {
            out_trap->trapped   = true;
            out_trap->job_index = trapped_idx;
            out_trap->trap_code = trapped_code;
            out_trap->message   = trapped_msg;
        }
        return false;
    }
    return true;
}

/*
 * Checked synchronous parallel wave dispatch with deterministic minimum-`job_index`
 * trap capture (`R032`). Returns `true` when all jobs complete cleanly, or `false`
 * when one or more jobs call `dk_par_raise_trap(...)` (or input validation fails),
 * populating `*out_trap` with the lowest trapping `job_index` regardless of OS
 * thread scheduling.
 */
static inline bool dk_par_dispatch_checked(
    DkParJob *jobs,
    uint32_t count,
    DkParTrapState *out_trap
) {
    return dk_par_dispatch_impl(jobs, count, true, out_trap);
}

/*
 * Execute every non-null job exactly once. Concurrent dispatches serialize;
 * recursive dispatch from a job runs inline, preventing pool starvation.
 */
static inline void dk_par_dispatch(DkParJob *jobs, uint32_t count) {
    (void)dk_par_dispatch_impl(jobs, count, false, NULL);
}

/* Effective parallelism includes the calling thread. */
static inline uint32_t dk_par_worker_count(void) {
    dk_par_load_config();
    if (dk_par_in_callback) {
        dk_par_gate_lock();
        uint32_t n = dk_par_deterministic ? 1u : dk_par_thread_count + 1u;
        dk_par_gate_unlock();
        return n;
    }
    dk_par_dispatch_lock_acquire();
    dk_par_gate_lock();
    bool deterministic = dk_par_deterministic;
    dk_par_gate_unlock();
    if (!deterministic) dk_par_ensure_started();
    dk_par_gate_lock();
    uint32_t n = dk_par_deterministic ? 1u : dk_par_thread_count + 1u;
    dk_par_gate_unlock();
    dk_par_dispatch_lock_release();
    return n;
}

/* Dynamic core-count cost model (`R029`, `P04`). */
static inline uint32_t dk_par_optimal_workers(uint32_t item_count, uint32_t work_weight) {
    uint32_t avail = dk_par_worker_count();
    if (avail <= 1u || item_count <= 64u) {
        return 1u;
    }
    uint64_t w = (work_weight == 0u) ? 1ULL : (uint64_t)work_weight;
    uint64_t min_per_worker = (uint64_t)(DK_PAR_MIN_WORK_PER_WORKER);
    if (min_per_worker == 0ULL) {
        min_per_worker = 1ULL;
    }
    uint64_t total_work = (uint64_t)item_count * w;
    if (min_per_worker <= (UINT64_MAX / 2ULL) && total_work < (min_per_worker * 2ULL)) {
        return 1u;
    }
    uint64_t desired = total_work / min_per_worker;
    if (desired == 0ULL) {
        return 1u;
    }
    if (desired > (uint64_t)avail) {
        return avail;
    }
    return (uint32_t)desired;
}

/* NUMA first-touch parallel page commitment across active pool workers (`R028`). */
typedef struct DkParNumaTouchArg {
    DkRegion *region;
    uint32_t  worker_idx;
    uint32_t  worker_total;
    size_t    page_size;
} DkParNumaTouchArg;

static inline void dk_par_numa_touch_job(void *raw) {
    const DkParNumaTouchArg *arg = (const DkParNumaTouchArg *)raw;
    DkRegion *p = arg->region;
    const uint32_t w = arg->worker_idx;
    const uint32_t workers = arg->worker_total;
    const size_t page_size = arg->page_size;

    for (uint32_t c = 0u; c < p->col_count; c++) {
        if ((p->frozen_col_mask & (UINT64_C(1) << c)) != 0ULL) continue;
        DkColMapping *col = &p->cols[c];
        if ((col->flags & (uint32_t)DK_COL_COLD) != 0u) continue;
        if (col->bank_committed_bytes == 0u) continue;

        const size_t total_pages = col->bank_committed_bytes / page_size;
        const uint32_t n_banks = (col->flags & (uint32_t)DK_COL_TMR) ? 3u : 1u;
        if (total_pages == 0u) {
            if (w == 0u) {
                for (uint32_t b = 0u; b < n_banks; b++) {
                    uint8_t *base = dk_col_vm_base(col, b);
                    if (!base) continue;
                    volatile uint8_t *addr = (volatile uint8_t *)base;
                    *addr = *addr;
                }
            }
            continue;
        }

        const size_t page_lo = (total_pages * (size_t)w) / (size_t)workers;
        const size_t page_hi = (total_pages * (size_t)(w + 1u)) / (size_t)workers;
        for (uint32_t b = 0u; b < n_banks; b++) {
            uint8_t *base = dk_col_vm_base(col, b);
            if (!base) continue;
            for (size_t pg = page_lo; pg < page_hi; pg++) {
                volatile uint8_t *addr = (volatile uint8_t *)(base + pg * page_size);
                *addr = *addr;
            }
        }
    }
}

static inline bool dk_par_touch_numa_region(DkRegion *p) {
    if (!p || !p->vm_base || p->col_count == 0u || p->col_count > DK_MAX_COLUMNS) {
        return false;
    }
    if (p->is_stack_backed || p->is_persistent || p->is_shared_mem ||
        p->is_shared_cap || p->phase_state != 0u || p->committed_slots == 0u) {
        return true;
    }
    size_t page_size = dk_os_page_size();
    if (page_size == 0u) page_size = 4096u;
    uint32_t workers = dk_par_worker_count();
    uint32_t max_w = (uint32_t)(DK_PAR_MAX_WORKERS);
    if (workers == 0u) workers = 1u;
    if (workers > max_w) workers = max_w;

    DkParNumaTouchArg args[DK_PAR_MAX_WORKERS];
    DkParJob jobs[DK_PAR_MAX_WORKERS];
    for (uint32_t w = 0u; w < workers; w++) {
        args[w].region = p;
        args[w].worker_idx = w;
        args[w].worker_total = workers;
        args[w].page_size = page_size;
        jobs[w].fn = dk_par_numa_touch_job;
        jobs[w].arg = &args[w];
    }
    dk_par_dispatch(jobs, workers);
    return true;
}

/* Changes affect subsequently started batches; active batches are unaffected. */
static inline void dk_par_set_deterministic(bool enabled) {
    dk_par_load_config();
    dk_par_gate_lock();
#if DK_PAR_FORCE_DETERMINISTIC
    (void)enabled;
    dk_par_deterministic = true;
#else
    dk_par_deterministic = enabled;
#endif
    dk_par_gate_unlock();
}

static inline bool dk_par_is_deterministic(void) {
    dk_par_load_config();
    dk_par_gate_lock();
    bool enabled = dk_par_deterministic;
    dk_par_gate_unlock();
    return enabled;
}

/* Stop and join persistent workers; a subsequent dispatch may restart them. */
static inline void dk_par_shutdown(void) {
    if (dk_par_in_callback) dk_par_trap();
    dk_par_dispatch_lock_acquire();
    if (dk_par_started) {
        uint32_t spawned = dk_par_thread_count;
        dk_par_u32_store_seq(&dk_par_stopping_flag, 1u);
        for (uint32_t i = 0u; i < spawned; i++) {
            DkParWorkerSlot *slot = &dk_par_worker_slots[i];
            (void)dk_par_u32_fetch_add_seq(&slot->wake_epoch, 1u);
            if (dk_par_u32_load_seq(&slot->sleeping) != 0u) {
                dk_par_futex_wake_all(&slot->wake_epoch);
            }
        }
        for (uint32_t i = 0u; i < spawned; i++) {
#ifdef _WIN32
            if (WaitForSingleObject(dk_par_threads[i], INFINITE) != WAIT_OBJECT_0)
                dk_par_trap();
            if (!CloseHandle(dk_par_threads[i])) dk_par_trap();
#else
            if (pthread_join(dk_par_threads[i], NULL) != 0) dk_par_trap();
#endif
        }
        for (uint32_t i = 0u; i < spawned; i++) {
            dk_par_u32_store_rlx(&dk_par_worker_slots[i].wake_epoch, 0u);
            dk_par_u32_store_rlx(&dk_par_worker_slots[i].sleeping, 0u);
            dk_par_worker_slots[i].worker_id = 0u;
            dk_par_worker_slots[i].observed_generation = 0u;
        }
        dk_par_u32_store_seq(&dk_par_stopping_flag, 0u);
        dk_par_u32_store_rlx(&dk_par_pending, 0u);
        dk_par_u32_store_rlx(&dk_par_done_sleeping, 0u);
        dk_par_u32_store_rlx(&dk_par_overflow_next, 0u);
        dk_par_u32_store_rlx(&dk_par_trap_min_index, UINT32_MAX);
        dk_par_trap_code = 0u;
        dk_par_trap_message = NULL;
        dk_par_jobs = NULL;
        dk_par_job_count = 0u;
        dk_par_active_workers = 0u;

        dk_par_gate_lock();
        dk_par_started = false;
        dk_par_thread_count = 0u;
        dk_par_gate_unlock();
    }
    dk_par_dispatch_lock_release();
}

static inline void dk_par_pool_shutdown(void) {
    dk_par_shutdown();
}

/* Legacy one-shot thread API retained for callers managing their own jobs. */
#ifdef _WIN32
static DWORD WINAPI dk_par_oneshot_entry(LPVOID raw) {
    DkParJob *job = (DkParJob *)raw;
    dk_par_invoke(job);
    return 0;
}
#else
static void *dk_par_oneshot_entry(void *raw) {
    DkParJob *job = (DkParJob *)raw;
    dk_par_invoke(job);
    return NULL;
}
#endif

static inline void dk_thread_spawn(DkThread *thr, DkParJob *job) {
    if (!thr || !job || !job->fn) dk_par_trap();
#ifdef _WIN32
    HANDLE h = CreateThread(NULL, 0, dk_par_oneshot_entry, job, 0, NULL);
    if (!h) dk_par_trap();
    *thr = h;
#else
    if (pthread_create(thr, NULL, dk_par_oneshot_entry, job) != 0) dk_par_trap();
#endif
}

static inline void dk_thread_join(DkThread thr) {
#ifdef _WIN32
    if (WaitForSingleObject(thr, INFINITE) != WAIT_OBJECT_0) dk_par_trap();
    if (!CloseHandle(thr)) dk_par_trap();
#else
    if (pthread_join(thr, NULL) != 0) dk_par_trap();
#endif
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_REGION_H */
