# Paper typecheck: W1 Verlet integration

Source: [corpus/positive/w1_verlet.bck](../../../../tests/conformance/binchkn/positive/w1_verlet.bck)

## Module

- Profile: `systems`
- Module: `physics.verlet`
- Exports: `Particle`, `integrate_verlet`

## `schema Particle`

| Field | Type |
| --- | --- |
| `px`, `py` | `f32[m]` |
| `vx`, `vy` | `f32[m / s]` |
| `ax`, `ay` | `f32[m / s * s]` |

All fields are copy. The schema is copy. No links, no cycles.

## `integrate_verlet`

```
@hot
fn integrate_verlet[N : usize](
    swarm : mut Columnar[Particle, N],
    dt : f32[s]
)
require dt > 0.0[s]
```

- `N` is a `usize` value parameter.
- `swarm` is an exclusive borrow of a fixed columnar slab.
- `dt` is copy.
- `require dt > 0.0[s]`: both sides `f32[s]`.

Body:

1. `let half_dt2 := 0.5 * dt * dt`
   - `0.5` adopts a numeric type from context
   - `dt * dt : f32[s * s]`
   - `half_dt2 : f32[s * s]`
2. `for p in swarm`
   - `swarm` is `mut`, so `p` is a mutable element projection of
     `Particle` for the current iteration
3. `p.vx * dt : f32[m / s] * f32[s] = f32[m]`
4. `p.ax * half_dt2 : f32[m / s * s] * f32[s * s] = f32[m]`
5. `p.px += ...` : both sides `f32[m]`, place is mutable
6. `p.vx += p.ax * dt` : `p.ax * dt : f32[m / s]`, matches `p.vx`

No capability is required. `@hot` is a lowering hint and does not change
types.

The loop-carried state lives in `swarm`, not in scratch. Per-iteration
temporaries do not escape the body.

## Verdict

Accept.
