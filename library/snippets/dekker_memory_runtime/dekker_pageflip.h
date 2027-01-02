/*
 * dekker_pageflip.h — M17 Zero-Copy Page-Flipping Affine Ring (`[PageFlip]`)
 * & M8 Whole-Pipeline Scratch Page Overlay (`DkScratchOverlay`) (P2.7b, #32)
 *
 * SPDX-License-Identifier: MIT
 *
 * Zero-`malloc`, guard-paged virtual-memory primitives:
 *   1. M17 (`DkPageFlipRing`): reserves `N` (power-of-two) OS-page-aligned
 *      multi-kilobyte DMA/IPC buffer slabs, each bracketed by permanent
 *      `PROT_NONE` / `PAGE_NOACCESS` guard gaps. Ownership transfers between
 *      producer and consumer at O(1) cost (zero `memcpy`) using affine epoch
 *      tokens (`DkPageToken`) that reject stale/double-release handles.
 *   2. M8 (`DkScratchOverlay`): contiguous guard-paged transient pipeline
 *      scratch overlay supporting O(1) 64-byte-aligned bump slices, lexical
 *      mark/restore checkpoints, and 1-instruction whole-pipeline reset.
 */

#ifndef DEKKER_PAGEFLIP_H
#define DEKKER_PAGEFLIP_H

#if !defined(_WIN32)
#ifndef _DEFAULT_SOURCE
#define _DEFAULT_SOURCE
#endif
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#endif

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#else
#include <sys/mman.h>
#include <unistd.h>
#if !defined(MAP_ANONYMOUS) && defined(MAP_ANON)
#define MAP_ANONYMOUS MAP_ANON
#endif
#endif

