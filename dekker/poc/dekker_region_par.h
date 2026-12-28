/*
 * dekker_region_par.h — Deterministic Parallel Reductions (R026) & Lock-Free
 * Bounded MPMC DkIdChannel (R030) for Dekker Regions
 *
 * SPDX-License-Identifier: MIT
 *
 * Companion header to `dekker_region.h` (Phase 2 / Task P2.9a):
 *   1. Fixed-order deterministic parallel binary-tree reductions
 *      (`dk_region_reduce_u64`, `dk_region_reduce_i64`, `dk_region_reduce_f64`)
 *      over live slots (supporting both normal and `[Tmr]` columns).
 *      Because each 64-slot liveness word is reduced in ascending slot order
 *      and word partials are combined in a fixed power-of-two binary tree
 *      independent of worker count, `DEKKER_SINGLE_THREAD=1` and multi-worker
 *      dispatches produce 100% bit-identical results — even for IEEE-754 f64.
 *   2. Zero-`malloc`, guard-paged, cache-line-padded Vyukov bounded MPMC
 *      lock-free ring buffer (`DkIdChannel`) for transferring affine `DkId`
 *      (`OwnedId<R>`) tokens between threads without data races.
 *      Note: When spinning on `dk_channel_try_send` / `dk_channel_try_recv`,
 *      producers and consumers must run on independent OS threads (e.g.,
 *      `dk_thread_spawn`), not saturate a bounded `dk_par_dispatch` pool.
 */

#ifndef DEKKER_REGION_PAR_H
#define DEKKER_REGION_PAR_H

#include "dekker_region.h"

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * Cross-Platform Acquire/Release Atomic Helpers for Lock-Free Ring Buffers
 * ------------------------------------------------------------------------- */

#if defined(__cplusplus)
#define DK_CH_ATOMIC_U32 std::atomic<uint32_t>
static inline uint32_t dk_ch_load_acq(const DK_CH_ATOMIC_U32 *p) {
    return p->load(std::memory_order_acquire);
}
static inline uint32_t dk_ch_load_rlx(const DK_CH_ATOMIC_U32 *p) {
    return p->load(std::memory_order_relaxed);
}
static inline void dk_ch_store_rel(DK_CH_ATOMIC_U32 *p, uint32_t v) {
    p->store(v, std::memory_order_release);
}
static inline void dk_ch_store_rlx(DK_CH_ATOMIC_U32 *p, uint32_t v) {
    p->store(v, std::memory_order_relaxed);
}
static inline bool dk_ch_cas_rel(DK_CH_ATOMIC_U32 *p, uint32_t *exp, uint32_t des) {
    return p->compare_exchange_weak(*exp, des, std::memory_order_acq_rel, std::memory_order_relaxed);
}
#elif defined(_WIN32)
#define DK_CH_ATOMIC_U32 volatile LONG
static inline uint32_t dk_ch_load_acq(const DK_CH_ATOMIC_U32 *p) {
    return (uint32_t)InterlockedCompareExchange((volatile LONG *)p, 0, 0);
}
static inline uint32_t dk_ch_load_rlx(const DK_CH_ATOMIC_U32 *p) {
    return (uint32_t)InterlockedCompareExchange((volatile LONG *)p, 0, 0);
}
static inline void dk_ch_store_rel(DK_CH_ATOMIC_U32 *p, uint32_t v) {
    (void)InterlockedExchange((volatile LONG *)p, (LONG)v);
}
static inline void dk_ch_store_rlx(DK_CH_ATOMIC_U32 *p, uint32_t v) {
    (void)InterlockedExchange((volatile LONG *)p, (LONG)v);
}
static inline bool dk_ch_cas_rel(DK_CH_ATOMIC_U32 *p, uint32_t *exp, uint32_t des) {
    LONG prev = InterlockedCompareExchange((volatile LONG *)p, (LONG)des, (LONG)*exp);
    if ((uint32_t)prev == *exp) return true;
    *exp = (uint32_t)prev;
    return false;
}
#else
#define DK_CH_ATOMIC_U32 _Atomic(uint32_t)
static inline uint32_t dk_ch_load_acq(const DK_CH_ATOMIC_U32 *p) {
    return atomic_load_explicit((DK_CH_ATOMIC_U32 *)p, memory_order_acquire);
}
static inline uint32_t dk_ch_load_rlx(const DK_CH_ATOMIC_U32 *p) {
    return atomic_load_explicit((DK_CH_ATOMIC_U32 *)p, memory_order_relaxed);
}
static inline void dk_ch_store_rel(DK_CH_ATOMIC_U32 *p, uint32_t v) {
    atomic_store_explicit(p, v, memory_order_release);
}
static inline void dk_ch_store_rlx(DK_CH_ATOMIC_U32 *p, uint32_t v) {
    atomic_store_explicit(p, v, memory_order_relaxed);
}
static inline bool dk_ch_cas_rel(DK_CH_ATOMIC_U32 *p, uint32_t *exp, uint32_t des) {
    return atomic_compare_exchange_weak_explicit(
        p, exp, des, memory_order_acq_rel, memory_order_relaxed);
}
#endif

