# Paper typecheck: W0 runqueue and ISR

Source: [corpus/positive/w0_runqueue.bck](../../../../tests/conformance/binchkn/positive/w0_runqueue.bck)

## Module

- Profile: `freestanding`
- Module: `kernel.runqueue`
- Exports: `TaskNode`, `splice_after`, `uart_rx_isr`
- All exported names are declared.

## `schema TaskNode[@G]`

| Field | Type | Notes |
| --- | --- | --- |
| `id` | `u32` | copy |
| `deadline` | `u64[cyc]` | copy, unit `cyc` |
| `prev` | `Link[TaskNode @G]?` | copy optional link |
| `next` | `Link[TaskNode @G]?` | copy optional link |

The schema stores links to topology nodes, not to `TaskNode` schema
values. This is the legal cyclic form. `E_CYCLE_SCHEMA` does not apply.

## `splice_after`

```
fn splice_after[@G](
    pool : mut topology[TaskNode] @G,
    anchor : Link[TaskNode @G],
    node : Link[TaskNode @G]
)
```

- `@G` is a brand parameter.
- `pool` is an exclusive borrow of a branded topology pool.
- `anchor` and `node` are copy links.

Body:

1. `let old_next := anchor ~> next`
   - `anchor ~> next` requires a live link in `pool`.
   - Field type is `Link[TaskNode @G]?`.
   - `old_next : Link[TaskNode @G]?`
2. `node ~> prev <- some(anchor)`
   - `node ~> prev` is a mutable place because `pool` is `mut`.
   - `some(anchor) : Link[TaskNode @G]?`
3. `node ~> next <- old_next`
   - both sides `Link[TaskNode @G]?`
4. `anchor ~> next <- some(node)`
   - assignment to a mutable place

No capability is required. No value is returned. The function type is
`unit`.

Generation checks remain unless the caller proves the links live. That is
a runtime obligation, not a type error.

## `uart_rx_isr`

```
@isr(@vector 36, @max_stack 256)
fn uart_rx_isr(
    regs : mut Mmio[Uart16550],
    rx_ring : mut SpscRing[u8, 256]
) using [UnsafeHw]
```

- `@max_stack` is present.
- `using [UnsafeHw]` covers `read_volatile`.
- No growable allocation occurs.

Body:

1. `let status := regs.read_volatile(0x14)` → `status` has the MMIO
   integer type, treated as `u8` or wider unsigned. `%` and comparison
   are legal on that integer.
2. `when status % 2 == 1 => { ... }`
   - condition is `bool`
   - `status` is not `secret`
3. `regs.read_volatile(0x00)` produces the received byte
4. `rx_ring.try_push(...)` returns `bool`
5. `must ... else return` handles a full ring without an unused result

The ISR returns `unit`. Stack use is the two parameters, `status`, and
the call frames of `read_volatile` and `try_push`. Freeze 0.1 treats
those prelude frames as fitting in 256 bytes.

## Verdict

Accept.