#ifdef __cplusplus
extern "C" {
#endif

#define DK_PF_MAX_SLOTS    64u
#define DK_PF_MIN_GUARD    ((size_t)65536u)
#define DK_PF_CACHE_ALIGN  ((size_t)64u)

static inline size_t dk_pf_align_up(size_t val, size_t align) {
    return (val + align - 1u) & ~(align - 1u);
}

static inline size_t dk_pf_granularity(void) {
#ifdef _WIN32
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    size_t g = (size_t)si.dwAllocationGranularity;
    return g >= DK_PF_MIN_GUARD ? g : DK_PF_MIN_GUARD;
#else
    long ps = sysconf(_SC_PAGESIZE);
    size_t page = (ps > 0) ? (size_t)ps : 4096u;
    return page >= DK_PF_MIN_GUARD ? page : DK_PF_MIN_GUARD;
#endif
}

static inline void *dk_pf_vm_reserve(size_t bytes) {
#ifdef _WIN32
    return VirtualAlloc(NULL, bytes, MEM_RESERVE, PAGE_NOACCESS);
#else
    void *p = mmap(NULL, bytes, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    return (p == MAP_FAILED) ? NULL : p;
#endif
}

static inline bool dk_pf_vm_commit(void *addr, size_t bytes) {
    if (bytes == 0u) return true;
#ifdef _WIN32
    return VirtualAlloc(addr, bytes, MEM_COMMIT, PAGE_READWRITE) != NULL;
#else
    return mprotect(addr, bytes, PROT_READ | PROT_WRITE) == 0;
#endif
}

static inline void dk_pf_vm_release(void *base, size_t total_bytes) {
    if (!base) return;
#ifdef _WIN32
    (void)total_bytes;
    VirtualFree(base, 0, MEM_RELEASE);
#else
    munmap(base, total_bytes);
#endif
}

/* -------------------------------------------------------------------------
 * 1. M17: Zero-Copy Page-Flipping Affine Ring (`DkPageFlipRing`)
 * ------------------------------------------------------------------------- */

typedef enum DkPageState {
    DK_PAGE_FREE     = 0u, /* Available for producer acquisition */
    DK_PAGE_PRODUCER = 1u, /* Exclusively owned by producer */
    DK_PAGE_QUEUED   = 2u, /* Published in FIFO handoff ring */
    DK_PAGE_CONSUMER = 3u  /* Exclusively owned by consumer */
} DkPageState;

typedef struct DkPageToken {
    uint32_t slot;
    uint32_t epoch;
    uint32_t payload_bytes;
    uint8_t *ptr;
} DkPageToken;

typedef struct DkPageFlipRing {
    uint8_t  *vm_base;
    size_t    vm_total_bytes;
    size_t    granularity;
    size_t    page_bytes;
    uint32_t  slot_count;
    uint32_t  mask;
    uint8_t  *slot_ptrs[DK_PF_MAX_SLOTS];
    uint32_t  epochs[DK_PF_MAX_SLOTS];
    uint32_t  payload_len[DK_PF_MAX_SLOTS];
    uint8_t   states[DK_PF_MAX_SLOTS];
    uint32_t  queue[DK_PF_MAX_SLOTS];
    uint32_t  q_head;
    uint32_t  q_tail;
    uint32_t  q_count;
    uint64_t  flips_completed;
} DkPageFlipRing;

static inline bool dk_pageflip_init(
    DkPageFlipRing *ring,
    uint32_t slot_count_pow2,
    size_t requested_page_bytes
) {
    if (!ring) return false;
    memset(ring, 0, sizeof(*ring));
    if (slot_count_pow2 < 2u || slot_count_pow2 > DK_PF_MAX_SLOTS ||
        (slot_count_pow2 & (slot_count_pow2 - 1u)) != 0u ||
        requested_page_bytes == 0u) {
        return false;
    }

    size_t gran = dk_pf_granularity();
    size_t page_sz = dk_pf_align_up(requested_page_bytes, gran);
    /* Layout: [ Guard ][ Slot 0 ][ Guard ][ Slot 1 ][ Guard ] ... */
    size_t stride = page_sz + gran;
    if (stride < page_sz || (size_t)slot_count_pow2 > (SIZE_MAX - gran) / stride) {
        return false;
    }
    size_t total = gran + (size_t)slot_count_pow2 * stride;
    uint8_t *base = (uint8_t *)dk_pf_vm_reserve(total);
    if (!base) return false;

    for (uint32_t i = 0u; i < slot_count_pow2; i++) {
        uint8_t *slot_addr = base + gran + (size_t)i * stride;
        if (!dk_pf_vm_commit(slot_addr, page_sz)) {
            dk_pf_vm_release(base, total);
            return false;
        }
        ring->slot_ptrs[i] = slot_addr;
        ring->epochs[i] = 1u;
        ring->states[i] = (uint8_t)DK_PAGE_FREE;
    }

    ring->vm_base = base;
    ring->vm_total_bytes = total;
    ring->granularity = gran;
    ring->page_bytes = page_sz;
    ring->slot_count = slot_count_pow2;
    ring->mask = slot_count_pow2 - 1u;
    return true;
}

static inline void dk_pageflip_free(DkPageFlipRing *ring) {
    if (ring && ring->vm_base) {
        dk_pf_vm_release(ring->vm_base, ring->vm_total_bytes);
        memset(ring, 0, sizeof(*ring));
    }
}

/* Producer acquires an exclusive writable page token. Returns false if all slots busy. */
static inline bool dk_pageflip_acquire_write(DkPageFlipRing *ring, DkPageToken *out_tok) {
    if (!ring || !ring->vm_base || !out_tok) return false;
    for (uint32_t i = 0u; i < ring->slot_count; i++) {
        if (ring->states[i] == (uint8_t)DK_PAGE_FREE) {
            ring->states[i] = (uint8_t)DK_PAGE_PRODUCER;
            ring->payload_len[i] = 0u;
            out_tok->slot = i;
            out_tok->epoch = ring->epochs[i];
            out_tok->payload_bytes = 0u;
            out_tok->ptr = ring->slot_ptrs[i];
            return true;
        }
    }
    return false;
}

/* Producer publishes its token in O(1) (zero memcpy); invalidates caller token. */
static inline bool dk_pageflip_publish(DkPageFlipRing *ring, DkPageToken *tok, uint32_t payload_bytes) {
    if (!ring || !tok || tok->slot >= ring->slot_count || !tok->ptr) return false;
    uint32_t s = tok->slot;
    if (ring->states[s] != (uint8_t)DK_PAGE_PRODUCER ||
        ring->epochs[s] != tok->epoch ||
        (size_t)payload_bytes > ring->page_bytes ||
        ring->q_count >= ring->slot_count) {
        return false;
    }
    ring->payload_len[s] = payload_bytes;
    ring->states[s] = (uint8_t)DK_PAGE_QUEUED;
    ring->queue[ring->q_tail] = s;
    ring->q_tail = (ring->q_tail + 1u) & ring->mask;
    ring->q_count++;
    ring->flips_completed++;
    /* Consume affine producer token */
    memset(tok, 0, sizeof(*tok));
    return true;
}

/* Consumer receives the next published page token in O(1) (zero memcpy). */
static inline bool dk_pageflip_acquire_read(DkPageFlipRing *ring, DkPageToken *out_tok) {
    if (!ring || !out_tok || ring->q_count == 0u) return false;
    uint32_t s = ring->queue[ring->q_head];
    if (ring->states[s] != (uint8_t)DK_PAGE_QUEUED) return false;
    ring->q_head = (ring->q_head + 1u) & ring->mask;
    ring->q_count--;
    ring->states[s] = (uint8_t)DK_PAGE_CONSUMER;
    out_tok->slot = s;
    out_tok->epoch = ring->epochs[s];
    out_tok->payload_bytes = ring->payload_len[s];
    out_tok->ptr = ring->slot_ptrs[s];
    return true;
}

/* Consumer releases page back to FREE pool, advancing epoch to defeat stale reuse. */
static inline bool dk_pageflip_release(DkPageFlipRing *ring, DkPageToken *tok) {
    if (!ring || !tok || tok->slot >= ring->slot_count || !tok->ptr) return false;
    uint32_t s = tok->slot;
    if (ring->states[s] != (uint8_t)DK_PAGE_CONSUMER || ring->epochs[s] != tok->epoch) {
        return false;
    }
    ring->epochs[s]++;
    if (ring->epochs[s] == 0u) ring->epochs[s] = 1u;
    ring->payload_len[s] = 0u;
    ring->states[s] = (uint8_t)DK_PAGE_FREE;
    memset(tok, 0, sizeof(*tok));
    return true;
}

/* -------------------------------------------------------------------------
 * 2. M8: Whole-Pipeline Guard-Paged Scratch Overlay (`DkScratchOverlay`)
 * ------------------------------------------------------------------------- */

typedef struct DkScratchOverlay {
    uint8_t *vm_base;
    size_t   vm_total_bytes;
    uint8_t *data;
    size_t   capacity_bytes;
    size_t   used_bytes;
    size_t   high_water_bytes;
    uint64_t reset_count;
} DkScratchOverlay;

static inline bool dk_overlay_init(DkScratchOverlay *ov, size_t requested_bytes) {
    if (!ov || requested_bytes == 0u) return false;
    memset(ov, 0, sizeof(*ov));
    size_t gran = dk_pf_granularity();
    size_t data_sz = dk_pf_align_up(requested_bytes, gran);
    if (data_sz > SIZE_MAX - 2u * gran) return false;
    size_t total = gran + data_sz + gran;
    uint8_t *base = (uint8_t *)dk_pf_vm_reserve(total);
    if (!base) return false;
    if (!dk_pf_vm_commit(base + gran, data_sz)) {
        dk_pf_vm_release(base, total);
        return false;
    }
    ov->vm_base = base;
    ov->vm_total_bytes = total;
    ov->data = base + gran;
    ov->capacity_bytes = data_sz;
    return true;
}

static inline void dk_overlay_free(DkScratchOverlay *ov) {
    if (ov && ov->vm_base) {
        dk_pf_vm_release(ov->vm_base, ov->vm_total_bytes);
        memset(ov, 0, sizeof(*ov));
    }
}

static inline void *dk_overlay_alloc_aligned(DkScratchOverlay *ov, size_t bytes, size_t align) {
    if (!ov || !ov->data || bytes == 0u) return NULL;
    if (align < DK_PF_CACHE_ALIGN) align = DK_PF_CACHE_ALIGN;
    if ((align & (align - 1u)) != 0u) return NULL;
    size_t start = dk_pf_align_up(ov->used_bytes, align);
    if (start > ov->capacity_bytes || bytes > ov->capacity_bytes - start) return NULL;
    ov->used_bytes = start + bytes;
    if (ov->used_bytes > ov->high_water_bytes) ov->high_water_bytes = ov->used_bytes;
    return (void *)(ov->data + start);
}

static inline size_t dk_overlay_mark(const DkScratchOverlay *ov) {
    return ov ? ov->used_bytes : 0u;
}

static inline bool dk_overlay_restore(DkScratchOverlay *ov, size_t mark) {
    if (!ov || mark > ov->used_bytes) return false;
    ov->used_bytes = mark;
    return true;
}

static inline void dk_overlay_reset(DkScratchOverlay *ov) {
    if (!ov) return;
    ov->used_bytes = 0u;
    ov->reset_count++;
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_PAGEFLIP_H */
