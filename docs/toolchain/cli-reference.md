# Toolchain CLI Reference (`dekker0` & `dekker1`)

## Stage 0 Bootstrap Compiler (`dekker0`)

| Command | Purpose |
|---|---|
| `dekker0 check <target> [--perf] [--json] [--agent-diag] [--hole-json]` | Parse `.dk`/`.bck`, lower to `DIR`, enforce Freeze 0.2 + column-effect/capability/race laws + polynomial Tier-0 `QF_LIA`/Octagon & dominator-coalesced `must`/wire-bounds verification (`DK-E341`), and optionally emit `U8` performance warnings (`--perf`), JSON/JSONL agent diagnostics (`--json`, `--agent-diag`), or typed `??` hole metadata (`--hole-json`) |
| `dekker0 outline <target\|file.dmeta>` | Emit body-free `.bcki` contract outline expanding exports, schemas/`pick` lenses, units, typestates, `T ! E` errors, inferred `using [...]` capabilities/effects, contracts, and `@profile(script)` CLI contracts (also reads precompiled `DKMETA01` `.dmeta` artifacts directly) |
| `dekker0 view <target> --style=classic\|clean` *(or `--c-style`\|`--bck-style`)* | Project any `.dk`, `.bck`, or `dekker.toml` package target into Classic `.dk` (`--style=classic` / `--c-style`) or Clean C-Brace `.bck` (`--style=clean` / `--bck-style`) syntax on `stdout` |
| `dekker0 fmt <targets>... [--check] [--stdout] [--heal] [--convert=classic\|clean [--write]]` | Format `.dk`/`.bck` files, directories, or `dekker.toml` packages to canonical 100-column style, optionally auto-healing `.bck` muscle-memory syntax (`--heal`) or converting a single file between dialects (`--convert=classic\|clean`, printing to `stdout` by default or rewriting in place with `--write`) |
| `dekker0 inspect <target\|file.dmeta> [--layout] [--effects] [--json]` | Inspect SoA region physical layouts (`--layout`), interprocedural column effects / pipeline waves (`--effects`), both (default), or precompiled `DKMETA01` `.dmeta` headers, contracts, capabilities, and Merkle proof chains; `--json` emits machine-readable metadata |
| `dekker0 doc <target> [--format=html\|md] [-o <out>]` | Generate searchable HTML (`index.html` + `search-index.json`) or Markdown API docs from `//!`/`///` comments and live `DIR` effects |
| `dekker0 prove <target> [--mode=dev\|release] [--solver=auto\|builtin\|z3] [--emit-smt <dir>] [--json]` | Run SSA WP formal verification (builtin CDCL(T) or external `z3`), `verify equivalence(RefFn, OptFn)`, compositional summaries, Liquid-Types, `[MaxUlp]`, static `QF_LIA` `MaxStackBytes`/`MaxMemoryBytes` WCMC proofs, `MaxSolverMs` fuel enforcement, runnable `.dk`/`.bck` counterexamples, and incremental proof caching |
| `dekker0 fuzz --guided <target> [--seeds <N>] [--seed <u64>] [--fn <name>] [--json]` | Run deterministic SMT-assisted generational concolic fuzzing (`F15`) over `requires`/refinement/wire/slice inputs to synthesize branch-flipping boundary seeds and runnable counterexample findings |
| `dekker0 context <target>` | Emit token-compressed Semantic Skeleton (eliding bodies while retaining layouts, inferred effects, and contracts) |
| `dekker0 build <target> [--release\|--prove-elide] [--emit=c23\|c-lib\|dmeta] [-o <out>] [--header <out.h>] [--proofs <file.json>] [--no-line] [--single-thread-deterministic]` | Emit Tier 2 C23 source, linkable C ABI library + `.h` header, or compact `DKMETA01` binary `.dmeta` artifact + Merkle-chained `dekker.proofs.json`; `--release` fails closed on unverified obligations and elides proven traps/optimizes divisions, `--prove-elide` elides proven sites without failing on unproven sites |
| `dekker0 run <target> [--release\|--prove-elide] [--cc <clang\|gcc\|cl>] [--runtime-dir <poc>] [--build-dir <dir>] [--no-line] [--single-thread-deterministic] [-- <args...>]` | Build via Tier 2 C23 (with optional fail-closed `--release` or `--prove-elide` proof-driven elision), compile with C compiler, and execute Classic `Main()` or Clean `.bck` `fn main` / `verify` / script entry points |
| `dekker0 spec --agent` | Print the compact AI-agent language law banner |
| `dekker0 explain <CODE>` *(or `--explain <CODE>`)* | Print summary, rationale, guidance, and failing/fixed examples for a `DK-*` diagnostic code or Binchkn `E_*` alias (for example `dekker0 explain DK-E326` or `dekker0 explain E_BARE_EQ`) |

