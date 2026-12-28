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
BINCHKN = CORPUS / "binchkn"
CATEGORIES = ("pass", "compile_fail", "prove_pass", "prove_fail", "run_output", "budgets")
CODE = re.compile(r"\bDK-[ET]\d{3}\b")
BINCHKN_POS_ROW = re.compile(r"^\|\s*`(positive/[^`]+\.bck)`\s*\|")
BINCHKN_NEG_ROW = re.compile(r"^\|\s*`(negative/[^`]+\.bck)`\s*\|\s*`(E_[A-Z0-9_]+)`\s*\|")
BCK_MAIN_RE = re.compile(r"(?m)^\s*(?:pub\s+)?fn\s+(?:main|Main)\s*(?:\[|\()")
BCK_VERIFY_RE = re.compile(r'(?m)^\s*verify\s+(?:[A-Za-z_][A-Za-z0-9_]*|"[^"]*")\s*\{?')
BCK_MODULE_RE = re.compile(r"(?m)^\s*module\s+[A-Za-z_]")
BCK_SCRIPT_PROFILE_RE = re.compile(r"@profile\s*\(\s*script\s*\)")

# Canonical Freeze 0.2 `E_*` -> `DK-E*` alias map (mirrors `dekker_front::diag::BCK_DIAG_ALIASES`).
BCK_CODE_TO_DK = {
    "E_PARSE": "DK-E100",
    "E_MIXED_BOOL": "DK-E145",
    "E_BARE_EQ": "DK-E150",
    "E_SEMICOLON": "DK-E151",
    "E_ANGLE_GENERIC": "DK-E152",
    "E_CHAINED_CMP": "DK-E153",
    "E_PREFIX_TYPE": "DK-E154",
    "E_MUST_ELSE": "DK-E155",
    "E_UNKNOWN_ATTR": "DK-E156",
    "E_SHADOW": "DK-E157",
    "E_IMPORT_CYCLE": "DK-E231",
    "E_NAME": "DK-E302",
    "E_TYPE": "DK-E303",
    "E_IMMUTABLE": "DK-E306",
    "E_REF_ESCAPE": "DK-E311",
    "E_UNIT_MISMATCH": "DK-E312",
    "E_PRIVATE": "DK-E313",
    "E_USE_AFTER_MOVE": "DK-E315",
    "E_TYPESTATE": "DK-E317",
    "E_NONEXHAUSTIVE": "DK-E320",
    "E_LINK_FORGE": "DK-E328",
    "E_CYCLE_SCHEMA": "DK-E329",
    "E_BRAND": "DK-E330",
    "E_STALE_LINK": "DK-E331",
    "E_EXPORT_MISSING": "DK-E332",
    "E_OPAQUE_FIELD": "DK-E333",
    "E_HOLE": "DK-E334",
    "E_UNUSED_RESULT": "DK-E335",
    "E_UNUSED_VALUE": "DK-E336",
    "E_ERROR_MISMATCH": "DK-E337",
    "E_PROFILE": "DK-E338",
    "E_ISR_ALLOC": "DK-E339",
    "E_ISR_STACK": "DK-E340",
    "E_SCRATCH_BUDGET": "DK-E341",
    "E_MUT_ALIAS": "DK-E502",
    "E_MISSING_CAP": "DK-E708",
    "E_AMBIENT_IO": "DK-E715",
    "E_SECRET_BRANCH": "DK-E920",
    "E_SECRET_INDEX": "DK-E921",
    "E_SECRET_LEAK": "DK-E922",
}
DK_CODE_TO_BCK = {dk: bck for bck, dk in BCK_CODE_TO_DK.items()}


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


def cc_kind(cc):
    return "msvc" if Path(str(cc)).stem.lower() == "cl" else "gnu"


def default_c_compiler():
    env_cc = os.environ.get("CC")
    if env_cc and env_cc.strip():
        return env_cc.strip()
    for name in ("clang", "gcc", "cl"):
        found = shutil.which(name)
        if found:
            return found
    if os.name == "nt":
        for candidate in (
            r"C:\Program Files\LLVM\bin\clang.exe",
            r"C:\Program Files (x86)\LLVM\bin\clang.exe",
            r"C:\msys64\ucrt64\bin\gcc.exe",
            r"C:\msys64\mingw64\bin\gcc.exe",
        ):
            if Path(candidate).is_file():
                return candidate
    return None


