#!/usr/bin/env python3
"""Unit tests for scripts/arch_fitness.py covering passing and failing synthetic repos."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

import arch_fitness as af  # noqa: E402


def _write_tree(root: Path, files: dict[str, str]) -> None:
    for rel, content in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8", newline="\n")


def _valid_synthetic_repo() -> dict[str, str]:
    return {
        "compiler/Cargo.toml": """[workspace]
resolver = "2"
members = [
    "crates/dekker-front",
    "crates/dekker-dir",
    "crates/dekker-smt",
    "crates/dekker-c23",
    "crates/dekker-cli",
]

[workspace.lints.rust]
unsafe_code = "forbid"
""",
        "compiler/crates/dekker-front/Cargo.toml": """[package]
name = "dekker-front"
version = "0.2.0"

[lints]
workspace = true
""",
        "compiler/crates/dekker-front/src/lib.rs": """//! Never use HashMap or HashSet here (comment only).
pub fn explain<'a>(s: &'a str) -> &'a str {
    let _msg = "HashMap and HashSet inside string literal are ignored";
    let _raw = r#"HashMap inside raw string"#;
    let _ch = '\\'';
    s
}
""",
        "compiler/crates/dekker-dir/Cargo.toml": """[package]
name = "dekker-dir"
version = "0.2.0"

[dependencies]
dekker-front = { path = "../dekker-front" }

[lints]
workspace = true
""",
        "compiler/crates/dekker-dir/src/lib.rs": """use std::collections::BTreeMap;
pub fn map() -> BTreeMap<u32, u32> { BTreeMap::new() }
""",
        "compiler/crates/dekker-smt/Cargo.toml": """[package]
name = "dekker-smt"
version = "0.2.0"

[dependencies]
dekker-front = { path = "../dekker-front" }
dekker-dir = { path = "../dekker-dir" }

[lints]
workspace = true
""",
        "compiler/crates/dekker-smt/src/lib.rs": "pub fn prove() -> bool { true }\n",
        "compiler/crates/dekker-c23/Cargo.toml": """[package]
name = "dekker-c23"
version = "0.2.0"

[dependencies]
dekker-front = { path = "../dekker-front" }
dekker-dir = { path = "../dekker-dir" }

[lints]
workspace = true
""",
        "compiler/crates/dekker-c23/src/lib.rs": "pub fn emit() -> &'static str { \"\" }\n",
        "compiler/crates/dekker-cli/Cargo.toml": """[package]
name = "dekker-cli"
version = "0.2.0"

[dependencies]
dekker-front = { path = "../dekker-front" }
dekker-dir = { path = "../dekker-dir" }
dekker-smt = { path = "../dekker-smt" }
dekker-c23 = { path = "../dekker-c23" }

[lints]
workspace = true
""",
        "compiler/crates/dekker-cli/src/main.rs": "fn main() {}\n",
        "dekker1/dekker.toml": """[package]
name = "dekker1"
version = "0.4.0"
entry = "src/main.dk"
modules = ["src/token.dk", "src/ast.dk", "src/main.dk"]
""",
        "dekker1/src/token.dk": """namespace Dekker1.Token;
// Comment mentioning PrintStr and [Capability(Fs)] must be ignored.
str BuiltinName() { return "FsReadFile"; }
""",
        "dekker1/src/ast.dk": """namespace Dekker1.Ast;
using Dekker1.Token;
/* Nested /* PrintU64 CliArgAt */ comment */
str TagName() { return "PrintStr"; }
""",
        "dekker1/src/main.dk": """namespace Dekker1.App;
