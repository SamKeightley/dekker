import sys
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_bench as db


SAMPLE_RUN_1 = """
Benchmark                                  |  Total ms |  ns/entity |   vs C AoS
-------------------------------------------+-----------+------------+-----------
1a. C AoS (128B contiguous, 100% dense)    |   2388.53 |     22.779 |      1.00x
1c. Dekker Region (SoA+SIMD, 100% dense)   |    187.77 |      1.791 |     12.72x
4b. Dekker Region Zero-Word Skip (2.5%)    |     12.84 |      0.122 |     56.13x
"""

SAMPLE_RUN_2 = """
1a. C AoS (128B contiguous, 100% dense)    |   2400.00 |     22.900 |      1.00x
1c. Dekker Region (SoA+SIMD, 100% dense)   |    190.00 |      1.810 |     12.65x
4b. Dekker Region Zero-Word Skip (2.5%)    |     13.00 |      0.124 |     55.50x
"""


class BenchTests(unittest.TestCase):
    def test_parse_aggregate_and_markdown(self):
        t1 = db.parse_bench_stdout(SAMPLE_RUN_1)
        t2 = db.parse_bench_stdout(SAMPLE_RUN_2)
        self.assertEqual(len(t1), 3)
        report = db.aggregate_runs([t1, t2])
        self.assertEqual(report["runs"], 2)
        soa = report["benchmarks"]["1c. Dekker Region (SoA+SIMD, 100% dense)"]
        self.assertAlmostEqual(soa["ns_per_entity"]["median"], 1.8005, places=3)
        self.assertGreater(soa["effective_bandwidth_gbps"], 15.0)
        md = db.render_markdown(report)
        self.assertIn("Dekker Region Benchmark Scorecard", md)
        self.assertIn("1c. Dekker Region", md)

    def test_regression_detection(self):
        base = db.aggregate_runs([db.parse_bench_stdout(SAMPLE_RUN_1)])
        slower_text = SAMPLE_RUN_1.replace("1.791", "2.200")
        cur = db.aggregate_runs([db.parse_bench_stdout(slower_text)])
        comps, regs = db.compare_against_baseline(cur, base, max_regression_pct=10.0)
        self.assertEqual(len(regs), 1)
        self.assertIn("1c. Dekker Region", regs[0]["benchmark"])
        self.assertGreater(comps[regs[0]["benchmark"]]["delta_pct"], 20.0)


if __name__ == "__main__":
    unittest.main()
