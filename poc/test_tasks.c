/*
 * test_tasks.c — Verification Suite for `poc/dekker_tasks.h` (P7.3a / #67)
 *
 * Build & run (Linux/macOS):
 *   gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_tasks.c -o poc/test_tasks
 *   ./poc/test_tasks
 *
 * SPDX-License-Identifier: MIT
 */

#include "dekker_tasks.h"

#include <stdio.h>

#define CHECK_TK(cond) do { \
    if (!(cond)) { \
        fprintf(stderr, "FAIL: %s at line %d\n", #cond, __LINE__); \
        return false; \
    } \
} while (0)

typedef struct CounterTask {
    uint32_t remaining_steps;
    uint32_t id_tag;
    uint32_t *trace;
    uint32_t *trace_len;
    bool     fail_on_last;
} CounterTask;

static DkPollStatus counter_task_poll(DkTaskContext *ctx, void *raw) {
    CounterTask *t = (CounterTask *)raw;
    if (dk_cancel_is_requested(ctx->cancel)) {
        return DK_POLL_CANCELLED;
    }
    if (t->trace && t->trace_len) {
        t->trace[(*t->trace_len)++] = t->id_tag;
    }
    if (t->remaining_steps > 1u) {
        t->remaining_steps--;
        return DK_POLL_PENDING;
    }
    t->remaining_steps = 0u;
    if (t->fail_on_last) {
        ctx->error_code = 42;
        return DK_POLL_FAILED;
    }
    return DK_POLL_READY;
}

static bool test_fifo_interleaving_and_join_group(void) {
    DkTaskSlot slots[8];
    uint32_t ring[8];
    DkTaskScheduler sched;
    CHECK_TK(!dk_sched_init(&sched, slots, ring, 6u));
    CHECK_TK(dk_sched_init(&sched, slots, ring, 8u));

    DkJoinGroup grp;
    dk_join_group_init(&grp);
    DkCancelToken root_tok;
    dk_cancel_init(&root_tok, NULL);

    uint32_t trace[16];
    uint32_t trace_len = 0u;
    CounterTask a = { 3u, 1u, trace, &trace_len, false };
    CounterTask b = { 2u, 2u, trace, &trace_len, false };
    CounterTask c = { 2u, 3u, trace, &trace_len, true  };

    CHECK_TK(dk_sched_spawn(&sched, counter_task_poll, &a, &root_tok, &grp) != 0u);
    CHECK_TK(dk_sched_spawn(&sched, counter_task_poll, &b, &root_tok, &grp) != 0u);
    CHECK_TK(dk_sched_spawn(&sched, counter_task_poll, &c, &root_tok, &grp) != 0u);
    CHECK_TK(grp.pending_count == 3u && !dk_join_group_is_done(&grp));

    CHECK_TK(dk_sched_run_all(&sched, 64u));
    CHECK_TK(dk_join_group_is_done(&grp));
    CHECK_TK(grp.completed_count == 2u && grp.failed_count == 1u && grp.first_error == 42);
    CHECK_TK(sched.total_polls == 7u);

    const uint32_t expected[7] = { 1u, 2u, 3u, 1u, 2u, 3u, 1u };
    CHECK_TK(trace_len == 7u && memcmp(trace, expected, sizeof(expected)) == 0);
    printf("  [PASS] Deterministic FIFO task interleaving & structured DkJoinGroup accounting\n");
    return true;
}

static bool test_hierarchical_cancellation_and_budget(void) {
    DkTaskSlot slots[4];
    uint32_t ring[4];
    DkTaskScheduler sched;
    CHECK_TK(dk_sched_init(&sched, slots, ring, 4u));

    DkCancelToken parent_tok, child_tok;
    dk_cancel_init(&parent_tok, NULL);
    dk_cancel_init(&child_tok, &parent_tok);

    DkJoinGroup grp;
    dk_join_group_init(&grp);

    CounterTask long_running = { 100u, 9u, NULL, NULL, false };
    CHECK_TK(dk_sched_spawn(&sched, counter_task_poll, &long_running, &child_tok, &grp) != 0u);

    CHECK_TK(dk_sched_run_budget(&sched, 3u) == 3u);
    CHECK_TK(long_running.remaining_steps == 97u && !dk_join_group_is_done(&grp));

    dk_cancel_trigger(&parent_tok);
    CHECK_TK(dk_cancel_is_requested(&child_tok));

    CHECK_TK(dk_sched_run_all(&sched, 16u));
    CHECK_TK(dk_join_group_is_done(&grp));
    CHECK_TK(grp.cancelled_count == 1u && grp.completed_count == 0u && grp.failed_count == 0u);
    printf("  [PASS] Hierarchical parent->child cancellation & bounded step budgets\n");
    return true;
}

int main(void) {
    printf("=== Dekker Structured Cooperative Task Runtime Verification (P7.3a) ===\n");
    if (!test_fifo_interleaving_and_join_group()) return 1;
    if (!test_hierarchical_cancellation_and_budget()) return 1;
    return 0;
}
