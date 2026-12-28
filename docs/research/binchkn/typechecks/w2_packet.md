# Paper typecheck: W2 wire parser

Source: [corpus/positive/w2_packet.bck](../../../../tests/conformance/binchkn/positive/w2_packet.bck)

## Module

- Profile: `systems`
- Module: `wire.packet`
- Exports: `PacketHeader`, `ParseErr`, `decode_packet`
- `MAGIC_V1` and `MAX_PAYLOAD` are private constants. That is legal.

## Constants

- `MAGIC_V1 : u32 := 0x4E4B_4342`
- `MAX_PAYLOAD : usize := 16_384`

## `schema PacketHeader`

| Field | Type |
| --- | --- |
| `version`, `flags` | `u8` |
| `seq` | `u64` |
| `body` | `Slice[u8]` |

`invariant body.len <= 16_384` is a `bool` predicate over schema fields.
`Slice[u8]` is non-copy, so `PacketHeader` is non-copy.

## `variant ParseErr`

| Arm | Payload |
| --- | --- |
| `Truncated` | `needed : usize`, `actual : usize` |
| `BadMagic` | `found : u32` |
| `Oversized` | `declared : usize` |

## `decode_packet`

```
fn decode_packet(buf : Slice[u8]) -> PacketHeader ! ParseErr
```

`buf` is an unannotated non-copy parameter, so it is a shared read for
the call.

### Checks and promotions

1. `must buf.len >= 16 else fail Truncated(16, buf.len)`
   - `buf.len : usize`
   - promotes `buf.len >= 16`
2. `buf.u32_le(0)` is proven in-bounds by the promotion
   - compare with `MAGIC_V1 : u32`
   - `BadMagic(buf.u32_le(0))` matches `found : u32`
3. `let body_len := buf.u16_le(6)`
   - offset 6 is proven by `buf.len >= 16`
   - `u16` widens to `usize` for later arithmetic
4. `must body_len <= MAX_PAYLOAD else fail Oversized(body_len)`
   - promotes `body_len <= 16_384`
5. `must 16 + body_len <= buf.len else fail Truncated(...)`
   - promotes the slice range
6. Constructor:
   - `@version buf.u8(4) : u8`
   - `@flags buf.u8(5) : u8`
   - `@seq buf.u64_le(8) : u64`
   - `@body buf.slice(16, body_len) : Slice[u8]`
   - invariant `body.len <= 16_384` holds by promotion

Unqualified `Truncated`, `BadMagic`, and `Oversized` resolve against
expected error type `ParseErr`.

`buf.slice(16, body_len)` is a view whose origin is the caller parameter
`buf`. The slice-origin rule allows that view to be returned inside
`PacketHeader`. A view of local storage would be `E_REF_ESCAPE`.

## Verdict

Accept.
