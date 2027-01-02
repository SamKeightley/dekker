# Paper typecheck: W4 CLI script

Source: [corpus/positive/w4_cli.bck](../../../../tests/conformance/binchkn/positive/w4_cli.bck)

## Profile and expansion

`@profile(script)` with no module declaration is a legal script unit.

```
fn main(
    log_file : ReadFile,
    out_dir : WriteDir,
    @min_bytes : usize := 4096
) -> usize ! IoErr using [Console]
```

Synthesized contract, which `bck expand` must print:

- CLI path argument for `log_file : ReadFile`
- CLI path argument for `out_dir : WriteDir`
- `--min-bytes` default `4096`
- `--help`
- sandbox grants `ReadFile`, `WriteDir`, and `Console` only

`Fs` is not named. `E_AMBIENT_IO` does not apply.

## Body

1. `log_file.lines()` → `Lines ! IoErr`
2. `?> filter_larger_than(min_bytes)`
   - propagates `IoErr`
   - passes `Lines` as the first argument
   - `min_bytes : usize`
   - result `Lines`
3. `let lines := ...` binds `Lines`
4. `lines.to_tsv()` → `Text`
5. `out_dir.write_atomic("summary.tsv", ...) -> unit ! IoErr`
6. `?` propagates `IoErr`
7. `Console.println(lines.count_summary())`
   - `using [Console]` is present
   - `count_summary() : Text`
   - result is `unit`
8. `return lines.len` → `usize`

The function return type is `usize ! IoErr`. Success returns `usize`.
Propagated failures return `IoErr`.

## Verdict

Accept.
