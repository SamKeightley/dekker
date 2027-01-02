# Paper typecheck: W3 typestate escrow

Source: [corpus/positive/w3_escrow.bck](../../../../tests/conformance/binchkn/positive/w3_escrow.bck)

## Module

- Profile: `systems`
- Module: `finance.escrow`
- Exports: `EscrowState`, `Escrow`, `fund`

## Declarations

- `state EscrowState { Created | Funded | Released }`
- `schema Escrow`
  - `id : u64`
  - `balance, fee : i64[aud_cents]`
  - invariant: `balance >= 0[aud_cents] and fee >= 0[aud_cents]`
    - both comparisons use unit `aud_cents`
    - `and` is not mixed with `or`

`Escrow` fields are copy, so `Escrow` is copy as a schema. The `iso`
mode still makes a particular value unique.

## `fund`

```
fn fund(
    e : iso Escrow@Created,
    deposit : i64[aud_cents],
    fee : i64[aud_cents]
) -> iso Escrow@Funded
require deposit > 0[aud_cents] and fee >= 0[aud_cents] and fee < deposit
ensure result.balance == deposit - fee
```

- `e` is moved in.
- `deposit` and `fee` are copy.
- `require` comparisons all use `aud_cents`.
- `ensure` sees `result : iso Escrow@Funded`.
- `result.balance == deposit - fee` : both sides `i64[aud_cents]`.

Body:

```
return e@Funded(@balance deposit - fee, @fee)
```

- `e` is `iso`, so the morph is legal.
- destination state `Funded` is declared.
- `@balance deposit - fee : i64[aud_cents]`
- `@fee` puns parameter `fee`
- `id` is preserved
- return type matches `iso Escrow@Funded`

After the morph, `e` is consumed. There is no use-after-move.

The invariant `balance >= 0` holds because `deposit - fee > 0` follows
from `fee < deposit` and `deposit > 0`. `fee >= 0` holds by `require`.

## Verdict

Accept.