/* -------------------------------------------------------------------------
 * 1. Fixed-Order Deterministic Parallel Binary-Tree Reduction (R026)
 * ------------------------------------------------------------------------- */

typedef enum DkReduceOp {
    DK_REDUCE_ADD    = 0u,
    DK_REDUCE_MUL    = 1u,
    DK_REDUCE_MIN    = 2u,
    DK_REDUCE_MAX    = 3u,
    DK_REDUCE_BITAND = 4u,
    DK_REDUCE_BITOR  = 5u
} DkReduceOp;

static inline uint64_t dk_reduce_combine_u64(DkReduceOp op, uint64_t a, uint64_t b) {
    switch (op) {
        case DK_REDUCE_ADD:    return a + b;
        case DK_REDUCE_MUL:    return a * b;
        case DK_REDUCE_MIN:    return a < b ? a : b;
        case DK_REDUCE_MAX:    return a > b ? a : b;
        case DK_REDUCE_BITAND: return a & b;
        case DK_REDUCE_BITOR:  return a | b;
        default:               return a;
    }
}

static inline int64_t dk_reduce_combine_i64(DkReduceOp op, int64_t a, int64_t b) {
    switch (op) {
        case DK_REDUCE_ADD:    return (int64_t)((uint64_t)a + (uint64_t)b);
        case DK_REDUCE_MUL:    return (int64_t)((uint64_t)a * (uint64_t)b);
        case DK_REDUCE_MIN:    return a < b ? a : b;
        case DK_REDUCE_MAX:    return a > b ? a : b;
        case DK_REDUCE_BITAND: return (int64_t)((uint64_t)a & (uint64_t)b);
        case DK_REDUCE_BITOR:  return (int64_t)((uint64_t)a | (uint64_t)b);
        default:               return a;
    }
}

static inline double dk_reduce_combine_f64(DkReduceOp op, double a, double b) {
    switch (op) {
        case DK_REDUCE_ADD: return a + b;
        case DK_REDUCE_MUL: return a * b;
        case DK_REDUCE_MIN: return a < b ? a : b;
        case DK_REDUCE_MAX: return a > b ? a : b;
        default:            return a;
    }
}

static inline uint64_t dk_reduce_read_slot_u64(const DkRegion *p, uint32_t col_idx, uint32_t slot) {
    const DkColMapping *col = &p->cols[col_idx];
    uint64_t v0 = 0u;
    memcpy(&v0, col->banks[0] + (size_t)slot * sizeof(uint64_t), sizeof(uint64_t));
    if (col->flags & DK_COL_TMR) {
        uint64_t v1 = 0u, v2 = 0u;
        memcpy(&v1, col->banks[1] + (size_t)slot * sizeof(uint64_t), sizeof(uint64_t));
        memcpy(&v2, col->banks[2] + (size_t)slot * sizeof(uint64_t), sizeof(uint64_t));
        return dk_tmr_vote_u64(v0, v1, v2);
    }
    return v0;
}

static inline double dk_reduce_read_slot_f64(const DkRegion *p, uint32_t col_idx, uint32_t slot) {
    uint64_t bits = dk_reduce_read_slot_u64(p, col_idx, slot);
    double out = 0.0;
    memcpy(&out, &bits, sizeof(out));
    return out;
}

typedef enum DkReduceElemKind {
    DK_REDUCE_ELEM_U64 = 0u,
    DK_REDUCE_ELEM_I64 = 1u,
    DK_REDUCE_ELEM_F64 = 2u
} DkReduceElemKind;

typedef union DkReduceVal {
    uint64_t u;
    int64_t  i;
    double   f;
} DkReduceVal;

