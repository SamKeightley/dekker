/*
 * dekker_tasks.h — Zero-`malloc` Structured Cooperative Task Scheduler,
 * Cancellation Tokens & Bounded Join Groups (`P7.3a` / `#67`)
 *
 * SPDX-License-Identifier: MIT
 *
 * Provides deterministic, fixed-capacity structured concurrency without heap
 * allocation or hidden background threads:
 *   1. `DkCancelToken`: monotonic cooperative cancellation flag shared by a
 *      structured task scope (parent cancellation propagates to children).
 *   2. `DkTaskScheduler`: caller-backed fixed-capacity FIFO poll queue running
 *      state-machine tasks (`DkTaskPollFn`) to completion with strict
 *      structured-concurrency join accounting (`DkJoinGroup`).
 *   3. Bounded step budgets (`dk_sched_run_budget`) and full drain
 *      (`dk_sched_run_all`) returning exact completion/cancellation tallies.
 */

#ifndef DEKKER_TASKS_H
#define DEKKER_TASKS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * 1. Cooperative Cancellation Token (Parent -> Child Hierarchical Check)
 * ------------------------------------------------------------------------- */

typedef struct DkCancelToken {
    const struct DkCancelToken *parent;
    bool                        cancelled;
} DkCancelToken;

static inline void dk_cancel_init(DkCancelToken *tok, const DkCancelToken *parent) {
    if (!tok) return;
    tok->parent = parent;
    tok->cancelled = false;
}

static inline void dk_cancel_trigger(DkCancelToken *tok) {
    if (tok) tok->cancelled = true;
}

static inline bool dk_cancel_is_requested(const DkCancelToken *tok) {
    uint32_t depth = 0u;
    while (tok && depth < 32u) {
        if (tok->cancelled) return true;
        tok = tok->parent;
        depth++;
    }
    return false;
}

/* -------------------------------------------------------------------------
 * 2. Structured Task Descriptor, Join Group & Cooperative Poll Result
 * ------------------------------------------------------------------------- */

typedef enum DkPollStatus {
    DK_POLL_PENDING   = 0u, /* Yield back to FIFO tail for next cooperative turn */
    DK_POLL_READY     = 1u, /* Completed normally */
    DK_POLL_CANCELLED = 2u, /* Stopped cleanly due to cancellation */
    DK_POLL_FAILED    = 3u  /* Terminated with explicit error code */
} DkPollStatus;

typedef struct DkJoinGroup {
    uint32_t pending_count;
    uint32_t completed_count;
    uint32_t cancelled_count;
    uint32_t failed_count;
    int32_t  first_error;
} DkJoinGroup;

static inline void dk_join_group_init(DkJoinGroup *grp) {
    if (!grp) return;
    memset(grp, 0, sizeof(*grp));
}

static inline bool dk_join_group_is_done(const DkJoinGroup *grp) {
    return grp && grp->pending_count == 0u;
}

typedef struct DkTaskContext {
    uint32_t             task_id;
    uint32_t             poll_count;
    const DkCancelToken *cancel;
    int32_t              error_code;
} DkTaskContext;

typedef DkPollStatus (*DkTaskPollFn)(DkTaskContext *ctx, void *state);

typedef struct DkTaskSlot {
    DkTaskPollFn         poll_fn;
    void                *state;
    const DkCancelToken *cancel;
    DkJoinGroup         *group;
    uint32_t             task_id;
    uint32_t             poll_count;
    bool                 active;
} DkTaskSlot;

/* -------------------------------------------------------------------------
 * 3. Deterministic Fixed-Capacity FIFO Cooperative Task Scheduler
 * ------------------------------------------------------------------------- */

typedef struct DkTaskScheduler {
    DkTaskSlot *slots;
    uint32_t   *ready_ring; /* Power-of-two circular index queue */
    uint32_t    capacity;   /* Must be power of two >= 2 */
    uint32_t    mask;
    uint32_t    head;
    uint32_t    tail;
    uint32_t    queued;
    uint32_t    active_count;
    uint32_t    next_task_id;
    uint64_t    total_polls;
} DkTaskScheduler;

static inline bool dk_sched_init(
    DkTaskScheduler *sched,
    DkTaskSlot *slot_backing,
    uint32_t *ring_backing,
    uint32_t capacity_pow2
) {
    if (!sched || !slot_backing || !ring_backing) return false;
    if (capacity_pow2 < 2u || (capacity_pow2 & (capacity_pow2 - 1u)) != 0u) return false;
    memset(sched, 0, sizeof(*sched));
    memset(slot_backing, 0, (size_t)capacity_pow2 * sizeof(DkTaskSlot));
    memset(ring_backing, 0, (size_t)capacity_pow2 * sizeof(uint32_t));
    sched->slots = slot_backing;
    sched->ready_ring = ring_backing;
    sched->capacity = capacity_pow2;
    sched->mask = capacity_pow2 - 1u;
    sched->next_task_id = 1u;
    return true;
}