def is_msvc_compiler(cc):
    return cc_kind(cc) == "msvc"


def first_detail(result):
    text = (result.stderr or result.stdout or "").strip()
    if not text:
        return ""
    first = text.splitlines()[0].strip()
    return f" ({first})" if first else ""


def _strip_bck_comments(source):
    out = []
    i = 0
    n = len(source)
    if source.startswith("#!"):
        nl = source.find("\n")
        i = n if nl == -1 else nl
    block_depth = 0
    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""
        if block_depth > 0:
            if ch == "/" and nxt == "*":
                block_depth += 1
                i += 2
            elif ch == "*" and nxt == "/":
                block_depth -= 1
                i += 2
            else:
                if ch == "\n":
                    out.append("\n")
                i += 1
            continue
        if ch == "/" and nxt == "*":
            block_depth = 1
            i += 2
            continue
        if ch == "/" and nxt == "/":
            nl = source.find("\n", i + 2)
            if nl == -1:
                break
            out.append("\n")
            i = nl + 1
            continue
        if ch == '"':
            out.append('"')
            i += 1
            while i < n:
                c = source[i]
                if c == "\\" and i + 1 < n:
                    out.append("  ")
                    i += 2
                    continue
                out.append(c)
                i += 1
                if c == '"':
                    break
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def is_runnable_bck_source(source):
    cleaned = _strip_bck_comments(source)
    if BCK_MAIN_RE.search(cleaned) or BCK_VERIFY_RE.search(cleaned):
        return True
    if BCK_SCRIPT_PROFILE_RE.search(cleaned) and not BCK_MODULE_RE.search(cleaned):
        stripped_without_profile = BCK_SCRIPT_PROFILE_RE.sub("", cleaned).strip()
        if stripped_without_profile:
            return True
    return False


def discover_binchkn_cases(binchkn_dir=BINCHKN):
    binchkn_dir = Path(binchkn_dir)
    index_path = binchkn_dir / "INDEX.md"
    if not index_path.is_file():
        raise ValueError(f"missing Binchkn corpus index: {index_path}")
    indexed_pos = set()
    indexed_neg = {}
    for line_no, line in enumerate(index_path.read_text(encoding="utf-8").splitlines(), 1):
        neg_match = BINCHKN_NEG_ROW.match(line)
        if neg_match:
            rel_path, bck_code = neg_match.groups()
            if rel_path in indexed_neg:
                raise ValueError(f"{index_path}:{line_no}: duplicate negative entry {rel_path}")
            indexed_neg[rel_path] = bck_code
            continue
        pos_match = BINCHKN_POS_ROW.match(line)
        if pos_match:
            rel_path = pos_match.group(1)
            if rel_path in indexed_pos:
                raise ValueError(f"{index_path}:{line_no}: duplicate positive entry {rel_path}")
            indexed_pos.add(rel_path)

    rosetta_files = sorted((binchkn_dir / "rosetta").glob("*.bck"))
    positive_files = sorted((binchkn_dir / "positive").glob("*.bck"))
    negative_files = sorted((binchkn_dir / "negative").glob("*.bck"))
    if not rosetta_files or not positive_files or not negative_files:
        raise ValueError(f"incomplete Binchkn conformance corpus under {binchkn_dir}")

    disk_pos = {p.relative_to(binchkn_dir).as_posix() for p in positive_files}
    if disk_pos != indexed_pos:
        raise ValueError(
            f"{index_path}: positive/*.bck mismatch between INDEX.md and disk: "
            f"only_in_index={sorted(indexed_pos - disk_pos)}, only_on_disk={sorted(disk_pos - indexed_pos)}"
        )

    disk_neg = {p.relative_to(binchkn_dir).as_posix() for p in negative_files}
    if disk_neg != set(indexed_neg):
        raise ValueError(
            f"{index_path}: negative/*.bck mismatch between INDEX.md and disk: "
            f"only_in_index={sorted(set(indexed_neg) - disk_neg)}, only_on_disk={sorted(disk_neg - set(indexed_neg))}"
        )

    neg_pairs = [
        (p, indexed_neg[p.relative_to(binchkn_dir).as_posix()])
        for p in negative_files
    ]
    return rosetta_files + positive_files, neg_pairs


