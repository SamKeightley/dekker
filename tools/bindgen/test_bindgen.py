import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from tools.bindgen.dekker_bindgen import (
    generate_cpp,
    generate_csharp,
    generate_rust,
    parse_header,
)


ROOT = Path(__file__).resolve().parents[2]
COMPILER = ROOT / "compiler"
MANIFEST = COMPILER / "Cargo.toml"


def find_dekker0() -> Path | None:
    exe = ".exe" if os.name == "nt" else ""
    env_bin = os.environ.get("DEKKER0_BIN")
    if env_bin:
        p = Path(env_bin)
        if p.is_file():
            return p
    candidates = []
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        ct = Path(cargo_target)
        if not ct.is_absolute():
            ct = COMPILER / ct
        candidates.extend([ct / "release" / f"dekker0{exe}", ct / "debug" / f"dekker0{exe}"])
    candidates.extend([
        COMPILER / "target/release" / f"dekker0{exe}",
        COMPILER / "target/debug" / f"dekker0{exe}",
    ])
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return None


def build_fixture(source: Path, stem: str, output_dir: Path) -> tuple[Path, Path]:
    header = output_dir / f"{stem}.h"
    proofs = output_dir / f"{stem}.proofs.json"
    c_file = output_dir / f"{stem}.c"
    dekker0 = find_dekker0()
    cmd = (
        [str(dekker0)]
        if dekker0 is not None
        else ["cargo", "run", "--quiet", "--manifest-path", str(MANIFEST), "-p", "dekker-cli", "--"]
    )
    subprocess.run(
        cmd
        + [
            "build",
            str(source),
            "--emit=c-lib",
            "-o",
            str(c_file),
            "--header",
            str(header),
            "--proofs",
            str(proofs),
        ],
        cwd=COMPILER,
        check=True,
        capture_output=True,
        text=True,
    )
    return header, proofs


class RealHeaderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tempdir = tempfile.TemporaryDirectory(prefix="dekker-bindgen-")
        cls.output_dir = Path(cls.tempdir.name)
        cls.ledger_header, cls.ledger_proofs = build_fixture(
            COMPILER / "examples/ledger.dk", "ledger_lib", cls.output_dir
        )
        cls.pkg_header, cls.pkg_proofs = build_fixture(
            COMPILER / "examples/pkg_demo/dekker.toml", "pkg_demo", cls.output_dir
        )
        cls.ledger = parse_header(
            cls.ledger_header.read_text(encoding="utf-8"),
            cls.ledger_proofs.read_text(encoding="utf-8"),
        )
        cls.pkg = parse_header(
            cls.pkg_header.read_text(encoding="utf-8"),
            cls.pkg_proofs.read_text(encoding="utf-8"),
        )

    @classmethod
    def tearDownClass(cls):
        cls.tempdir.cleanup()

    def test_real_ledger_prototypes_and_proofs_generate_all_languages(self):
        self.assertIn("dk_Transfer", {fn.name for fn in self.ledger.functions})
        self.assertIn("DkRes_TxReceipt_TxErr", {ty.name for ty in self.ledger.types})
        self.assertEqual(self.ledger.proof_status, "VERIFIED")
        digest = self.ledger.ast_sha256
        self.assertRegex(digest, r"^[0-9a-f]{64}$")

        rust = generate_rust(self.ledger)
        cpp = generate_cpp(self.ledger, self.ledger_header.name)
        csharp = generate_csharp(self.ledger, "ledger")
        for output in (rust, cpp, csharp):
            self.assertIn("dk_Transfer", output)
            self.assertIn(digest, output)
            self.assertIn("VERIFIED", output)
        self.assertIn("a: *mut DkRegion", rust)
        self.assertIn("from: DkId", rust)
        self.assertIn("DkRegion* a", cpp)
        self.assertIn("DkId from", cpp)
        self.assertIn('EntryPoint = \"dk_Transfer\"', csharp)
        self.assertIn("DkRegion* a", csharp)
        self.assertIn("uint from", csharp)
        self.assertIn("DkRes_TxReceipt_TxErr", csharp)

    def test_real_package_header_parses_exported_functions(self):
        self.assertTrue(self.pkg.functions)
        self.assertTrue(any(fn.name.startswith("dk_") for fn in self.pkg.functions))
        self.assertIsNotNone(self.pkg.ast_sha256)
        for fn in self.pkg.functions:
            self.assertIn(fn.name, generate_rust(self.pkg))

    def test_cli_writes_requested_language_outputs(self):
        script = ROOT / "tools/bindgen/dekker_bindgen.py"
        for language, extension in (("rust", "rs"), ("cpp", "hpp"), ("csharp", "cs")):
            output = self.output_dir / f"cli.{extension}"
            subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "--header",
                    str(self.ledger_header),
                    "--proofs",
                    str(self.ledger_proofs),
                    "--lib",
                    "ledger",
                    "--lang",
                    language,
                    "-o",
                    str(output),
                ],
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertIn("dk_Transfer", output.read_text(encoding="utf-8"))

    def test_optional_rust_and_cpp_syntax_checks(self):
        rustc = shutil.which("rustc")
        if rustc:
            rust_file = self.output_dir / "ledger.rs"
            rust_file.write_text(generate_rust(self.ledger), encoding="utf-8")
            subprocess.run(
                [
                    rustc,
                    "--crate-type",
                    "lib",
                    "--edition",
                    "2021",
                    "--emit",
                    "metadata",
                    str(rust_file),
                    "-o",
                    str(self.output_dir / "ledger.rmeta"),
                ],
                check=True,
                capture_output=True,
                text=True,
            )

        clang = shutil.which("clang++")
        if clang:
            probe = subprocess.run(
                [clang, "-std=c++20", "-fsyntax-only", "-x", "c++", "-"],
                input="#include <cstddef>\n",
                capture_output=True,
                text=True,
            )
            if probe.returncode == 0:
                cpp_file = self.output_dir / "ledger.hpp"
                cpp_file.write_text(
                    generate_cpp(self.ledger, self.ledger_header.name),
                    encoding="utf-8",
                )
                subprocess.run(
                    [
                        clang,
                        "-std=c++20",
                        "-fsyntax-only",
                        "-I",
                        str(ROOT / "poc"),
                        str(cpp_file),
                    ],
                    check=True,
                    capture_output=True,
                    text=True,
                )


