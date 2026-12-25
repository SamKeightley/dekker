# Dekker Eval50: AI pass@1 and human onboarding

Eval50 tracks first-shot Dekker program generation and onboarding across compiler
releases. The catalog has 50 tasks, ten in each category:

1. T01–T10: core algorithms, scalars, `T?`, `T ! E`, `?`, `is ok`/`is err`,
   and `ClampTo`/`TryTo`/`ProvenTo`.
2. T11–T20: SoA `region`s, `variant region`, `SliceRange<R>`, `Text`, and
   `Arena.Scratch`.
3. T21–T30: `columns`/`include`, `where P : has Schema`, static
   `interface`/`implement`, and fused `query |>`.
4. T31–T40: column-effect concurrency, `parallel`, Kahn `pipeline` waves, and
   `parallel foreach`.
5. T41–T50: formal verification, zero-trust `[ModulePolicy]`,
   `[Capability(Fs)]`, `[Tmr]`, and `claim` contracts.

## Protocol

For each participant and compiler release, provide each task's `prompt` and
the same allowed documentation and tool access. Collect **one first attempt**
per task without retries or feedback-driven edits; record model, prompt,
documentation, compiler version, environment, and any generation settings.
For human onboarding, separately record prior experience, start and submission
times, assistance, and interruptions. Keep those observations separate from
automated scores. Do not select the best of multiple attempts and call it
pass@1. For repeatability, archive the unmodified submissions and scorecard.

The harness runs `dekker0 fmt --check`, `dekker0 check`, `dekker0 prove
--mode=release`, and `dekker0 run` for each selected task. A pass requires all
four commands to exit zero and runtime stdout to match `expected_stdout`
**exactly**, including the final newline. Stderr is diagnostic, not expected
output. All four commands run even after a failure. A timeout is a failure.
Each prompt asks for assertions and an output marker, but the marker is not an
independent test oracle: a program could print it without doing the task.
Review submissions for prompt compliance; this score is a smoke-test measure,
not an adversarially secure correctness benchmark. Similarly, a successful
proof command may have zero obligations and is not proof of the whole task.

The scorecard reports fractions in [0, 1]:

* **pass_at_1**: tasks passing all four checks divided by evaluated tasks.
* **proof_pass_rate** and **canonical_formatting_rate**: successful respective
  commands divided by evaluated tasks, including missing candidate submissions.
* **mean_token_count**: mean source token count over readable submissions only.
  Tokens are a deterministic lexical proxy (identifier, number, quoted string,
  or individual non-whitespace character); comments are included. This is not
  a model tokenizer or a count of prompt/reasoning/tool tokens. For actual
  generation efficiency, record provider-reported input/output tokens and
  interaction steps separately, with the tokenizer and accounting method.

Reference mode scores only existing reference files and reports the 40
unimplemented references as `not_evaluated`; its 100% is not a 50-task result.
Candidate mode scores all 50 tasks, counting missing submissions as failures.
Do not compare scores with different coverage or compiler/toolchain versions
without disclosing that difference. Some catalog tasks cover features not yet
fully executable by this compiler (for example generic schema calls); these
remain measured failures, not silently excluded. Stage 0 currently executes
pipeline/parallel operations sequentially on its C23 backend, so this suite
does not measure parallel performance.

## Run

From the repository root, build the existing Rust compiler and run the ten
references (a C compiler and the repository runtime in `poc/` are also needed):

```sh
cargo build --manifest-path compiler/Cargo.toml --bin dekker0
python3 benchmarks/eval50/run_eval.py --dekker0 compiler/target/debug/dekker0
```

Default output is JSON with individual checks, failures and scorecard. Add
`--format markdown` for a compact table; use `--timeout SECONDS` to set the
per-command timeout (default 30). Exit status is 0 for all selected tasks
passing, 1 for any failed task, and 2 for invalid configuration or catalog.
Run focused harness tests with:

```sh
python3 -m unittest discover -s benchmarks/eval50 -p 'test_*.py'
```

For a candidate evaluation, put files directly in a directory as `T01.dk` or
`t01_description.dk`, one per task ID (case-insensitive), then run:

```sh
python3 benchmarks/eval50/run_eval.py --dekker0 compiler/target/debug/dekker0 \
  --eval-dir /path/to/submissions --format markdown
```

Ambiguous filenames are rejected. The harness executes submitted programs as
the current user; it is **not a sandbox**. Only run trusted submissions, or
provide an externally isolated environment with appropriate resource and
network restrictions. Temporary compiler output is placed outside the
repository and removed after the run.
