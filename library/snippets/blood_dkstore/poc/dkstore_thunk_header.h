/*
 * poc/dkstore_thunk_header.h
 *
 * Strict ISO C11/C23 Freestanding Binary Layout Specification for Dekker `DkStore`:
 *   - 64-byte cache-line-aligned `@Persistent` SoA header (`M10`)
 *   - 4-tier Red-Green Merkle function digests (`abi`, `effect`, `contract`, `body`)
 *   - Per-function `DkNativeThunkEntry` & `DkRelocSlot` descriptors
 *   - Slack-padded `.text` slot descriptor for zero-linker in-place patching
 *   - `DkTestLedgerRow` for O(1) transitive hash-cone test skipping
 */

#ifndef DEKKER_DKSTORE_THUNK_HEADER_H
#define DEKKER_DKSTORE_THUNK_HEADER_H

#include <stdalign.h>
#include <stddef.h>
#include <stdint.h>

#define DKSTORE_MAGIC_LE       UINT64_C(0x524F54535F524B44) /* "DKR_STOR" */
#define DKSTORE_FORMAT_VERSION UINT32_C(1)

/* Data-only security flags: cache blobs NEVER execute compile-time hooks */
#define DKSTORE_FLAG_DATA_ONLY_NON_EXEC (UINT32_C(1) << 0)
#define DKSTORE_FLAG_BOUNDS_MASKED_SOA  (UINT32_C(1) << 1)

/* NativeThunk flags */
#define DK_THUNK_LEAF                   ((uint16_t)(1u << 0))
#define DK_THUNK_TAIL_RESUMPTIVE        ((uint16_t)(1u << 1))
#define DK_THUNK_CONSTANT_TIME_CLEAN    ((uint16_t)(1u << 2))
#define DK_THUNK_SIMD_VECTORIZED        ((uint16_t)(1u << 3))

/* Relocation kinds inside a cached NativeThunk */
enum DkRelocKind {
    DK_RELOC_NONE          = 0,
    DK_RELOC_CALL_REL32    = 1, /* x86-64 E8 rel32 / ARM64 BL imm26 */
    DK_RELOC_RODATA_REL32  = 2, /* RIP-relative or ADRP+ADD read-only constant */
    DK_RELOC_COLD_TRAP_REL = 3  /* Out-of-line cold trap block displacement */
};

/* TestLedger capability purity classification */
enum DkTestCapClass {
    DK_TEST_CAP_PURE_OR_VIRTUAL = 0, /* Eligible for O(1) TestLedger memoized skip */
    DK_TEST_CAP_LIVE_OS         = 1  /* Touches live OS layer; always re-runs by default */
};

typedef struct DkHash256 {
    uint8_t bytes[32];
} DkHash256;

/*
 * Master 128-byte (2 cache lines) mmap header for `~/.cache/dekker/<sha>/<ws>/store.dkdb`.
 * `_Alignas(64)` on the first member enforces 64B struct alignment in pure ISO C11/C23.
 */
typedef struct DkStoreHeader {
    _Alignas(64) uint64_t magic_le;  /* 0x00: DKSTORE_MAGIC_LE */
    uint32_t  format_version;        /* 0x08: DKSTORE_FORMAT_VERSION */
    uint32_t  security_flags;        /* 0x0C: DKSTORE_FLAG_* */
    DkHash256 compiler_build_sha;    /* 0x10: Exact compiler + target ISA identity */
    uint64_t  func_count;            /* 0x30: Rows in DkFuncDigests SoA table */
    uint64_t  func_table_offset;     /* 0x38: Byte offset to DkFuncDigests */
    /* --- Cache line 1 boundary (0x40) --- */
    uint64_t  thunk_count;           /* 0x40: Rows in DkNativeThunkEntry table */
    uint64_t  thunk_table_offset;    /* 0x48: Byte offset to DkNativeThunkEntry */
    uint64_t  reloc_count;           /* 0x50: Rows in DkRelocSlot table */
    uint64_t  reloc_table_offset;    /* 0x58: Byte offset to DkRelocSlot */
    uint64_t  code_blob_bytes;       /* 0x60: Total machine bytes in code arena */
    uint64_t  code_blob_offset;      /* 0x68: Byte offset to 64B-aligned machine bytes */
    uint64_t  test_ledger_count;     /* 0x70: Rows in DkTestLedgerRow table */
    uint64_t  test_ledger_offset;    /* 0x78: Byte offset to DkTestLedgerRow */
} DkStoreHeader;

_Static_assert(sizeof(DkStoreHeader) == 128, "DkStoreHeader must occupy exactly 2 64B cache lines");
_Static_assert(_Alignof(DkStoreHeader) == 64, "DkStoreHeader must be 64B cache-line aligned");
_Static_assert(offsetof(DkStoreHeader, thunk_count) == 64, "Second cache line starts at thunk_count");

/*
 * Four-tier Red-Green Merkle digest row per function definition (128 bytes = 2 cache lines).
 */
