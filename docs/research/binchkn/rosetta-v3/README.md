# Rosetta v3.0 (`Freeze 0.2` Verified Programs)

← [Release README](../README.md) · [Documentation Index](../INDEX.md) · [`23 — Freeze 0.2 Semantic Checker Pass`](../monographs/23-FREEZE-02-SEMANTIC-CHECKER-PASS.md)

This directory contains the seven canonical Binchkn **v3.0 (`Freeze 0.1` LL(1) + `Freeze 0.2` Semantic Checker)** Rosetta programs (`01_verlet_soa.bck` .. `07_scavenge_logs.bck`), verified end-to-end by both `prototype/bck_ll1.py` (`k = 1` `LL(1)` syntax + taint/ISR/loop gates) and `prototype/bck_sema.py` (3-pass modular `Freeze 0.2` semantic checker).

---

## 1. Verified Token & `.bcki` Contract Outline Metrics (`v3.0`)

Measured deterministically via `BPE_SUBWORD_RE` (`prototype/bck_ll1.py`):

| File | Domain & `@profile` | Lex Tokens | Subword BPE | `.bcki` Outline BPE | Context Delta |
| :--- | :--- | ---: | ---: | ---: | ---: |
| [`01_verlet_soa.bck`](./01_verlet_soa.bck) | SIMD SoA Verlet integrator (`systems`) | `147` | `175` | `122` | `-30.3%` |
| [`02_ingest_pipeline.bck`](./02_ingest_pipeline.bck) | OCap concurrent telemetry pipeline (`systems`) | `208` | `267` | `148` | `-44.6%` |
| [`03_escrow_typestate.bck`](./03_escrow_typestate.bck) | Linear typestate financial ledger (`app`) | `211` | `253` | `223` | `-11.9%` |
| [`04_wire_parser.bck`](./04_wire_parser.bck) | Total wire codec + `secret` CT MAC (`systems`) | `254` | `359` | `187` | `-47.9%` |
| [`05_specs_and_mocks.bck`](./05_specs_and_mocks.bck) | Universal `law forall` + algebraic mocks (`default`) | `274` | `388` | `22` | `-94.3%` |
| [`06_baremetal_isr.bck`](./06_baremetal_isr.bck) | `@G` generational topology + `@isr` (`freestanding`) | `180` | `229` | `148` | `-35.4%` |
| [`07_scavenge_logs.bck`](./07_scavenge_logs.bck) | Sandboxed `/bin/chkn` CLI script (`script`) | `85` | `124` | `60` | `-51.6%` |
| **Total (`7` programs)** | — | **`1,359`** | **`1,795`** | **`910`** | **`-49.3%`** |

---

## 2. File-by-File Deltas: v3.0 `Freeze 0.2` (`rosetta-v3/`) vs. Stripped `Freeze 0.1` (`tests/conformance/binchkn/rosetta/`)

The companion [`tests/conformance/binchkn/rosetta/`](../../../../tests/conformance/binchkn/rosetta/) directory preserves the **stripped `Freeze 0.1`** variants where constructs deferred from `Freeze 0.1` (`arena`, `par`, `law forall`, explicit `effect` declarations, `Pair[...]`, and expression-bodied `=>` helpers) were simplified. The **v3.0 `Freeze 0.2`** files here exercise the full language surface verified by `bck_ll1.py` + `bck_sema.py`:

1. **[`01_verlet_soa.bck`](./01_verlet_soa.bck) vs. Freeze 0.1:**
   - Identical core `@hot` `Columnar[Particle, N]` Verlet kernel with dimensional Abelian units (`f32[m]`, `f32[m/s]`, `f32[m/s^2]`, `f32[s]`), `require dt > 0.0[s]`, and pure `using []` signature; adds architectural SoA alignment/Stratum-0 annotations.
2. **[`02_ingest_pipeline.bck`](./02_ingest_pipeline.bck) vs. Freeze 0.1:**
   - Declares explicit first-class capability interfaces `effect Net`, `effect Store`, and `@tail effect Clock` (replacing Freeze 0.1's stub `variant AppErr`).
   - Exercises `arena scratch { ... }`, error-piping `?> validate_checksum(@region scratch)`, and structured fork-join `par { branch seq_a := ... branch seq_b := ... return seq_a? + seq_b? }` over `val frame` shared borrows.
3. **[`03_escrow_typestate.bck`](./03_escrow_typestate.bck) vs. Freeze 0.1:**
   - Returns structural `Pair[iso Escrow@Released, i64[aud_cents]]` directly from `release(e : iso Escrow@Funded)` instead of requiring an auxiliary `ClosedEscrow` wrapper schema, exercising generic container linear `iso` tracking and read-before-consume typestate transition `e@Released(@balance 0[aud_cents])`.
4. **[`04_wire_parser.bck`](./04_wire_parser.bck) vs. Freeze 0.1:**
   - Uses fixed-length `Slice[u8, 32]` types and single-expression `=> ct_hmac_blake3_eq(secret mac_key, msg, expected_tag)` with explicit `secret` call-site marking on `verify_mac_ct`.
5. **[`05_specs_and_mocks.bck`](./05_specs_and_mocks.bck) vs. Freeze 0.1:**
   - Expands Freeze 0.1's 4-line `verify codec_smoke` stub into the complete 39-line multi-module verification suite importing `wire.packet`, `escrow.ledger`, and `telemetry.ingest`, specifying three universal `law ... forall (...)` properties (`codec_roundtrip`, `prefix_truncation_never_panics`, `escrow_conservation`) plus deterministic algebraic effect mocking (`handle { ... } with { Clock.now_mono() => resume(10[ms]) ... }`).
6. **[`06_baremetal_isr.bck`](./06_baremetal_isr.bck) vs. Freeze 0.1:**
   - Uses canonical capitalized `Some(anchor)` / `Some(node)` constructors when mutating `Link[TaskNode @G]?` fields inside `splice_after[@G] (pool : mut topology[TaskNode] @G, ...)` and concise `when (status % 2) == 1 => rx_ring.try_push(...)` inside `@isr(@vector 36, @max_stack 256)`.
7. **[`07_scavenge_logs.bck`](./07_scavenge_logs.bck) vs. Freeze 0.1:**
   - Adds `schema EntrySummary := LogRecord pick [timestamp, shard_id, payload_bytes]` structural DTO projection lens alongside capability-injected `main(log_file : ReadFile, out_dir : WriteDir, @min_bytes : usize := 4096) -> usize ! IoErr using [Console]`.