load_binchkn_suite = discover_binchkn_cases


def binchkn_cc_command(cc, cfile, work, slug, runnable):
    kind = cc_kind(cc)
    if runnable:
        exe_ext = ".exe" if os.name == "nt" else ".bin"
        target = work / f"binchkn_{slug}{exe_ext}"
        if kind == "msvc":
            objfile = work / f"binchkn_{slug}.obj"
            args = [
                cc, "/nologo", "/std:c11", "/O2", "/W4", "/WX",
                f"/I{ROOT / 'poc'}", cfile, f"/Fo:{objfile}", f"/Fe:{target}",
            ]
        else:
            args = [
                cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                "-I", ROOT / "poc", cfile, "-o", target,
            ]
            if os.name != "nt":
                args.extend(["-lm", "-lpthread"])
        return args, target

    if kind == "msvc":
        objfile = work / f"binchkn_{slug}.obj"
        args = [
            cc, "/nologo", "/std:c11", "/O2", "/W4", "/WX", "/c",
            f"/I{ROOT / 'poc'}", cfile, f"/Fo:{objfile}",
        ]
        return args, objfile

    objfile = work / f"binchkn_{slug}.o"
    args = [
        cc, "-std=c11", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
        "-I", ROOT / "poc", "-c", cfile, "-o", objfile,
    ]
    return args, objfile


def execute_binchkn_positive(fixture, dekker0, cc, work, binchkn_dir=BINCHKN):
    check_res = command([dekker0, "check", fixture])
    if check_res.returncode < 0:
        return f"check terminated by signal {-check_res.returncode}"
    if check_res.returncode != 0:
        return f"check failed, exit={check_res.returncode}{first_detail(check_res)}"

    slug = fixture.relative_to(binchkn_dir).with_suffix("").as_posix().replace("/", "__")
    cfile = work / f"binchkn_{slug}.c"
    build_res = command([dekker0, "build", fixture, "-o", cfile])
    if build_res.returncode < 0:
        return f"build terminated by signal {-build_res.returncode}"
    if build_res.returncode != 0:
        return f"C generation failed, exit={build_res.returncode}{first_detail(build_res)}"

    source = fixture.read_text(encoding="utf-8")
    runnable = is_runnable_bck_source(source)
    cc_args, artifact = binchkn_cc_command(cc, cfile, work, slug, runnable)
    cc_res = command(cc_args)
    if cc_res.returncode != 0:
        return f"C compilation failed, exit={cc_res.returncode}{first_detail(cc_res)}"

    if runnable:
        if os.name != "nt" and artifact.is_file():
            artifact.chmod(0o755)
        run_res = command([artifact], cwd=work)
        if run_res.returncode < 0:
            return f"binary terminated by signal {-run_res.returncode}"
        if run_res.returncode != 0:
            return f"binary execution failed, exit={run_res.returncode}{first_detail(run_res)}"
    return None


def matches_binchkn_diagnostic(item, expected_code):
    dk_code = item.get("code") if isinstance(item.get("code"), str) else None
    bck_code = item.get("bck_code") if isinstance(item.get("bck_code"), str) else None
    if expected_code.startswith("E_"):
        expected_dk = BCK_CODE_TO_DK.get(expected_code)
        if bck_code is not None:
            if bck_code != expected_code:
                return False
            if expected_dk is not None and dk_code is not None and dk_code != expected_dk:
                return False
            return True
        return expected_dk is not None and dk_code == expected_dk
    expected_bck = DK_CODE_TO_BCK.get(expected_code)
    if dk_code != expected_code:
        return False
    if expected_bck is not None and bck_code is not None and bck_code != expected_bck:
        return False
    return True


