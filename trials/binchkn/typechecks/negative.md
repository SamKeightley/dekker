# Paper review: negative corpus

Each file is rejected for the primary reason below. A future checker must
produce the listed code.

| File | Why it fails | Code |
| --- | --- | --- |
| `e_bare_eq.bck` | `x = 2` uses bare `=` | `E_BARE_EQ` |
| `e_mixed_bool.bck` | `a and b or c` is ungrouped | `E_MIXED_BOOL` |
| `e_angle_generic.bck` | `Slice<u8>` uses angle brackets | `E_ANGLE_GENERIC` |
| `e_semicolon.bck` | statement ends with `;` | `E_SEMICOLON` |
| `e_chained_cmp.bck` | `a < b < c` | `E_CHAINED_CMP` |
| `e_secret_branch.bck` | `when flag` branches on `secret bool` | `E_SECRET_BRANCH` |
| `e_secret_index.bck` | `buf.u8(i)` indexes with `secret usize` | `E_SECRET_INDEX` |
| `e_missing_cap.bck` | `Console.println` without `using [Console]` | `E_MISSING_CAP` |
| `e_ambient_io.bck` | script names `Fs` with no handle | `E_AMBIENT_IO` |
| `e_cycle_schema.bck` | `Node` contains `Node?` | `E_CYCLE_SCHEMA` |
| `e_link_forge.bck` | `usize` returned as `Link` | `E_LINK_FORGE` |
| `e_use_after_move.bck` | `e.id` after `take(e)` | `E_USE_AFTER_MOVE` |
| `e_mut_alias.bck` | `bump(xs, xs)` overlaps `mut` borrows | `E_MUT_ALIAS` |
| `e_unit_mismatch.bck` | `f32[m] + f32[s]` | `E_UNIT_MISMATCH` |
| `e_typestate.bck` | `fund` requires `Escrow@Created`, caller has `Funded` | `E_TYPESTATE` |
| `e_must_else.bck` | `must n > 0` has no `else` | `E_MUST_ELSE` |
| `e_nonexhaustive.bck` | `match` omits `Off` | `E_NONEXHAUSTIVE` |
| `e_isr_alloc.bck` | ISR calls `columnar_new` | `E_ISR_ALLOC` |
| `e_unused_result.bck` | `load()` result is ignored | `E_UNUSED_RESULT` |
| `e_export_missing.bck` | `exports [missing]` has no declaration | `E_EXPORT_MISSING` |
| `e_ref_escape.bck` | returns a slice whose origin is local `columnar_new` storage | `E_REF_ESCAPE` |

The origin rule is in [spec/05-places-ownership.md](../spec/05-places-ownership.md).
`decode_packet` may return a slice of its parameter `buf`. `bad` may not
return a slice of local storage.
