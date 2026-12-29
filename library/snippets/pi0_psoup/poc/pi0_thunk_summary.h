/*
 * poc/pi0_thunk_summary.h
 *
 * Strict ISO C11/C23 Binary Summary of a Condensed Pi0 (.psoup) Block/Function Molecule.
 * Stored alongside each DkNativeThunkEntry in DkStore so hardware facts bubble
 * directly into DIR/BCAST without re-scanning machine instructions.
 */

#ifndef DEKKER_PI0_THUNK_SUMMARY_H
#define DEKKER_PI0_THUNK_SUMMARY_H

#include <stdalign.h>
#include <stddef.h>
#include <stdint.h>

/* Condensed hardware assurance flags bubbled from Stratum 0 -> Stratum 2 */
#define PI0_PROP_CONSTANT_TIME_CLEAN   (UINT32_C(1) << 0) /* Zero secret branch/idx/idiv leaks */
#define PI0_PROP_SECRET_SLOTS_WIPED    (UINT32_C(1) << 1) /* All dirty secret slots volatile-zeroed */
#define PI0_PROP_C11_UB_FREE           (UINT32_C(1) << 2) /* Zero undischarged signed-ovf/div0/OOB */
#define PI0_PROP_STACK_BALANCED        (UINT32_C(1) << 3) /* rsp delta == 0 across all exits */
#define PI0_PROP_PINNED_REGS_INTACT    (UINT32_C(1) << 4) /* R14/R15 (X27/X28) untouched by user ops */
#define PI0_PROP_CARRY_FLAG_ABI        (UINT32_C(1) << 5) /* CF=0 on Ok exit, CF=1 on cold fail */
#define PI0_PROP_RFO_STREAMING_STORES  (UINT32_C(1) << 6) /* Write-only non-temporal stores active */
#define PI0_PROP_SPECTRE_MASKED_LOADS  (UINT32_C(1) << 7) /* Dynamic coordinates masked by 2^k - 1 */

typedef struct Pi0CondensedSummary {
    _Alignas(64) uint64_t gp_clobber_mask;   /* 0x00: Exact modified GP registers (enables U2 RegCall) */
    uint64_t simd_clobber_mask;              /* 0x08: Exact modified YMM/ZMM/V registers */
    uint32_t nominal_wcet_cycles;            /* 0x10: Worst-case straight-line/loop-body cycle sum */
    uint32_t fuel_checkpoint_max_delta;      /* 0x14: Must be <= 256 cycles for Menhir Pass 5 */
    uint32_t peak_stack_frame_bytes;         /* 0x18: Exact verified stack depth (feeds @isr MaxStack) */
    uint32_t assurance_flags;                /* 0x1C: PI0_PROP_* bitmask */
    uint32_t undischarged_vc_count;          /* 0x20: 0 in --mode=release once QF_LIA/QF_BV proves VCs */
    uint32_t elidable_guard_count;           /* 0x24: Number of jo/jc guards proven dead (U5) */
    uint64_t read_block_mask;                /* 0x28: Condensed Separation-Logic ReadMask */
    uint64_t write_block_mask;               /* 0x30: Condensed Separation-Logic WriteMask */
    uint64_t secret_taint_out_mask;          /* 0x38: Bitmask of return registers carrying secret */
} Pi0CondensedSummary;

_Static_assert(sizeof(Pi0CondensedSummary) == 64, "Pi0CondensedSummary must fit 1 64B cache line");
_Static_assert(_Alignof(Pi0CondensedSummary) == 64, "Pi0CondensedSummary must be 64B aligned");

#endif /* DEKKER_PI0_THUNK_SUMMARY_H */
