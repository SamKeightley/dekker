# Paper typechecks

These derivations apply freeze 0.1 to the **positive corpus** (`corpus/positive/`)
and the freeze-aligned **Rosetta programs** (`rosetta/*.bck`). They also record
why each negative file is rejected.

Original v2.2 research syntax lives under [`trials/binchkn/rosetta/v2.2/`](../../../../trials/binchkn/rosetta/v2.2/); typechecks here target
freeze 0.1 only (see [`monographs/00-FREEZE-RECONCILIATION.md`](../monographs/00-FREEZE-RECONCILIATION.md)).

| File | Subject | Primary sources |
| --- | --- | --- |
| [w0_runqueue.md](w0_runqueue.md) | Bare-metal topology pool and ISR | `corpus/positive/w0_runqueue.bck`, `rosetta/06_baremetal_isr.bck` |
| [w1_verlet.md](w1_verlet.md) | W1 Verlet integration | `corpus/positive/w1_verlet.bck`, `rosetta/01_verlet_soa.bck` |
| [w2_packet.md](w2_packet.md) | W2 wire parser | `corpus/positive/w2_packet.bck`, `rosetta/04_wire_parser.bck` |
| [w3_escrow.md](w3_escrow.md) | W3 typestate escrow | `corpus/positive/w3_escrow.bck`, `rosetta/03_escrow_typestate.bck` |
| [w4_cli.md](w4_cli.md) | W4 CLI script | `corpus/positive/w4_cli.bck`, `rosetta/07_scavenge_logs.bck` |
| [negative.md](negative.md) | Negative corpus | `corpus/negative/*.bck` |

The four report workloads are W1 through W4. W0 is included because the
freestanding profile is part of the core.