using Dekker1.Token;
using Dekker1.Ast;
[Capability(Fs)]
i32 Main() {
    PrintStr(BuiltinName());
    return 0;
}
""",
    }


class ArchFitnessTests(unittest.TestCase):
    def test_valid_synthetic_repo_passes_all_checks(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _write_tree(root, _valid_synthetic_repo())
            violations = af.run_all_checks(
                root, tracked_files=["compiler/Cargo.toml", "dekker1/dekker.toml"]
            )
            self.assertEqual(violations, [])

    def test_detects_third_party_rust_dependency(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = _valid_synthetic_repo()
            files["compiler/crates/dekker-front/Cargo.toml"] += '\n[dependencies]\nserde = "1.0"\n'
            _write_tree(root, files)
            violations = af.check_rust_workspace(root)
            self.assertTrue(any("serde" in v and "third-party" in v for v in violations), violations)

    def test_detects_rust_layer_violation_between_siblings(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = _valid_synthetic_repo()
            files["compiler/crates/dekker-c23/Cargo.toml"] = files[
                "compiler/crates/dekker-c23/Cargo.toml"
            ].replace(
                'dekker-dir = { path = "../dekker-dir" }',
                'dekker-dir = { path = "../dekker-dir" }\ndekker-smt = { path = "../dekker-smt" }',
            )
            _write_tree(root, files)
            violations = af.check_rust_workspace(root)
            self.assertTrue(any("layer violation" in v and "dekker-smt" in v for v in violations), violations)

    def test_detects_missing_unsafe_forbid(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = _valid_synthetic_repo()
            files["compiler/Cargo.toml"] = files["compiler/Cargo.toml"].replace(
                'unsafe_code = "forbid"', 'unsafe_code = "warn"'
            )
            _write_tree(root, files)
            violations = af.check_rust_workspace(root)
            self.assertTrue(any("unsafe_code" in v for v in violations), violations)

    def test_detects_dekker1_dag_order_violation(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = _valid_synthetic_repo()
            files["dekker1/src/token.dk"] = (
                "namespace Dekker1.Token;\nusing Dekker1.Ast;\n"
            )
            _write_tree(root, files)
            violations = af.check_dekker1_module_dag_and_caps(root)
            self.assertTrue(
                any("DAG order violation" in v and "Dekker1.Ast" in v for v in violations),
                violations,
            )

    def test_detects_dekker1_capability_or_io_outside_main(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = _valid_synthetic_repo()
            files["dekker1/src/ast.dk"] += "\n[Capability(Fs)]\nvoid Sneaky() { PrintStr(\"x\"); FsReadFile(\"a\", buf); }\n"
            _write_tree(root, files)
            violations = af.check_dekker1_module_dag_and_caps(root)
            self.assertTrue(any("Capability" in v for v in violations), violations)
            self.assertTrue(any("PrintStr" in v for v in violations), violations)
            self.assertTrue(any("FsReadFile" in v for v in violations), violations)

    def test_detects_rust_hashmap_and_hashset_in_code_only(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = _valid_synthetic_repo()
            files["compiler/crates/dekker-dir/src/lib.rs"] = (
                "use std::collections::{HashMap, HashSet};\n"
                "pub fn bad() { let _m: HashMap<u32, u32> = HashMap::new(); }\n"
            )
            _write_tree(root, files)
            violations = af.check_no_rust_hash_collections(root)
            self.assertTrue(any("HashMap" in v for v in violations), violations)
            self.assertTrue(any("HashSet" in v for v in violations), violations)

    def test_detects_tracked_tmp_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            violations = af.check_no_tracked_tmp_files(
                root,
                tracked_files=["README.md", "compiler/snapshot.v0.1.tmp", "foo/bar.TMP"],
            )
            self.assertEqual(len(violations), 2, violations)
            self.assertTrue(any("snapshot.v0.1.tmp" in v for v in violations), violations)
            self.assertTrue(any("bar.TMP" in v for v in violations), violations)

    def test_escaped_single_quote_char_literal_does_not_desync_hash_check(self) -> None:
        clean = "let x = ('\\'', '\"'); let _s = \"HashMap\";\n"
        self.assertNotIn("HashMap", af.strip_rust_comments_and_strings(clean))
        bad = "let x = ('\\'', '\"'); let m: HashMap<u32, u32> = HashMap::new();\n"
        self.assertIn("HashMap", af.strip_rust_comments_and_strings(bad))

    def test_live_repository_passes_fitness_gate(self) -> None:
        repo_root = Path(__file__).resolve().parent.parent
        violations = af.run_all_checks(repo_root)
        self.assertEqual(violations, [])
        # Relative path check (exercises repo_root.resolve())
        rel_root = Path(".")
        if (rel_root / "compiler" / "Cargo.toml").is_file():
            self.assertEqual(af.check_rust_workspace(rel_root), [])


if __name__ == "__main__":
    unittest.main()
