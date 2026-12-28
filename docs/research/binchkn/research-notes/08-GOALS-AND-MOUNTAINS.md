# 08 — Goals and mountains

← [07 — Idea seeds](./07-IDEA-SEEDS.md) · [Research notes](./README.md)

Binchkn is new and still in development. Freeze 0.1 is a working draft.
The numeric ambitions and supremacy statements in the v2.2 monographs,
the v2.9 reports, and earlier reviews remain **goals**: directions to
point to, and mountains to climb.

This note lists those goals. It keeps each one as a direction. It
records where the wording appears, the current status, what a climb
would require, what would count as success, and the honest limit.

Nothing in this note retracts, erases, or rewrites the v2.9 reports or
the v2.2 monographs. A goal is labeled as a goal. A printed percentage
or KiB figure in those reports is a target or a proxy count until a
named measurement exists.

## How to read a row

| Field | Meaning |
| --- | --- |
| Goal | The direction, in the wording of the reports or reviews |
| Where | Files that still carry that wording |
| Status | `not yet measured` or `not yet built`, plus any live source gate |
| Climb | What would be needed to test or reach the goal |
| Success | What would count as reaching it |
| Limit | The honest bound on the claim |

Current repository reality used below: `prototype/bck_ll1.py` is a
freeze 0.1 parse and shallow-gate checker. It has no C11 backend, no
native emitter, no `bck outline` command, and no `--agent-diag` flag.
`estimate_bpe_tokens` in that checker is a character-length heuristic.
Chapter 06 of v2.9 cites a regex subword proxy. Neither run is a
published `tiktoken` measurement.

---

## 1. Runtime speed and assembly

### G1. Beat the assembly a person actually writes

- **Goal.** Outperform / beat / be faster than hand-written assembly,
  and outperform human-written assembly at scale. The user restated the
  climb as: beat the assembly a person actually writes, on a named
  program, machine, and measurement.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  title and §1: *"Direct Machine-Code Generation & Outperforming
  Hand-Written Assembly"*; *"Across real subsystems of 500 to 500,000
  lines, however, human-written assembly (and C/C++) routinely leaves
  20%–300% throughput uncaptured"*.
  [`../v2.9/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  records the earlier title *"Outperforming Hand-Written Assembly"*.
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md)
  names *"Beating hand-written assembly"*.
  [`../00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md)
  keeps *"beating hand-written assembly"* as a research claim.
  [`../DEFERRED.md`](../DEFERRED.md) lists *"Outperforming
  hand-written assembly"*.
  [`04-THEORY-SYNTHESIS.md`](./04-THEORY-SYNTHESIS.md) and
  [`01-CONVERSATION-RECORD.md`](./01-CONVERSATION-RECORD.md) record
  the earlier review: *"beats assembly"* remains unsupported as a
  result.
- **Status.** Not yet built. No native backend and no runtime
  benchmark exist.
- **Climb.** Finish the freeze checker and a boring C11 backend.
  Then emit machine code. Write, for each named kernel, the assembly a
  competent person would actually ship. Run both on a named CPU, with
  a named compiler or assembler, input size, and metric (wall time,
  cycles, or throughput).
- **Success.** On that named program, machine, and measurement, the
  Binchkn binary is faster than the person's assembly, and the sources,
  flags, and raw numbers are published.
- **Limit.** A 6-instruction micro-loop written by an expert can match
  the ISA peak. The useful mountain is large evolving subsystems, where
  people leave register allocation, SoA layout, and port scheduling on
  the table. A win on one kernel is a win on that kernel.

### G2. Faster than C, and recover the 20%–300% left on the table

- **Goal.** Be faster than C on real subsystems. Capture the
  `20%–300%` throughput that v2.2 says human-written assembly and C/C++
  leave uncaptured.