`<target>` accepts a single `.dk` or `.bck` file, a `dekker.toml` manifest path, or a package directory containing `dekker.toml`.

### Agent Diagnostics & Typed Synthesis Holes (`dekker0 check --agent-diag --hole-json`)

- **`--agent-diag`:** Prints one compact JSONL object per diagnostic (`{"sev":"error","code":"DK-E150","bck_code":"E_BARE_EQ","file":"...","line":4,"col":9,"msg":"..."}`), attaching the matching Binchkn Freeze 0.1 `E_*` alias from `BCK_DIAG_ALIASES` whenever defined (see [Diagnostic Code Index](../reference/diagnostics.md)).
- **`--hole-json`:** Serializes every typed synthesis hole (`??`) discovered during typechecking as deterministic JSON (`fn_name`, `expected_ty`, active `caps`, in-scope `locals` with types, and `span`). Compilation still fails closed with `DK-E334` (`E_HOLE`) until all `??` holes are replaced.

### Contract Outlines (`dekker0 outline`)

`dekker0 outline <target>` emits a deterministic, body-free `.bcki` contract outline for `.dk`, `.bck`, or multi-module `dekker.toml` packages. Outlines preserve and expand:

- Module profile (`@profile(...)`) and `exports [...]` / `pub` symbol surface
- `state` typestate sets, value `variant` ADTs, `schema` definitions, `schema ... pick [...]` projection lenses, and dimensional `unit` annotations
- Function signatures with `T ! E` error types, inferred `using [...]` capability sets and column effects, and `require`/`ensure` contracts
- Synthesized `@profile(script)` `fn main` CLI flag contracts (`@flag` -> `--flag`, `--help`) and attenuated object-capability handle requirements (`ReadFile`, `WriteDir`)

### Dialect Projection & Source Healing (`dekker0 view` & `dekker0 fmt --convert --heal`)

- **`dekker0 view <target> --style=classic|clean` *(or `--c-style` / `--bck-style`)*:** Renders a `.dk` file, `.bck` file, or `dekker.toml` / package directory AST in Classic `.dk` (`--style=classic` / `--c-style`) or Clean C-Brace `.bck` (`--style=clean` / `--bck-style`) syntax to `stdout` without modifying source files (see [Lexical Structure & Grammar](../reference/lexical-and-grammar.md)).
- **`dekker0 fmt <file.dk|file.bck> --convert=classic|clean [--write | --stdout]`:** Converts a single `.dk` or `.bck` file into canonical formatted source of the target dialect. Prints to `stdout` by default (or when `--stdout` is passed), or rewrites the input file in place when `--write` is passed (`--convert` cannot be combined with `--check`).
- **`dekker0 fmt <targets>... --heal [--check | --stdout]`:** Mechanically repairs common C/Rust/TypeScript muscle-memory mistakes in `.bck` code (trailing `;`, `let x =` instead of `:=`, `&&`/`||` instead of `and`/`or`, and `T<U>` generics instead of `T[U]`) before running canonical formatting (rewriting in place by default, printing to `stdout` with `--stdout`, or verifying formatting without modifying files under `--check`).

### Layout Inspection (`dekker0 inspect --layout`)

`dekker0 inspect <target> --layout [--json]` reports per-region capacity, silicon/storage flags, metadata payload estimates, and per-column element size, bank count, and raw payload bytes:

- **Zero-cost `ghost` columns (`R046`):** `ghost` columns occupy 0 physical bytes and are excluded from `raw_column_payload_bytes`. Human output reports `element_size=0 B`, `banks=0`, `raw_payload_total=0 B`, and `layout_attrs: [ghost]`; `--json` emits `"element_size_bytes": 0`, `"banks": 0`, `"raw_payload_per_bank_bytes": 0`, `"raw_payload_total_bytes": 0`, and `"ghost": true`.

### Diagnostic Explanations (`dekker0 explain <CODE>`)

`dekker0 explain <CODE>` (also accepted as `dekker0 --explain <CODE>`, case-insensitive) prints the plain-English summary, rationale, agent guidance, and concrete failing/fixed Dekker examples for any compiler diagnostic code, including `dekker0 explain DK-E326` for typed contract (`requires`/`ensures`/`invariant`/`decreases`) and `ghost` non-interference errors.

### Performance Lints (`dekker0 check --perf`)

