import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
IMPORTER = ROOT / "tools/import_c/dekker_import_c.py"


def find_dekker0() -> Path:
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
            ct = ROOT / "compiler" / ct
        candidates.extend([ct / "release" / f"dekker0{exe}", ct / "debug" / f"dekker0{exe}"])
    candidates.extend([
        ROOT / "compiler/target/release" / f"dekker0{exe}",
        ROOT / "compiler/target/debug" / f"dekker0{exe}",
    ])
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return ROOT / "compiler/target/debug" / f"dekker0{exe}"


DEKKER = find_dekker0()


class ImportCTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.assertTrue(DEKKER.is_file(), "Build dekker0 with cargo build --manifest-path compiler/Cargo.toml --bin dekker0")

    def run_import(self, header):
        path = self.directory / "input.h"
        output = self.directory / "output.dk"
        report = self.directory / "report.json"
        path.write_text(header, encoding="utf-8")
        proc = subprocess.run(
            [sys.executable, str(IMPORTER), str(path), "--namespace", "Example.Import",
             "-o", str(output), "--report-json", str(report)],
            text=True, capture_output=True,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        for command in ("fmt", "check"):
            args = [str(DEKKER), command, str(output)]
            if command == "fmt":
                args.append("--check")
            check = subprocess.run(args, text=True, capture_output=True)
            self.assertEqual(check.returncode, 0, check.stdout + check.stderr)
        return output.read_text(encoding="utf-8"), json.loads(report.read_text(encoding="utf-8"))

    def test_pod_enums_and_functions(self):
        source, report = self.run_import("""
            #ifndef EXAMPLE_H
            #define EXAMPLE_H
            #include <stdint.h>
            #include <stdbool.h>
            /* Hex, negative and implicit discriminants. */
            typedef enum Status {
                STATUS_NEGATIVE = -2, STATUS_READY = 0x10,
                STATUS_NEXT, STATUS_ZERO = 0,
            } Status;
            typedef struct Outer {
                struct Inner inner;
                Status status;
                bool enabled;
                double ratio;
            } Outer;
            typedef struct Inner {
                uint8_t x;
                int32_t count;
                uint64_t total;
                float fraction;
            } Inner;
            int32_t get_value(const char *user_name, uint32_t max_count);
            void reset_all(void);
            #endif /* EXAMPLE_H */
        """)
        self.assertIn("StatusNegative = -2,", source)
        self.assertIn("StatusReady = 16,", source)
        self.assertIn("StatusNext = 17,", source)
        self.assertLess(source.index("wire struct Inner"), source.index("wire struct Outer"))
        for field in ("u8 x;", "i32 count;", "u64 total;", "f32 fraction;",
                      "Inner inner;", "Status status;", "bool enabled;", "f64 ratio;"):
            self.assertIn(field, source)
        self.assertIn("[Capability(Ffi)]\ni32 GetValue(str userName, u32 maxCount) todo;", source)
        self.assertIn("[Capability(Ffi)]\nvoid ResetAll() todo;", source)
        entry = next(r for r in report if r["name"] == "get_value")
        self.assertIn("lifetime", entry["detail"])
        self.assertIn("not necessarily C ABI", source)
        self.assertFalse(any(r["status"] == "quarantined" for r in report))

    def test_hazards_and_dependency_quarantine(self):
        source, report = self.run_import("""
            typedef struct HasPointer { int32_t *value; } HasPointer;
            typedef union Value { int32_t i; float f; } Value;
            typedef struct HasUnion { union Value value; } HasUnion;
            typedef struct Flags { uint32_t bits : 2; } Flags;
            typedef struct Nested { HasPointer bad; } Nested;
            void fill_buffer(uint8_t *output, uint32_t length);
            int32_t *get_pointer(void);
            int32_t unspecified();
            enum Broken { BROKEN = OTHER + 1 };
        """)
        for name in ("HasPointer", "Value", "HasUnion", "Flags", "Nested", "fill_buffer", "unspecified", "Broken"):
            self.assertTrue(any(r["name"] == name and r["status"] == "quarantined" for r in report), name)
        self.assertIn("Opaque handle", source)
        self.assertIn("review Span/out manually", source)
        self.assertNotIn("wire struct", source)
        self.assertNotIn("[Capability(Ffi)]", source)
        self.assertTrue(any(r["kind"] == "declaration" and r["status"] == "quarantined" for r in report))

    def test_macros_and_conditional_code_fail_closed(self):
        for header in (
            "#define EXPOSE(x) x\nint32_t safe(void);\n",
            "#define int32_t uint64_t\nint32_t safe(void);\n",
            "#ifdef PLATFORM\nint32_t first(void);\n#else\nint32_t second(void);\n#endif\n",
            "// continuation hides the next line \\\nint32_t hidden(void);\n",
        ):
            with self.subTest(header=header):
                source, report = self.run_import(header)
                self.assertNotIn("[Capability(Ffi)]", source)
                self.assertTrue(any(r["kind"] == "preprocessor" and r["status"] == "quarantined"
                                    for r in report))

    def test_name_collisions_and_unknown_types_are_not_guessed(self):
        source, report = self.run_import("""
            typedef struct Known { uint16_t count; } Known;
            typedef struct Unknown { size_t size; } Unknown;
            void set_value(int32_t first_name, int32_t firstName);
            void set_mode(int32_t state);
            void get_value(const char *user_name, uint64_t very_long_parameter_name,
                           uint64_t another_very_long_parameter_name, uint64_t final_parameter_name);
        """)
        self.assertIn("wire struct Known", source)
        self.assertNotIn("wire struct Unknown", source)
        self.assertNotIn("void SetValue", source)
        self.assertNotIn("void SetMode", source)
        self.assertIn("void GetValue(\n", source)
        self.assertGreaterEqual(sum(r["status"] == "quarantined" for r in report), 3)

    def test_cli_errors_and_stdout_report(self):
        header = self.directory / "input.h"
        header.write_text("void hello(void);", encoding="utf-8")
        proc = subprocess.run([sys.executable, str(IMPORTER), str(header), "--namespace", "Demo"],
                              text=True, capture_output=True)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("void Hello() todo;", proc.stdout)
        self.assertEqual(json.loads(proc.stderr)[0]["status"], "stub")
        for args in (["--namespace", "Demo.if"], ["--namespace", "Demo", "-o", str(header)]):
            proc = subprocess.run([sys.executable, str(IMPORTER), str(header), *args],
                                  text=True, capture_output=True)
            self.assertNotEqual(proc.returncode, 0)
        self.assertEqual(header.read_text(encoding="utf-8"), "void hello(void);")


if __name__ == "__main__":
    unittest.main()
