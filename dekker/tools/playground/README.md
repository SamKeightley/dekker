# Dekker Interactive Browser Playground (`P8.3b` / `#72`)

Zero-dependency local web playground bridging a single-file browser UI (`index.html`) directly to `dekker0` (`check`, `prove`, `fmt`, `context`, `inspect --json`, `--explain`).

## Quickstart
```sh
cargo build --manifest-path compiler/Cargo.toml --bin dekker0
python3 tools/playground/dekker_playground_server.py --port 8087
# Open http://127.0.0.1:8087 in your browser
```

## Run Tests
```sh
python3 -m unittest discover -s tools/playground -p 'test_*.py' -v
```