Passing `--perf` to `dekker0 check` runs static `U8` performance lints (`DK-W801`–`DK-W804`; see [Diagnostic Code Index](../reference/diagnostics.md)) after error-free `DIR` lowering:

- **Non-blocking exit code:** Performance diagnostics carry `"severity": "warning"` (`category: "perf"`). Warnings print to `stderr` alongside the normal `OK:` line on `stdout` (or appear in `diagnostics` with `"status": "OK"` under `--json`) and exit **`0`**. Exit code **`1`** occurs only when compilation errors exist.
- **Short-circuit on errors:** If lexing, parsing, typechecking, or `DIR` lowering reports errors, `--perf` does not run.

### Tier-0 Bounds & Scratch Verification (`dekker0 check`)

During every error-free `DIR` lowering, `dekker0 check` executes the polynomial-time Tier-0 local `QF_LIA`/Octagon and dominator-coalesced `must`/slice/wire-bounds verifier (`P3.2` / `Binchkn U2`) across `.dk` and `.bck` modules:

- **Dominator-coalesced bounds:** Dominating length guards (`if (buf.Len < 16) { return; }` or `must buf.len >= 16 else ...`) establish verified minimum carrier lengths down the Cooper-Harvey-Kennedy dominator tree, coalescing downstream constant-offset `Span`/`Slice` and `wire` reads (`offset + width <= 16`).
- **Static failure reporting (`DK-E341`):** Statically violated Tier-0 slice/wire bounds and `@max_scratch(Bytes)` scratch-budget overruns fail `dekker0 check` with `DK-E341` (`E_SCRATCH_BUDGET` under `--agent-diag`; see [Diagnostic Code Index](../reference/diagnostics.md)).

### Formal Verification, Proof Caching, Solver Fuel & `[MaxUlp]` (`dekker0 prove`)

`dekker0 prove <target> [--mode=dev|release] [--solver=auto|builtin|z3] [--emit-smt <dir>] [--json]` lowers functions to SSA basic-block CFGs, generates linear-DAG Weakest-Precondition `QF_BV`/`QF_LIA` scripts, verifies callers compositionally against callee `requires`/`ensures` + `WriteMask` frame summaries, propagates Liquid-Type refinements (`F6`), and certifies `[MaxUlp]` floating-point bounds (`F20`):

- **Modes & solver backends:**
  - `--mode=release` *(default)*: Fails closed (exit `1`, `DK-P001`) on any `FAILED` or `UNIMPLEMENTED` obligation. `--mode=dev` downgrades unproved runtime-trappable arithmetic/bounds checks to `CHECKED_TRAP` (exit `0` when no hard contract/policy failure exists).
  - `--solver=builtin`: Runs the zero-dependency builtin CDCL(T) solver (`cdcl.rs` + up-to-256-bit `QF_BV` bit-blaster + tight integer Octagon + Dual Simplex `QF_LIA` with Gomory cuts and branch-and-bound). `--solver=z3` delegates strictly to `z3` on `PATH` without fallback; `--solver=auto` *(default)* uses `z3` when available and otherwise runs `builtin`.
- **Incremental Proof Cache (`C5`):**
  - Enabled automatically in `dekker0 prove` under `<os_temp_dir>/dekker-proof-cache-<user_hash>/` (`dekker-proof-cache-v2`, outside the repository tree, written atomically via temp file + rename).
  - Function cache keys hash `(cache_version, mode, solver_flag, resolved_solver_mode, canonical_proof_interface_sha256, subject, canonical_fn_decl_sha256)`; module-level passes (CRDT laws, silicon layout/migration VCs, and `claim` blocks) hash `dir.ast_sha256`, `canonical_proof_interface_sha256`, and (for `claim` blocks) the `fn_proven` status fingerprint.
  - Unchanged functions replay cached obligations in deterministic `SMT-01..N` order without re-invoking the solver, while any edit to a callee contract, refinement alias, or module policy changes `canonical_proof_interface_sha256` and invalidates affected callers. Human output prints `Proof cache: <N> function proof(s) reused` / `Proof cache: <M> module-level pass(es) reused` on hits; `--json` emits `"cache_hits"` and `"module_cache_hits"`.
- **Cooperative Solver Fuel (`MaxSolverMs` / `[policy].max_solver_ms`, `C4`):**
  - Declare `[ModulePolicy(MaxSolverMs = 500)]` in `.dk` or `max_solver_ms = 500` under `[policy]` in `dekker.toml` to cap per-query solver execution time in milliseconds across both `builtin` and `z3`.
  - A module's `MaxSolverMs` cannot exceed its package `[policy].max_solver_ms` ceiling (`DK-E703`). Queries exceeding the budget fail closed in `--mode=release` with `solver fuel exhausted (MaxSolverMs = <N>)`.
