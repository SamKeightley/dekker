/*
 * dekker_silicon.h — P2.7 Silicon & Layout Runtime Primitives (M7, M8, M22)
 *
 * SPDX-License-Identifier: MIT
 *
 * Zero-`malloc`, guard-paged companion header to `dekker_region.h` and
 * `dekker_pageflip.h`:
 *   - M7: Hardware Intel MPK/PKU (`SYS_pkey_alloc` + `SYS_pkey_mprotect` +
 *     `RDPKRU`/`WRPKRU` on Linux x86-64, with transparent software `mprotect`/
 *     `VirtualProtect` fallback) & deterministic 4-bit ARM MTE slot tagging.
 *   - M8: Whole-pipeline physical page overlay binding (`dk_region_overlay_bind`
 *     / `dk_region_overlay_unbind`) connecting `DkRegion` columns to a
 *     `DkScratchOverlay` with lazy-commit & post-unbind commit safety.
 *   - M22: Capability-delegated shared-memory views (`[SharedCap]`) with
 *     monotonic attenuation (zero privilege escalation), schema-hash checks,
 *     and OS page-protection enforcement (`PROT_READ` / `PROT_NONE`) that
 *     preserves original source freeze state on detach.
 */

#ifndef DEKKER_SILICON_H
#define DEKKER_SILICON_H

#include "dekker_region.h"
#include "dekker_pageflip.h"

