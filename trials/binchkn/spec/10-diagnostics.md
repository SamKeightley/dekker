# 10 — Diagnostics

The checker is fail-closed. The codes below are stable for freeze 0.1.

| Code | Meaning |
| --- | --- |
| `E_BARE_EQ` | bare `=` |
| `E_MIXED_BOOL` | `and` mixed with `or` without grouping |
| `E_CHAINED_CMP` | chained comparison |
| `E_ANGLE_GENERIC` | `<...>` used as generics |
| `E_PREFIX_TYPE` | prefix type syntax |
| `E_SEMICOLON` | semicolon statement terminator |
| `E_UNKNOWN_ATTR` | unknown attribute |
| `E_EXPORT_MISSING` | exported name not declared |
| `E_PRIVATE` | private name used across modules |
| `E_IMPORT_CYCLE` | cyclic import |
| `E_SHADOW` | illegal shadowing |
| `E_OPAQUE_FIELD` | field access across a module boundary |
| `E_UNIT_MISMATCH` | unit algebra failure |
| `E_HOLE` | `??` remains |
| `E_UNUSED_VALUE` | unused non-unit expression |
| `E_UNUSED_RESULT` | unhandled `T ! E` |
| `E_IMMUTABLE` | mutation of an immutable place |
| `E_USE_AFTER_MOVE` | use of a moved `iso` value |
| `E_MUT_ALIAS` | overlapping exclusive access |
| `E_REF_ESCAPE` | shared read or borrow escapes |
| `E_TYPESTATE` | wrong state or illegal morph |
| `E_MUST_ELSE` | `must` without `else` |
| `E_NONEXHAUSTIVE` | incomplete `match` |
| `E_ERROR_MISMATCH` | propagated error type differs |
| `E_SECRET_BRANCH` | secret-dependent control flow |
| `E_SECRET_INDEX` | secret-dependent index |
| `E_SECRET_LEAK` | secret converted to non-secret |
| `E_MISSING_CAP` | effect without capability |
| `E_AMBIENT_IO` | ambient OS authority |
| `E_CYCLE_SCHEMA` | cyclic ordinary schema |
| `E_LINK_FORGE` | integer or pointer cast to `Link` |
| `E_BRAND` | link or pool brand mismatch |
| `E_STALE_LINK` | runtime stale or vacant link |
| `E_ISR_STACK` | ISR stack budget exceeded |
| `E_ISR_ALLOC` | ISR growable allocation |
| `E_SCRATCH_BUDGET` | scratch budget exceeded |
| `E_PROFILE` | construct forbidden by profile |
| `E_PARSE` | any other syntax error |
| `E_TYPE` | any other type error |
| `E_NAME` | unknown name |

Negative corpus files name exactly one primary code. A checker may emit
additional codes after the primary one. The primary code must appear.

Runtime traps use the same code spellings where a code exists, notably
`E_STALE_LINK`.
