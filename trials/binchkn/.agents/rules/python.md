---
description: High-assurance Python standards covering Ruff/Bandit, Pyright/Mypy strict checking, pip-audit, unsafe deserialization/injection kill-list, and Hypothesis property-based testing.
---

# Python Assurance Standards

## Deterministic Gates (Run Before Semantic Audit)
- **Lint & Security AST:** `ruff check .` (enable `S` / flake8-bandit rules) and `ruff format --check .`.
- **Static Typing:** `pyright` or `mypy --strict` across source and boundary models.
- **Supply Chain:** `pip-audit` (or `uv`/`poetry` equivalent) inside the project's virtual environment—never run global `pip install`.
- **Fast Iteration:** `pytest <path/to/test_file.py> -k "<test_name>" -v` before full `pytest`.

## Python Kill-List
- **No unsafe deserialization or dynamic execution:** Never use `pickle`, `marshal`, `shelve`, `yaml.load` (always use `yaml.safe_load`), `eval`, or `exec` on untrusted data.
- **No shell injection or SQL formatting:** Never pass `shell=True` to `subprocess.*` with variable input (pass an argument list with `check=True` and explicit `timeout=`), and never interpolate SQL via f-strings/`%`/`.format()`.
- **Path & SSRF defense:** Resolve untrusted paths with `Path.resolve()` and verify `resolved.is_relative_to(allowed_root)`. Validate outbound URLs (scheme allowlist + block private/link-local IPs) and always set explicit `timeout=` on `requests`/`httpx`/`urllib` calls.
- **Cryptography & secrets:** Never use `random` for security tokens (use `secrets`) or `md5`/`sha1` for passwords/signatures (use Argon2/bcrypt or SHA-256+/HMAC with `hmac.compare_digest`).
- **Correctness traps:** Never use mutable default arguments (`def f(x=[])`), bare `except:` clauses, or `assert` statements for runtime security/validation checks (assertions are stripped under `python -O`).

## Verification, Fitness Functions & Efficiency
- **Architectural Fitness Functions:** Enforce package/module import boundaries with `import-linter` or `tach` (rather than prose rules) and keep Ruff `S` + strict typecheck gates active in CI.
- **Property-Based Testing:** Use `hypothesis` to verify parsers, transforms, and business invariants across edge inputs (empty strings, Unicode, extreme numbers, `NaN`/`Inf`).
- **Measure before optimizing:** Profile with `cProfile`/`py-spy` before optimizing; target N+1 DB calls, quadratic list scans (prefer sets/dicts), and streaming large files instead of loading them wholesale into RAM.