- **Floating-Point ULP Certification & Dekker `f64x2` Promotion (`[MaxUlp]` / `[AutoF64x2]`, `F20`):**
  - `[MaxUlp(N)]` on an `f32`- or `f64`-returning function certifies worst-case rounding drift `<= N` ULPs over finite `requires(...)` input/column intervals and constant-trip loops (`<= 256` trips).
  - `[MaxUlp(N, AutoF64x2 = true)]` and `[AutoF64x2]` opt into Theodorus Dekker `TwoSum`/`TwoProd` double-double (`f64x2`) promotion in `dekker-c23` (`dekker0 build` / `dekker0 run`) and `max_ulp` verification.
- **Proof-Unlocked Codegen, Equivalence Proofs, Concolic Fuzzing, WCMC & `.dmeta` Merkle Chains (`P3.5`–`P3.6`):**
  - **`dekker0 build` / `dekker0 run --release` & `--prove-elide` (`U4`, `U5`, `R036`):** Runs `dekker-smt` in `Release` mode before C23 emission, harvesting fail-closed `ProvenOps` (`dekker-dir/src/proven_ops.rs`) to elide verified arithmetic/div/shift/bit/slice traps, lower constant divisors via shift or `QF_LIA`-certified Granlund-Montgomery magic multiply, and apply single-eval `QF_BV`-certified peepholes. `--release` fails closed (exit `1`) on any failed or unimplemented obligation.
  - **`verify equivalence(RefFn, OptFn)` (`F1`):** Supported in both `.dk` `claim "..." { verify equivalence(RefFn, OptFn); }` and `.bck` `verify "..." { check equivalence(ref_fn, opt_fn) }` using bit-precise `QF_BV` input/output equivalence verification.
  - **`dekker0 fuzz --guided` (`F15`):** Runs deterministic SMT-guided generational concolic fuzzing over `requires`/refinement/wire/slice inputs, flipping magic-header and range predicates via the builtin solver and exiting `1` with runnable repro snippets on any trap or postcondition violation.
  - **Static WCMC `MaxMemoryBytes` & `MaxStackBytes` (`M12`, `R044`):** `[ModulePolicy(MaxMemoryBytes = N)]` / `[policy].max_memory_bytes` proves total worst-case stack + region + scratch + channel memory `<= N` in `QF_LIA` and fails closed on recursion or unbounded `[Resizable]` regions.
  - **Compact Binary `.dmeta` & Merkle-Chained `dekker.proofs.json` (`C6`, `R045`):** `dekker0 build --emit=dmeta` writes a deterministic `DKMETA01` binary artifact with trailing SHA-256 verification and RFC-6962 `proof_merkle_root` matching `dekker.proofs.json`; `dekker0 outline` / `dekker0 inspect` read `.dmeta` directly, and `dekker.toml` dependencies can link precompiled `.dmeta` interfaces.

## Stage 1 Native Self-Hosting Compiler (`dekker1`)

Compiled from native `.dk` modules with zero `malloc` (`.dk` Classic frontend; `.bck` frontend and `.bcki`-from-`.dmeta` parity in `dekker1` are scheduled for Phase 4 / `Binchkn U3`):

| Command | Purpose |
|---|---|
| `dekker1` *(no args)* | Run built-in self-test (Lex -> Parse -> DIR `DK-E012`/`DK-E706` -> SMT -> C23 -> Tier 1 PE32+/ELF64) |
| `dekker1 check <file.dk>` | Native zero-malloc Lex + Parse + DIR verification |
| `dekker1 context <file.dk>` | Native Semantic Skeleton emission |
| `dekker1 prove <file.dk> [out.proofs.json]` | Native formal prover (dominating guards + policy/static claims + `dekker.proofs.json`) |
| `dekker1 build <file.dk> <out.c>` | Compile a single `.dk` module to strict `-Werror` Tier 2 C23 |
| `dekker1 build-pkg <dekker.toml> <out.c>` | Multi-module package build (used for the 3-stage bit-exact self-hosting fixpoint `dekker2.c == dekker3.c`) |
| `dekker1 build-pe <file.dk> <out.exe>` | **Tier 1 Direct x86-64** standalone Windows PE32+ executable (zero C compiler) |
| `dekker1 build-elf <file.dk> <out>` | **Tier 1 Direct x86-64** standalone Linux ELF64 executable (zero C compiler) |
