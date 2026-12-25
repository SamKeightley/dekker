#!/usr/bin/env python3
"""Run the shared Stage 0/Stage 1 differential corpus.

Run from any directory with Python 3, Cargo, and clang or gcc. The corpus uses
JSON string escapes in EXPECT_STDOUT and per-fixture exact XFAIL signatures.
Stage 1 has no release-mode flag; its prover result is compared as-is and does
not establish release-mode parity. Tier 1 is run on Linux/Windows x86-64 only.
Budget probes report binary size; instruction counts and limits are not yet
enforced. Use --dekker0/--dekker1 to reuse existing compiler executables.
"""

import argparse
import collections
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
CORPUS = ROOT / "tests" / "conformance"
CATEGORIES = ("pass", "compile_fail", "prove_pass", "prove_fail", "run_output", "budgets")
CODE = re.compile(r"\bDK-[ET]\d{3}\b")


def command(args, cwd=ROOT):
    try:
        return subprocess.run(
            [str(x) for x in args], cwd=cwd, capture_output=True, text=True,
            encoding="utf-8", errors="replace", timeout=300,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise RuntimeError(f"could not run {args[0]}: {exc}") from exc


def require(args):
    result = command(args)
    if result.returncode:
        raise RuntimeError(f"command failed: {' '.join(map(str, args))}\n{result.stdout}{result.stderr}")
    return result


def metadata(path):
    values = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"// (EXPECT_ERROR|EXPECT_EXIT|EXPECT_STDOUT|TIER1_X64)(?:: ?(.*))?", line)
        if match:
            key, value = match.groups()
            if key in values:
                raise ValueError(f"{path}: duplicate {key}")
            values[key] = value
    category = path.parent.name
    if category == "compile_fail" and not re.fullmatch(r"DK-[ET]\d{3}", values.get("EXPECT_ERROR") or ""):
        raise ValueError(f"{path}: missing or invalid EXPECT_ERROR")
    if category == "run_output" and (values.get("EXPECT_EXIT") is None or values.get("EXPECT_STDOUT") is None):
        raise ValueError(f"{path}: missing output expectations")
    if category == "run_output":
        int(values["EXPECT_EXIT"])
        json.loads('"' + values["EXPECT_STDOUT"] + '"')
    return values


def expectation(result, category, meta):
    output = result.stdout + result.stderr
    if result.returncode < 0:
        return f"terminated by signal {-result.returncode}"
    if category == "compile_fail":
        codes = set(CODE.findall(output))
        if result.returncode and meta["EXPECT_ERROR"] in codes:
            return None
        detail = "; ".join(line for line in output.splitlines() if re.match(
            r"^(?:\[ERROR\]|Parse errors:|DIR errors:|Naming errors:|Capability errors:|Duplicate column errors:)", line))
        return (f"expected {meta['EXPECT_ERROR']}, exit={result.returncode}, "
                f"codes={','.join(sorted(codes)) or 'none'}" + (f", {detail}" if detail else ""))
    if category == "prove_fail":
        if result.returncode and re.search(r"\b(FAILED|UNIMPLEMENTED|FAIL)\b", output):
            return None
        detail = "; ".join(line for line in output.splitlines() if re.match(
            r"^(?:Underflow checks:|Overflow checks:|Claims checked:|Obligations proven:|Obligations failed:|\[PASS\] VERIFIED)", line))
        return f"expected failed proof, exit={result.returncode}" + (f", {detail}" if detail else "")
    if category == "prove_pass":
        if result.returncode == 0 and re.search(r"\bVERIFIED\b", output):
            return None
        return f"expected VERIFIED, exit={result.returncode}"
    if result.returncode:
        return f"command failed, exit={result.returncode}"
    return None


def execute(stage, category, fixture, meta, compiler, cc, work, native=None):
    stem = work / (stage + "_" + fixture.stem)
    if category == "compile_fail":
        result = command([compiler, "check", fixture])
        return expectation(result, category, meta)
    if category == "pass":
        cfile = stem.with_suffix(".c")
        args = [compiler, "build", fixture]
        args += ["-o", cfile] if stage == "dekker0" else [cfile]
        result = command(args)
        if result.returncode:
            return f"C generation failed, exit={result.returncode}"
        result = command([cc, "-std=c11", "-I", ROOT / "poc", "-fsyntax-only", cfile])
        if result.returncode:
            return f"C compilation failed, exit={result.returncode}"
        return None
    if category in ("prove_pass", "prove_fail"):
        # Stage 1 has no release-mode option; compare its actual proof outcome.
        args = [compiler, "prove", fixture]
        if stage == "dekker0":
            args += ["--mode=release", "--solver=builtin"]
        result = command(args)
        return expectation(result, category, meta)
    executable = stem.with_suffix(".exe" if os.name == "nt" else ".bin")
    if native:
        result = command([compiler, native, fixture, executable])
        if result.returncode:
            return f"native build failed, exit={result.returncode}"
        if os.name != "nt":
            executable.chmod(0o755)
    else:
        cfile = stem.with_suffix(".c")
        args = [compiler, "build", fixture]
        args += ["-o", cfile] if stage == "dekker0" else [cfile]
        result = command(args)
        if result.returncode:
            return f"C generation failed, exit={result.returncode}"
        result = command([cc, "-std=c11", "-O2", "-I", ROOT / "poc", cfile, "-o", executable])
        if result.returncode:
            return f"C compilation failed, exit={result.returncode}"
    result = command([executable])
    if category == "budgets":
        if result.returncode:
            return f"probe failed, exit={result.returncode}"
        print(f"  B8 {stage}/{fixture.name}: {executable.stat().st_size} bytes (baseline, not a budget assertion)")
        return None
    expected_stdout = json.loads('"' + meta["EXPECT_STDOUT"] + '"')
    if result.returncode != int(meta["EXPECT_EXIT"]) or result.stdout.replace("\r\n", "\n") != expected_stdout:
        return f"output mismatch: exit={result.returncode}, stdout={result.stdout!r}, stderr={result.stderr!r}"
    return None


