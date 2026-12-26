# 03 — Error Handling & Design-by-Contract

Dekker enforces **Law 6 (Zero Null & Zero Exceptions)**: `null`, `try`, and `catch` are intercepted as foreign idioms (`DK-T003`, `DK-T006`). Failure is represented explicitly in the return type as a register-packed tagged union `T ! E`.

## Defining Error Enums & Returning `T ! E`

```dekker
enum TxErr : u8 {
    InvalidAccount = 1,
    InsufficientFunds,
    Overflow,
}

struct TxReceipt {
    u64 Amount;
    u64 NewBalance;
}

TxReceipt ! TxErr Transfer(Accounts a, Id<Accounts> from, Id<Accounts> to, u64 amt)
    requires(amt > 0)
    ensures(ok => a.Sum(Balance) == old(a.Sum(Balance))) {
    if (!a.TryGet(from, out var src)) {
        return err TxErr.InvalidAccount;
    }
    if (!a.TryGet(to, out var dst)) {
        return err TxErr.InvalidAccount;
    }
    if (src.Balance < amt) {
        return err TxErr.InsufficientFunds;
    }
    if (dst.Balance > u64.MaxValue - amt) {
        return err TxErr.Overflow;
    }

    src.Balance -= amt;
    dst.Balance += amt;
    src.Nonce += 1;
    return ok TxReceipt { Amount = amt, NewBalance = dst.Balance };
}
```

## Propagating Errors (`?`) & Pattern Matching (`is ok` / `is err` / `switch`)

Use postfix `?` to propagate errors up to any caller returning a compatible `! E` type, inspect results directly with `is ok` / `is err`, or exhaustively match `T ! E` and `T?` values with `switch` statements and `switch` expressions (`DK-E320`):

```dekker
void ! TxErr RunSettlementBatch(Accounts a, Id<Accounts> alice, Id<Accounts> bob) {
    for (var step in 0..4) {
        var receipt = Transfer(a, alice, bob, 100)?;
        Assert(receipt.Amount == 100);
    }
    return ok;
}

// Exhaustive switch expression with target-typed inference:
u64 settled = switch (Transfer(accounts, alice, bob, 9_999)) {
    case ok var receipt: receipt.Amount;
    case err var overdraftErr: 0;
};
```

## Contracts (`requires` & `ensures`)

Function contracts are first-class syntax verified statically by `dekker prove`:
- `requires(cond)`: Precondition assumed on function entry.
- `ensures(cond)`: Postcondition proved across all return paths (including `ok => ...` guards and `old(...)` conservation equations).

Next: [04 — Column-Effect Concurrency & Pipelines](04-concurrency-and-pipelines.md).
