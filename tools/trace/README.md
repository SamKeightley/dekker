# Dekker Zero-Overhead `[Trace]` Runtime & Exporter (`F25` / `P8.2e`, `#71`)

Zero-`malloc` C telemetry ring (`poc/dekker_trace.h`) paired with a zero-dependency Python 3 decoder (`tools/trace/dekker_trace.py`) exporting Chrome/Perfetto JSON traces, collapsed flamegraph stacks, and per-probe latency summaries.

## Quickstart
```sh
gcc -std=c11 -O2 -Wall -Wextra -Wpedantic -Werror -Ipoc poc/test_trace.c -o poc/test_trace
./poc/test_trace
python3 tools/trace/dekker_trace.py run.dktrace --chrome-out trace.json --flame-out stacks.folded
python3 -m unittest discover -s tools/trace -p 'test_*.py' -v
```
