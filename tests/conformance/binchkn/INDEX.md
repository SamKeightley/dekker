# Corpus index

Positive files must be accepted. Negative files must be rejected with the
listed primary code.

## Positive

| File | Workload |
| --- | --- |
| `positive/w0_runqueue.bck` | Bare-metal topology pool and ISR |
| `positive/w1_verlet.bck` | W1 SIMD SoA Verlet integration |
| `positive/w2_packet.bck` | W2 bounds-checked wire parser |
| `positive/w3_escrow.bck` | W3 typestate escrow |
| `positive/w4_cli.bck` | W4 OCap CLI script |

## Negative

| File | Primary code |
| --- | --- |
| `negative/e_bare_eq.bck` | `E_BARE_EQ` |
| `negative/e_mixed_bool.bck` | `E_MIXED_BOOL` |
| `negative/e_angle_generic.bck` | `E_ANGLE_GENERIC` |
| `negative/e_semicolon.bck` | `E_SEMICOLON` |
| `negative/e_chained_cmp.bck` | `E_CHAINED_CMP` |
| `negative/e_secret_branch.bck` | `E_SECRET_BRANCH` |
| `negative/e_secret_index.bck` | `E_SECRET_INDEX` |
| `negative/e_missing_cap.bck` | `E_MISSING_CAP` |
| `negative/e_ambient_io.bck` | `E_AMBIENT_IO` |
| `negative/e_cycle_schema.bck` | `E_CYCLE_SCHEMA` |
| `negative/e_link_forge.bck` | `E_LINK_FORGE` |
| `negative/e_use_after_move.bck` | `E_USE_AFTER_MOVE` |
| `negative/e_mut_alias.bck` | `E_MUT_ALIAS` |
| `negative/e_unit_mismatch.bck` | `E_UNIT_MISMATCH` |
| `negative/e_typestate.bck` | `E_TYPESTATE` |
| `negative/e_must_else.bck` | `E_MUST_ELSE` |
| `negative/e_nonexhaustive.bck` | `E_NONEXHAUSTIVE` |
| `negative/e_isr_alloc.bck` | `E_ISR_ALLOC` |
| `negative/e_unused_result.bck` | `E_UNUSED_RESULT` |
| `negative/e_export_missing.bck` | `E_EXPORT_MISSING` |
| `negative/e_ref_escape.bck` | `E_REF_ESCAPE` |

The freeze-aligned Rosetta suite in [`../rosetta/`](../rosetta/) is also
positive. Original v2.2 programs live in [`../rosetta/v2.2/`](../rosetta/v2.2/)
and may use deferred syntax.

Run `python prototype/bck_ll1.py` to check this corpus. Paper review of
each negative file is recorded in
[typechecks/negative.md](../typechecks/negative.md).
