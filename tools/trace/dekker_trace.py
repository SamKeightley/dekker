#!/usr/bin/env python3
"""Zero-dependency Dekker `[Trace]` decoder & flamegraph exporter (`F25` / `P8.2e`, `#71`).

Converts binary `DkTraceRecord` dumps (32-byte little-endian records matching
`poc/dekker_trace.h`) or JSON trace dumps into:
  - Chrome Trace Event JSON (`--chrome-out`, viewable in `chrome://tracing` / Perfetto)
  - Collapsed flamegraph stacks (`--flame-out`, compatible with `flamegraph.pl` / speedscope)
  - Per-probe latency summary statistics (count, total_ns, mean_ns, max_ns).
"""

import argparse
import json
from pathlib import Path
import struct
import sys


RECORD_FMT = "<QIIIIQ"
RECORD_SIZE = struct.calcsize(RECORD_FMT)
assert RECORD_SIZE == 32

KIND_BEGIN = 1
KIND_END = 2
KIND_INSTANT = 3
KIND_COUNTER = 4


def decode_binary_records(raw: bytes) -> list:
    if len(raw) % RECORD_SIZE != 0:
        raise ValueError(f"Binary trace length {len(raw)} is not a multiple of {RECORD_SIZE} bytes")
    records = []
    for off in range(0, len(raw), RECORD_SIZE):
        ts, probe_id, thread_id, kind, _pad, value = struct.unpack_from(RECORD_FMT, raw, off)
        records.append({
            "timestamp_ns": ts,
            "probe_id": probe_id,
            "thread_id": thread_id,
            "kind": kind,
            "value": value,
        })
    return records


def build_trace_views(records: list, probe_names: dict = None) -> dict:
    probe_names = probe_names or {}
    chrome_events = []
    stacks_by_tid = {}
    collapsed_ns = {}
    probe_stats = {}

    def name_of(pid: int) -> str:
        return probe_names.get(str(pid), probe_names.get(pid, f"probe_{pid}"))

    for rec in records:
        ts = int(rec["timestamp_ns"])
        pid = int(rec["probe_id"])
        tid = int(rec["thread_id"])
        kind = int(rec["kind"])
        val = int(rec.get("value", 0))
        pname = name_of(pid)

        if kind == KIND_BEGIN:
            chrome_events.append({
                "name": pname, "ph": "B", "ts": round(ts / 1000.0, 3),
                "pid": 1, "tid": tid, "args": {"value": val},
            })
            stacks_by_tid.setdefault(tid, []).append((pid, pname, ts))
        elif kind == KIND_END:
            chrome_events.append({
                "name": pname, "ph": "E", "ts": round(ts / 1000.0, 3),
                "pid": 1, "tid": tid,
            })
            stack = stacks_by_tid.get(tid, [])
            if stack:
                _spid, spname, start_ts = stack.pop()
                dur = max(0, ts - start_ts)
                path = ";".join([frame[1] for frame in stack] + [spname])
                collapsed_ns[path] = collapsed_ns.get(path, 0) + dur
                st = probe_stats.setdefault(spname, {"count": 0, "total_ns": 0, "max_ns": 0})
                st["count"] += 1
                st["total_ns"] += dur
                if dur > st["max_ns"]:
                    st["max_ns"] = dur
        elif kind == KIND_INSTANT:
            chrome_events.append({
                "name": pname, "ph": "i", "s": "t", "ts": round(ts / 1000.0, 3),
                "pid": 1, "tid": tid, "args": {"value": val},
            })
        elif kind == KIND_COUNTER:
            chrome_events.append({
                "name": pname, "ph": "C", "ts": round(ts / 1000.0, 3),
                "pid": 1, "tid": tid, "args": {pname: val},
            })

    summary = {}
    for pname, st in sorted(probe_stats.items()):
        summary[pname] = {
            "count": st["count"],
            "total_ns": st["total_ns"],
            "mean_ns": round(st["total_ns"] / st["count"], 2) if st["count"] else 0.0,
            "max_ns": st["max_ns"],
        }

    collapsed_lines = [f"{stack} {dur}" for stack, dur in sorted(collapsed_ns.items())]
    return {
        "schema_version": "dekker.trace/1.0",
        "record_count": len(records),
        "summary": summary,
        "chrome_trace": {"traceEvents": chrome_events},
        "flamegraph_collapsed": "\n".join(collapsed_lines) + ("\n" if collapsed_lines else ""),
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path, help="Input .dktrace binary or .json trace file")
    parser.add_argument("--probes", type=Path, help="Optional JSON map of probe_id -> symbol name")
    parser.add_argument("--chrome-out", type=Path, help="Write Chrome/Perfetto JSON trace")
    parser.add_argument("--flame-out", type=Path, help="Write collapsed flamegraph stacks")
    args = parser.parse_args(argv)
    try:
        probes = json.loads(args.probes.read_text(encoding="utf-8")) if args.probes else {}
        if args.input.suffix.lower() == ".json":
            records = json.loads(args.input.read_text(encoding="utf-8"))
        else:
            records = decode_binary_records(args.input.read_bytes())
        views = build_trace_views(records, probes)
        if args.chrome_out:
            args.chrome_out.write_text(json.dumps(views["chrome_trace"], indent=2) + "\n", encoding="utf-8")
        if args.flame_out:
            args.flame_out.write_text(views["flamegraph_collapsed"], encoding="utf-8")
        sys.stdout.write(json.dumps({
            "schema_version": views["schema_version"],
            "record_count": views["record_count"],
            "summary": views["summary"],
        }, indent=2) + "\n")
        return 0
    except (OSError, ValueError) as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 1


if __name__ == "__main__":
    sys.exit(main())
