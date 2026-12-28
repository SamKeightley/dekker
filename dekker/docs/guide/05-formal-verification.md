# 05 — Formal Verification & Policy Gates

Dekker pairs fast everyday compilation with embedded formal verification via `[ModulePolicy]`, capability gates, and `claim` blocks.

**Core bar:** fail-closed `prove` with `QF_BV` / `QF_LIA` obligations; unknown claims stay unproved. **Current implementation:** `dekker0 prove` walks nested statements, invalidates stale guards, and fails closed on unknown claims. It is still a narrow builtin checker, not a full SMT solver. Treat a `PROVEN` result as covering only the obligations that checker actually discharged.

## Module Policies & Zero Ambient Authority (Law 7)

Every module can declare its execution contract at the top of the file (or inherit workspace defaults from `dekker.toml`):

```dekker
[ModulePolicy(
    Environment = Std.Env.Sys,
    ForbidCapabilities = [Capability.Net, Capability.Ffi],
    Deterministic = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
)]
namespace Dekker1.App;
```

Calling a privileged primitive such as `FsReadFile`, `FsWriteFile`, or `FsWriteArena` without an explicit `[Capability(Fs)]` annotation fails compilation with **`DK-E706`**. Requesting a capability forbidden by `[ModulePolicy]` fails with **`DK-E701`**.

## Two-Speed Verification (`--mode=dev` vs `--mode=release`)

The Core bar separates two modes so everyday compilation stays fast while release proofs stay fail-closed:

| Mode | Command | Core bar | Current implementation |
|---|---|---|---|
| **Fast Dev** | `dekker0 prove file.dk --mode=dev` | Checks decidable local guards and emits deterministic runtime traps for unproved obligations | Nested guard matching plus C23 overflow traps; unproved arithmetic can downgrade to `CHECKED_TRAP` |
| **Strict Release** | `dekker0 prove file.dk --mode=release` | Requires fail-closed `QF_BV`/`QF_LIA` proof for every arithmetic, contract, and `claim` obligation; unknown claims stay unproved | Fail-closed builtin checker plus optional `z3`; unmatched or unknown claims fail rather than prove |

## Claims & Proof Ledgers (`dekker.proofs.json`)

```dekker
claim "LEDGER-01: Settlement strictly conserves total balance with zero dynamic heap growth" {
    verify static_proof(Transfer);
    verify policy(Ledger.Settlement, Deterministic && NoDynamicGrowth);
}
```

Run verification with either `dekker0` (Rust bootstrap) or `dekker1` (native self-hosted prover):

```bash
# Stage 0 verifier (with JSON output & optional external Z3 solver)
dekker0 prove examples/ledger.dk --json --solver=auto

# Stage 1 native verifier emitting dekker.proofs.json
dekker1 prove examples/ledger.dk ledger.proofs.json
```

For normative details on every diagnostic code and proof rule, proceed to the [Language Reference](../reference/lexical-and-grammar.md).
