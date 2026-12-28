# 02 — Regions, Handles & Zero-Heap Memory

Dekker enforces **Law 1 (No Global Heap)**: `malloc` (`DK-T001`) and `free` (`DK-T002`) are rejected at lex time. Instead, Dekker provides three orthogonal, guard-paged memory primitives:

| Primitive | Lifetime | Layout | Primary Use Case |
|---|---|---|---|
| `region R[Cap]` | Lexical (`using var`) | Struct-of-Arrays (SoA) | Persistent entity tables, graphs, accounts, ASTs |
| `Text` | Lexical (`using var`) | Guard-paged hash-interned UTF-8 slab | Identifiers, strings, symbol tables (`TextId`) |
| `Arena.Scratch(N)` | Lexical (`using var`) | Bump-allocated linear byte arena | Temporary I/O buffers, codegen output, scratch arrays |

## Declaring & Using a Region

Every column of a `region` is allocated as its own 64-byte-aligned contiguous array flanked by virtual guard pages. Distinct columns are statically guaranteed never to alias (`restrict` / `noalias`).

```dekker
/// Guard-paged account table with radiation-hardened triple-modular redundancy.
[Static, Tmr]
region Accounts[4_096] {
    u64 Balance;
    u64 Nonce;
}
```

Allocate a region with lexical RAII (`using var`), spawn handles with `Spawn()` (or zero-initialized `SpawnDefault()` on non-variant regions), access slots safely through `TryGet`, schedule LIFO scope cleanup with `defer { ... }`, and reclaim slots with `Destroy()`:

```dekker
i32 Main() {
    using var accounts = Accounts.Init();
    var alice = accounts.Spawn();

    if (accounts.TryGet(alice, out var a)) {
        a.Balance = 1_000;
        a.Nonce = 0;
    }

    accounts.Destroy(alice);

    // Stale handle is deterministically rejected via 10-bit generation epoch mismatch
    Assert(!accounts.TryGet(alice, out var stale));
    return 0;
} // `dk_region_free(&accounts)` is automatically emitted on every exit path
```

## 32-Bit Epoch Handles (`Id<R>`)

An `Id<R>` packs a **22-bit slot index** and a **10-bit generation epoch** into 32 bits (runtime and spec: bits `[21:0]` slot, `[31:22]` epoch; epoch `0` reserved as the empty handle). Handles are freely copyable, allowing cyclic graphs and parent/child links with zero borrow-checker friction and zero garbage collection. When a slot is destroyed and later reused by a subsequent `Spawn()`, its epoch increments, invalidating all stale handles in $O(1)$ time.

## Variable-Length Children (`SliceRange<R>`) & `variant region`

To represent trees and ASTs without heap-allocated `Vec`s, allocate child spans contiguously and store a 64-bit `SliceRange<R>` (`Offset` + `Len`), or declare a tagged `variant region`:

```dekker
[Static]
variant region Exprs[1_024] {
    u32 Line;
    case Literal {
        u64 Value;
    }
    case Add {
        Id<Exprs> Left;
        Id<Exprs> Right;
    }
}
```

The compiler automatically synthesizes `enum ExprsTag` (`ExprsTag.Literal`, `ExprsTag.Add`), stores `Tag` in column 0, and enforces exhaustive `switch (node.Tag)` coverage (`DK-E320`).

## String Interning (`Text`) & Scratch Arenas (`Arena.Scratch`)

```dekker
using var text = Text.Init(65_536);
var sym = text.Intern("alpha");
Assert(text.Len(sym) == 5);
Assert(StrEq(text.Get(sym), "alpha"));

using var buf = Arena.Scratch(64.KB);
buf.AppendStr("hello");
var mark = buf.Mark();
buf.AppendStr(" temp");
buf.Restore(mark); // O(1) rollback to saved watermark
buf.AppendByte(10);
```

Both `Text` and `Arena.Scratch` are guard-paged virtual allocations with deterministic LIFO scope-exit cleanup unified with `defer { ... }` blocks.

Next: [03 — Error Handling & Design-by-Contract](03-errors-and-contracts.md).
