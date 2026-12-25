#!/usr/bin/env python3
"""Zero-dependency Dekker package & doc-test runner (`dekker test`, P8.2d / #71).

Discovers Dekker packages (`dekker.toml`) and standalone `.dk` files, extracts
fenced ```` ```dekker ```` doc-tests from `/// # Examples` comments, runs
`dekker0 fmt --check`, `dekker0 check`, `dekker0 prove`, and `dekker0 run`
(for runnable `entry` packages), and emits human or JSON test summaries.
"""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parents[2]
DOC_FENCE_START = re.compile(r"^\s*///\s*```dekker(?:\s+([a-zA-Z0-9_-]+))?\s*$")
DOC_FENCE_END = re.compile(r"^\s*///\s*```\s*$")
DOC_LINE = re.compile(r"^\s*/// ?(.*)$")
ENTRY_RE = re.compile(r'^\s*entry\s*=\s*"([^"]+)"', re.MULTILINE)


def _resolve_compiler_path(path_str: str) -> str:
    p = Path(path_str)
    if p.is_file():
        return str(p)
    if os.name == "nt" and p.suffix.lower() != ".exe":
        p_exe = Path(path_str + ".exe")
        if p_exe.is_file():
            return str(p_exe)
    return path_str


def find_compiler(explicit=None) -> str:
    if explicit:
        return _resolve_compiler_path(explicit)
    env_bin = os.environ.get("DEKKER0_BIN")
    if env_bin:
        return _resolve_compiler_path(env_bin)

    target_dirs = []
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        ct = Path(cargo_target)
        target_dirs.append(ct)
        if not ct.is_absolute():
            target_dirs.append(ROOT / "compiler" / ct)
    target_dirs.append(ROOT / "compiler" / "target")

    exe_names = ("dekker0.exe", "dekker0") if os.name == "nt" else ("dekker0",)
    for target_dir in target_dirs:
        for profile in ("release", "debug"):
            for exe_name in exe_names:
                p = target_dir / profile / exe_name
                if p.is_file():
                    return str(p)

    fallback = "dekker0.exe" if os.name == "nt" else "dekker0"
    found = shutil.which(fallback) or shutil.which("dekker0")
    return found if found else fallback


def extract_doctests(dk_path: Path):
    """Extracts fenced ```dekker blocks from `///` doc comments."""
    lines = dk_path.read_text(encoding="utf-8").splitlines()
    blocks = []
    in_block = False
    tag = ""
    start_line = 0
    buf = []
    for idx, line in enumerate(lines, 1):
        if not in_block:
            m = DOC_FENCE_START.match(line)
            if m:
                in_block = True
                tag = (m.group(1) or "").strip()
                start_line = idx + 1
                buf = []
        else:
            if DOC_FENCE_END.match(line):
                blocks.append({
                    "file": str(dk_path),
                    "line": start_line,
                    "tag": tag,
                    "code": "\n".join(buf) + "\n",
                })
                in_block = False
                buf = []
            else:
                dm = DOC_LINE.match(line)
                if dm:
                    buf.append(dm.group(1))
                else:
                    in_block = False
                    buf = []
    return blocks


def discover_targets(paths):
    """Discovers `dekker.toml` packages and standalone `.dk` files deterministically."""
    manifests = []
    standalone = []
    for raw in paths:
        p = Path(raw)
        if p.is_file():
            if p.name == "dekker.toml":
                manifests.append(p.resolve())
            elif p.suffix == ".dk":
                standalone.append(p.resolve())
        elif p.is_dir():
            found = sorted(p.rglob("dekker.toml"))
            if found:
                manifests.extend(m.resolve() for m in found)
            else:
                standalone.extend(f.resolve() for f in sorted(p.rglob("*.dk")))
    return sorted(set(manifests)), sorted(set(standalone))


def manifest_has_entry(manifest_path: Path) -> bool:
    return bool(ENTRY_RE.search(manifest_path.read_text(encoding="utf-8")))


def run_step(cmd, timeout: int = 60):
    t0 = time.perf_counter()
    if os.name == "nt" and cmd and str(cmd[0]).lower().endswith(".py"):
        cmd = [sys.executable, *cmd]
    try:
        proc = subprocess.run(
            cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=timeout
        )
        elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 2)
        return {
            "ok": proc.returncode == 0,
            "exit_code": proc.returncode,
            "elapsed_ms": elapsed_ms,
            "stdout": proc.stdout.strip(),
            "stderr": proc.stderr.strip(),
        }
    except (OSError, subprocess.SubprocessError) as exc:
        elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 2)
        return {
            "ok": False,
            "exit_code": 1,
            "elapsed_ms": elapsed_ms,
            "stdout": "",
            "stderr": str(exc),
        }


