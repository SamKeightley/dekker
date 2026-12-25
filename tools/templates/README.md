# Dekker Project Template Scaffolder (`dekker new`, P7.4c / `#68`)

Zero-dependency Python 3 scaffolder creating policy-clean, zero-heap Edition 2027 Dekker packages across 5 templates:

| Template | Purpose |
| :--- | :--- |
| `app` | Deterministic standalone executable with `[Static]` SoA region and verification `claim` |
| `lib` | Zero-capability library package paired with a `verify/` test harness |
| `embedded` | Strict `[Static, Tmr]` real-time controller (`Std.Env.Rt`, `MaxStackBytes = 1024`) |
| `ffi-lib` | Exportable `--emit=c-lib` library with `wire struct` ABI + `dekker_bindgen.py` instructions |
| `showcase` | Multi-module Kahn lock-free `pipeline` + fused `query \|>` application |

## Quickstart
```sh
python3 tools/templates/dekker_new.py flight_control --template embedded
python3 tools/templates/dekker_new.py my_ledger --template ffi-lib --dir ./my_ledger
python3 -m unittest discover -s tools/templates -p 'test_*.py' -v
```