#ifdef __cplusplus
extern "C" {
#endif

/* -------------------------------------------------------------------------
 * M7: Hardware MPK/PKU Column Isolation & Deterministic 4-Bit MTE Tagging
 * ------------------------------------------------------------------------- */

static inline bool dk_mpk_supported(void) {
#if DK_HAVE_LINUX_MPK
    long pkey = syscall(SYS_pkey_alloc, 0UL, 0UL);
    if (pkey >= 0) {
        (void)syscall(SYS_pkey_free, pkey);
        return true;
    }
#endif
    return false;
}

static inline bool dk_mpk_protect_region(DkRegion *p) {
    if (!p || !p->vm_base || p->is_stack_backed) return false;
    if (!dk_region_freeze_all(p)) return false;
#if DK_HAVE_LINUX_MPK
    if (p->mpk_key_plus1 == 0u) {
        long pkey = syscall(SYS_pkey_alloc, 0UL, 0UL);
        if (pkey > 0 && pkey < 16) {
            bool hw_ok = true;
            uint32_t fail_c = 0u;
            uint32_t fail_b = 0u;
            for (uint32_t c = 0u; c < p->col_count && hw_ok; c++) {
                const DkColMapping *col = &p->cols[c];
                if (col->bank_committed_bytes == 0u) continue;
                uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
                for (uint32_t b = 0u; b < n_banks; b++) {
                    uint8_t *base = dk_col_vm_base(col, b);
                    if (!base) continue;
                    if (syscall(SYS_pkey_mprotect, base, col->bank_committed_bytes,
                                PROT_READ, (int)pkey) != 0) {
                        hw_ok = false;
                        fail_c = c;
                        fail_b = b;
                        break;
                    }
                }
            }
            if (hw_ok) {
                p->mpk_key_plus1 = (uint32_t)pkey + 1u;
                uint32_t pkru = dk_x86_rdpkru();
                pkru |= (UINT32_C(2) << (2u * (uint32_t)pkey));
                dk_x86_wrpkru(pkru);
            } else {
                /* Roll back all previously tagged banks to pkey 0, keep PROT_READ */
                for (uint32_t rc = 0u; rc <= fail_c; rc++) {
                    const DkColMapping *col = &p->cols[rc];
                    if (col->bank_committed_bytes == 0u) continue;
                    uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
                    uint32_t limit_b = (rc == fail_c) ? fail_b : n_banks;
                    for (uint32_t rb = 0u; rb < limit_b; rb++) {
                        uint8_t *base = dk_col_vm_base(col, rb);
                        if (base) {
                            (void)syscall(SYS_pkey_mprotect, base, col->bank_committed_bytes,
                                          PROT_READ, 0);
                        }
                    }
                }
                (void)syscall(SYS_pkey_free, pkey);
                p->mpk_key_plus1 = 0u;
            }
        }
    }
#endif
    return true;
}

static inline bool dk_mpk_unprotect_region(DkRegion *p) {
    if (!p || !p->vm_base || p->is_stack_backed) return false;
    bool ok = true;
#if DK_HAVE_LINUX_MPK
    if (p->mpk_key_plus1 != 0u) {
        uint32_t pkey = p->mpk_key_plus1 - 1u;
        uint32_t pkru = dk_x86_rdpkru();
        pkru &= ~(UINT32_C(3) << (2u * pkey));
        dk_x86_wrpkru(pkru);
        for (uint32_t c = 0u; c < p->col_count; c++) {
            const DkColMapping *col = &p->cols[c];
            if (col->bank_committed_bytes == 0u) continue;
            uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
            for (uint32_t b = 0u; b < n_banks; b++) {
                uint8_t *base = dk_col_vm_base(col, b);
                if (base && syscall(SYS_pkey_mprotect, base, col->bank_committed_bytes,
                                    PROT_READ | PROT_WRITE, 0) != 0) {
                    ok = false;
                }
            }
        }
        (void)syscall(SYS_pkey_free, (long)pkey);
        p->mpk_key_plus1 = 0u;
    }
#endif
    for (uint32_t c = 0u; c < p->col_count; c++) {
        if (!dk_region_unfreeze_col(p, c)) ok = false;
    }
    return ok;
}

typedef struct DkMpkScope {
    DkRegion *region;
    uint64_t  write_mask;
    uint64_t  saved_frozen_mask;
    uint32_t  saved_pkru;
    uint32_t  mpk_key_plus1;
    bool      active;
} DkMpkScope;

static inline DkMpkScope dk_mpk_scope_enter(DkRegion *p, uint64_t write_mask) {
    DkMpkScope scope;
    memset(&scope, 0, sizeof(scope));
    if (!p || !p->vm_base || p->is_stack_backed) return scope;
    if (p->col_count < 64u && (write_mask >> p->col_count) != 0ULL) return scope;
    if (p->is_shared_cap && (write_mask & ~p->cap_write_mask) != 0ULL) return scope;

    scope.saved_frozen_mask = p->frozen_col_mask;
    scope.mpk_key_plus1     = p->mpk_key_plus1;

#if DK_HAVE_LINUX_MPK
    if (scope.mpk_key_plus1 != 0u) {
        uint32_t pkey = scope.mpk_key_plus1 - 1u;
        scope.saved_pkru = dk_x86_rdpkru();
        dk_x86_wrpkru(scope.saved_pkru & ~(UINT32_C(3) << (2u * pkey)));
    }
#endif

    /* Enforce exact WriteMask attenuation across all columns */
    for (uint32_t c = 0u; c < p->col_count; c++) {
        uint64_t bit = UINT64_C(1) << c;
        bool want_frozen = (write_mask & bit) == 0ULL;
        bool is_frozen   = (p->frozen_col_mask & bit) != 0ULL;
        if (want_frozen == is_frozen) continue;
        if (!dk_region_set_col_frozen(p, c, want_frozen)) {
            for (uint32_t j = 0u; j < c; j++) {
                bool orig_frozen = (scope.saved_frozen_mask & (UINT64_C(1) << j)) != 0ULL;
                (void)dk_region_set_col_frozen(p, j, orig_frozen);
            }
#if DK_HAVE_LINUX_MPK
            if (scope.mpk_key_plus1 != 0u) {
                dk_x86_wrpkru(scope.saved_pkru);
            }
#endif
            memset(&scope, 0, sizeof(scope));
            return scope;
        }
    }

    scope.region     = p;
    scope.write_mask = write_mask;
    scope.active     = true;
    return scope;
}

static inline void dk_mpk_scope_exit(DkMpkScope *scope) {
    if (!scope || !scope->active) return;
    DkRegion *p = scope->region;
    if (p && p->vm_base) {
        for (uint32_t c = 0u; c < p->col_count; c++) {
            uint64_t bit = UINT64_C(1) << c;
            bool want_frozen = (scope->saved_frozen_mask & bit) != 0ULL;
            bool is_frozen   = (p->frozen_col_mask & bit) != 0ULL;
            if (want_frozen != is_frozen) {
                (void)dk_region_set_col_frozen(p, c, want_frozen);
            }
        }
    }
#if DK_HAVE_LINUX_MPK
    if (scope->mpk_key_plus1 != 0u) {
        dk_x86_wrpkru(scope->saved_pkru);
    }
#endif
    memset(scope, 0, sizeof(*scope));
}

/* Deterministic 4-bit MTE tag in 1..=15 (0 reserved as invalid/untagged). */
static inline uint8_t dk_mte_tag_slot(uint32_t seed, uint32_t slot) {
    uint32_t x = seed ^ (slot * UINT32_C(0x9E3779B1)) ^ UINT32_C(0x85EBCA6B);
    x ^= x >> 16;
    x *= UINT32_C(0x7FEB352D);
    x ^= x >> 15;
    uint8_t tag = (uint8_t)(x & 0x0Fu);
    return tag == 0u ? 1u : tag;
}

static inline bool dk_mte_verify_slot(const DkRegion *p, uint32_t slot, uint8_t tag) {
    if (!p || !p->vm_base || slot >= p->capacity) return false;
    if (tag == 0u || tag > 15u) return false;
    return dk_mte_tag_slot(p->mte_tag_seed, slot) == tag;
}

/* -------------------------------------------------------------------------
 * M22: Capability-Delegated Shared Memory (`[SharedCap]`)
 * ------------------------------------------------------------------------- */

typedef struct DkSharedCapGrant {
    const DkRegion *source;
    uint64_t        read_mask;
    uint64_t        write_mask;
    uint64_t        schema_hash;
    uint32_t        capacity;
    uint32_t        col_count;
    bool            valid;
} DkSharedCapGrant;

static inline uint64_t dk_shared_cap_schema_hash(const DkRegion *p) {
    if (!p) return 0ULL;
    uint64_t h = UINT64_C(0xCBF29CE484222325);
    h ^= (uint64_t)p->col_count;
    h *= UINT64_C(0x100000001B3);
    h ^= (uint64_t)p->capacity;
    h *= UINT64_C(0x100000001B3);
    for (uint32_t c = 0u; c < p->col_count && c < DK_MAX_COLUMNS; c++) {
        h ^= (uint64_t)p->cols[c].elem_size;
        h *= UINT64_C(0x100000001B3);
        h ^= (uint64_t)p->cols[c].flags;
        h *= UINT64_C(0x100000001B3);
    }
    return h;
}

static inline bool dk_shared_cap_can_read(const DkRegion *p, uint32_t col_idx) {
    if (!p || !p->vm_base || col_idx >= p->col_count) return false;
    if (!p->is_shared_cap) return true;
    return (p->cap_read_mask & (UINT64_C(1) << col_idx)) != 0ULL;
}

static inline bool dk_shared_cap_can_write(const DkRegion *p, uint32_t col_idx) {
    if (!p || !p->vm_base || col_idx >= p->col_count) return false;
    if ((p->frozen_col_mask & (UINT64_C(1) << col_idx)) != 0ULL) return false;
    if (!p->is_shared_cap) return true;
    return (p->cap_write_mask & (UINT64_C(1) << col_idx)) != 0ULL;
}

static inline bool dk_shared_cap_export(
    const DkRegion *src,
    uint64_t read_mask,
    uint64_t write_mask,
    DkSharedCapGrant *out
) {
    if (out) memset(out, 0, sizeof(*out));
    if (!src || !src->vm_base || !out || src->col_count == 0u ||
        src->col_count > DK_MAX_COLUMNS) {
        return false;
    }
    uint64_t valid_cols = (src->col_count == 64u)
        ? ~UINT64_C(0)
        : ((UINT64_C(1) << src->col_count) - UINT64_C(1));
    if ((read_mask & ~valid_cols) != 0ULL || (write_mask & ~valid_cols) != 0ULL) {
        return false;
    }
    if (src->is_shared_cap) {
        if ((write_mask & ~src->cap_write_mask) != 0ULL) return false;
        if ((read_mask & ~src->cap_read_mask) != 0ULL) return false;
    }
    if ((write_mask & src->frozen_col_mask) != 0ULL) {
        return false;
    }

    out->source      = src;
    out->read_mask   = read_mask;
    out->write_mask  = write_mask;
    out->schema_hash = dk_shared_cap_schema_hash(src);
    out->capacity    = src->capacity;
    out->col_count   = src->col_count;
    out->valid       = true;
    return true;
}

static inline bool dk_shared_cap_attach(DkRegion *view, const DkSharedCapGrant *grant) {
    if (!view) return false;
    memset(view, 0, sizeof(*view));
    if (!grant || !grant->valid || !grant->source || !grant->source->vm_base) {
        return false;
    }
    const DkRegion *src = grant->source;
    if (grant->col_count != src->col_count || grant->capacity != src->capacity ||
        grant->schema_hash != dk_shared_cap_schema_hash(src)) {
        return false;
    }

    *view                      = *src;
    view->is_shared_cap        = true;
    view->is_persistent        = false;
    view->is_shared_mem        = false;
    view->intern_state         = NULL;
    view->intern_free_fn       = NULL;
    view->delta_state          = NULL;
    view->delta_free_fn        = NULL;
    view->delta_on_destroy_fn  = NULL;
    view->cap_read_mask        = grant->read_mask;
    view->cap_write_mask       = grant->write_mask;
    view->cap_orig_frozen_mask = src->frozen_col_mask;

    for (uint32_t c = 0u; c < view->col_count; c++) {
        uint64_t bit = UINT64_C(1) << c;
        bool can_r = (grant->read_mask & bit) != 0ULL;
        bool can_w = (grant->write_mask & bit) != 0ULL;
        if (!can_w) {
            view->frozen_col_mask |= bit;
            DkColMapping *col = &view->cols[c];
            uint32_t n_banks = (col->flags & DK_COL_TMR) ? 3u : 1u;
            if (!view->is_stack_backed && col->bank_committed_bytes > 0u) {
                for (uint32_t b = 0u; b < n_banks; b++) {
                    uint8_t *base = dk_col_vm_base(col, b);
                    if (!base) continue;
                    if (can_r) {
                        (void)dk_vm_protect_ro(base, col->bank_committed_bytes);
                    } else {
                        (void)dk_vm_protect_none(base, col->bank_committed_bytes);
                    }
                }
            }
            if (!can_r) {
                for (uint32_t b = 0u; b < n_banks; b++) {
                    col->banks[b] = NULL;
                }
            }
        }
    }
    return true;
}

static inline void dk_shared_cap_detach(DkRegion *view) {
    if (!view || !view->is_shared_cap) return;
    dk_region_restore_shared_cap_prot(view);
    memset(view, 0, sizeof(*view));
}

/* -------------------------------------------------------------------------
 * M8: Whole-Pipeline Physical Page Overlay Binding (`DkOverlayBackup`)
 * ------------------------------------------------------------------------- */

typedef struct DkOverlayBackup {
    uint8_t *orig_bank0;
    uint8_t *orig_alloc_base0;
    size_t   orig_color_offset;
    size_t   orig_committed_bytes;
    uint32_t col_idx;
    bool     active;
} DkOverlayBackup;

static inline bool dk_region_overlay_bind(
    DkRegion *p,
    uint32_t col_idx,
    uint8_t *overlay_ptr,
    size_t overlay_bytes,
    DkOverlayBackup *bak
) {
    if (!p || !p->vm_base || !overlay_ptr || !bak || col_idx >= p->col_count) {
        return false;
    }
    if (p->is_stack_backed || p->is_persistent || p->is_shared_mem || p->is_shared_cap) {
        return false;
    }
    uint64_t bit = UINT64_C(1) << col_idx;
    if ((p->overlaid_col_mask & bit) != 0ULL) return false;
    if ((p->frozen_col_mask & bit) != 0ULL) return false;
    if (((uintptr_t)overlay_ptr & (DK_COL_ALIGN - 1u)) != 0u) return false;

    DkColMapping *col = &p->cols[col_idx];
    if ((col->flags & (uint32_t)DK_COL_TMR) != 0u) return false;

    size_t required = col->bank_committed_bytes;
    if (required == 0u) {
        required = dk_col_data_bytes(p->capacity, col->elem_size, col->flags);
    }
    if (overlay_bytes < required) return false;

    bak->orig_bank0           = col->banks[0];
    bak->orig_alloc_base0     = col->bank_alloc_base[0];
    bak->orig_color_offset    = col->color_offset;
    bak->orig_committed_bytes = col->bank_committed_bytes;
    bak->col_idx              = col_idx;
    bak->active               = true;

    memset(overlay_ptr, 0, overlay_bytes);
    col->banks[0]             = overlay_ptr;
    col->bank_alloc_base[0]   = overlay_ptr;
    col->color_offset         = 0u;
    col->bank_committed_bytes = overlay_bytes;
    p->overlaid_col_mask     |= bit;
    return true;
}

static inline void dk_region_overlay_unbind(DkRegion *p, DkOverlayBackup *bak) {
    if (!p || !bak || !bak->active || bak->col_idx >= p->col_count) return;
    uint32_t col_idx          = bak->col_idx;
    DkColMapping *col         = &p->cols[col_idx];
    col->banks[0]             = bak->orig_bank0;
    col->bank_alloc_base[0]   = bak->orig_alloc_base0;
    col->color_offset         = bak->orig_color_offset;
    col->bank_committed_bytes = bak->orig_committed_bytes;
    p->overlaid_col_mask     &= ~(UINT64_C(1) << col_idx);
    memset(bak, 0, sizeof(*bak));

    if (p->committed_slots > 0u) {
        size_t data_need = dk_col_data_bytes(p->committed_slots, col->elem_size, col->flags);
        size_t need = dk_align_up(col->color_offset + data_need, p->granularity);
        if (need > col->bank_reserved_bytes) need = col->bank_reserved_bytes;
        if (need > col->bank_committed_bytes) {
            size_t delta = need - col->bank_committed_bytes;
            uint8_t *base = dk_col_vm_base(col, 0u);
            if (base && dk_vm_commit(base + col->bank_committed_bytes, delta)) {
                bool frozen = (p->frozen_col_mask & (UINT64_C(1) << col_idx)) != 0ULL;
#if DK_HAVE_LINUX_MPK
                if (p->mpk_key_plus1 != 0u) {
                    int prot = frozen ? PROT_READ : (PROT_READ | PROT_WRITE);
                    (void)syscall(SYS_pkey_mprotect, base + col->bank_committed_bytes, delta,
                                  prot, (int)(p->mpk_key_plus1 - 1u));
                } else
#endif
                if (frozen) {
                    (void)dk_vm_protect_ro(base + col->bank_committed_bytes, delta);
                }
                col->bank_committed_bytes = need;
            }
        }
    }
}

#ifdef __cplusplus
}
#endif

#endif /* DEKKER_SILICON_H */
