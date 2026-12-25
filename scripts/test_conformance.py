import subprocess
import tempfile
import unittest
from pathlib import Path

if __package__:
    from . import conformance
else:
    import conformance


class ConformanceTests(unittest.TestCase):
    def result(self, code, stdout="", stderr=""):
        return subprocess.CompletedProcess([], code, stdout, stderr)

    def test_exact_diagnostic_and_failure_status(self):
        meta = {"EXPECT_ERROR": "DK-E303"}
        self.assertIsNone(conformance.expectation(self.result(1, stderr="error[DK-E303]"), "compile_fail", meta))
        self.assertIsNotNone(conformance.expectation(self.result(0, stderr="error[DK-E303]"), "compile_fail", meta))
        self.assertIsNotNone(conformance.expectation(self.result(1, stderr="error[DK-E3030]"), "compile_fail", meta))
        self.assertIsNotNone(conformance.expectation(self.result(-11, stderr="DK-E303"), "compile_fail", meta))

    def test_proof_must_fail_closed(self):
        self.assertIsNone(conformance.expectation(self.result(1, "Overall: FAILED"), "prove_fail", {}))
        self.assertIsNotNone(conformance.expectation(self.result(0, "VERIFIED"), "prove_fail", {}))
        self.assertIsNotNone(conformance.expectation(self.result(1, "syntax error"), "prove_fail", {}))
        self.assertIsNone(conformance.expectation(self.result(0, "VERIFIED"), "prove_pass", {}))
        self.assertIsNotNone(conformance.expectation(self.result(0, "UNVERIFIED"), "prove_pass", {}))

    def test_xfail_requires_exact_failure_and_flags_xpass(self):
        self.assertEqual(conformance.classify("same", "same"), "XFAIL")
        self.assertEqual(conformance.classify("different", "same"), "FAIL")
        self.assertEqual(conformance.classify(None, "same"), "XPASS")
        self.assertEqual(conformance.classify("unexpected", None), "FAIL")
        self.assertEqual(conformance.classify(None, None), "PASS")

    def test_fixture_metadata_validation(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "run_output"
            path.mkdir()
            fixture = path / "test.dk"
            fixture.write_text("// EXPECT_EXIT: 0\n// EXPECT_STDOUT: café\\n\n// TIER1_X64\n", encoding="utf-8")
            data = conformance.metadata(fixture)
            self.assertEqual(data["EXPECT_STDOUT"], "café\\n")
            self.assertIn("TIER1_X64", data)
            fixture.write_text("// EXPECT_EXIT: 0\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                conformance.metadata(fixture)
            fixture.write_text("// EXPECT_EXIT: 0\n// EXPECT_EXIT: 0\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                conformance.metadata(fixture)


if __name__ == "__main__":
    unittest.main()