typedef struct DkReduceWorkerArg {
    const DkRegion    *region;
    uint32_t           col_idx;
    DkReduceOp         op;
    DkReduceElemKind   kind;
    DkReduceVal        identity;
    uint32_t           word_lo;
    uint32_t           word_hi;
    DkReduceVal       *word_partials;
} DkReduceWorkerArg;

static inline DkReduceVal dk_reduce_combine_val(DkReduceElemKind kind, DkReduceOp op,
                                                DkReduceVal a, DkReduceVal b) {
    DkReduceVal out;
    if (kind == DK_REDUCE_ELEM_U64) {
        out.u = dk_reduce_combine_u64(op, a.u, b.u);
    } else if (kind == DK_REDUCE_ELEM_I64) {
        out.i = dk_reduce_combine_i64(op, a.i, b.i);
    } else {
        out.f = dk_reduce_combine_f64(op, a.f, b.f);
    }
    return out;
}

static inline void dk_reduce_word_range_worker(void *raw) {
    DkReduceWorkerArg *arg = (DkReduceWorkerArg *)raw;
    const DkRegion *p = arg->region;
    const bool is_linear = (p->is_monotonic || p->is_frame || !p->liveness);
    for (uint32_t w = arg->word_lo; w < arg->word_hi; w++) {
        uint64_t live = 0ULL;
        if (is_linear) {
            uint32_t base = w << 6;
            if (base < p->live_count) {
                uint32_t rem = p->live_count - base;
                live = (rem >= 64u) ? ~0ULL : ((1ULL << rem) - 1ULL);
            }
        } else {
            live = p->liveness[w];
        }
        DkReduceVal acc = arg->identity;
        bool has_any = false;
        while (live) {
            uint32_t bit = dk_ctz64(live);
            live &= live - 1ULL;
            uint32_t slot = (w << 6) | bit;
            DkReduceVal cur;
            if (arg->kind == DK_REDUCE_ELEM_U64) {
                cur.u = dk_reduce_read_slot_u64(p, arg->col_idx, slot);
            } else if (arg->kind == DK_REDUCE_ELEM_I64) {
                uint64_t bits = dk_reduce_read_slot_u64(p, arg->col_idx, slot);
                memcpy(&cur.i, &bits, sizeof(cur.i));
            } else {
                cur.f = dk_reduce_read_slot_f64(p, arg->col_idx, slot);
            }
            if (!has_any) {
                acc = dk_reduce_combine_val(arg->kind, arg->op, arg->identity, cur);
                has_any = true;
            } else {
                acc = dk_reduce_combine_val(arg->kind, arg->op, acc, cur);
            }
        }
        arg->word_partials[w] = acc;
    }
}

/*
 * Reduces all live slots in `col_idx` using a fixed topology independent of
 * worker count:
 *   Phase 1 (parallel): reduce each 64-slot liveness word `w in [0, hww)` in
 *                       fixed ascending slot order -> `word_partials[w]`.
 *   Phase 2 (fixed tree): pairwise combine `word_partials[0..hww)` at strides
 *                         `1, 2, 4, ...` so evaluation order depends ONLY on
 *                         `hww`, never on thread scheduling or worker count.
 * Uses stack storage for <= 1024 words (65,536 slots) and guard-paged OS VM
 * (zero `malloc`) for larger regions.
 */