- **Where.** [`04-THEORY-SYNTHESIS.md`](./04-THEORY-SYNTHESIS.md):
  *"Performance claims such as 'faster than C' or 'beats assembly'
  remain unsupported."*
  [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  §1.
- **Status.** Not yet measured.
- **Climb.** Same backend path as G1. Compare Binchkn, C, and the
  person's assembly on the same named workloads, including
  `rosetta/01_verlet_soa.bck` and a multi-module pipeline.
- **Success.** A published table where Binchkn is faster than C on the
  named programs, with the 20%–300% band either observed or revised
  from the measurement.
- **Limit.** C with `restrict`, LTO, and a tuned SoA layout is a
  strong baseline. The comparison has to name the C that was actually
  written.

### G3. SIMD fusion, `noalias`, clobber masks, `@hot` superoptimization

- **Goal.** Fuse `Columnar` pipelines into one SIMD loop; keep
  `100%` disjoint columns; preserve only actual callee clobbers;
  run a microsecond-bounded `@hot` e-graph pass.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  §§1.1, 1.3, 1.4.
  [`../v2.9/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  hypotheses H2 and H3.
  [`../../DEFERRED.md`](../DEFERRED.md): SIMD loop fusion,
  interprocedural clobber masks, e-graph superoptimization.
- **Status.** Not yet built.
- **Climb.** Stage-A C11 with `restrict` first. Then a native or
  optimizing backend that can fuse loops and record clobbers. Measure
  LLC misses, DRAM traffic, and spill counts against the C11 baseline.
- **Success.** Named pipelines show fewer intermediate stores and
  fewer spills than the Stage-A C11 build, with matching results.
- **Limit.** Fusion and clobber masks help when the source invariants
  hold. They do not by themselves beat expert assembly on a tiny
  kernel.

### G4. Zero extra hot-path instructions versus C / Rust / Zig

- **Goal.** Graduation Gate 3: *"Zero extra hot-path instructions
  compared to optimal hand-written C/Rust/Zig"* (`VFMADD`/`FMLA`,
  2-byte `JC`, branchless `AND` mask).
- **Where.** [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  Gate 3.
- **Status.** Not yet measured. No native hot path exists.
- **Climb.** Compile the named Rosetta kernels through a backend.
  Disassemble. Count hot-path instructions against C, Rust, and Zig
  builds of the same workload.
- **Success.** The Binchkn hot path uses no extra instructions versus
  those baselines on the named kernels.
- **Limit.** Instruction count is one metric. Cache behavior, ABI
  spills, and check placement still matter.

---

## 2. Carry-flag error ABI

### G5. `CF=1` error ABI speedups

- **Goal.** Lower `T ! E` so success returns in ordinary registers
  with `CF = 0`, failure sets `CF = 1`, and `?` / `must` emit a
  2-byte `JC` (`B.CS` on ARM64), predicted not-taken at about
  `0.25` cycle. Cut `.text` size and register spills on error-heavy
  parsers versus tagged structs. Avoid the `20–40%` `.eh_frame`
  bloat attributed to C++ / C# exceptions.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  §1.2.
  [`../v2.9/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  hypothesis H1.
  [`../v2.9/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-07.
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-06: *"lowers to 2-byte `JC .L_cold_fail`"*.
  [`../05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md)
  Tier 1 names the `CF=1` ABI.
  [`../00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md)
  and [`../../DEFERRED.md`](../DEFERRED.md) keep the ABI deferred.
  [`../16-MASTER-IMPLEMENTATION-PLAN.md`](../monographs/16-MASTER-IMPLEMENTATION-PLAN.md)
  Phase 5: benchmark `CF=1` against C11 structs.
  [`04-THEORY-SYNTHESIS.md`](./04-THEORY-SYNTHESIS.md) lists the
  carry-flag ABI among claims that stay unproven as results.
- **Status.** Not yet built. Source `T ! E` exists. Machine lowering
  is deferred.
- **Climb.** Ship Stage-A tagged C11 structs. Then a Stage-B x86-64
  and ARM64 emitter. Compile `rosetta/04_wire_parser.bck` both ways.
  Measure `.text` size, spill counts, and parser throughput.
- **Success.** On that named parser, the `CF=1` ABI produces a
  smaller or faster hot path than the C11 tagged-struct lowering,
  with published disassembly.
- **Limit.** The ABI is an internal calling convention. FFI and
  debuggers still need a defined mapping. A 2-byte `JC` is a local
  encoding fact; end-to-end speed still depends on the rest of the
  function.

---

## 3. Spectre, masks, and `secret`

### G6. Spectre / mask confinement, narrowed to what can be claimed

- **Goal.** Keep a branchless `AND`-mask confinement on sealed
  power-of-two slabs, as a per-load Spectre-v1 spatial bounds
  mitigation. The original v2.2 wording aimed higher: mask loads
  *"physically cannot form an effective virtual address outside
  `[0, 2^k - 1]`"*, *"eliminating spatial OOB, type confusion, and
  Spectre-PHT speculative cross-object reads simultaneously"*, and
  *"without `LFENCE`"*.
- **Where.** [`../02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  §2.2.
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-03.
  [`../v2.9/02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md):
  *"On sealed $2^k$ slabs, `slot & CAPACITY_MASK` provides a
  branchless per-load Spectre-v1 spatial bounds mitigation for that
  array access."*
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md)
  records the narrowed wording.
  [`../00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md)
  lists *"hardware Spectre enforcement"*.
  [`../../DEFERRED.md`](../DEFERRED.md) lists the same.
  [`04-THEORY-SYNTHESIS.md`](./04-THEORY-SYNTHESIS.md): *"An index
  mask is a Spectre-v1 mitigation for that load."*
- **Status.** Not yet built as a lowering. Recyclable pools in the
  later law use generational `Link[T @G]`, which needs a generation
  check as well as a mask.
- **Climb.** Specify the sealed-slab case separately from recyclable
  pools. Emit the mask on a real backend. Run a named Spectre-v1
  probe on named hardware, with and without the mask, and publish
  the observed leakage or its absence for that load.
- **Success.** On sealed `2^k` slabs, a published probe shows the
  masked load stays inside that column under speculation, on the
  named CPU.
- **Limit.** The claim that can be climbed is per-load Spectre-v1
  spatial confinement on append-only `2^k` slabs. Generational
  checks, ordinary branches, SMT, and other Spectre variants remain
  separate mountains. Language-wide Spectre immunity stays a
  direction whose honest summit is that narrowed mitigation plus
  whatever further probes later justify.

### G7. Hardware Spectre enforcement and end-to-end `secret`

- **Goal.** Hardware-enforced Spectre resistance, plus constant-time
  `secret`: no secret branch or index, volatile zeroization, and a
  backend constant-latency ISA whitelist checked by disassembly.
- **Where.** [`../02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  §3.
  [`../v2.9/02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  §5.
  [`../v2.9/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-08.
  [`../17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md`](../monographs/17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md)
  hole 9.
  [`../22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md`](../monographs/22-ARCHITECTURAL-COHESION-AND-CONSTITUTIONAL-LAWS.md)
  Law IX.
  [`../00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md).
- **Status.** Source gate live: `E_SECRET_BRANCH` (and
  `E_SECRET_INDEX` in the corpus). Backend whitelist, zeroization
  lowering, and disassembly corpus are not yet built.
- **Climb.** Lower `secret` through Stage-A C11 with volatile
  barriers. Then add a Stage-B ISA whitelist and an `objdump`
  regression corpus. Measure timing on named secret kernels.
- **Success.** Disassembly of named `secret` functions stays inside
  the whitelist, zeroization survives optimization, and a timing
  test on named hardware shows no secret-dependent branch.
- **Limit.** Source rejection of secret branches is a compile-time
  gate. Optimizing C and LLVM can reintroduce branches. ISA
  constant-time claims wait on the backend corpus.

### G8. 50%–75% smaller links

- **Goal.** Store pool handles as `u16` or `u32` coordinates and cut
  pointer memory and L1d pressure by `50%` to `75%` versus 8-byte
  pointers.
- **Where.** [`../02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  §2.2.
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-03: *"50–75% smaller links"*.
- **Status.** Not yet measured. Later law defaults `Link[T @G]` to
  `(slot: u32, gen: u32)`, which is 8 bytes, with `Link32` as a
  freestanding opt-in.
- **Climb.** Implement both layouts. Measure RSS and cache misses on
  a named graph workload against 64-bit pointers.
- **Success.** A published footprint table for `Link32` and default
  `Link` on that workload.
- **Limit.** Default generational links match pointer width. The
  50%–75% band belongs to the compact `u16`/`u32` layouts, on
  workloads whose working set is handle-heavy.

---

## 4. Token counts and agent tokens

### G9. Token-count supremacy and most efficient token use

- **Goal.** Most efficient token use; token-count supremacy; author
  the four study workloads in fewer tokens than C, C++, C#, Go, Rust,
  Zig, and Koka, and match Python.
- **Where.** [`01-CONVERSATION-RECORD.md`](./01-CONVERSATION-RECORD.md):
  opening claims included *"most efficient token use"*.
  [`04-THEORY-SYNTHESIS.md`](./04-THEORY-SYNTHESIS.md): *"Agent
  token supremacy is unproven."*
  [`../../DEFERRED.md`](../DEFERRED.md): *"Token-count
  supremacy"*.
  [`../00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md).
  [`../06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  table: Binchkn `775` (outline `370`); Python `760`; Rust `1,139`
  (`+47.0%`); C `1,274` (`+64.4%`); *"matches Python within
  `1.4%–1.9%`"*.
  [`../v2.9/06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  reprints the `775` / `370` proxy counts.
- **Status.** Not yet measured as `tiktoken` BPE. The printed counts
  are monograph proxy counts. The live checker does not implement
  the cited `BPE_SUBWORD_RE`.
- **Climb.** Freeze the 36 source snippets. Count them with
  `tiktoken` (`cl100k_base` and `o200k_base`) and with the regex
  proxy. Publish both tables. Repeat after freeze 0.1 syntax
  (`break` / `continue`, `in` / `inout`) is the counted surface.
- **Success.** A published `tiktoken` table on the named workloads
  where Binchkn authoring tokens beat the named baselines, or a
  revised goal if they do not.
- **Limit.** Source tokens are one term. Familiar syntax, libraries,
  diagnostics, and repair turns can outweigh a 10% source-token win.
  Python can still win raw token count on short scripts.

### G10. Outline reductions: 55.9%, 49.3%, 75%–85%, and 370 read tokens

- **Goal.** Body-free `.bcki` outlines cut agent read tokens:
  v2.2 says `55.9%` (`1,778` → `784`) and `~75–85%` on large
  modules; chapter 06 says outline read `370`; v2.9 says `49.3%`
  (`1,795` → `910`).
- **Where.** [`../05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md).
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-09.
  [`../06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md).
  [`../v2.9/05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md).
  [`../v2.9/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-09.
  [`../v2.9/06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  outline `370`.
- **Status.** Not yet built as a live `bck outline` on this tree.
  The printed reductions are therefore not yet measured here.
- **Climb.** Implement `bck outline` so every exported signature
  prints inferred `using [...]`, brands, units, and contracts.
  Count source versus outline with `tiktoken` on the seven Rosetta
  files and on at least one larger module.
- **Success.** A published outline/source token table. The
  49.3% / 55.9% / 75–85% figures become measured, or they are
  replaced by the measured percentages, while remaining the
  original mountain heights.
- **Limit.** Outlines save read tokens only when agents actually
  consume `.bcki` and the outline is sufficient to skip bodies.
  Sufficiency is a separate study (v2.9 Gate 4).

### G11. About 91% agent-token reduction

- **Goal.** About `91%` agent token reduction across multi-file
  coding-agent sessions.
- **Where.** [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md)
  names *"~91% agent token reduction"* and *"unmeasured multi-file
  session percentages (`~91%`, `5–12%`)"*. The original session
  study text is not reprinted in the live chapter 05 files; the
  ledger is the surviving wording.
- **Status.** Not yet measured.
- **Climb.** Define a named agent loop: explore, edit, compile,
  repair. Run it on a named multi-file task with and without
  outlines, compact diagnostics, and holes. Count total session
  tokens, including retries.
- **Success.** A published session-token comparison. Success on
  this mountain is a measured reduction near the `91%` target, or
  a measured figure that resets the height of the mountain.
- **Limit.** Session tokens include model chatter, diffs, and
  failed repairs. Outline savings on Rosetta files do not by
  themselves establish a 91% session reduction.

### G12. 5%–12% indent savings

- **Goal.** `5–12%` indent savings.
- **Where.** [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md)
  names *"5–12% indent savings"*. v2.8 chapters proposed an
  indentation surface; v2.9 keeps Clean C-Brace as the parsed
  `.bck` surface.
- **Status.** Not yet measured. Indent is not the current parsed
  surface.
- **Climb.** If an indent view or dialect is studied, count the
  same programs in Clean C-Brace and in the indent form with
  `tiktoken`. Keep the parsed grammar singular unless a later
  freeze changes that.
- **Success.** A published token delta for indent versus braces
  on named files.
- **Limit.** Brace familiarity and `LL(1)` parsing are part of the
  current surface goal. An indent token win would still have to
  pay for dialect split and tooling.

### G13. Agent session buckets, holes, diagnostics, and CLI concision

- **Goal.** Attack the session split printed in v2.2 chapter 05:
  context exploration `~45–55%`, boilerplate `~20–30%`, compile-fix
  cascades `~20–35%`. Emit `~50`-token hole JSON. Keep
  `--agent-diag` under `35` tokens. Save hundreds of diagnostic
  tokens per iteration. Write the CLI workload in `103`/`104`
  tokens versus Python `203`.
- **Where.** [`../05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md).
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-09 and BCK-10.
  [`../v2.9/05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md).
- **Status.** Not yet built as `bck outline`, `--hole-json`, or
  `--agent-diag` on this tree. Hole syntax and some diagnostics
  exist in research text; the live CLI is `check` plus the corpus
  verifier.
- **Climb.** Implement the three CLI surfaces. Count diagnostic
  tokens and hole payloads with `tiktoken`. Run a named agent
  repair loop and count retries.
- **Success.** Diagnostics stay under 35 tokens on the named
  corpus errors; hole JSON stays near 50 tokens; the CLI Rosetta
  file stays near the printed token count under `tiktoken`.
- **Limit.** Compact diagnostics help only if the fix hint is
  correct. The 45–55 / 20–30 / 20–35 split is itself unmeasured
  telemetry in the monograph.

### G14. Dual-sympathy token reduction as a graduation gate

- **Goal.** v2.2 Gate 2: demonstrated subword BPE token reduction
  for authoring and for `.bcki` exploration. v2.9 Gate 4: real
  `tiktoken` BPE measurements and outline sufficiency, within a
  `≤ 3`-chunk per-line readability rule.
- **Where.** [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md).
  [`../v2.9/07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md).
- **Status.** Not yet measured under `tiktoken`.
- **Climb.** Same counts as G9 and G10, plus a sufficiency check
  that an agent can implement a caller from the outline alone.
- **Success.** Both gates pass on published counts and a named
  sufficiency trial.
- **Limit.** Token reduction without readability or sufficiency
  fails the later gate even if the count drops.

### G15. Syntax-cost token goals still printed in chapters 04 and 08

- **Goal.** Keep brace cost near `+0.5%` versus `do ... end`;
  treat mandatory `;` as `+5%` to `+8%` token burn; keep C-family
  skin from importing `15%–300%` slower class-and-exception
  semantics.
- **Where.** [`../04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md`](../monographs/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md).
  [`../v2.9/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md`](../monographs/04-SYNTAX-DIALECTS-AND-LL1-GRAMMAR.md).
  [`../08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md`](../monographs/08-C-FAMILY-SYNTAX-COST-AND-BRACE-HYBRID.md).
- **Status.** Not yet measured under `tiktoken`. Parser costs are
  grammar arguments, still to be locked by the freeze checker on
  the live corpus.
- **Climb.** Recount the dialect snippets with `tiktoken`. Keep
  runtime comparisons separate from token comparisons.
- **Success.** Published token deltas for the named dialect
  snippets.
- **Limit.** `+0.5%` is a proxy-count result on four short files.
  Merged BPE tokens can move the sign.

---

## 5. Compile throughput

### G16. 500k–1.5M LOC/s

- **Goal.** Compile at `500k–1.5M LOC/s` (v2.2 also writes
  `500k–1.5M+ LOC/s`) by skipping LLVM and emitting machine code
  directly.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  §2.
  [`../06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  Binchkn row: *"**500k–1.5M+ LOC/s** (target) · **4–24 KiB**"*.
  [`../v2.9/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  H5: measure actual clean-build `LOC/s`.
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md).
  [`../00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md).
  [`../16-MASTER-IMPLEMENTATION-PLAN.md`](../monographs/16-MASTER-IMPLEMENTATION-PLAN.md)
  Phase 5.
- **Status.** Not yet built. No compiler throughput exists.
- **Climb.** After Stage-A C11 works, build a direct emitter or
  measure the C11 path honestly. Time clean builds of a named
  corpus on a named machine. Report LOC/s with the line-count
  rule, core count, and whether link time is included.
- **Success.** A published clean-build rate in the
  `500k–1.5M LOC/s` band on that machine, or a measured rate that
  resets the mountain.
- **Limit.** Stage-A C11 will compile at C-compiler speed. The
  500k–1.5M band is a direct-emitter goal. Line-count rules change
  the number.

### G17. Skip LLVM and remove ~90% of compile latency

- **Goal.** *"Skipping LLVM and external system linkers (`ld` /
  `link.exe`) removes ~90% of modern compile-time latency."*
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  §2.
- **Status.** Not yet measured.
- **Climb.** Time the same programs through LLVM-based C/Rust
  toolchains and through the Binchkn path, on a named machine.
- **Success.** A published latency table showing about 90% less
  compile time than the named LLVM baseline, or a revised figure.
- **Limit.** Debug builds, LTO, and linkers dominate different
  slices of latency. The 90% figure needs a named baseline.

### G18. Incremental rebuild in single-digit milliseconds

- **Goal.** Edit one function, recompile only that slice, and patch
  `CALL rel32` in single-digit milliseconds, using `impl_hash`.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  §2 item 2.
- **Status.** Not yet built.
- **Climb.** Implement content-hash incremental native rebuild.
  Time a one-function edit on a named module.
- **Success.** Median rebuild of that edit is under 10 ms on the
  named machine.
- **Limit.** Cold start, I/O, and antivirus can dominate
  single-digit milliseconds on Windows hosts.

### G19. Sub-millisecond modular function verification

- **Goal.** v2.2 Gate 1: *"sub-millisecond modular function
  verification."*
- **Where.** [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md).
- **Status.** Not yet measured. The live checker verifies the
  freeze corpus; no published per-function timing exists.
- **Climb.** Time `bck check` per function on named files after
  the freeze 0.2 semantic checker exists.
- **Success.** Median modular check of a named function is under
  1 ms on the named machine.
- **Limit.** Whole-graph passes stay outside this budget by the
  later constitutional law.

### G20. Direct native emission without LLVM

- **Goal.** Compile directly to ELF64 / PE32+ / Mach-O without
  LLVM, patterned on Go and Zig self-hosted backends. Chapter 06
  cites Go at `300–600k LOC/s` as the nearby compiled baseline.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md).
  [`../06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md).
  [`../v2.9/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  H5.
  [`../../DEFERRED.md`](../DEFERRED.md).
- **Status.** Not yet built. The first backend may interpret or
  lower through C, QBE, or Cranelift.
- **Climb.** Keep Stage A boring. Then write the direct emitter
  and a small linker path. Differential-test against Stage A.
- **Success.** Named Rosetta programs run as native binaries from
  the direct emitter, matching Stage-A results.
- **Limit.** Direct emission is a means to G16 and G21. It is
  allowed to arrive after a working C11 path.

### G21. 16-byte BCAST nodes as the compile-speed substrate

- **Goal.** Represent IR as flat 16-byte records, four nodes per
  64-byte cache line, with zero pointer-chasing ASTs.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md).
  [`../15-BCAST-128BIT-RVSDG-ALGEBRA.md`](../monographs/15-BCAST-128BIT-RVSDG-ALGEBRA.md).
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md)
  lists 16-byte `BCAST` as a long-horizon goal.
- **Status.** Not yet built.
- **Climb.** After Stage A, implement BCAST and measure cache
  misses and LOC/s against an AST baseline.
- **Success.** The IR stays cache-dense on named compiles, and
  throughput moves toward G16.
- **Limit.** A 16-byte node layout is a design target. Compile
  speed still depends on the checker, allocator, and emitter.

---

## 6. Binary size and freestanding footprint

### G22. 4–24 KiB freestanding binaries

- **Goal.** Minimal `@profile(freestanding)` native binaries of
  `4–24 KiB` (ELF64 / PE32+), for UEFI loaders, nanokernels,
  firmware, and drivers.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  pipeline diagram.
  [`../05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md)
  Tier 0.
  [`../06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  Binchkn row.
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  Gate 3.
  [`../v2.9/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  H5.
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md).
  [`../00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md).
- **Status.** Not yet built. No Binchkn native binary exists.
- **Climb.** Produce a freestanding binary for a named program
  such as `rosetta/06_baremetal_isr.bck` or corpus
  `w0_runqueue.bck`. Report file size, `.text`, and whether libc
  or a runtime is linked. Name the OS format and strip flags.
- **Success.** That named freestanding binary lands in
  `4–24 KiB` under the published size rule.
- **Limit.** Debug info, unwind tables, and a C runtime push size
  up. Size without a working program is an empty win.

### G23. At or under 8 KiB, matching the Rust `no_std` comparison

- **Goal.** Reach the tighter floor printed beside Rust in the
  nine-language tables: `8 KiB` `no_std`. The user named
  `<= 8 KiB` as part of the small-binary mountain.
- **Where.** [`../06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  Rust row: *"`8 KiB` `no_std`"*.
  [`../v2.9/06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  same comparison cell.
- **Status.** Not yet built.
- **Climb.** After G22, strip a named freestanding hello or ISR
  image and compare it with a Rust `no_std` build of the same
  program on the same target.
- **Success.** The named Binchkn image is `<= 8 KiB` and still
  runs.
- **Limit.** `8 KiB` is a comparison landmark from the monograph
  table. Startup code and the target ABI set a floor that may sit
  above 8 KiB on some hosts.

### G24. Systems 16–150 KiB and app 64–350 KiB

- **Goal.** `@profile(systems)` binaries of `16–150 KiB`;
  `@profile(app)` binaries of `64–350 KiB`.
- **Where.** [`../05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md)
  Tiers 1 and 2.
- **Status.** Not yet built.
- **Climb.** After profiles exist, ship one named systems program
  and one named app program. Publish stripped sizes.
- **Success.** Those named binaries land inside the printed bands.
- **Limit.** Libraries and assets dominate app size. The bands
  apply to the language runtime and program text, which the
  measurement must define.

### G25. Size-class polymorphism against monomorphization bloat

- **Goal.** Share one machine body per `(byte_size, align,
  ptr_mask)` so generic containers do not duplicate `.text` the
  way C++ templates and Rust generics do.
- **Where.** [`../03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  §1.5.
  [`../v2.9/03-DIRECT-CODEGEN-AND-PERFORMANCE.md`](../monographs/03-DIRECT-CODEGEN-AND-PERFORMANCE.md)
  H4.
  [`../../DEFERRED.md`](../DEFERRED.md).
- **Status.** Not yet built.
- **Climb.** Implement size-class sharing. Compile a named set of
  50+ domain types. Compare `.text` with full monomorphization.
- **Success.** `.text` drops on that named set without changing
  results.
- **Limit.** `@hot` numeric kernels still specialize. Sharing
  helps container glue more than SIMD inner loops.

---

## 7. Memory lowering numbers still printed as goals

### G26. Loop scratch stays at constant peak RAM

- **Goal.** A 10-million-iteration loop allocating 2 KiB of
  scratch per iteration runs in **2 KiB constant peak RAM**, with
  a 1-instruction watermark restore (`MOV r13, r12`).
- **Where.** [`../02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  Stratum 0.
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-02.
- **Status.** Not yet built. `R12` / `R13` scratch registers are
  deferred.
- **Climb.** Implement loop-rewound scratch. Measure peak RSS on
  the named loop against an unrewound arena.
- **Success.** Peak scratch stays at the per-iteration watermark
  on that loop.
- **Limit.** Accumulators that escape the iteration still live in
  the parent stratum. The 2 KiB figure is the monograph's example
  loop.

### G27. Destination-passing and in-place morph with zero return copies

- **Goal.** Aggregate returns write into a caller cursor; typestate
  morph mutates in place with zero allocations of unchanged fields.
- **Where.** [`../02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  Strata 1 and 2.
  [`../07-GRADUATION-LEDGER-AND-TOMBSTONES.md`](../monographs/07-GRADUATION-LEDGER-AND-TOMBSTONES.md)
  BCK-02 and BCK-07.
- **Status.** Not yet built.
- **Climb.** Lower returns and `e@State(...)` through Stage A,
  then Stage B. Count allocations on `rosetta/03_escrow_typestate.bck`.
- **Success.** The named escrow update performs no heap allocation
  of unchanged fields.
- **Limit.** Stage A may copy through C structs and still be a
  correct first backend.

---

## 8. Broader supremacy and fitness goals

### G28. General purpose, every application, bare metal without inherited debt

- **Goal.** The v2.2 opening claims recorded in the conversation:
  general purpose; suitable for every application; bare-metal
  without inherited debt.
- **Where.** [`01-CONVERSATION-RECORD.md`](./01-CONVERSATION-RECORD.md).
  [`../../DEFERRED.md`](../DEFERRED.md): *"Suitability for
  every software domain"*.
- **Status.** Not yet built. The lab has a freeze checker, Rosetta
  programs, and paper laws.
- **Climb.** Ship libraries, FFI, debugging, teaching material,
  and real programs in more than one domain. Keep freestanding
  profiles free of a hidden hosted runtime.
- **Success.** Named programs in systems, application, and script
  profiles run, with a written account of domains still out of
  reach.
- **Limit.** Suitability for every domain is a long direction.
  Libraries and ecosystem decide usefulness after the checker
  works.

### G29. Occupy the empty cell: freestanding + `T ! E` + `using [...]`

- **Goal.** Be a general-purpose language at the intersection of
  freestanding execution, ergonomic `T ! E` errors, and
  capability-safe non-ambient I/O.
- **Where.** [`../v2.9/05-AGENT-ERGONOMICS-AND-PROFILES.md`](../monographs/05-AGENT-ERGONOMICS-AND-PROFILES.md)
  §2.
  [`../09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`](../monographs/09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md)
  *"The Target Empty Cell"*.
- **Status.** Syntax for profiles, errors, and `using [...]` is
  partly checked. The running language in that cell is not yet
  built.
- **Climb.** Finish the checker, Stage-A freestanding C11, and
  Rings 0–2 with caller-provided slabs.
- **Success.** A named freestanding program uses `T ! E` and
  `using [...]` with no ambient OS imports.
- **Limit.** Austral and other capability languages occupy nearby
  cells. The empty-cell claim needs a current census, with
  unknowns left unknown.

### G30. Native machine-code binary with compile-time units, typestates, and OCap

- **Goal.** Chapter 06: match Python's token floor *"while running
  as a zero-GC native machine-code binary with compile-time units,
  typestates, and OCap security."*
- **Where.** [`../06-NINE-LANGUAGE-BENCHMARK-STUDY.md`](../monographs/06-NINE-LANGUAGE-BENCHMARK-STUDY.md)
  §3.3.
- **Status.** Not yet built. Token counts are proxy counts; native
  execution is absent.
- **Climb.** Combine G9 with a working backend and the unit,
  typestate, and capability checkers.
- **Success.** The four study workloads run as native binaries
  and the token table is remeasured.
- **Limit.** Matching Python tokens and beating C runtime speed
  are separate mountains.

### G31. Machine-checked package sandbox

- **Goal.** A third-party parser with no `using` authority carries
  a *"machine-checked proof"* that it cannot read `~/.ssh` or open
  the network.
- **Where.** [`../02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  §3 item 2.
- **Status.** Not yet built as a call-graph capability checker.
  Some ambient-I/O traps exist in the freeze corpus.
- **Climb.** Implement transitive `using [...]` checking. Try to
  compile a package that smuggles I/O. Show the rejection.
- **Success.** Named packages without the capability fail closed,
  and named packages with the capability run.
- **Limit.** The proof covers safe Binchkn code. FFI and
  `UnsafeHw` remain gated holes.

---

## 9. Former ledger overclaims that remain directions

These are the items named in the v2.9 epistemic ledger. They stay
on the map as directions. Honest naming and honest measurement are
part of the climb.

### G32. Memory safety without a borrow checker

- **Goal.** Earlier drafts described second-class projections as
  *"memory safety without a borrow checker."* The remaining
  direction is memory safety with a **Second-Class Access-Path
  Borrow Checker**: `in` / `inout` never stored or returned,
  disjoint paths at call sites, no `'a` annotations on ordinary
  calls.
- **Where.** [`../v2.9/02-MEMORY-AND-SECURITY-LS-UCA.md`](../monographs/02-MEMORY-AND-SECURITY-LS-UCA.md)
  §2.
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md).
- **Status.** Not yet built as a full checker. Freeze 0.1 has
  shallow alias traps.
- **Climb.** Implement disjoint access-path checking and `iso`
  consumption. Reject the named alias corpus.
- **Success.** The checker accepts disjoint `inout` paths and
  rejects overlapping ones on a published suite.
- **Limit.** Handles, pools, and affine transfer still carry the
  rest of memory safety. Second-class borrows are one law in that
  set.

### G33. Evidenced census instead of 51/200 and 97.8%

- **Goal.** Replace the earlier *"51/200 OCap languages"* and
  *"97.8% of production software executes with unrestricted
  ambient I/O"* figures with an evidenced census: unknowns stay
  unknown; general-purpose capability languages stay separate
  from domain DSLs; popularity weights stay labeled as heuristic.
- **Where.** [`../09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md`](../monographs/09-200-LANGUAGE-META-STUDY-AND-THEORY-MATRIX.md).
  [`../11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md`](../monographs/11-POPULARITY-WEIGHTS-PARETO-CORE-AND-PAIN-POINTS.md).
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md).
  [`05-LANGUAGE-FEATURE-CENSUS.md`](./05-LANGUAGE-FEATURE-CENSUS.md).
- **Status.** Not yet finished as a complete 200-compiler
  inspection. The repository census and the research census leave
  unknowns unknown.
- **Climb.** Keep filling unknown cells from primary sources.
  Recompute shares only on known rows.
- **Success.** A published table whose capability-language count
  and ambient-I/O share can be audited cell by cell.
- **Limit.** Global private code volume cannot be measured to
  `0.1%`. Weighted figures stay order-of-magnitude.

### G34. Close the 28 blind spots across language, library, and tools

- **Goal.** Earlier text said five primitives *"solve all 28
  blind spots."* The remaining direction is to close those spots
  at the honest layer: 8 core language laws, 11 library/OS
  contracts, and 9 later tools.
- **Where.** [`../12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md`](../monographs/12-TWENTY-EIGHT-BLIND-SPOTS-AND-UNIFICATION.md).
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md).
- **Status.** Not yet built. The partition is written; most
  enforcement is still paper.
- **Climb.** Implement Tier A in the checker. Implement Tier B
  behind real OS barriers. Keep Tier C outside `bck check`.
- **Success.** Each of the 28 items has a named test or a named
  runtime barrier.
- **Limit.** Brands and typestates do not by themselves prove
  WCET, NUMA placement, `fsync` durability, or ISA constant-time
  execution.

### G35. Keep Dekker's status as an experimental lab

- **Goal.** Earlier v2.8 text treated Dekker as a production
  systems compiler. The remaining direction is to keep Dekker's
  status honest: experimental, Core incomplete, quarantined from
  Binchkn.
- **Where.** [`../10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md`](../monographs/10-DEKKER-BINCHKN-OMNI-AND-THE-MISSING-HORIZON.md).
  [`../00-STATUS-AND-FREEZE-RECONCILIATION.md`](../monographs/00-STATUS-AND-FREEZE-RECONCILIATION.md).
  [`01-CONVERSATION-RECORD.md`](./01-CONVERSATION-RECORD.md).
- **Status.** This is a status goal for the sibling lab. Binchkn
  does not develop Dekker in this repository.
- **Climb.** Recheck Dekker only when a later review asks. Keep
  `allow_dekker_imports = false`.
- **Success.** Binchkn docs describe Dekker as the experimental
  lab it is, until Dekker's own evidence changes.
- **Limit.** Idea transfer stays allowed. Compiler coupling stays
  closed.

---

## 10. Long-horizon research goals named beside the numeric mountains

Chapter 00 lists further unbuilt proposals. They are directions as
well. They are recorded here so the numeric mountains stay attached
to the rest of the research agenda.

| ID | Goal | Where | Status | Climb | Success | Limit |
| --- | --- | --- | --- | --- | --- | --- |
| G36 | Constant-time ISA whitelist + disassembly corpus | Ch. 00 tier 3; v2.9/02; Ch. 16 Phase 5 | Not yet built | See G7 | Named `secret` objects stay inside the whitelist | Source gates alone do not prove ISA timing |
| G37 | `bck view --c-style` read-only printer | Ch. 00; Ch. 08; Ch. 18 | Not yet built | Pretty-print a checked AST; never parse `.bckc` | Named files round-trip as views | A view is documentation, not a second grammar |
| G38 | Diachronic `morph` with residual columns | Ch. 00; Ch. 13; Ch. 17 hole 12 | Not yet built | Implement residual-preserving migrations | `v2 -> v1 -> v2` keeps dropped fields | Needs a storage engine |
| G39 | Geodesic AoSoA auto-tiling | Ch. 00; Ch. 13 | Not yet built | RAPL + LLC study versus manual SoA | Named kernel uses less energy or fewer misses | Layout wins are workload-specific |
| G40 | DMA typestate tickets | Ch. 00; Ch. 17 hole 7 | Not yet built | Pin buffers until device completion | Use-after-submit fails closed | Needs a real device path |
| G41 | Tarjan / Lyapunov flow pass | Ch. 00; Ch. 13 | Not yet built | Opt-in `bck verify --flow` | Named deadlock and unbounded-queue cases flag | Stays outside core typechecking |
| G42 | Single-seed DST harness | Ch. 00; Ch. 16 Phase 4 | Not yet built | 1,000-seed fault injection after Stage A | Named pipeline replays from one seed | Sequential execution comes first |
| G43 | Counterfactual 1-bit `fork` CEGIS | Ch. 00; Ch. 13; v2.9/05 | Not yet built | External `bck cegis-fork` | Surviving mutants yield a witness input | Stays outside the fast checker |

---

## 11. What stays in the reports

The v2.2 chapters, the v2.9 chapters, and the earlier research
notes keep their wording. This file is a reading note beside them.

When a later measurement lands, update this note with the method,
the machine, and the raw numbers. Leave the original goal sentences
in the monographs so the mountain remains visible.

Freeze 0.1 remains a working draft. These goals do not change
`SPEC.md`, the grammar, the corpus, the checker, or Interlinked.

## Date

Note written 2026-12-28.
