# `dekker1/` — Stage 1 Self-Hosting Compiler (Native `.dk`)

14 native `.dk` modules compiled in the order declared in [`dekker.toml`](./dekker.toml) ([`src/token.dk`](./src/token.dk) through [`src/main.dk`](./src/main.dk)), supporting both Classic `.dk` and Clean C-Brace `.bck` frontends.

## Local Invariants

- **Zero `malloc` & Strict Policy:** Allocate exclusively from `[Static] region` slabs and `Arena.Scratch`. Preserve `[ModulePolicy]` (`Deterministic = true`, `NoDynamicGrowth = true`, `MaxStackBytes = 4096`, `ForbidCapabilities = [Capability.Net, Capability.Ffi]`).
- **Capability Isolation:** `[Capability(Fs)]` is restricted strictly to [`src/main.dk`](./src/main.dk); all compiler passes remain pure.
- **Tier 2 Real Backend:** [`src/c23.dk`](./src/c23.dk) must emit `-std=c11 -Wall -Wextra -Wpedantic -Werror`-clean C linking [`../poc/dekker_region.h`](../poc/dekker_region.h).
- **Tier 1 Scalar Subset:** [`src/x64.dk`](./src/x64.dk) (`build-pe`/`build-elf`) supports scalar integers only and must fail closed on unsupported constructs.

## Local Verification

- **3-Stage Bit-Exact Fixpoint (from `compiler/`):** Run `dekker0 build ../dekker1/dekker.toml`, compile `dekker1` to emit `dekker2.c`, compile `dekker2` to emit `dekker3.c`, and verify `dekker2.c == dekker3.c` byte-for-byte.
- **Stage 1 Tests (from repo root):** `python3 dekker1/tests/test_conversions.py <dekker2>` · `python3 dekker1/tests/test_diagnostics.py <dekker2>` · `python3 dekker1/tests/test_p4a_frontend.py <dekker2>` · `python3 scripts/conformance.py` (see [`tests/test_conversions.py`](./tests/test_conversions.py), [`tests/test_diagnostics.py`](./tests/test_diagnostics.py), [`tests/test_p4a_frontend.py`](./tests/test_p4a_frontend.py), [`../scripts/conformance.py`](../scripts/conformance.py)).

## Landmines

- **XPASS Fails CI:** [`../tests/conformance/xfail_dekker1.txt`](../tests/conformance/xfail_dekker1.txt) tracks 127 remaining Stage 1 parity gaps (down from 144 after P4.1 + dual frontend). Whenever you fix a gap, delete its entry from that file immediately or conformance CI will fail on `XPASS`.
