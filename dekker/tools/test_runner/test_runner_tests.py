import json
from pathlib import Path
import stat
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_test as dt


class DekkerTestRunnerTests(unittest.TestCase):
    def test_extracts_doctests_and_respects_ignore_tag(self):
        with tempfile.TemporaryDirectory() as tmp:
            dk = Path(tmp) / "sample.dk"
            dk.write_text(
                "/// Adds two numbers.\n"
                "///\n"
                "/// # Examples\n"
                "/// ```dekker\n"
                "/// u64 x = 1 + 2;\n"
                "/// ```\n"
                "/// ```dekker ignore\n"
                "/// bad syntax here\n"
                "/// ```\n"
                "namespace Sample;\n"
                "void F() { return; }\n",
                encoding="utf-8",
            )
            blocks = dt.extract_doctests(dk)
            self.assertEqual(len(blocks), 2)
            self.assertEqual(blocks[0]["tag"], "")
            self.assertIn("u64 x = 1 + 2;", blocks[0]["code"])
            self.assertEqual(blocks[1]["tag"], "ignore")

    def test_discovers_packages_and_runs_suite_with_stub_compiler(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            pkg = tmp / "my_pkg"
            (pkg / "src").mkdir(parents=True)
            (pkg / "dekker.toml").write_text(
                '[package]\nname = "my_pkg"\nentry = "src/main.dk"\nmodules = ["src/main.dk"]\n',
                encoding="utf-8",
            )
            (pkg / "src" / "main.dk").write_text(
                "/// Example:\n"
                "/// ```dekker\n"
                "/// u64 v = 42;\n"
                "/// ```\n"
                "/// ```dekker ignore\n"
                "/// skipped\n"
                "/// ```\n"
                "namespace MyPkg;\n"
                "i32 Main() { return 0; }\n",
                encoding="utf-8",
            )

            stub = tmp / "fake_dekker0.py"
            stub.write_text("#!/usr/bin/env python3\nimport sys\nsys.exit(0)\n", encoding="utf-8")
            stub.chmod(stub.stat().st_mode | stat.S_IXUSR)

            report = dt.run_suite(str(stub), [str(tmp)])
            s = report["summary"]
            self.assertEqual(s["total"], 6)
            self.assertEqual(s["passed"], 5)
            self.assertEqual(s["skipped"], 1)
            self.assertEqual(s["failed"], 0)
            self.assertEqual(report["schema_version"], "dekker.test/1.0")
            encoded = json.dumps(report)
            self.assertIn("my_pkg:prove", encoded)


if __name__ == "__main__":
    unittest.main()
