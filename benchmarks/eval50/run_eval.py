#!/usr/bin/env python3
"""Evaluate one first-shot submission per task with the stage-0 compiler."""

import argparse
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tempfile


HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
CHECKS = ("fmt", "check", "prove", "run")
TOKEN = re.compile(r'[A-Za-z_][A-Za-z_0-9]*|[0-9]+(?:\.[0-9]+)?|"(?:\\.|[^"\\])*"|[^\s]')


def load_tasks(path):
    with path.open(encoding="utf-8") as source:
        tasks = json.load(source)
    if not isinstance(tasks, list) or len(tasks) != 50:
        raise ValueError("catalog must contain exactly 50 tasks")
    seen = set()
    paths = set()
    for task in tasks:
        if not isinstance(task, dict):
            raise ValueError("each task must be an object")
        task_id = task.get("id")
        if not isinstance(task_id, str) or not re.fullmatch(r"T(?:0[1-9]|[1-4][0-9]|50)", task_id) or task_id in seen:
            raise ValueError(f"invalid or duplicate task id: {task_id!r}")
        seen.add(task_id)
        if type(task.get("category")) is not int or task["category"] != (int(task_id[1:]) - 1) // 10 + 1:
            raise ValueError(f"{task_id}: incorrect category")
        for field in ("title", "prompt", "expected_stdout", "reference_solution"):
            if not isinstance(task.get(field), str) or not task[field]:
                raise ValueError(f"{task_id}: {field} must be a nonempty string")
        checks = task.get("required_checks")
        if (not isinstance(checks, list) or len(checks) != len(CHECKS)
                or not all(isinstance(check, str) for check in checks) or set(checks) != set(CHECKS)):
            raise ValueError(f"{task_id}: required_checks must contain each of {CHECKS} once")
        ref = PurePosixPath(task["reference_solution"])
        if ref.is_absolute() or ".." in ref.parts or len(ref.parts) != 2 or ref.parts[0] != "reference" or ref.suffix != ".dk" or str(ref) in paths:
            raise ValueError(f"{task_id}: invalid or duplicate reference path")
        paths.add(str(ref))
    return sorted(tasks, key=lambda task: task["id"])


def candidate_for(directory, task_id):
    pattern = re.compile(rf"^{task_id}(?:_.*)?\.dk$", re.IGNORECASE)
    matches = sorted(path for path in directory.iterdir() if path.is_file() and pattern.fullmatch(path.name))
    if len(matches) > 1:
        raise ValueError(f"{task_id}: multiple candidate files")
    return matches[0] if matches else None


def evaluate(task, source, compiler, timeout, build_dir):
    result = {"id": task["id"], "source": str(source) if source else None,
              "tokens": None, "checks": {}, "pass": False}
    if source is None:
        result["error"] = "missing submission"
        result["checks"] = {name: False for name in CHECKS}
        return result
    try:
        result["tokens"] = len(TOKEN.findall(source.read_text(encoding="utf-8")))
    except (OSError, UnicodeError) as exc:
        result["error"] = f"cannot read submission: {exc}"
        result["checks"] = {name: False for name in CHECKS}
        return result

    commands = {
        "fmt": [compiler, "fmt", "--check", str(source)],
        "check": [compiler, "check", str(source)],
        "prove": [compiler, "prove", "--mode=release", str(source)],
        "run": [compiler, "run", str(source)],
    }
    errors = {}
    env = dict(os.environ, DEKKER_BUILD_DIR=str(build_dir))
    for name in CHECKS:
        try:
            completed = subprocess.run(commands[name], cwd=ROOT, env=env, capture_output=True,
                                       text=True, encoding="utf-8", errors="replace", timeout=timeout)
            passed = completed.returncode == 0
            if name == "run":
                passed = passed and completed.stdout == task["expected_stdout"]
            if not passed:
                errors[name] = {"exit_code": completed.returncode,
                                "stdout": completed.stdout[-2000:], "stderr": completed.stderr[-2000:]}
        except subprocess.TimeoutExpired:
            passed = False
            errors[name] = {"error": f"timed out after {timeout} seconds"}
        result["checks"][name] = passed
    if errors:
        result["errors"] = errors
    result["pass"] = all(result["checks"].values())
    return result


def score(results, total):
    count = len(results)
    def rate(predicate):
        return sum(1 for result in results if predicate(result)) / count if count else 0.0
    tokens = [result["tokens"] for result in results if result["tokens"] is not None]
    return {
        "evaluated": count, "catalog_tasks": total, "not_evaluated": total - count,
        "pass_at_1": rate(lambda r: r["pass"]),
        "proof_pass_rate": rate(lambda r: r["checks"]["prove"]),
        "canonical_formatting_rate": rate(lambda r: r["checks"]["fmt"]),
        "mean_token_count": sum(tokens) / len(tokens) if tokens else None,
        "token_counted_submissions": len(tokens),
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dekker0", default=str(ROOT / "compiler/target/debug/dekker0"))
    parser.add_argument("--eval-dir", type=Path, help="directory containing T01.dk or t01_description.dk submissions")
    parser.add_argument("--format", choices=("json", "markdown"), default="json")
    parser.add_argument("--timeout", type=float, default=30, help="per-command timeout in seconds")
    args = parser.parse_args(argv)
    try:
        if not 0 < args.timeout < float("inf"):
            raise ValueError("timeout must be positive and finite")
        compiler = str(Path(args.dekker0).resolve())
        if not Path(compiler).is_file() or not os.access(compiler, os.X_OK):
            raise ValueError(f"compiler is not executable: {compiler}")
        tasks = load_tasks(HERE / "tasks.json")
        directory = args.eval_dir.resolve() if args.eval_dir else None
        if directory is not None and not directory.is_dir():
            raise ValueError(f"candidate directory does not exist: {directory}")
        selected = []
        for task in tasks:
            source = candidate_for(directory, task["id"]) if directory else HERE / task["reference_solution"]
            if directory is not None or source.is_file():
                selected.append((task, source))
        if not selected:
            raise ValueError("no reference solutions found")
        with tempfile.TemporaryDirectory(prefix="dekker-eval50-") as build_dir:
            results = [evaluate(task, source, compiler, args.timeout, build_dir) for task, source in selected]
        summary = score(results, len(tasks))
        report = {"mode": "candidates" if directory else "references", "scorecard": summary, "tasks": results}
        if args.format == "json":
            print(json.dumps(report, indent=2))
        else:
            print("| Metric | Value |\n| --- | ---: |")
            for key, value in summary.items():
                print(f"| {key} | {value if value is not None else 'n/a'} |")
            print("\n| Task | fmt | check | prove | run | pass@1 |\n| --- | --- | --- | --- | --- | --- |")
            for result in results:
                values = ["pass" if result["checks"][name] else "fail" for name in CHECKS]
                print(f"| {result['id']} | {' | '.join(values)} | {'pass' if result['pass'] else 'fail'} |")
        return 0 if all(result["pass"] for result in results) else 1
    except (ValueError, OSError, json.JSONDecodeError) as exc:
        print(f"eval50: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