class SyntheticHeaderTests(unittest.TestCase):
    def setUp(self):
        self.digest = "a" * 64
        self.header = """
            typedef enum Status {
                Status_Ready = 2,
                Status_Done = 5
            } Status;
            typedef struct Item {
                DkId id;
                uint64_t value;
            } Item;
            typedef struct DkRes_Item_Status {
                bool is_ok;
                Item ok;
                Status err;
            } DkRes_Item_Status;
            typedef struct DkOpt_u64 {
                bool is_some;
                uint64_t val;
            } DkOpt_u64;
            bool dk_update(DkRegion * restrict plane, DkId id, Status status);
            DkRes_Item_Status dk_get(const DkRegion * restrict plane, DkId id);
            DkOpt_u64 dk_try_value(DkRegion *plane);
        """
        self.proofs = (
            '{"canonical_ast_sha256":"' + self.digest
            + '","policy":{"status":"PARTIAL"}}'
        )
        self.abi = parse_header(self.header, self.proofs)

    def test_parses_enums_structs_runtime_and_result_option_types(self):
        types = {ty.name: ty for ty in self.abi.types}
        self.assertEqual(types["DkId"].alias, "uint32_t")
        self.assertEqual(types["DkRegion"].kind, "opaque")
        self.assertEqual(types["Status"].variants, [("Status_Ready", 2), ("Status_Done", 5)])
        self.assertIn("DkRes_Item_Status", types)
        self.assertIn("DkOpt_u64", types)
        functions = {fn.name: fn for fn in self.abi.functions}
        update = functions["dk_update"]
        self.assertEqual(update.parameters[0].c_type, "DkRegion *")
        get = functions["dk_get"]
        self.assertEqual(get.parameters[0].c_type, "const DkRegion *")

    def test_all_renderers_preserve_symbols_types_and_proof_attestation(self):
        rust = generate_rust(self.abi)
        cpp = generate_cpp(self.abi, "synthetic.h")
        csharp = generate_csharp(self.abi, "synthetic")
        for output in (rust, cpp, csharp):
            for symbol in ("dk_update", "dk_get", "dk_try_value"):
                self.assertIn(symbol, output)
            self.assertIn(self.digest, output)
            self.assertIn("PARTIAL", output)
            self.assertIn("DkRes_Item_Status", output)
            self.assertIn("DkOpt_u64", output)
        self.assertIn("*mut DkRegion", rust)
        self.assertIn("*const DkRegion", rust)
        self.assertIn("DkId = u32", rust)
        self.assertIn("DkRegion* plane", cpp)
        self.assertIn("DkId id", cpp)
        self.assertIn('EntryPoint = \"dk_get\"', csharp)
        self.assertIn("DkRegion* plane", csharp)
        self.assertIn("uint id", csharp)


if __name__ == "__main__":
    unittest.main()
