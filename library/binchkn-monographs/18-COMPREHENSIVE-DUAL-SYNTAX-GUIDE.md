# 18 — Canonical `Freeze 0.1 / 0.2` Clean C-Brace Syntax Guide & Read-Only C-View Mapping

← [17 — Complete Theoretical Map & 12-Hole Gap Audit](./17-COMPLETE-THEORETICAL-MAP-AND-GAP-AUDIT.md) · `Index` (`./INDEX.md`) · Next: `19 — 5-Ring Standard Library Specification →` (`./19-STANDARD-LIBRARY-AUDIT-AND-DUAL-SPEC.md`)

---

## 1. One Parsed Surface (`.bck`), One Optional Pretty-Printed Read View

All Binchkn source files (`.bck`) use **one canonical parsed grammar**: `Freeze 0.1` Clean C-Brace (`{ ... }` blocks, `//` comments, `[T]` compile-time brackets, `:=` / `<-` / `+=` / `==`, newline statement termination). The right-hand column below shows how a future read-only pretty-printer (`bck view --c-style`) can render the checked AST for C++/C# readers **without** parsing `<T>`, prefix types, `public`, `;`, or bare `=`:

| Construct | Canonical Parsed `.bck` (`Freeze 0.1 / 0.2` Clean C-Brace) | Optional Read-Only View (`bck view --c-style`, Not Parsed) |
| :--- | :--- | :--- |
| **Module & Ceiling** | `module net.wire exports [Hdr, decode] using [Telemetry]` | `namespace net.wire /* ceiling: Telemetry */` |
| **Comments** | `// Single canonical comment token` | `// Single canonical comment token` |
| **Type / Unit Alias** | `type Cents := i64[aud_cents]` | `using Cents = i64<aud_cents>;` |
| **Schema (`struct`)** | `schema Vec2 { x, y : f32[m] }` | `public struct Vec2 { public f32<m> x, y; }` |
| **Projected Lens** | `schema UserCard := User pick [id, name]` | `public struct UserCard = User pick (id, name);` |
| **Sum Type (`variant`)** | `variant ParseErr { Truncated(need : usize) }` | `public enum ParseErr { Truncated(usize need) }` |
| **Typestate Set** | `state ConnState { Closed \| Open \| Draining }` | `public state ConnState { Closed, Open, Draining }` |
| **Function (`T ! E`)** | `fn decode(buf : in Slice[u8]) -> Hdr ! ParseErr { ... }` | `public Hdr!ParseErr decode(in Slice<u8> buf) { ... }` |
| **Mutable / Linear Param** | `fn step(p : inout Body, tok : iso Permit) { ... }` | `public void step(inout Body p, iso Permit tok) { ... }` |
| **Bindings & Mutation** | `let x := 10` · `var acc := 0` · `acc <- 5` · `acc += 1` | `const auto x = 10;` · `auto acc = 0;` · `acc = 5;` · `acc += 1;` |
| **Positive Proof Guard** | `must buf.len >= 16 else fail Truncated(16)` | `if (!(buf.len >= 16)) return Err(Truncated(16));` |
| **Loops & Exit Control** | `for x in items { when x == 0 => continue; when x < 0 => break }` | `foreach (var x in items) { if (x == 0) continue; if (x < 0) break; }` |
| **Pool Handle Lifecycle** | `let h := pool.mint(node)?` · `let v := h ~> val` · `pool.get(h)` | `var h = pool.mint(node)?;` · `var v = pool.trap_at(h).val;` · `pool.get(h)` |
| **Typestate Transition** | `return acct@Settled(@principal rem)` | `return acct.transition<Settled>(principal: rem);` |
| **Effect Mock Handler** | `handle { ... } with { Clock.now() => resume(10[ms]) }` | `handle { ... } with { Clock.now() => resume(10<ms>); }` |

---

## 2. Complete Canonical `.bck` Idiom Walkthrough (100% Valid `bck_ll1.py` Syntax)

```rust
@profile(systems)
module scheduler.queue exports [Task, splice_and_scan]

schema Task[@G] {
    id         : u32
    cost       : u64[cyc]
    prev, next : Link[Task @G]?
}

fn splice_and_scan[@G](
    pool   : inout topology[Task] @G,
    anchor : Link[Task @G],
    fresh  : Link[Task @G],
    budget : u64[cyc]
) -> u32 ! SchedErr {
    must budget > 0[cyc] else fail ZeroBudget

    // Trapping generational dereference (`~>` faults deterministically if stale)
    let tail := anchor ~> next
    fresh ~> prev <- Some(anchor)
    fresh ~> next <- tail
    anchor ~> next <- Some(fresh)

    var spent : u64[cyc] := 0[cyc]
    var count : u32 := 0
    repeat while count < 64 {
        let step_cost := fresh ~> cost
        when step_cost == 0[cyc] => continue
        when spent + step_cost > budget => break
        spent += step_cost
        count += 1
    }
    return count
}
```