def check_binchkn_negative_result(result, expected_bck_code):
    if result.returncode < 0:
        return f"terminated by signal {-result.returncode}"
    if result.returncode == 0:
        return f"expected {expected_bck_code}, exit=0"
    raw_lines = [ln for ln in result.stdout.splitlines() if ln.strip()]
    if not raw_lines:
        return (
            f"expected {expected_bck_code}, exit={result.returncode}, "
            f"empty --agent-diag stdout{first_detail(result)}"
        )
    seen_codes = []
    matched = False
    for ln in raw_lines:
        try:
            item = json.loads(ln)
        except json.JSONDecodeError as exc:
            return f"invalid --agent-diag JSONL: {exc}"
        if not isinstance(item, dict):
            return "invalid --agent-diag JSONL: line is not an object"
        bck = item.get("bck_code")
        dk = item.get("code")
        if isinstance(bck, str) and bck:
            seen_codes.append(bck)
        elif isinstance(dk, str) and dk:
            seen_codes.append(dk)
        if matches_binchkn_diagnostic(item, expected_bck_code):
            matched = True
    if matched:
        return None
    found = ",".join(sorted(set(seen_codes))) or "none"
    return f"expected {expected_bck_code}, exit={result.returncode}, bck_codes={found}"


def execute_binchkn_negative(fixture, expected_bck_code, dekker0):
    result = command([dekker0, "check", "--agent-diag", fixture])
    return check_binchkn_negative_result(result, expected_bck_code)


def run_binchkn_stage(dekker0, cc, work, counts, stage_counts):
    pos_fixtures, neg_fixtures = discover_binchkn_cases()
    for fixture in pos_fixtures:
        rel = fixture.relative_to(CORPUS).as_posix()
        failure = execute_binchkn_positive(fixture, dekker0, cc, work)
        status = "FAIL" if failure else "PASS"
        counts[status] += 1
        stage_counts["binchkn"][status] += 1
        if status != "PASS":
            print(f"{status:5} {'binchkn':7} {rel}: {failure}")
    for fixture, expected_code in neg_fixtures:
        rel = fixture.relative_to(CORPUS).as_posix()
        failure = execute_binchkn_negative(fixture, expected_code, dekker0)
        status = "FAIL" if failure else "PASS"
        counts[status] += 1
        stage_counts["binchkn"][status] += 1
        if status != "PASS":
            print(f"{status:5} {'binchkn':7} {rel}: {failure}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dekker0", type=Path)
    parser.add_argument("--dekker1", type=Path)
    parser.add_argument("--cc", default=default_c_compiler())
    parser.add_argument("--only-binchkn", action="store_true", help="Run only the 33-file Binchkn Stage 0 suite")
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
        counts = collections.Counter()
        stage_counts = collections.defaultdict(collections.Counter)
        if not args.only_binchkn:
            if args.dekker1:
                dekker1 = args.dekker1.resolve()
            else:
                cfile = work / "dekker1.c"
                dekker1 = work / ("dekker1" + suffix)
                require([dekker0, "build", ROOT / "dekker1" / "dekker.toml", "-o", cfile])
                require([args.cc, "-std=c11", "-O2", "-I", ROOT / "poc", cfile, "-o", dekker1])
            xfails = load_xfails()
            seen = set()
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
        run_binchkn_stage(dekker0, args.cc, work, counts, stage_counts)
        columns = ("PASS", "XFAIL", "XPASS", "FAIL", "SKIP")
        print("\nStage     " + " ".join(f"{k:>6}" for k in columns))
        shown_stages = ("binchkn",) if args.only_binchkn else ("dekker0", "dekker1", "tier1", "binchkn")
        for stage in shown_stages:
            print(f"{stage:9} " + " ".join(f"{stage_counts[stage][k]:6}" for k in columns))
        print(f"{'total':9} " + " ".join(f"{counts[k]:6}" for k in columns))
        return 1 if counts["FAIL"] or counts["XPASS"] else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (RuntimeError, ValueError, OSError) as exc:
        print(f"conformance: {exc}", file=sys.stderr)
        sys.exit(1)