typedef struct DkFuncDigests {
    _Alignas(64) DkHash256 abi_hash; /* 0x00: Calling convention + param/return physical layouts */
    DkHash256 effect_hash;           /* 0x20: (R,W,S+,S-) masks + ServiceSet + @Capability mask */
    /* --- Cache line 1 boundary (0x40) --- */
    DkHash256 contract_hash;         /* 0x40: Typed AST of require/ensure/invariant/ProvenId */
    DkHash256 body_hash;             /* 0x60: Whitespace-stripped alpha-normalized DIR body */
} DkFuncDigests;

_Static_assert(sizeof(DkFuncDigests) == 128, "DkFuncDigests must be 128 bytes");
_Static_assert(_Alignof(DkFuncDigests) == 64, "DkFuncDigests must be 64B aligned");

/*
 * Compact 16-byte relocation fixup slot inside a cached NativeThunk.
 */
typedef struct DkRelocSlot {
    uint32_t patch_offset;           /* Offset within thunk machine bytes */
    uint32_t target_sym_id;          /* Interned target symbol ID */
    int32_t  addend;                 /* Signed addend (e.g. -4 for x86-64 PC-rel32) */
    uint16_t reloc_kind;             /* enum DkRelocKind */
    uint16_t reserved_zero;
} DkRelocSlot;

_Static_assert(sizeof(DkRelocSlot) == 16, "DkRelocSlot must be 16 bytes");

/*
 * 64-byte (1 cache line) cached NativeThunk metadata entry.
 */
typedef struct DkNativeThunkEntry {
    _Alignas(64) DkHash256 codegen_key; /* 0x00: Full specialization & layer-binding digest */
    uint64_t  code_blob_rel_off;     /* 0x20: Offset inside code blob arena */
    uint32_t  code_byte_len;         /* 0x28: Emitted machine code size */
    uint32_t  reloc_first_idx;       /* 0x2C: Start index in DkRelocSlot table */
    uint64_t  clobber_reg_mask;      /* 0x30: Touched registers (for release caller spill elision) */
    uint32_t  stack_frame_bytes;     /* 0x38: Verified static frame size (feeds @isr MaxStack) */
    uint16_t  reloc_count;           /* 0x3C: Number of relocations */
    uint16_t  thunk_flags;           /* 0x3E: DK_THUNK_* bitmask */
} DkNativeThunkEntry;

_Static_assert(sizeof(DkNativeThunkEntry) == 64, "DkNativeThunkEntry must fit 1 64B cache line");
_Static_assert(_Alignof(DkNativeThunkEntry) == 64, "DkNativeThunkEntry must be 64B aligned");

/*
 * 32-byte `.text` slack-padded slot descriptor used by the dev-mode in-place binary patcher.
 */
typedef struct DkTextSlotDesc {
    uint32_t sym_id;                 /* 0x00: Specialized function symbol ID */
    uint32_t slot_file_off;          /* 0x04: File offset inside dev executable `.text` */
    uint64_t slot_rva;               /* 0x08: Virtual address / RVA of canonical entry point */
    uint32_t slot_capacity;          /* 0x10: 64B-aligned reserved slack capacity (~1.5x initial) */
    uint32_t active_code_len;        /* 0x14: Current live machine code bytes */
    uint32_t overflow_rva;           /* 0x18: Non-zero if routed to Tail Overflow Arena via JMP/B */
    uint32_t patch_generation;       /* 0x1C: Monotonic hot-patch counter */
} DkTextSlotDesc;

_Static_assert(sizeof(DkTextSlotDesc) == 32, "DkTextSlotDesc must be 32 bytes");

/*
 * 64-byte (1 cache line) TestLedger row for O(1) deterministic test skipping.
 */
typedef struct DkTestLedgerRow {
    _Alignas(64) DkHash256 test_run_key; /* 0x00: blake3(compiler_sha || layer_wiring || XOR(thunk_keys)) */
    uint64_t  last_pass_epoch_ms;    /* 0x20: Timestamp of verified PASS */
    uint32_t  test_sym_id;           /* 0x28: Test or simulation block symbol ID */
    uint32_t  duration_micros;       /* 0x2C: Recorded execution time */
    uint32_t  effective_os_cap_mask; /* 0x30: Must be 0 (None) for automatic cache skip */
    uint16_t  cap_class;             /* 0x34: enum DkTestCapClass */
    uint16_t  last_status;           /* 0x36: 1 = PASS, 2 = FAIL */
    uint64_t  shrunk_seed;           /* 0x38: Minimal failing counterexample seed if status == FAIL */
} DkTestLedgerRow;

_Static_assert(sizeof(DkTestLedgerRow) == 64, "DkTestLedgerRow must fit 1 64B cache line");
_Static_assert(_Alignof(DkTestLedgerRow) == 64, "DkTestLedgerRow must be 64B aligned");

#endif /* DEKKER_DKSTORE_THUNK_HEADER_H */
