---
name: performance-audit
description: >-
  Use this skill when auditing code for efficiency, latency, throughput,
  memory usage, or algorithmic bottlenecks—enforcing a measure-first
  workflow that forbids speculative micro-optimizations.
---

# Measure-First Performance Audit

Improve real efficiency using empirical baselines—never trade correctness, security, or clarity for unmeasured micro-tweaks.

## Ground Rules

- **No Measurement, No Optimization:** Do not rewrite hot paths based on intuition alone unless fixing an unmistakable unbounded algorithmic or I/O defect (e.g., $O(n^2)$ on unbounded input, N+1 database queries, unbounded memory growth, or blocking I/O on an async executor).
- **Idiomatic & Data-Oriented Over Code-Golfing:** Shorter source code does not mean fewer CPU instructions. Prefer optimal algorithms, flat contiguous data structures, and clean idiomatic loops that optimizing compilers (`-O3`/LTO/LLVM/JIT) can inline and vectorize; inspect generated IR/assembly (`cargo-asm`, Compiler Explorer) only on profiled hotspots.
- **Zero-Findings Permission:** If profiling and complexity inspection show no meaningful bottleneck against latency/memory targets, report **`0 actionable bottlenecks`** and stop.

## Steps

1. **Define Target & Workload:**
   - Identify the exact bottleneck metric (p95 latency, throughput, startup time, peak RSS/allocations, bundle size, query count) and realistic input scale.
2. **Capture Statistical & Zero-Variance Baselines First:**
   - Run interleaved A/B benchmarks with warmup cycles and statistical significance / confidence intervals (`criterion`, `hyperfine`, `benchstat`) rather than single noisy wall-clock timings.
   - For p99/p99.9 latency, avoid **Coordinated Omission**: drive open-loop arrival schedules and record HDR Histograms rather than closed-loop request-wait loops.
   - In noisy CI runners, pair timings with deterministic zero-variance proxy metrics (CPU instruction counts, Callgrind/Iai cache-simulation reads, exact heap-allocation counts/bytes, or SQL `EXPLAIN (ANALYZE, BUFFERS)` page reads).
3. **Hunt High-Leverage Bottlenecks (In Priority Order):**
   - **I/O & Network:** N+1 queries, missing indexes, unbatched round trips, missing caching/streaming, blocking calls inside async event loops.
   - **Algorithmic Complexity:** Nested scans ($O(n^2)$) over unbounded collections, repeated full-payload parsing/cloning inside loops.
   - **Memory & Concurrency:** Unbounded buffers/queues, retained references/leaks, coarse lock contention across I/O boundaries, excessive allocations in tight loops.
4. **Optimize Minimal Scope:**
   - Apply one focused optimization at a time without weakening security checks, bounds, or error handling.
5. **Re-Measure & Verify Correctness:**
   - Re-run the exact interleaved statistical baseline and report **Before vs. After** delta with confidence bounds (or deterministic instruction/allocation counters).
   - Run the full test suite from `AGENTS.md` to confirm zero behavioral regressions.
   - If the change delivers negligible measurable gain while hurting readability, revert it.
