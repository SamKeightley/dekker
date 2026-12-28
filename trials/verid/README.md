# Verid (`trials/verid`)

> **Verified Deterministic Notation** — A clean-slate, first-principles systems programming language incubated under Dekker's `trials/` sandbox to explore zero-C-bias notation, strict $O(N)$ `LL(1)` (`k = 1`) predictive parsing, evidence-passed capability simulation (`simulate`), inline property/metamorphic `law` verification, and low working-memory chunk density.

## Core Properties

1. **Zero-Conflict `LL(1)` (`k = 1`) Grammar:** `114` terminals, `186` reachable/productive non-terminals, `401` productions, `0` `FIRST`/`FIRST` or `FIRST`/`FOLLOW` conflicts ([`grammar/verid.ebnf`](./grammar/verid.ebnf)).
2. **Cognitive Ergonomics (Cowan $4 \pm 1$ Chunks):**
   - Distinct binding (`let x := e`), mutable declaration (`mut x := e`), explicit state-write beacon (`set target <- e`), and pure mathematical equality (`=`) across expressions and SMT contracts.
   - Uniform column-0 introducer keywords (`module`, `policy`, `import`, `unit`, `const`, `type`, `table`, `effect`, `protocol`, `fn`, `pipeline`, `law`, `verify`) placing every identifier consistently in token slot 2.
   - `[...]` type/unit/typestate parameterization (`Id[Escrows @ Funded]`, `f32[kg * m / s^2]`), freeing `<` and `>` 100% for comparisons.
   - Grammar-enforced partial precedence forbidding unparenthesized `and`/`or` mixing or bitwise/arithmetic/comparison mixing.
3. **First-Class Simulation & Verification:** Native `law` (`forall` shrinking PBT + deductive `QF_BV`/`QF_LIA` obligations) and `simulate(.seed := ...) with { on Effect.op() -> ... }` deterministic capability replay.
4. **Stage-0 Modular Semantic Checker (`verid0`, Freeze 0.2 Rigor):** Zero-dependency `#![forbid(unsafe_code)]` Rust workspace enforcing second-class borrow confinement (`E_SECOND_CLASS_ESCAPE`), unforgeable table handles (`E_LINK_FORGERY`), scoped pool brand confinement (`E_BRAND_ESCAPE`, `E_BRAND_MISMATCH`), disjoint access-path borrows (`E_ALIAS_OVERLAP`, `E_IMMUT_MUTATION`), affine `linear` typestates (`E_USE_AFTER_MOVE`), Abelian `[unit]` algebra (`E_UNIT_MISMATCH`), constant-time `Secret` / `untrusted` ingress tainting (`E_SECRET_BRANCH`, `E_UNTRUSTED_DEREF`), transitive `with [...]` / `policy` capability ceilings (`E_CAP_ESCALATION`), JSONL `--agent-diag`, `--hole-json`, and `.vdi` contract outlines.

## Directory Layout

| Path | Purpose |
| :--- | :--- |
| [`SPEC.md`](./SPEC.md) | Complete Phases 1–4 first-principles research synthesis, 36-row Evidence Matrix, 8-Axis Bridge, formal grammar rationale, and Tombstone critique |
| [`grammar/verid.ebnf`](./grammar/verid.ebnf) | Mechanically verified `0`-conflict `LL(1)` (`k = 1`) Context-Free Grammar |
| [`compiler/`](./compiler/Cargo.toml) | Stage-0 Rust compiler workspace (`verid0`: [`verid-front`](./compiler/crates/verid-front/src/lib.rs), [`verid-sema`](./compiler/crates/verid-sema/src/lib.rs), [`verid-cli`](./compiler/crates/verid-cli/src/main.rs)) |
| [`prototype/verid_ll1.py`](./prototype/verid_ll1.py) | Zero-dependency Python 3 `LL(1)` prover, 1-lookahead continuation lexer, $O(N)$ predictive stack parser, and 6-language benchmark suite |
| [`rosetta/`](./rosetta/) | Five standalone `.vd` Rosetta Stone modules ([`01_kinematics_dsp.vd`](./rosetta/01_kinematics_dsp.vd) .. [`05_verification_specs.vd`](./rosetta/05_verification_specs.vd)) |
| [`tests/run_tests.py`](./tests/run_tests.py) | Automated Python `LL(1)` & Rosetta grammar verification entrypoint |
| [`verid.toml`](./verid.toml) | Trial package manifest |

## Stage-0 Rust Compiler (`verid0`)

The [`compiler/`](./compiler/Cargo.toml) workspace uses zero third-party crates, `#![forbid(unsafe_code)]`, and deterministic `BTreeMap`/`BTreeSet` collections across three crates:

- **[`verid-front`](./compiler/crates/verid-front/src/lib.rs):** Stateless 1-lookahead continuation lexer (`S_start ∩ S_cont = ∅`), $O(N)$ `LL(1)` (`k = 1`) recursive-descent parser for the full Verid grammar, synthesis hole (`?` / `todo`) AST inspector (`--hole-json`), and single-line JSONL diagnostic formatter (`--agent-diag`).
- **[`verid-sema`](./compiler/crates/verid-sema/src/lib.rs):** Three-pass Freeze 0.2 modular semantic checker (Pass 1 signature/unit/storage audit, Pass 2 body/borrow/linear/unit/taint verification, Pass 3 fixed-point capability propagation with `simulate` local effect discharge) and expanded `.vdi` contract outliner (`emit_vdi_outline`).
- **[`verid-cli`](./compiler/crates/verid-cli/src/main.rs):** `verid0` CLI driver supporting `check`, `sema`, and `outline`.

## Quickstart

```bash
# 1. Formal LL(1) (k = 1) grammar proof & 6-language cognitive benchmark
python trials/verid/tests/run_tests.py

# 2. Stage-0 Rust compiler test suite & strict Clippy gate
cargo test --manifest-path trials/verid/compiler/Cargo.toml --workspace
cargo clippy --manifest-path trials/verid/compiler/Cargo.toml --workspace --all-targets -- -D warnings

# 3. Run verid0 CLI commands over the Rosetta corpus
cargo run --manifest-path trials/verid/compiler/Cargo.toml --bin verid0 -- check trials/verid/rosetta [--agent-diag] [--hole-json]
cargo run --manifest-path trials/verid/compiler/Cargo.toml --bin verid0 -- sema trials/verid/rosetta [--outline]
cargo run --manifest-path trials/verid/compiler/Cargo.toml --bin verid0 -- outline trials/verid/rosetta/03_escrow_ledger.vd
```
