import copy
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import run_eval


class CatalogTests(unittest.TestCase):
    def setUp(self):
        self.tasks = run_eval.load_tasks(run_eval.HERE / "tasks.json")

    def check_invalid(self, tasks):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "tasks.json"
            path.write_text(json.dumps(tasks), encoding="utf-8")
            with self.assertRaises(ValueError):
                run_eval.load_tasks(path)

    def test_catalog_and_categories(self):
        self.assertEqual(len(self.tasks), 50)
        self.assertEqual([sum(t["category"] == c for t in self.tasks) for c in range(1, 6)], [10] * 5)

    def test_duplicate_id_category_and_path_rejected(self):
        for field, value in (("id", "T02"), ("category", 2),
                             ("reference_solution", "reference/../outside.dk"),
                             ("required_checks", ["fmt", "check", "prove", []])):
            tasks = copy.deepcopy(self.tasks)
            tasks[0][field] = value
            with self.subTest(field=field):
                self.check_invalid(tasks)

    def test_candidate_matching_and_duplicates(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            self.assertIsNone(run_eval.candidate_for(directory, "T01"))
            (directory / "t01_fib.dk").touch()
            self.assertEqual(run_eval.candidate_for(directory, "T01").name, "t01_fib.dk")
            (directory / "T01.dk").touch()
            with self.assertRaises(ValueError):
                run_eval.candidate_for(directory, "T01")


class EvaluationTests(unittest.TestCase):
    def setUp(self):
        self.task = {"id": "T01", "expected_stdout": "T01 OK\n"}

    def test_all_commands_and_exact_stdout(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "T01.dk"
            source.write_text('i32 Main() { PrintStr("T01 OK"); }', encoding="utf-8")
            outputs = [subprocess.CompletedProcess([], 0, "", "") for _ in range(3)]
            outputs.append(subprocess.CompletedProcess([], 0, "T01 OK\nextra\n", ""))
            with mock.patch("run_eval.subprocess.run", side_effect=outputs) as run:
                result = run_eval.evaluate(self.task, source, "/compiler", 5, directory)
            self.assertEqual(run.call_count, 4)
            self.assertFalse(result["pass"])
            self.assertTrue(result["checks"]["prove"])
            self.assertFalse(result["checks"]["run"])
            self.assertGreater(result["tokens"], 0)
            self.assertIn("--mode=release", run.call_args_list[2].args[0])

    def test_missing_and_timeout_count_as_failures(self):
        missing = run_eval.evaluate(self.task, None, "/compiler", 5, "/tmp")
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "T01.dk"
            source.write_text("i32 Main() {}", encoding="utf-8")
            with mock.patch("run_eval.subprocess.run", side_effect=subprocess.TimeoutExpired("dekker0", 5)):
                timed_out = run_eval.evaluate(self.task, source, "/compiler", 5, directory)
        summary = run_eval.score([missing, timed_out], 50)
        self.assertEqual(summary["pass_at_1"], 0)
        self.assertEqual(summary["proof_pass_rate"], 0)
        self.assertEqual(summary["not_evaluated"], 48)
        self.assertEqual(summary["token_counted_submissions"], 1)


if __name__ == "__main__":
    unittest.main()