static inline DkReduceVal dk_region_reduce_impl(
    const DkRegion *p,
    uint32_t col_idx,
    DkReduceOp op,
    DkReduceElemKind kind,
    DkReduceVal identity
) {
    if (!p || !p->vm_base || col_idx >= p->col_count ||
        p->cols[col_idx].elem_size != sizeof(uint64_t) ||
        p->high_water_word == 0u || p->live_count == 0u) {
        return identity;
    }

    uint32_t hww = p->high_water_word;
    DkReduceVal stack_partials[1024];
    DkReduceVal *partials = stack_partials;
    size_t vm_bytes = 0u;
    if (hww > 1024u) {
        size_t gran = dk_os_page_granularity();
        vm_bytes = dk_align_up((size_t)hww * sizeof(DkReduceVal), gran);
        void *mem = dk_vm_reserve(vm_bytes);
        if (!mem || !dk_vm_commit(mem, vm_bytes)) {
            if (mem) dk_vm_release(mem, vm_bytes);
            return identity;
        }
        partials = (DkReduceVal *)mem;
    }

    uint32_t workers = dk_par_worker_count();
    if (workers > DK_PAR_MAX_WORKERS) workers = DK_PAR_MAX_WORKERS;
    if (workers > hww) workers = hww;
    if (workers == 0u) workers = 1u;

    DkReduceWorkerArg args[DK_PAR_MAX_WORKERS];
    DkParJob jobs[DK_PAR_MAX_WORKERS];
    uint32_t cursor = 0u;
    for (uint32_t t = 0u; t < workers; t++) {
        uint32_t span = hww / workers + (t < (hww % workers) ? 1u : 0u);
        args[t].region = p;
        args[t].col_idx = col_idx;
        args[t].op = op;
        args[t].kind = kind;
        args[t].identity = identity;
        args[t].word_lo = cursor;
        args[t].word_hi = cursor + span;
        args[t].word_partials = partials;
        jobs[t].fn = dk_reduce_word_range_worker;
        jobs[t].arg = &args[t];
        cursor += span;
    }
    dk_par_dispatch(jobs, workers);

    /* Fixed binary-tree combine independent of `workers` */
    for (uint32_t stride = 1u; stride < hww; stride <<= 1) {
        uint32_t step = stride << 1;
        for (uint32_t i = 0u; i + stride < hww; i += step) {
            partials[i] = dk_reduce_combine_val(kind, op, partials[i], partials[i + stride]);
        }
    }

    DkReduceVal result = partials[0];
    if (vm_bytes != 0u) {
        dk_vm_release(partials, vm_bytes);
    }
    return result;
}

static inline uint64_t dk_region_reduce_u64(const DkRegion *p, uint32_t col_idx,
                                            DkReduceOp op, uint64_t identity) {
    DkReduceVal id;
    id.u = identity;
    return dk_region_reduce_impl(p, col_idx, op, DK_REDUCE_ELEM_U64, id).u;
}

static inline int64_t dk_region_reduce_i64(const DkRegion *p, uint32_t col_idx,
                                           DkReduceOp op, int64_t identity) {
    DkReduceVal id;
    id.i = identity;
    return dk_region_reduce_impl(p, col_idx, op, DK_REDUCE_ELEM_I64, id).i;
}

static inline double dk_region_reduce_f64(const DkRegion *p, uint32_t col_idx,
                                          DkReduceOp op, double identity) {
    DkReduceVal id;
    id.f = identity;
    return dk_region_reduce_impl(p, col_idx, op, DK_REDUCE_ELEM_F64, id).f;
}

/* -------------------------------------------------------------------------
 * 2. Bounded Lock-Free MPMC [Ring] Channel for Affine DkId Handles (R030)
 * ------------------------------------------------------------------------- */

typedef struct DkIdChannelSlot {
    DK_ALIGNAS(64) DK_CH_ATOMIC_U32 sequence;
    DkId value;
} DkIdChannelSlot;

typedef struct DkIdChannel {
    uint8_t         *vm_base;
    size_t           vm_total_bytes;
    DkIdChannelSlot *slots;
    uint32_t         capacity;
    uint32_t         mask;
    DK_ALIGNAS(64) DK_CH_ATOMIC_U32 enqueue_pos;
    DK_ALIGNAS(64) DK_CH_ATOMIC_U32 dequeue_pos;
    DK_ALIGNAS(64) DK_CH_ATOMIC_U32 closed;
} DkIdChannel;

static inline bool dk_channel_init(DkIdChannel *ch, uint32_t capacity_pow2) {
    if (!ch) return false;
    memset(ch, 0, sizeof(*ch));
    if (capacity_pow2 < 2u || (capacity_pow2 & (capacity_pow2 - 1u)) != 0u) {
        return false;
    }
    size_t gran = dk_os_page_granularity();
    size_t slot_bytes = (size_t)capacity_pow2 * sizeof(DkIdChannelSlot);
    size_t data_bytes = dk_align_up(slot_bytes, gran);
    size_t total = gran + data_bytes + gran; /* Guard pages before & after ring */
    uint8_t *base = (uint8_t *)dk_vm_reserve(total);
    if (!base) return false;
    if (!dk_vm_commit(base + gran, data_bytes)) {
        dk_vm_release(base, total);
        return false;
    }
    ch->vm_base = base;
    ch->vm_total_bytes = total;
    ch->slots = (DkIdChannelSlot *)(void *)(base + gran);
    ch->capacity = capacity_pow2;
    ch->mask = capacity_pow2 - 1u;
    for (uint32_t i = 0u; i < capacity_pow2; i++) {
        dk_ch_store_rlx(&ch->slots[i].sequence, i);
        ch->slots[i].value = DK_ID_NONE;
    }
    dk_ch_store_rlx(&ch->enqueue_pos, 0u);
    dk_ch_store_rlx(&ch->dequeue_pos, 0u);
    dk_ch_store_rlx(&ch->closed, 0u);
    return true;
}

