# Dekker Package & Doc-Test Runner (`dekker test`, P8.2d / `#71`)

Zero-dependency Python 3 test harness discovering Dekker packages (`dekker.toml`) and standalone `.dk` files, extracting fenced ```` ```dekker ```` examples from `///` doc comments, running `dekker0 fmt --check`, `check`, `prove`, and `run`, and outputting human or structured `dekker.test/1.0` JSON summaries.

## Quickstart
```sh
cargo build --manifest-path compiler/Cargo.toml --bin dekker0
python3 tools/test_runner/dekker_test.py std/ showcase/
python3 tools/test_runner/dekker_test.py std/ --json
python3 -m unittest discover -s tools/test_runner -p 'test_*.py' -v
```
