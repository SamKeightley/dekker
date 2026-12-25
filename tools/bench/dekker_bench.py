#!/usr/bin/env python3
"""Zero-dependency Dekker statistical benchmark & roofline scorecard tool (P7.5).

Parses `poc/bench_region_vs_aos` benchmark tables across repeated runs, computes
median / p95 / IQR / CV% statistics, estimates memory-bandwidth roofline utilization,
detects regressions against a baseline JSON file, and emits JSON or Markdown scorecards.
"""

import argparse
import json
import math
from pathlib import Path
import re
import statistics
import subprocess
import sys


ROW_RE = re.compile(
    r"^\s*(?P<name>[1-4][a-d]\.\s+.+?)\s*\|\s*(?P<total_ms>[0-9.]+)\s*\|\s*"
    r"(?P<ns_per_entity>[0-9.]+)\s*\|\s*(?P<speedup>[0-9.]+)x\s*$"
)


def parse_bench_stdout(stdout: str) -> dict:
    results = {}
    for line in stdout.splitlines():
        m = ROW_RE.match(line)
        if not m:
            continue
        name = m.group("name").strip()
        results[name] = {
            "total_ms": float(m.group("total_ms")),
            "ns_per_entity": float(m.group("ns_per_entity")),
            "speedup_vs_aos": float(m.group("speedup")),
        }
    return results


def percentile(sorted_vals, pct: float) -> float:
    if not sorted_vals:
        return 0.0
    if len(sorted_vals) == 1:
        return sorted_vals[0]
    rank = (pct / 100.0) * (len(sorted_vals) - 1)
    lo = int(math.floor(rank))
    hi = min(lo + 1, len(sorted_vals) - 1)
    frac = rank - lo
    return sorted_vals[lo] * (1.0 - frac) + sorted_vals[hi] * frac


def summarize_samples(samples):
    s = sorted(float(x) for x in samples)
    med = statistics.median(s)
    mean = statistics.mean(s)
    stdev = statistics.stdev(s) if len(s) >= 2 else 0.0
    q25 = percentile(s, 25.0)
    q75 = percentile(s, 75.0)
    p95 = percentile(s, 95.0)
    cv_pct = (stdev / mean * 100.0) if mean > 0 else 0.0
    return {
        "n": len(s),
        "min": round(s[0], 4),
        "median": round(med, 4),
        "mean": round(mean, 4),
        "p95": round(p95, 4),
        "iqr": round(q75 - q25, 4),
        "cv_pct": round(cv_pct, 2),
    }


def aggregate_runs(run_tables, bytes_per_entity_soa: float = 36.0, bytes_per_entity_aos: float = 128.0) -> dict:
    if not run_tables:
        raise ValueError("No benchmark runs provided")
    names = list(run_tables[0].keys())
    benchmarks = {}
    for name in names:
        ns_samples = [r[name]["ns_per_entity"] for r in run_tables if name in r]
        ms_samples = [r[name]["total_ms"] for r in run_tables if name in r]
        sp_samples = [r[name]["speedup_vs_aos"] for r in run_tables if name in r]
        ns_stats = summarize_samples(ns_samples)
        bpe = bytes_per_entity_soa if "Dekker Region" in name else bytes_per_entity_aos
        eff_gbps = round(bpe / ns_stats["median"], 3) if ns_stats["median"] > 0 else 0.0
        benchmarks[name] = {
            "ns_per_entity": ns_stats,
            "total_ms_median": summarize_samples(ms_samples)["median"],
            "speedup_median": summarize_samples(sp_samples)["median"],
            "effective_bandwidth_gbps": eff_gbps,
        }
    return {
        "schema_version": "dekker.bench/1.0",
        "runs": len(run_tables),
        "benchmarks": benchmarks,
    }


def compare_against_baseline(current: dict, baseline: dict, max_regression_pct: float = 10.0):
    regressions = []
    comparisons = {}
    base_b = baseline.get("benchmarks", {})
    for name, cur_entry in current.get("benchmarks", {}).items():
        if name not in base_b:
            continue
        cur_ns = cur_entry["ns_per_entity"]["median"]
        base_ns = base_b[name]["ns_per_entity"]["median"]
        if base_ns <= 0:
            continue
        delta_pct = round(((cur_ns - base_ns) / base_ns) * 100.0, 2)
        comparisons[name] = {
            "baseline_ns": base_ns,
            "current_ns": cur_ns,
            "delta_pct": delta_pct,
        }
        if delta_pct > max_regression_pct:
            regressions.append({
                "benchmark": name,
                "baseline_ns": base_ns,
                "current_ns": cur_ns,
                "delta_pct": delta_pct,
            })
    return comparisons, regressions


def render_markdown(report: dict, comparisons=None) -> str:
    lines = [
        f"## Dekker Region Benchmark Scorecard ({report['runs']} runs)",
        "",
        "| Benchmark | Median ns/entity | p95 ns/entity | CV% | Speedup vs AoS | Eff. BW (GB/s) |",
        "| :--- | ---: | ---: | ---: | ---: | ---: |",
    ]
    for name, b in report["benchmarks"].items():
        ns = b["ns_per_entity"]
        lines.append(
            f"| {name} | {ns['median']:.3f} | {ns['p95']:.3f} | {ns['cv_pct']:.1f}% | "
            f"{b['speedup_median']:.2f}x | {b['effective_bandwidth_gbps']:.2f} |"
        )
    if comparisons:
        lines.extend(["", "### Baseline Comparison", "", "| Benchmark | Baseline ns | Current ns | Delta |", "| :--- | ---: | ---: | ---: |"])
        for name, c in comparisons.items():
            sign = "+" if c["delta_pct"] > 0 else ""
            lines.append(f"| {name} | {c['baseline_ns']:.3f} | {c['current_ns']:.3f} | {sign}{c['delta_pct']:.2f}% |")
    return "\n".join(lines) + "\n"


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True, help="Path to compiled bench_region_vs_aos binary")
    parser.add_argument("--entities", type=int, default=65536)
    parser.add_argument("--sweeps", type=int, default=100)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--baseline", type=Path, help="Optional baseline JSON for regression gate")
    parser.add_argument("--max-regression-pct", type=float, default=10.0)
    parser.add_argument("--json-out", type=Path)
    parser.add_argument("--md-out", type=Path)
    args = parser.parse_args(argv)

    run_tables = []
    for _ in range(max(1, args.runs)):
        proc = subprocess.run(
            [str(args.bin), str(args.entities), str(args.sweeps)],
            capture_output=True, text=True, check=True,
        )
        parsed = parse_bench_stdout(proc.stdout)
        if not parsed:
            sys.stderr.write("error: could not parse benchmark rows from output\n")
            return 1
        run_tables.append(parsed)

    report = aggregate_runs(run_tables)
    comparisons = None
    regressions = []
    if args.baseline and args.baseline.is_file():
        baseline = json.loads(args.baseline.read_text(encoding="utf-8"))
        comparisons, regressions = compare_against_baseline(report, baseline, args.max_regression_pct)
        report["comparisons"] = comparisons
        report["regressions"] = regressions

    md = render_markdown(report, comparisons)
    if args.json_out:
        args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if args.md_out:
        args.md_out.write_text(md, encoding="utf-8")
    sys.stdout.write(md)

    if regressions:
        sys.stderr.write(f"error: {len(regressions)} benchmark regression(s) exceeded +{args.max_regression_pct}%\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
