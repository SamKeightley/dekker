# Corpus index

Positive and Rosetta files must be accepted by `verid0 sema`. Negative files must
be rejected with the listed primary Freeze 0.2 diagnostic code.

## Rosetta

| File | Workload |
| --- | --- |
| [`rosetta/01_kinematics_dsp.vd`](./rosetta/01_kinematics_dsp.vd) | Zero-allocation SIMD columnar/SoA kinematics & biquad DSP kernel |
| [`rosetta/02_telemetry_gateway.vd`](./rosetta/02_telemetry_gateway.vd) | Capability-sandboxed concurrent gateway, SPSC nursery & deterministic `simulate` replay |
| [`rosetta/03_escrow_ledger.vd`](./rosetta/03_escrow_ledger.vd) | Typestate escrow ledger with `linear Id[Escrows @ State]` & conservation contracts |
| [`rosetta/04_wire_parser.vd`](./rosetta/04_wire_parser.vd) | Zero-copy binary wire parser over `untrusted Slice[u8]` ingress bytes |
| [`rosetta/05_verification_specs.vd`](./rosetta/05_verification_specs.vd) | Inline property/metamorphic `law` (`forall`) & seeded `verify` simulation specs |

## Positive

| File | Workload |
| --- | --- |
| [`positive/w1_soa_units.vd`](./positive/w1_soa_units.vd) | W1 64B-aligned SoA columnar physics, Abelian `[unit]` algebra & `pipeline` waves |
| [`positive/w2_untrusted_wire.vd`](./positive/w2_untrusted_wire.vd) | W2 `untrusted Slice[u8]` ingress sanitization, packed `wire` header & zero-copy frame |
| [`positive/w3_typestate_linear.vd`](./positive/w3_typestate_linear.vd) | W3 linear `protocol` typestate transitions & lexically confined `.scoped()` pool |
| [`positive/w4_simulate_effects.vd`](./positive/w4_simulate_effects.vd) | W4 algebraic OCap `effect` handlers & static capability discharge via `simulate` |
| [`positive/w5_inline_laws.vd`](./positive/w5_inline_laws.vd) | W5 inline `law` (`forall` round-trip/monotonic), constant-time `Secret[u64]` & `verify` harness |

## Negative

| File | Primary code |
| --- | --- |
| [`negative/e_link_forgery.vd`](./negative/e_link_forgery.vd) | `E_LINK_FORGERY` |
| [`negative/e_brand_escape.vd`](./negative/e_brand_escape.vd) | `E_BRAND_ESCAPE` |
| [`negative/e_brand_mismatch.vd`](./negative/e_brand_mismatch.vd) | `E_BRAND_MISMATCH` |
| [`negative/e_second_class_escape.vd`](./negative/e_second_class_escape.vd) | `E_SECOND_CLASS_ESCAPE` |
| [`negative/e_alias_overlap.vd`](./negative/e_alias_overlap.vd) | `E_ALIAS_OVERLAP` |
| [`negative/e_immut_mutation.vd`](./negative/e_immut_mutation.vd) | `E_IMMUT_MUTATION` |
| [`negative/e_use_after_move.vd`](./negative/e_use_after_move.vd) | `E_USE_AFTER_MOVE` |
| [`negative/e_unit_mismatch.vd`](./negative/e_unit_mismatch.vd) | `E_UNIT_MISMATCH` |
| [`negative/e_cap_escalation.vd`](./negative/e_cap_escalation.vd) | `E_CAP_ESCALATION` |
| [`negative/e_secret_branch.vd`](./negative/e_secret_branch.vd) | `E_SECRET_BRANCH` |
| [`negative/e_untrusted_deref.vd`](./negative/e_untrusted_deref.vd) | `E_UNTRUSTED_DEREF` |
| [`negative/e_loop_ctrl.vd`](./negative/e_loop_ctrl.vd) | `E_LOOP_CTRL` |

Normative language baseline and unification notes live in
[`docs/research/verid/README.md`](../../../docs/research/verid/README.md) and
[`docs/research/verid/SPEC.md`](../../../docs/research/verid/SPEC.md).

Run `cargo run --manifest-path trials/verid/compiler/Cargo.toml --bin verid0 -- sema <path> [--agent-diag]`
against [`trials/verid/compiler/Cargo.toml`](../../../trials/verid/compiler/Cargo.toml)
to check this corpus.