static inline bool dk_sched_ring_push(DkTaskScheduler *sched, uint32_t slot_idx) {
    if (sched->queued >= sched->capacity) return false;
    sched->ready_ring[sched->tail] = slot_idx;
    sched->tail = (sched->tail + 1u) & sched->mask;
    sched->queued++;
    return true;
}

static inline bool dk_sched_ring_pop(DkTaskScheduler *sched, uint32_t *out_slot) {
    if (sched->queued == 0u) return false;
    *out_slot = sched->ready_ring[sched->head];
    sched->head = (sched->head + 1u) & sched->mask;
    sched->queued--;
    return true;
}

/* Spawns a cooperative task into a free slot and enqueues it onto the FIFO ring.
 * Returns non-zero task_id on success, or 0 if capacity is exhausted. */
static inline uint32_t dk_sched_spawn(
    DkTaskScheduler *sched,
    DkTaskPollFn poll_fn,
    void *state,
    const DkCancelToken *cancel,
    DkJoinGroup *group
) {
    if (!sched || !poll_fn || sched->active_count >= sched->capacity) return 0u;
    uint32_t chosen = UINT32_MAX;
    for (uint32_t i = 0u; i < sched->capacity; i++) {
        if (!sched->slots[i].active) {
            chosen = i;
            break;
        }
    }
    if (chosen == UINT32_MAX) return 0u;

    uint32_t tid = sched->next_task_id++;
    if (tid == 0u) tid = sched->next_task_id++;

    DkTaskSlot *slot = &sched->slots[chosen];
    slot->poll_fn = poll_fn;
    slot->state = state;
    slot->cancel = cancel;
    slot->group = group;
    slot->task_id = tid;
    slot->poll_count = 0u;
    slot->active = true;

    if (!dk_sched_ring_push(sched, chosen)) {
        slot->active = false;
        return 0u;
    }
    sched->active_count++;
    if (group) group->pending_count++;
    return tid;
}

/* Polls exactly one task from the FIFO head. Returns true if a task was polled. */
static inline bool dk_sched_poll_one(DkTaskScheduler *sched) {
    if (!sched) return false;
    uint32_t idx = 0u;
    if (!dk_sched_ring_pop(sched, &idx)) return false;

    DkTaskSlot *slot = &sched->slots[idx];
    if (!slot->active || !slot->poll_fn) return false;

    slot->poll_count++;
    sched->total_polls++;

    DkTaskContext ctx;
    ctx.task_id = slot->task_id;
    ctx.poll_count = slot->poll_count;
    ctx.cancel = slot->cancel;
    ctx.error_code = 0;

    DkPollStatus st = slot->poll_fn(&ctx, slot->state);
    if (st == DK_POLL_PENDING) {
        (void)dk_sched_ring_push(sched, idx);
        return true;
    }

    DkJoinGroup *grp = slot->group;
    slot->active = false;
    slot->poll_fn = NULL;
    slot->state = NULL;
    sched->active_count--;

    if (grp) {
        if (grp->pending_count > 0u) grp->pending_count--;
        if (st == DK_POLL_READY) {
            grp->completed_count++;
        } else if (st == DK_POLL_CANCELLED) {
            grp->cancelled_count++;
        } else {
            grp->failed_count++;
            if (grp->first_error == 0) {
                grp->first_error = (ctx.error_code != 0) ? ctx.error_code : -1;
            }
        }
    }
    return true;
}

/* Runs up to `max_polls` cooperative turns. Returns number of polls executed. */
static inline uint32_t dk_sched_run_budget(DkTaskScheduler *sched, uint32_t max_polls) {
    uint32_t ran = 0u;
    while (ran < max_polls && dk_sched_poll_one(sched)) {
        ran++;
    }
    return ran;
}

/* Drains all queued tasks up to a hard safety ceiling `max_polls`.
 * Returns true iff the scheduler reached quiescence (`active_count == 0`). */
static inline bool dk_sched_run_all(DkTaskScheduler *sched, uint32_t max_polls) {
    (void)dk_sched_run_budget(sched, max_polls);
    return sched && sched->active_count == 0u;
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_TASKS_H */
