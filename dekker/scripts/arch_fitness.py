#!/usr/bin/env python3
"""Zero-dependency architecture fitness gate for the Dekker compiler repository.

Enforces four deterministic structural invariants (exit 0 on pass, exit 1 on fail):
1. Rust workspace DAG (`compiler/Cargo.toml` & member `Cargo.toml`s): zero third-party
   dependencies, `unsafe_code = "forbid"`, and strictly acyclic layer order
   (`dekker-front` -> `dekker-dir` -> `{dekker-smt, dekker-c23}` -> `dekker-cli`).
2. `dekker1/dekker.toml` module DAG & capability boundary: every `using Dekker1.*`
   references only an earlier module in `modules = [...]`, and `[Capability(...)]` /
   `FsReadFile` / `FsWriteFile` / `FsWriteArena` / `CliArg*` / `Print*` appear only
   in `dekker1/src/main.dk` (outside comments and string literals).
3. Zero `HashMap` / `HashSet` usage in `compiler/crates/*/src/**/*.rs` (outside comments
   and string literals).
4. Zero tracked `*.tmp` files in `git ls-files`.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tomllib
from pathlib import Path

LAYER_RANK: dict[str, int] = {
    "dekker-front": 0,
    "dekker-dir": 1,
    "dekker-smt": 2,
    "dekker-c23": 2,
    "dekker-cli": 3,
    "dekker-fuzz-smoke": 4,
}

DEKKER1_FORBIDDEN_CAP_RE = re.compile(
    r"\[\s*Capability\s*\(|\b(?:FsReadFile|FsWriteFile|FsWriteArena|CliArg\w*|Print\w*)\b"
)
DEKKER1_NAMESPACE_RE = re.compile(r"^\s*namespace\s+([A-Za-z0-9_.]+)\s*;", re.MULTILINE)
DEKKER1_USING_RE = re.compile(r"^\s*using\s+(Dekker1\.[A-Za-z0-9_.]+)\s*;", re.MULTILINE)
RUST_HASH_COLLECTION_RE = re.compile(r"\b(?:HashMap|HashSet)\b")


def _load_toml(path: Path) -> dict:
    return tomllib.loads(path.read_text(encoding="utf-8"))


def strip_dekker_comments_and_strings(source: str) -> str:
    """Replaces `.dk` comments and string/char literals with spaces, preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        if ch in ('"', "'"):
            quote = ch
            out.append(" ")
            i += 1
            while i < n:
                cur = source[i]
                if cur == "\\" and i + 1 < n:
                    if source[i + 1] == "\n":
                        out.append("\n")
                    else:
                        out.append("  ")
                    i += 2
                elif cur == quote:
                    out.append(" ")
                    i += 1
                    break
                else:
                    out.append("\n" if cur == "\n" else " ")
                    i += 1
        elif ch == "/" and i + 1 < n and source[i + 1] == "/":
            i += 2
            while i < n and source[i] != "\n":
                i += 1
        elif ch == "/" and i + 1 < n and source[i + 1] == "*":
            out.append(" ")
            i += 2
            depth = 1
            while i < n and depth > 0:
                if source[i] == "/" and i + 1 < n and source[i + 1] == "*":
                    depth += 1
                    i += 2
                elif source[i] == "*" and i + 1 < n and source[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if source[i] == "\n":
                        out.append("\n")
                    i += 1
        else:
            out.append(ch)
            i += 1
    return "".join(out)


def _match_rust_raw_string_prefix(source: str, pos: int) -> tuple[int, int] | None:
    """If `source[pos:]` starts a Rust raw string (`r#"..."#`, `br#"..."#`, `cr#"..."#`),
    returns `(quote_pos, hash_count)`."""
    n = len(source)
    if pos > 0 and (source[pos - 1].isalnum() or source[pos - 1] == "_"):
        return None
    cur = pos
    if source[cur] in ("b", "c") and cur + 1 < n and source[cur + 1] == "r":
        cur += 2
    elif source[cur] == "r":
        cur += 1
    else:
        return None
    hashes = 0
    while cur < n and source[cur] == "#":
        hashes += 1
        cur += 1
    if cur < n and source[cur] == '"':
        return (cur, hashes)
    return None


def _try_skip_rust_char_literal(source: str, pos: int) -> int | None:
    """If `source[pos:]` is a Rust char literal (not a lifetime like `'a`), returns end index."""
    n = len(source)
    if pos + 2 >= n or source[pos] != "'":
        return None
    if source[pos + 1] == "\\":
        if pos + 3 >= n or source[pos + 2] == "\n":
            return None
        cur = pos + 3
        while cur < n and source[cur] != "\n":
            if source[cur] == "'":
                return cur + 1
            cur += 1
        return None
    if source[pos + 1] != "\n" and source[pos + 1] != "'" and source[pos + 2] == "'":
        return pos + 3
    return None


def strip_rust_comments_and_strings(source: str) -> str:
    """Replaces Rust comments and string/char literals with spaces, preserving newlines."""
    out: list[str] = []
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        if ch == "/" and i + 1 < n and source[i + 1] == "/":
            i += 2
            while i < n and source[i] != "\n":
                i += 1
            continue
        if ch == "/" and i + 1 < n and source[i + 1] == "*":
            out.append(" ")
            i += 2
            depth = 1
            while i < n and depth > 0:
                if source[i] == "/" and i + 1 < n and source[i + 1] == "*":
                    depth += 1
                    i += 2
                elif source[i] == "*" and i + 1 < n and source[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if source[i] == "\n":
                        out.append("\n")
                    i += 1
            continue

        raw_prefix = _match_rust_raw_string_prefix(source, i)
        if raw_prefix is not None:
            quote_pos, hashes = raw_prefix
            out.append(" ")
            i = quote_pos + 1
            closing = '"' + ("#" * hashes)
            while i < n:
                if source.startswith(closing, i):
                    i += len(closing)
                    break
                if source[i] == "\n":
                    out.append("\n")
                i += 1
            continue

        if (
            ch in ("b", "c")
            and i + 1 < n
            and source[i + 1] == '"'
            and (i == 0 or not (source[i - 1].isalnum() or source[i - 1] == "_"))
        ):
            i += 1
            ch = '"'

        if ch == '"':
            out.append(" ")
            i += 1
            while i < n:
                cur = source[i]
                if cur == "\\" and i + 1 < n:
                    if source[i + 1] == "\n":
                        out.append("\n")
                    i += 2
                elif cur == '"':
                    i += 1
                    break
                else:
                    if cur == "\n":
                        out.append("\n")
                    i += 1
            continue

        if ch == "'":
            char_end = _try_skip_rust_char_literal(source, i)
            if char_end is not None:
                out.append(" ")
                i = char_end
                continue

        out.append(ch)
        i += 1
    return "".join(out)


def _find_cycles(graph: dict[str, list[str]]) -> list[list[str]]:
    """Detects directed cycles deterministically using 3-color DFS."""
    color: dict[str, int] = {}
    stack: list[str] = []
    cycles: list[list[str]] = []

    def dfs(node: str) -> None:
        color[node] = 1
        stack.append(node)
        for dep in sorted(graph.get(node, [])):
            state = color.get(dep, 0)
            if state == 1:
                idx = stack.index(dep)
                cycles.append(stack[idx:] + [dep])
            elif state == 0 and dep in graph:
                dfs(dep)
        stack.pop()
        color[node] = 2

    for node in sorted(graph):
        if color.get(node, 0) == 0:
            dfs(node)
    return cycles


def check_rust_workspace(repo_root: Path) -> list[str]:
    """Check 1: Rust workspace zero-dep, unsafe_code=forbid, and acyclic layer DAG."""
    repo_root = repo_root.resolve()
    violations: list[str] = []
    compiler_dir = repo_root / "compiler"
    root_cargo = compiler_dir / "Cargo.toml"
    if not root_cargo.is_file():
        return [f"rust-workspace: missing {root_cargo.relative_to(repo_root).as_posix()}"]

    root_data = _load_toml(root_cargo)
    workspace = root_data.get("workspace", {})
    ws_unsafe = workspace.get("lints", {}).get("rust", {}).get("unsafe_code")
    if ws_unsafe != "forbid":
        violations.append(
            "rust-workspace: compiler/Cargo.toml must set [workspace.lints.rust] unsafe_code = \"forbid\""
        )

    members: list[str] = workspace.get("members", [])
    if not members:
        violations.append("rust-workspace: compiler/Cargo.toml declares no workspace members")
        return violations

    member_dirs: dict[Path, str] = {}
    member_manifests: dict[str, tuple[Path, dict]] = {}
    for rel_member in sorted(members):
        m_dir = (compiler_dir / rel_member).resolve()
        m_cargo = m_dir / "Cargo.toml"
        if not m_cargo.is_file():
            violations.append(f"rust-workspace: missing member Cargo.toml at compiler/{rel_member}/Cargo.toml")
            continue
        m_data = _load_toml(m_cargo)
        pkg_name = m_data.get("package", {}).get("name")
        if not pkg_name:
            violations.append(f"rust-workspace: member compiler/{rel_member}/Cargo.toml missing [package].name")
            continue
        member_dirs[m_dir] = pkg_name
        member_manifests[pkg_name] = (m_dir, m_data)

    # Check [workspace.dependencies] for any third-party crate declarations.
    for dep_name, dep_spec in sorted(workspace.get("dependencies", {}).items()):
        if not isinstance(dep_spec, dict) or "path" not in dep_spec or "git" in dep_spec or "registry" in dep_spec:
            violations.append(
                f"rust-workspace: third-party workspace dependency `{dep_name}` is forbidden in compiler/Cargo.toml"
            )
            continue
        resolved = (compiler_dir / dep_spec["path"]).resolve()
        if resolved not in member_dirs or member_dirs[resolved] != dep_name:
            violations.append(
                f"rust-workspace: workspace dependency `{dep_name}` path `{dep_spec['path']}` is not a workspace member"
            )

    dep_graph: dict[str, list[str]] = {name: [] for name in member_manifests}
    for crate_name, (m_dir, m_data) in sorted(member_manifests.items()):
        rel_cargo = (m_dir / "Cargo.toml").relative_to(repo_root).as_posix()

        # Verify `unsafe_code = "forbid"` is active on this member.
        lints = m_data.get("lints", {})
        inherits_ws_lints = lints.get("workspace") is True and ws_unsafe == "forbid"
        local_forbid = lints.get("rust", {}).get("unsafe_code") == "forbid"
        if not (inherits_ws_lints or local_forbid):
            violations.append(
                f"rust-workspace: {rel_cargo} ({crate_name}) must forbid unsafe_code via `[lints] workspace = true` or `[lints.rust] unsafe_code = \"forbid\"`"
            )

        for section in ("dependencies", "dev-dependencies", "build-dependencies"):
            deps = m_data.get(section, {})
            if not isinstance(deps, dict):
                continue
            for dep_name, dep_spec in sorted(deps.items()):
                if not isinstance(dep_spec, dict):
                    violations.append(
                        f"rust-workspace: {rel_cargo} [{section}] `{dep_name}` is a third-party dependency (zero external deps required)"
                    )
                    continue
                if "git" in dep_spec or "registry" in dep_spec or "version" in dep_spec:
                    violations.append(
                        f"rust-workspace: {rel_cargo} [{section}] `{dep_name}` declares external source/version (zero external deps required)"
                    )
                    continue
                if "path" not in dep_spec:
                    violations.append(
                        f"rust-workspace: {rel_cargo} [{section}] `{dep_name}` must use a local workspace `path`"
                    )
                    continue
                resolved = (m_dir / dep_spec["path"]).resolve()
                target_pkg = member_dirs.get(resolved)
                if target_pkg is None or target_pkg != dep_name:
                    violations.append(
                        f"rust-workspace: {rel_cargo} [{section}] `{dep_name}` path `{dep_spec['path']}` does not resolve to workspace member `{dep_name}`"
                    )
                    continue

                dep_graph[crate_name].append(dep_name)
                if crate_name in LAYER_RANK and dep_name in LAYER_RANK:
                    if LAYER_RANK[dep_name] >= LAYER_RANK[crate_name]:
                        violations.append(
                            f"rust-workspace: layer violation in {rel_cargo}: `{crate_name}` (rank {LAYER_RANK[crate_name]}) cannot depend on `{dep_name}` (rank {LAYER_RANK[dep_name]})"
                        )

    for cycle in _find_cycles(dep_graph):
        violations.append(f"rust-workspace: dependency cycle detected: {' -> '.join(cycle)}")

    return sorted(violations)


def check_dekker1_module_dag_and_caps(repo_root: Path) -> list[str]:
    """Check 2: `dekker1/dekker.toml` forward-only module DAG & `main.dk`-only capabilities."""
    repo_root = repo_root.resolve()
    violations: list[str] = []
    d1_dir = repo_root / "dekker1"
    manifest_path = d1_dir / "dekker.toml"
    if not manifest_path.is_file():
        return [f"dekker1: missing {manifest_path.relative_to(repo_root).as_posix()}"]

    manifest = _load_toml(manifest_path)
    pkg = manifest.get("package", {})
    modules: list[str] = pkg.get("modules", [])
    entry_rel: str = pkg.get("entry", "src/main.dk")
    entry_resolved = (d1_dir / entry_rel).resolve()

    if not modules:
        return ["dekker1: dekker1/dekker.toml declares no [package].modules"]

    ns_to_idx: dict[str, int] = {}
    parsed_modules: list[tuple[int, str, Path, str]] = []
    for idx, mod_rel in enumerate(modules):
        mod_path = (d1_dir / mod_rel).resolve()
        if not mod_path.is_file():
            violations.append(f"dekker1: missing module `{mod_rel}` listed in dekker1/dekker.toml")
            continue
        stripped = strip_dekker_comments_and_strings(mod_path.read_text(encoding="utf-8"))
        ns_matches = DEKKER1_NAMESPACE_RE.findall(stripped)
        if not ns_matches:
            violations.append(f"dekker1: module `{mod_rel}` is missing a `namespace ...;` declaration")
        else:
            ns = ns_matches[0]
            if ns in ns_to_idx:
                violations.append(f"dekker1: duplicate namespace `{ns}` in `{mod_rel}`")
            ns_to_idx[ns] = idx
        parsed_modules.append((idx, mod_rel, mod_path, stripped))

    # Enforce strict topological ordering: `using Dekker1.*` must target an earlier module.
    for idx, mod_rel, _mod_path, stripped in parsed_modules:
        for target_ns in DEKKER1_USING_RE.findall(stripped):
            if target_ns not in ns_to_idx:
                violations.append(
                    f"dekker1: `{mod_rel}` imports unknown module `{target_ns}` not in dekker1/dekker.toml"
                )
            elif ns_to_idx[target_ns] >= idx:
                violations.append(
                    f"dekker1: DAG order violation in `{mod_rel}` (index {idx}): `using {target_ns};` references non-earlier module at index {ns_to_idx[target_ns]}"
                )

    # Enforce capability / I/O boundary: only `dekker1/src/main.dk` (entry) may use capabilities or I/O builtins.
    src_dir = d1_dir / "src"
    dk_files = sorted(src_dir.rglob("*.dk")) if src_dir.is_dir() else []
    for dk_path in dk_files:
        if dk_path.resolve() == entry_resolved:
            continue
        rel_path = dk_path.relative_to(repo_root).as_posix()
        stripped = strip_dekker_comments_and_strings(dk_path.read_text(encoding="utf-8"))
        for line_no, line in enumerate(stripped.splitlines(), start=1):
            for match in DEKKER1_FORBIDDEN_CAP_RE.finditer(line):
                token = match.group(0).strip()
                violations.append(
                    f"dekker1-cap: {rel_path}:{line_no}: forbidden capability/I/O token `{token}` outside `{entry_rel}`"
                )

    return sorted(violations)


def check_no_rust_hash_collections(repo_root: Path) -> list[str]:
    """Check 3: Zero `HashMap` / `HashSet` usage in `compiler/crates/*/src/**/*.rs`."""
    repo_root = repo_root.resolve()
    violations: list[str] = []
    crates_dir = repo_root / "compiler" / "crates"
    if not crates_dir.is_dir():
        return ["rust-determinism: missing compiler/crates directory"]

    rs_files: list[Path] = []
    for crate_dir in sorted(crates_dir.iterdir()):
        src_dir = crate_dir / "src"
        if src_dir.is_dir():
            rs_files.extend(sorted(src_dir.rglob("*.rs")))

    for rs_path in rs_files:
        rel_path = rs_path.relative_to(repo_root).as_posix()
        stripped = strip_rust_comments_and_strings(rs_path.read_text(encoding="utf-8"))
        for line_no, line in enumerate(stripped.splitlines(), start=1):
            for match in RUST_HASH_COLLECTION_RE.finditer(line):
                violations.append(
                    f"rust-determinism: {rel_path}:{line_no}: forbidden `{match.group(0)}` (use BTreeMap/BTreeSet)"
                )

    return sorted(violations)


def check_no_tracked_tmp_files(
    repo_root: Path, tracked_files: list[str] | None = None
) -> list[str]:
    """Check 4: Zero tracked `*.tmp` files in `git ls-files`."""
    if tracked_files is None:
        proc = subprocess.run(
            ["git", "-c", "core.fsmonitor=false", "ls-files"],
            cwd=str(repo_root),
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            err = proc.stderr.strip() or f"exit code {proc.returncode}"
            return [f"git-hygiene: `git ls-files` failed: {err}"]
        files = [line.strip() for line in proc.stdout.splitlines() if line.strip()]
    else:
        files = list(tracked_files)

    violations = [
        f"git-hygiene: tracked temporary file `{path}` must not be committed"
        for path in sorted(files)
        if path.lower().endswith(".tmp")
    ]
    return violations


def run_all_checks(
    repo_root: Path, tracked_files: list[str] | None = None
) -> list[str]:
    """Runs all four architecture fitness checks and returns deterministic violations."""
    violations: list[str] = []
    violations.extend(check_rust_workspace(repo_root))
    violations.extend(check_dekker1_module_dag_and_caps(repo_root))
    violations.extend(check_no_rust_hash_collections(repo_root))
    violations.extend(check_no_tracked_tmp_files(repo_root, tracked_files=tracked_files))
    return violations


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Deterministic zero-dependency architecture fitness gate for Dekker."
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="Repository root directory (defaults to parent of scripts/).",
    )
    args = parser.parse_args(argv)
    violations = run_all_checks(args.root.resolve())
    if violations:
        print(f"[FAIL] Architecture fitness gate found {len(violations)} violation(s):", file=sys.stderr)
        for item in violations:
            print(f"  - {item}", file=sys.stderr)
        return 1
    print("[PASS] Architecture fitness gate passed (4/4 checks).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