def load_xfails():
    entries = {}
    for number, line in enumerate((CORPUS / "xfail_dekker1.txt").read_text(encoding="utf-8").splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        parts = line.split(" | ", 2)
        if len(parts) != 3 or not all(parts) or (parts[0], parts[1]) in entries:
            raise ValueError(f"invalid xfail line {number}")
        entries[parts[0], parts[1]] = parts[2]
    return entries


def classify(failure, expected):
    if expected is None:
        return "FAIL" if failure else "PASS"
    if failure is None:
        return "XPASS"
    return "XFAIL" if failure == expected else "FAIL"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dekker0", type=Path)
    parser.add_argument("--dekker1", type=Path)
    parser.add_argument("--cc", default=os.environ.get("CC") or shutil.which("clang") or shutil.which("gcc"))
    args = parser.parse_args()
    if not args.cc:
        raise RuntimeError("clang or gcc is required (or specify --cc)")
    suffix = ".exe" if os.name == "nt" else ""
    with tempfile.TemporaryDirectory(prefix="dekker-conformance-") as tmp:
        work = Path(tmp)
        if args.dekker0:
            dekker0 = args.dekker0.resolve()
        else:
            build = require(["cargo", "build", "--manifest-path", ROOT / "compiler" / "Cargo.toml",
                             "--bin", "dekker0", "--message-format=json"])
            artifacts = (json.loads(line) for line in build.stdout.splitlines())
            executables = [item["executable"] for item in artifacts
                           if item.get("reason") == "compiler-artifact"
                           and item.get("target", {}).get("name") == "dekker0"
                           and item.get("executable")]
            if not executables:
                raise RuntimeError("cargo did not report the dekker0 executable")
            dekker0 = Path(executables[-1])
        if args.dekker1:
            dekker1 = args.dekker1.resolve()
        else:
            cfile = work / "dekker1.c"
            dekker1 = work / ("dekker1" + suffix)
            require([dekker0, "build", ROOT / "dekker1" / "dekker.toml", "-o", cfile])
            require([args.cc, "-std=c11", "-O2", "-I", ROOT / "poc", cfile, "-o", dekker1])
        xfails = load_xfails()
        seen = set()
        counts = collections.Counter()
        stage_counts = collections.defaultdict(collections.Counter)
        native = None
        if platform.machine().lower() in ("x86_64", "amd64"):
            native = {"Linux": "build-elf", "Windows": "build-pe"}.get(platform.system())
        for category in CATEGORIES:
            fixtures = sorted((CORPUS / category).glob("*.dk"))
            if not fixtures:
                raise ValueError(f"empty corpus category: {category}")
            for fixture in fixtures:
                meta = metadata(fixture)
                stages = [("dekker0", dekker0, None), ("dekker1", dekker1, None)]
                if "TIER1_X64" in meta:
                    if not native:
                        print(f"SKIP  tier1   {fixture.relative_to(CORPUS).as_posix()}: unsupported host")
                        counts["SKIP"] += 1
                        stage_counts["tier1"]["SKIP"] += 1
                    else:
                        stages.append(("tier1", dekker1, native))
                for stage, compiler, native_cmd in stages:
                    key = (stage, fixture.relative_to(CORPUS).as_posix())
                    failure = execute(stage, category, fixture, meta, compiler, args.cc, work, native_cmd)
                    expected = xfails.get(key)
                    if expected is not None:
                        seen.add(key)
                    status = classify(failure, expected)
                    counts[status] += 1
                    stage_counts[stage][status] += 1
                    if status != "PASS":
                        print(f"{status:5} {stage:7} {key[1]}: {failure or 'gap closed'}" +
                              (f" (expected: {expected})" if status == "FAIL" and expected else ""))
        for key in sorted(set(xfails) - seen):
            print(f"FAIL  stale xfail: {' '.join(key)}")
            counts["FAIL"] += 1
        columns = ("PASS", "XFAIL", "XPASS", "FAIL", "SKIP")
        print("\nStage     " + " ".join(f"{k:>6}" for k in columns))
        for stage in ("dekker0", "dekker1", "tier1"):
            print(f"{stage:9} " + " ".join(f"{stage_counts[stage][k]:6}" for k in columns))
        print(f"{'total':9} " + " ".join(f"{counts[k]:6}" for k in columns))
        return 1 if counts["FAIL"] or counts["XPASS"] else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, ValueError, OSError) as exc:
        print(f"conformance: {exc}", file=sys.stderr)
        sys.exit(1)