def run_doctest_block(compiler: str, block: dict) -> dict:
    if block["tag"] in ("ignore", "no_check"):
        return {"name": f"doctest:{block['file']}:{block['line']}", "status": "skipped", "elapsed_ms": 0.0}
    code = block["code"]
    if "namespace " not in code:
        code = (
            "namespace DocTest.Auto;\n\n"
            "void DocExample() {\n"
            + "\n".join("    " + ln for ln in code.splitlines())
            + "\n}\n"
        )
    with tempfile.TemporaryDirectory(prefix="dekker-doctest-") as tmp:
        dk = Path(tmp) / "doctest.dk"
        dk.write_text(code, encoding="utf-8")
        res = run_step([compiler, "check", str(dk)], timeout=30)
        return {
            "name": f"doctest:{block['file']}:{block['line']}",
            "status": "passed" if res["ok"] else "failed",
            "elapsed_ms": res["elapsed_ms"],
            "stderr": res["stderr"] if not res["ok"] else "",
        }


def run_suite(compiler: str, paths, check_fmt: bool = True, run_prove: bool = True, run_exec: bool = True, run_docs: bool = True) -> dict:
    manifests, standalone = discover_targets(paths)
    results = []

    for m in manifests:
        steps = []
        if check_fmt:
            steps.append(("fmt", [compiler, "fmt", "--check", str(m)]))
        steps.append(("check", [compiler, "check", str(m)]))
        if run_prove:
            steps.append(("prove", [compiler, "prove", str(m)]))
        if run_exec and manifest_has_entry(m):
            steps.append(("run", [compiler, "run", str(m)]))

        for step_name, cmd in steps:
            r = run_step(cmd)
            results.append({
                "name": f"{m.parent.name}:{step_name}",
                "target": str(m),
                "step": step_name,
                "status": "passed" if r["ok"] else "failed",
                "elapsed_ms": r["elapsed_ms"],
                "stderr": r["stderr"] if not r["ok"] else "",
            })

        if run_docs:
            for dk in sorted(m.parent.rglob("*.dk")):
                for blk in extract_doctests(dk):
                    results.append(run_doctest_block(compiler, blk))

    for dk in standalone:
        steps = []
        if check_fmt:
            steps.append(("fmt", [compiler, "fmt", "--check", str(dk)]))
        steps.append(("check", [compiler, "check", str(dk)]))
        if run_prove:
            steps.append(("prove", [compiler, "prove", str(dk)]))
        for step_name, cmd in steps:
            r = run_step(cmd)
            results.append({
                "name": f"{dk.name}:{step_name}",
                "target": str(dk),
                "step": step_name,
                "status": "passed" if r["ok"] else "failed",
                "elapsed_ms": r["elapsed_ms"],
                "stderr": r["stderr"] if not r["ok"] else "",
            })
        if run_docs:
            for blk in extract_doctests(dk):
                results.append(run_doctest_block(compiler, blk))

    passed = sum(1 for r in results if r["status"] == "passed")
    failed = sum(1 for r in results if r["status"] == "failed")
    skipped = sum(1 for r in results if r["status"] == "skipped")
    return {
        "schema_version": "dekker.test/1.0",
        "compiler": compiler,
        "summary": {"total": len(results), "passed": passed, "failed": failed, "skipped": skipped},
        "results": results,
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="+", help="Package directories, dekker.toml files, or .dk files")
    parser.add_argument("--dekker0", help="Path to dekker0 binary")
    parser.add_argument("--no-fmt", action="store_true")
    parser.add_argument("--no-prove", action="store_true")
    parser.add_argument("--no-run", action="store_true")
    parser.add_argument("--no-doctest", action="store_true")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)

    compiler = find_compiler(args.dekker0)
    report = run_suite(
        compiler,
        args.paths,
        check_fmt=not args.no_fmt,
        run_prove=not args.no_prove,
        run_exec=not args.no_run,
        run_docs=not args.no_doctest,
    )
    if args.json:
        sys.stdout.write(json.dumps(report, indent=2) + "\n")
    else:
        for r in report["results"]:
            tag = "PASS" if r["status"] == "passed" else ("SKIP" if r["status"] == "skipped" else "FAIL")
            print(f"  [{tag}] {r['name']} ({r['elapsed_ms']:.1f} ms)")
            if r.get("stderr"):
                print(f"         {r['stderr']}")
        s = report["summary"]
        print(f"Summary: {s['passed']}/{s['total']} passed, {s['failed']} failed, {s['skipped']} skipped")
    return 0 if report["summary"]["failed"] == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