static inline void dk_channel_free(DkIdChannel *ch) {
    if (ch && ch->vm_base) {
        dk_vm_release(ch->vm_base, ch->vm_total_bytes);
        memset(ch, 0, sizeof(*ch));
    }
}

static inline uint32_t dk_channel_capacity(const DkIdChannel *ch) {
    return ch ? ch->capacity : 0u;
}

static inline void dk_channel_close(DkIdChannel *ch) {
    if (!ch) return;
    dk_ch_store_rel(&ch->closed, 1u);
}

static inline bool dk_channel_is_closed(const DkIdChannel *ch) {
    if (!ch) return true;
    return dk_ch_load_acq(&ch->closed) != 0u;
}

static inline uint32_t dk_channel_len(const DkIdChannel *ch) {
    if (!ch || !ch->slots) return 0u;
    uint32_t deq = dk_ch_load_acq(&ch->dequeue_pos);
    uint32_t enq = dk_ch_load_acq(&ch->enqueue_pos);
    int32_t diff = (int32_t)(enq - deq);
    if (diff <= 0) return 0u;
    uint32_t udiff = (uint32_t)diff;
    return udiff > ch->capacity ? ch->capacity : udiff;
}

/* Non-blocking MPMC send. Rejects DK_ID_NONE and closed channels fail-closed. */
static inline bool dk_channel_try_send(DkIdChannel *ch, DkId id) {
    if (!ch || !ch->slots || id == DK_ID_NONE || dk_channel_is_closed(ch)) return false;
    uint32_t pos = dk_ch_load_rlx(&ch->enqueue_pos);
    for (;;) {
        if (dk_channel_is_closed(ch)) return false;
        DkIdChannelSlot *slot = &ch->slots[pos & ch->mask];
        uint32_t seq = dk_ch_load_acq(&slot->sequence);
        int32_t diff = (int32_t)(seq - pos);
        if (diff == 0) {
            if (dk_ch_cas_rel(&ch->enqueue_pos, &pos, pos + 1u)) {
                slot->value = id;
                dk_ch_store_rel(&slot->sequence, pos + 1u);
                return true;
            }
        } else if (diff < 0) {
            return false; /* Ring full */
        } else {
            pos = dk_ch_load_rlx(&ch->enqueue_pos);
        }
    }
}

/* Spin-waiting MPMC send. Returns false if closed or invalid without deadlocking. */
static inline bool dk_channel_send(DkIdChannel *ch, DkId id) {
    if (!ch || !ch->slots || id == DK_ID_NONE) return false;
    for (;;) {
        if (dk_channel_try_send(ch, id)) return true;
        if (dk_channel_is_closed(ch)) return false;
        dk_cpu_pause();
    }
}

/* Non-blocking MPMC receive. Transfers affine ownership of a single live DkId. */
static inline bool dk_channel_try_recv(DkIdChannel *ch, DkId *out_id) {
    if (!ch || !ch->slots || !out_id) return false;
    uint32_t pos = dk_ch_load_rlx(&ch->dequeue_pos);
    for (;;) {
        DkIdChannelSlot *slot = &ch->slots[pos & ch->mask];
        uint32_t seq = dk_ch_load_acq(&slot->sequence);
        int32_t diff = (int32_t)(seq - (pos + 1u));
        if (diff == 0) {
            if (dk_ch_cas_rel(&ch->dequeue_pos, &pos, pos + 1u)) {
                *out_id = slot->value;
                slot->value = DK_ID_NONE;
                dk_ch_store_rel(&slot->sequence, pos + ch->mask + 1u);
                return true;
            }
        } else if (diff < 0) {
            return false; /* Ring empty */
        } else {
            pos = dk_ch_load_rlx(&ch->dequeue_pos);
        }
    }
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_REGION_PAR_H */
