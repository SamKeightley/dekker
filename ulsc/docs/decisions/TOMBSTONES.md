# Tombstone Ledger — Ruled-Out Designs & Optimizations

> Counterfactual failure memory. Consult this file during `orient-codebase` and `systematic-debug` before re-proposing retired designs.

## Entry Rules

- Record any design, optimization, or naming/representation experiment that failed against measurable evidence or architectural constraints.
- Keep each entry to **1 concise row** with concrete evidence and a falsifiable **Revisit Only If** trigger.

## Ruled-Out Approaches

| Date | Ruled-Out Design / Optimization | Context / Constraint | Observed Failure Evidence | Revisit Only If |
| :--- | :--- | :--- | :--- | :--- |
| `2026-12-28` | Binary-only on-disk source repository (no UTF-8 working-tree text) | Spec 02 persistence & VCS audit | Breaks vanilla `git diff`, GitHub PR review, and `ripgrep` unless every host installs custom `textconv`/FUSE daemons | Native semantic VCS (`.stria`) ships universal zero-plugin web & CLI review adapters |
| `2026-12-28` | Line-number-indexed lexer comment side-streams | Spec 04 multi-skin Trivia round-tripping | Braces `{ }` disappear in `.pyk` and reappear in `.dek`, shifting line numbers and corrupting comment attachment | Never (semantic `NodeId`-anchored `TriviaSidecar` is strictly superior) |
| `2026-12-28` | Non-rewound function-scoped bump arena for loop-local temporaries | Spec 07/09 `ThetaLoop` allocation benchmark (`100k` iters x `64B`) | Consumed `6,400,000 B` (`6.4 MB`) peak RAM vs `64 B` (`100,000x` lower) with 1-instruction `S0LoopScratch` back-edge rewind | Temporary allocation is proven via Pass 3 to survive across the loop back-edge |
| `2026-12-28` | Pairing `FastRegisterFlagSplit` (`_out_ok` pointer) with indirect `TailEvidenceVTable` in C23 | Spec 11 16-combination `gcc -O3` x86-64 disassembly matrix | Spilling `_out_ok` across indirect SysV `call *0x8(%rdx)` inflated `extract_and_account` from `89 B` (`tagged_struct`) to `103 B` | Target ABI passes vtable evidence in a dedicated callee-preserved register (`R14`) natively |
| `2026-12-28` | Emitting textual assembly (`.s`) and invoking external `as`/`ld` on normal builds | Spec 12 native backend pipeline | Subprocess `as` + `ld` + glibc startup inflated standalone binary to `~16,100 B` vs `480 B` (`33.5x` smaller) via direct byte + `ELF64` emission | User explicitly requests human textual export via `ulsc view --skin=ulsc` (Skin `-1`) |
