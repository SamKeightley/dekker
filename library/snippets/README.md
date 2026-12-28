# Reference Code Snippets & Executable Prototypes (`library/snippets/`)

Standalone, zero-dependency reference implementations, freestanding ISO C11/C23 binary layout headers, grammars, and multi-skin Rosetta programs extracted from the **`New Language Dev`** and **`Universal Semantic Core`** design sessions for direct reference during compiler and runtime implementation.

## Quick Verification

Run every prototype demo, automated `unittest` suite, and C11 static-layout header check in one command:

```bash
python3 library/snippets/run_all_snippets.py
```

## Snippet Suites

| Folder | Origin Session | Contents & Purpose |
| :--- | :--- | :--- |
| [`dekker_memory_runtime/`](./dekker_memory_runtime/) | [Volume 08 — *Dekker Memory Architecture*](../08-dekker-memory-architecture.md) | Freestanding C11/C23 reference headers for constant-time `secret<T>` scrubbing (`dekker_hardening.h`), OS sandboxing (`dekker_sandbox.h`), `M16`/`M24` column compression (`dekker_compress.h`), `F4`/`F13` deterministic replay (`dekker_replay.h`), `M14`/`M18` interning & append deltas (`dekker_interned.h`), zero-`malloc` task pools (`dekker_tasks.h`), and `M17`/`M8` page-flip rings (`dekker_pageflip.h`). |
| [`unified_precision_c_brace/`](./unified_precision_c_brace/) | [Volume 09 — *Rebranding & Syntax Harmonization*](../09-rebranding-and-name-alternatives.md) | Harmonized Dekker ↔ Binchkn `k=1 LL(1)` Precision C-Brace EBNF ([`precision_c_brace_unified.ebnf`](./unified_precision_c_brace/precision_c_brace_unified.ebnf)), side-by-side surface comparisons ([`showcase_tour.bck`](./unified_precision_c_brace/showcase_tour.bck), [`Showcase.bckc`](./unified_precision_c_brace/Showcase.bckc), [`Showcase_Allman_CSharp.bck`](./unified_precision_c_brace/Showcase_Allman_CSharp.bck)), and runnable case-folded `@Field` pun parser + `.bcki` outliner ([`unified_pack/`](./unified_precision_c_brace/unified_pack/prototype/bck_ll1.py)). |
| [`bcast_dual/`](./bcast_dual/) | [Volume 10 — *Overall Specification Generation*](../10-overall-specification-generation.md) | Fixed 16-byte (128-bit) 32-opcode `BCAST` RVSDG node slab, closed-form symbolic reverse-mode Automatic Differentiation (`grad_reverse`), and Flavour M (`.bck`) ↔ Flavour C (`.bckc`) bijective digest verifier ([`bcast_dual.py`](./bcast_dual/bcast_dual.py)). |
| [`blood_dkstore/`](./blood_dkstore/) | [Volume 11 — *Dekker Architecture & Blood Lessons*](../11-dekker-architecture-and-blood-lessons.md) | `DkStore` 4-tier Red-Green Merkle DAG (`abi`/`effect`/`contract`/`body`), slack-padded `.text` in-place `NativeThunk` binary patcher (`0xE9` Tail Overflow Arena fallback), `TestLedger` selective hash-cone skipping, zero-vtable `service`/`layer`/`provide` specialization, `DK-E702` capability attenuation, and 64B-aligned C11 header ([`poc/dkstore_thunk_header.h`](./blood_dkstore/poc/dkstore_thunk_header.h)). |
| [`pi0_psoup/`](./pi0_psoup/) | [Volume 11 — *Dekker Architecture & Blood Lessons*](../11-dekker-architecture-and-blood-lessons.md) | 30-rule x86-64 `.psoup` reaction catalog ([`isa/x86_64_core.psoup`](./pi0_psoup/isa/x86_64_core.psoup)), Bit-Vector Separation Logic (`&*`) upward CHAM condenser ([`prototype/psoup_condense.py`](./pi0_psoup/prototype/psoup_condense.py)), C11 signed-overflow UB bubbling & `U5` trap elision, hardware `secret` leak detection, and 64B `Pi0CondensedSummary` C11 capsule ([`poc/pi0_thunk_summary.h`](./pi0_psoup/poc/pi0_thunk_summary.h)). |
| [`ulsc_primordial_soup/`](./ulsc_primordial_soup/) | [Volume 12 — *Universal Semantic Core Genesis*](../12-universal-semantic-core-ulsc-genesis.md) | Direct x86-64 machine-byte → Assembly Lens → Core RVSDG molecule condenser ([`primordial_soup_engine.py`](./ulsc_primordial_soup/primordial_soup_engine.py)) + multi-skin Rosetta examples (`.dek`, `.pyk`, `.rsk`, and Skin `-1` [`.asm`](./ulsc_primordial_soup/examples/skin_minus1_extract_and_account.asm)). |
