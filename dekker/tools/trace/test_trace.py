import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_trace as dt


class TraceToolTests(unittest.TestCase):
    def test_binary_decode_chrome_trace_and_flamegraph(self):
        raw = b"".join([
            struct.pack(dt.RECORD_FMT, 1000, 1, 0, dt.KIND_BEGIN, 0, 0),
            struct.pack(dt.RECORD_FMT, 1100, 2, 0, dt.KIND_BEGIN, 0, 0),
            struct.pack(dt.RECORD_FMT, 1350, 2, 0, dt.KIND_END,   0, 0),
            struct.pack(dt.RECORD_FMT, 1500, 1, 0, dt.KIND_END,   0, 0),
        ])
        records = dt.decode_binary_records(raw)
        self.assertEqual(len(records), 4)
        views = dt.build_trace_views(records, {"1": "TickWorld", "2": "StepPos"})
        self.assertEqual(views["summary"]["TickWorld"]["total_ns"], 500)
        self.assertEqual(views["summary"]["StepPos"]["total_ns"], 250)
        self.assertIn("TickWorld;StepPos 250", views["flamegraph_collapsed"])
        self.assertIn("TickWorld 500", views["flamegraph_collapsed"])
        self.assertEqual(len(views["chrome_trace"]["traceEvents"]), 4)

    def test_cli_round_trip(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            bin_path = tmp / "run.dktrace"
            chrome_out = tmp / "trace.json"
            flame_out = tmp / "stacks.folded"
            bin_path.write_bytes(
                struct.pack(dt.RECORD_FMT, 2000, 7, 1, dt.KIND_BEGIN, 0, 0)
                + struct.pack(dt.RECORD_FMT, 2400, 7, 1, dt.KIND_END, 0, 0)
            )
            self.assertEqual(dt.main([str(bin_path), "--chrome-out", str(chrome_out), "--flame-out", str(flame_out)]), 0)
            chrome = json.loads(chrome_out.read_text(encoding="utf-8"))
            self.assertEqual(len(chrome["traceEvents"]), 2)
            self.assertIn("probe_7 400", flame_out.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
