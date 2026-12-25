#!/usr/bin/env python3
"""Zero-dependency Dekker supply-chain tool (P6.5 / P8.3c):
  - `lock`: generate or verify deterministic `dekker.lock` (SHA-256 + capability ceilings)
  - `attest`: emit SLSA v1.0 / in-toto v1 JSON provenance bundle from `dekker.proofs.json`
  - `registry-index`: build & audit a capability/proof-verified package registry index (S3)
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import sys


FORBIDDEN_BUILD_KEYS = ("build",)
FORBIDDEN_SECTIONS = ("build-dependencies",)


def strip_toml_comment(line: str) -> str:
    in_str = False
    esc = False
    for i, ch in enumerate(line):
        if in_str:
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
        elif ch == '"':
            in_str = True
        elif ch == "#":
            return line[:i]
    return line


def split_top_level(text: str, sep: str = ","):
    parts = []
    buf = []
    in_str = False
    esc = False
    b_depth = 0
    c_depth = 0
    for ch in text:
        if in_str:
            buf.append(ch)
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
            buf.append(ch)
        elif ch == "[":
            b_depth += 1
            buf.append(ch)
        elif ch == "]":
            b_depth = max(0, b_depth - 1)
            buf.append(ch)
        elif ch == "{":
            c_depth += 1
            buf.append(ch)
        elif ch == "}":
            c_depth = max(0, c_depth - 1)
            buf.append(ch)
        elif ch == sep and b_depth == 0 and c_depth == 0:
            item = "".join(buf).strip()
            if item:
                parts.append(item)
            buf = []
        else:
            buf.append(ch)
    tail = "".join(buf).strip()
    if tail:
        parts.append(tail)
    return parts


def unquote(val: str) -> str:
    val = val.strip()
    if len(val) >= 2 and val[0] == '"' and val[-1] == '"':
        return val[1:-1]
    return val


def parse_array(val: str):
    inner = val.strip()
    if inner.startswith("[") and inner.endswith("]"):
        inner = inner[1:-1].strip()
    if not inner:
        return []
    return [unquote(x) for x in split_top_level(inner, ",") if unquote(x)]


def parse_inline_table(val: str):
    inner = val.strip()
    if not (inner.startswith("{") and inner.endswith("}")):
        raise ValueError(f"Expected inline table, got: {val}")
    out = {}
    for entry in split_top_level(inner[1:-1], ","):
        if "=" not in entry:
            raise ValueError(f"Malformed inline table entry: {entry}")
        k, v = entry.split("=", 1)
        k = unquote(k.strip())
        v = v.strip()
        if v.startswith("["):
            out[k] = parse_array(v)
        elif v in ("true", "false"):
            out[k] = v == "true"
        else:
            out[k] = unquote(v)
    return out


def parse_dekker_toml(path: Path) -> dict:
    raw = path.read_text(encoding="utf-8")
    data = {
        "package": {"name": "", "version": "0.0.0", "edition": "2027", "modules": [], "entry": None},
        "policy": {
            "deterministic": False,
            "constant_time": False,
            "no_dynamic_growth": False,
            "max_stack_bytes": None,
            "forbid_capabilities": [],
        },
        "dependencies": {},
        "violations": [],
    }
    section = ""
    for line_no, raw_line in enumerate(raw.splitlines(), 1):
        line = strip_toml_comment(raw_line).strip()
        if not line:
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            if section in FORBIDDEN_SECTIONS:
                data["violations"].append(f"DK-E712: forbidden section `[{section}]` at line {line_no}")
            continue
        if "=" not in line:
            data["violations"].append(f"DK-E711: malformed line {line_no}: {line}")
            continue
        k, v = line.split("=", 1)
        key = unquote(k.strip())
        val = v.strip()
        if section == "package":
            if key in FORBIDDEN_BUILD_KEYS:
                data["violations"].append(f"DK-E712: forbidden build script key `{key}` at line {line_no}")
            elif key == "modules":
                data["package"]["modules"] = parse_array(val)
            elif key in ("name", "version", "edition", "environment", "entry"):
                data["package"][key] = unquote(val)
        elif section == "policy":
            if key in ("deterministic", "constant_time", "no_dynamic_growth"):
                data["policy"][key] = val == "true"
            elif key == "max_stack_bytes":
                data["policy"]["max_stack_bytes"] = int(val.replace("_", ""))
            elif key == "forbid_capabilities":
                data["policy"]["forbid_capabilities"] = sorted(
                    c.removeprefix("Capability.") for c in parse_array(val)
                )
        elif section == "dependencies":
            data["dependencies"][key] = parse_inline_table(val)
    if not data["package"]["name"]:
        data["violations"].append("DK-E710: missing `[package] name`")
    return data


def scan_declared_capabilities(dk_text: str):
    caps = set()
    for match in re.finditer(r"\[\s*Capability\s*\(([^)]*)\)\s*\]", dk_text):
        for item in match.group(1).split(","):
            clean = item.strip().removeprefix("Capability.")
            if clean:
                caps.add(clean)
    return sorted(caps)


def hash_package_dir(manifest_path: Path, manifest: dict):
    root = manifest_path.parent
    h = hashlib.sha256()
    raw_manifest = manifest_path.read_bytes().replace(b"\r\n", b"\n")
    h.update(b"manifest\0")
    h.update(raw_manifest)
    modules = list(manifest["package"]["modules"])
    entry = manifest["package"].get("entry")
    if entry and entry not in modules:
        modules.append(entry)
    declared_caps = set()
    for rel in sorted(modules):
        mod_path = root / rel
        if not mod_path.is_file():
            raise FileNotFoundError(f"Missing module `{rel}` referenced by `{manifest_path}`")
        content = mod_path.read_bytes().replace(b"\r\n", b"\n")
        h.update(b"\0module:" + rel.encode("utf-8") + b"\0")
        h.update(content)
        declared_caps.update(scan_declared_capabilities(content.decode("utf-8", errors="replace")))
    return h.hexdigest(), sorted(modules), sorted(declared_caps)


def build_lock_graph(root_manifest: Path) -> dict:
    root_manifest = root_manifest.resolve()
    visited = {}
    errors = []

    def walk(manifest_path: Path, dep_constraint=None):
        m = parse_dekker_toml(manifest_path)
        if m["violations"]:
            errors.extend(f"{manifest_path.name}: {v}" for v in m["violations"])
        digest, modules, caps = hash_package_dir(manifest_path, m)
        pkg_name = m["package"]["name"]
        if dep_constraint is not None:
            allowed = set(c.removeprefix("Capability.") for c in dep_constraint.get("allow", []))
            for cap in caps:
                if cap not in allowed:
                    errors.append(
                        f"DK-E702: dependency `{pkg_name}` declares Capability.{cap}, outside allow={sorted(allowed)}"
                    )
            for req in dep_constraint.get("require", []):
                key_map = {
                    "Deterministic": "deterministic",
                    "NoDynamicGrowth": "no_dynamic_growth",
                    "ConstantTime": "constant_time",
                }
                pkey = key_map.get(req)
                if pkey and not m["policy"].get(pkey, False):
                    errors.append(f"DK-E704: dependency `{pkg_name}` lacks required policy `{req}`")

        entry = {
            "name": pkg_name,
            "version": m["package"]["version"],
            "edition": m["package"]["edition"],
            "sha256": digest,
            "modules": modules,
            "capabilities": caps,
            "policy": m["policy"],
            "dependencies": sorted(m["dependencies"].keys()),
        }
        if pkg_name in visited and visited[pkg_name]["sha256"] != digest:
            errors.append(f"DK-E705: conflicting digests for package `{pkg_name}`")
        visited[pkg_name] = entry

        for dep_name in sorted(m["dependencies"].keys()):
            spec = m["dependencies"][dep_name]
            rel = spec.get("path")
            if not rel:
                continue
            dep_manifest = (manifest_path.parent / rel / "dekker.toml").resolve()
            if not dep_manifest.is_file():
                errors.append(f"DK-E709: missing dependency manifest `{dep_manifest}`")
                continue
            walk(dep_manifest, spec)

    walk(root_manifest, None)
    if errors:
        raise ValueError("\n".join(errors))

    return {
        "schema_version": "dekker.lock/1.0",
        "root": visited[parse_dekker_toml(root_manifest)["package"]["name"]]["name"],
        "packages": [visited[k] for k in sorted(visited.keys())],
    }


def render_lock_toml(lock: dict) -> str:
    lines = [
        "# Generated deterministically by dekker_supply_chain.py (schema dekker.lock/1.0).",
        f'schema_version = "{lock["schema_version"]}"',
        f'root = "{lock["root"]}"',
        "",
    ]
    for pkg in lock["packages"]:
        lines.append("[[package]]")
        lines.append(f'name = "{pkg["name"]}"')
        lines.append(f'version = "{pkg["version"]}"')
        lines.append(f'edition = "{pkg["edition"]}"')
        lines.append(f'sha256 = "{pkg["sha256"]}"')
        caps = ", ".join(f'"{c}"' for c in pkg["capabilities"])
        deps = ", ".join(f'"{d}"' for d in pkg["dependencies"])
        mods = ", ".join(f'"{m}"' for m in pkg["modules"])
        lines.append(f"capabilities = [{caps}]")
        lines.append(f"dependencies = [{deps}]")
        lines.append(f"modules = [{mods}]")
        lines.append("")
    return "\n".join(lines)


def build_slsa_attestation(proofs_path: Path, lock_data: dict, artifact_path: Path = None) -> dict:
    proofs = json.loads(proofs_path.read_text(encoding="utf-8"))
    subjects = []
    if artifact_path and artifact_path.is_file():
        art_sha = hashlib.sha256(artifact_path.read_bytes()).hexdigest()
        subjects.append({"name": artifact_path.name, "digest": {"sha256": art_sha}})
    elif proofs.get("binary_sha256"):
        subjects.append({
            "name": proofs.get("package", "dekker_package"),
            "digest": {"sha256": proofs["binary_sha256"]},
        })

    return {
        "_type": "https://in-toto.io/Statement/v1",
        "subject": subjects,
        "predicateType": "https://slsa.dev/provenance/v1",
        "predicate": {
            "buildDefinition": {
                "buildType": "https://dekker-lang.org/build/edition-2027/v1",
                "externalParameters": {
                    "package": proofs.get("package"),
                    "environment": proofs.get("environment"),
                    "lock_root": lock_data.get("root"),
                },
                "resolvedDependencies": [
                    {
                        "uri": f"dekker://{p['name']}@{p['version']}",
                        "digest": {"sha256": p["sha256"]},
                        "annotations": {"capabilities": p["capabilities"]},
                    }
                    for p in lock_data.get("packages", [])
                ],
            },
            "runDetails": {
                "builder": {"id": f"dekker-compiler/{proofs.get('compiler_version', 'unknown')}"},
                "metadata": {
                    "canonical_ast_sha256": proofs.get("canonical_ast_sha256"),
                    "verification": proofs.get("verification", {}),
                    "memory_budget": proofs.get("memory_budget", {}),
                    "dependency_proof_roots": proofs.get("dependency_proof_roots", []),
                },
            },
        },
    }


def build_registry_index(packages_dir: Path) -> dict:
    entries = []
    rejected = []
    for manifest_path in sorted(packages_dir.rglob("dekker.toml")):
        try:
            lock = build_lock_graph(manifest_path)
            root_pkg = next(p for p in lock["packages"] if p["name"] == lock["root"])
            entries.append({
                "name": root_pkg["name"],
                "version": root_pkg["version"],
                "sha256": root_pkg["sha256"],
                "capabilities": root_pkg["capabilities"],
                "deterministic": root_pkg["policy"]["deterministic"],
                "no_dynamic_growth": root_pkg["policy"]["no_dynamic_growth"],
                "dependencies": root_pkg["dependencies"],
            })
        except (ValueError, FileNotFoundError) as exc:
            rejected.append({"manifest": str(manifest_path), "reason": str(exc)})
    entries.sort(key=lambda e: (e["name"], e["version"], e["sha256"]))
    return {
        "schema_version": "dekker.registry/1.0",
        "verified_packages": entries,
        "rejected_packages": rejected,
    }


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_lock = sub.add_parser("lock", help="Generate or verify deterministic dekker.lock")
    p_lock.add_argument("manifest", type=Path)
    p_lock.add_argument("-o", "--output", type=Path)
    p_lock.add_argument("--check", action="store_true")

    p_att = sub.add_parser("attest", help="Generate SLSA/in-toto JSON attestation bundle")
    p_att.add_argument("--manifest", type=Path, required=True)
    p_att.add_argument("--proofs", type=Path, required=True)
    p_att.add_argument("--artifact", type=Path)
    p_att.add_argument("-o", "--output", type=Path)

    p_reg = sub.add_parser("registry-index", help="Build capability-verified registry index")
    p_reg.add_argument("root_dir", type=Path)
    p_reg.add_argument("-o", "--output", type=Path)

    args = parser.parse_args(argv)
    try:
        if args.cmd == "lock":
            lock = build_lock_graph(args.manifest)
            rendered = render_lock_toml(lock)
            if args.check:
                target = args.output or (args.manifest.parent / "dekker.lock")
                if not target.is_file() or target.read_text(encoding="utf-8") != rendered:
                    sys.stderr.write(f"error: `{target}` is out of date\n")
                    return 1
                print(f"OK: `{target}` matches deterministic lock graph ({len(lock['packages'])} package(s))")
                return 0
            if args.output:
                args.output.write_text(rendered, encoding="utf-8", newline="\n")
            else:
                sys.stdout.write(rendered)
            return 0
        if args.cmd == "attest":
            lock = build_lock_graph(args.manifest)
            stmt = build_slsa_attestation(args.proofs, lock, args.artifact)
            encoded = json.dumps(stmt, indent=2, sort_keys=True) + "\n"
            if args.output:
                args.output.write_text(encoded, encoding="utf-8", newline="\n")
            else:
                sys.stdout.write(encoded)
            return 0
        if args.cmd == "registry-index":
            idx = build_registry_index(args.root_dir)
            encoded = json.dumps(idx, indent=2, sort_keys=True) + "\n"
            if args.output:
                args.output.write_text(encoded, encoding="utf-8", newline="\n")
            else:
                sys.stdout.write(encoded)
            return 0
    except (OSError, ValueError) as exc:
        sys.stderr.write(f"error: {exc}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
