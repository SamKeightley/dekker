# Dekker Statistical Benchmark & Roofline Profiler (`P7.5` / `#69`)

Zero-dependency Python 3 harness running repeated trials of `poc/bench_region_vs_aos`, computing median/p95/IQR/CV% statistics, estimating effective memory bandwidth (GB/s), emitting Markdown/JSON scorecards, and gating regressions against saved baselines.

## Quickstart
```sh
gcc -std=c2x -O3 -march=native -Wall -Wextra -Wpedantic -Werror -pthread poc/bench_region_vs_aos.c -o poc/bench_region_vs_aos -lm
python3 tools/bench/dekker_bench.py --bin poc/bench_region_vs_aos --entities 65536 --sweeps 100 --runs 5 --json-out bench_baseline.json --md-out bench_scorecard.md
python3 tools/bench/dekker_bench.py --bin poc/bench_region_vs_aos --runs 5 --baseline bench_baseline.json --max-regression-pct 10
python3 -m unittest discover -s tools/bench -p 'test_*.py' -v
```
