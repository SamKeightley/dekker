import subprocess
import tempfile
import unittest
from pathlib import Path

if __package__:
    from . import conformance
else:
    import conformance


class ConformanceTests(unittest.TestCase):
    def result(self, code, stdout="", stderr=""):
        return subprocess.CompletedProcess([], code, stdout, stderr)

    def test_exact_diagnostic_and_failure_status(self):
        meta = {"EXPECT_ERROR": "DK-E303"}
        self.assertIsNone(conformance.expectation(self.result(1, stderr="error[DK-E303]"), "compile_fail", meta))
        self.assertIsNotNone(conformance.expectation(self.result(0, stderr="error[DK-E303]"), "compile_fail", meta))
        self.assertIsNotNone(conformance.expectation(self.result(1, stderr="error[DK-E3030]"), "compile_fail", meta))
        self.assertIsNotNone(conformance.expectation(self.result(-11, stderr="DK-E303"), "compile_fail", meta))

    def test_proof_must_fail_closed(self):
        self.assertIsNone(conformance.expectation(self.result(1, "Overall: FAILED"), "prove_fail", {}))
        self.assertIsNotNone(conformance.expectation(self.result(0, "VERIFIED"), "prove_fail", {}))
        self.assertIsNotNone(conformance.expectation(self.result(1, "syntax error"), "prove_fail", {}))
        self.assertIsNone(conformance.expectation(self.result(0, "VERIFIED"), "prove_pass", {}))
        self.assertIsNotNone(conformance.expectation(self.result(0, "UNVERIFIED"), "prove_pass", {}))

    def test_xfail_requires_exact_failure_and_flags_xpass(self):
        self.assertEqual(conformance.classify("same", "same"), "XFAIL")
        self.assertEqual(conformance.classify("different", "same"), "FAIL")
        self.assertEqual(conformance.classify(None, "same"), "XPASS")
        self.assertEqual(conformance.classify("unexpected", None), "FAIL")
        self.assertEqual(conformance.classify(None, None), "PASS")

    def test_fixture_metadata_validation(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "run_output"
            path.mkdir()
            fixture = path / "test.dk"
            fixture.write_text("// EXPECT_EXIT: 0\n// EXPECT_STDOUT: café\\n\n// TIER1_X64\n", encoding="utf-8")
            data = conformance.metadata(fixture)
            self.assertEqual(data["EXPECT_STDOUT"], "café\\n")
            self.assertIn("TIER1_X64", data)
            fixture.write_text("// EXPECT_EXIT: 0\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                conformance.metadata(fixture)
            fixture.write_text("// EXPECT_EXIT: 0\n// EXPECT_EXIT: 0\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                conformance.metadata(fixture)

    def test_discover_binchkn_cases_loads_real_corpus_and_rejects_drift(self):
        pos_cases, neg_cases = conformance.discover_binchkn_cases()
        self.assertEqual(len(pos_cases), 12)
        self.assertEqual(len(neg_cases), 21)
        self.assertTrue(any(p.name == "05_specs_and_mocks.bck" for p in pos_cases))
        self.assertTrue(any(p.name == "w4_cli.bck" for p in pos_cases))
        self.assertIn("E_BARE_EQ", {code for _, code in neg_cases})
        for _, code in neg_cases:
            self.assertIn(code, conformance.BCK_CODE_TO_DK)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for sub in ("rosetta", "positive", "negative"):
                (root / sub).mkdir()
            (root / "rosetta" / "01_demo.bck").write_text("@profile(systems)\nmodule r exports []\n", encoding="utf-8")
            (root / "positive" / "w0_ok.bck").write_text("@profile(systems)\nmodule p exports []\n", encoding="utf-8")
            (root / "negative" / "e_bare_eq.bck").write_text("@profile(systems)\nmodule n exports []\n", encoding="utf-8")
            (root / "INDEX.md").write_text(
                "| `positive/w0_ok.bck` | ok |\n| `negative/e_bare_eq.bck` | `E_BARE_EQ` |\n",
                encoding="utf-8",
            )
            pos_tmp, neg_tmp = conformance.discover_binchkn_cases(root)
            self.assertEqual(len(pos_tmp), 2)
            self.assertEqual(len(neg_tmp), 1)

            # Unindexed negative file on disk must fail closed.
            (root / "negative" / "e_extra.bck").write_text("bad\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                conformance.discover_binchkn_cases(root)
            (root / "negative" / "e_extra.bck").unlink()

            # Duplicate INDEX.md entry must fail closed.
            (root / "INDEX.md").write_text(
                "| `positive/w0_ok.bck` | ok |\n"
                "| `negative/e_bare_eq.bck` | `E_BARE_EQ` |\n"
                "| `negative/e_bare_eq.bck` | `E_BARE_EQ` |\n",
                encoding="utf-8",
            )
            with self.assertRaises(ValueError):
                conformance.discover_binchkn_cases(root)

    def test_binchkn_diagnostic_alias_matching(self):
        self.assertEqual(conformance.BCK_CODE_TO_DK["E_BARE_EQ"], "DK-E150")
        self.assertEqual(conformance.BCK_CODE_TO_DK["E_MIXED_BOOL"], "DK-E145")
        self.assertEqual(conformance.BCK_CODE_TO_DK["E_SECRET_BRANCH"], "DK-E920")
        self.assertEqual(conformance.DK_CODE_TO_BCK["DK-E339"], "E_ISR_ALLOC")

        valid_jsonl = (
            '{"sev":"error","code":"DK-E150","bck_code":"E_BARE_EQ",'
            '"file":"e_bare_eq.bck","line":6,"col":7,"msg":"bare `=`"}\n'
        )
        self.assertIsNone(
            conformance.check_binchkn_negative_result(self.result(1, stdout=valid_jsonl), "E_BARE_EQ")
        )
        self.assertIsNone(
            conformance.check_binchkn_negative_result(self.result(1, stdout=valid_jsonl), "DK-E150")
        )
        # Fallback alias matching when only canonical `DK-E*` is present in JSONL.
        dk_only_jsonl = '{"sev":"error","code":"DK-E920","file":"e_secret_branch.bck","line":5,"col":10,"msg":"secret"}\n'
        self.assertIsNone(
            conformance.check_binchkn_negative_result(self.result(1, stdout=dk_only_jsonl), "E_SECRET_BRANCH")
        )
        # Contradictory `DK-E*` + `E_*` pair must be rejected.
        mismatched_alias = '{"sev":"error","code":"DK-E303","bck_code":"E_BARE_EQ","file":"bad.bck","line":1,"col":1,"msg":"bad"}\n'
        self.assertIsNotNone(
            conformance.check_binchkn_negative_result(self.result(1, stdout=mismatched_alias), "E_BARE_EQ")
        )
        # Exit 0, signal crash, malformed JSONL, or wrong error code must fail closed.
        self.assertIsNotNone(
            conformance.check_binchkn_negative_result(self.result(0, stdout=valid_jsonl), "E_BARE_EQ")
        )
        self.assertIsNotNone(
            conformance.check_binchkn_negative_result(self.result(-9, stdout=valid_jsonl), "E_BARE_EQ")
        )
        self.assertIsNotNone(
            conformance.check_binchkn_negative_result(self.result(1, stdout="{not-json\n"), "E_BARE_EQ")
        )
        self.assertIsNotNone(
            conformance.check_binchkn_negative_result(self.result(1, stdout=valid_jsonl), "E_SEMICOLON")
        )

    def test_binchkn_runnable_detection_and_strict_msvc_flags(self):
        # Runnable: `fn main`, identifier `verify name { ... }`, string `verify "..." { ... }`, and script top-stmts.
        self.assertTrue(
            conformance.is_runnable_bck_source(
                "@profile(script)\nfn main(log_file : ReadFile) -> usize ! IoErr using [Console] {\n    return 0\n}\n"
            )
        )
        self.assertTrue(
            conformance.is_runnable_bck_source(
                "@profile(systems)\nmodule wire.packet_specs exports []\n\nverify codec_smoke {\n    check true\n}\n"
            )
        )
        self.assertTrue(
            conformance.is_runnable_bck_source(
                '@profile(systems)\nmodule demo exports []\nverify "escrow invariant" {\n    check 1 == 1\n}\n'
            )
        )
        self.assertTrue(
            conformance.is_runnable_bck_source(
                '@profile(script)\nConsole.println("hello")\n'
            )
        )
        # Real corpus check: `05_specs_and_mocks.bck`, `07_scavenge_logs.bck`, and `w4_cli.bck` are runnable;
        # `04_wire_parser.bck` (`fn verify_mac_ct`) and `01_verlet_soa.bck` are library-only.
        pos_cases, _ = conformance.discover_binchkn_cases()
        runnable_names = {
            p.name for p in pos_cases if conformance.is_runnable_bck_source(p.read_text(encoding="utf-8"))
        }
        self.assertEqual(runnable_names, {"05_specs_and_mocks.bck", "07_scavenge_logs.bck", "w4_cli.bck"})

        # Commented-out `fn main` or `verify` must not be misclassified as runnable.
        self.assertFalse(
            conformance.is_runnable_bck_source(
                "@profile(systems)\nmodule lib exports [verify_mac_ct]\n// fn main() {}\n/* verify \"fake\" { check false } */\nfn verify_mac_ct() -> bool {\n    return true\n}\n"
            )
        )

        # MSVC (`cl` / `cl.exe`) must always pass `/std:c11 /O2 /W4 /WX`, and Clang/GCC `-Wall -Wextra -Wpedantic -Werror`.
        work = Path("/tmp/dekker-work")
        cfile = work / "demo.c"
        msvc_exe_args, _ = conformance.binchkn_cc_command("cl.exe", cfile, work, "spec", runnable=True)
        for flag in ("/std:c11", "/O2", "/W4", "/WX"):
            self.assertIn(flag, msvc_exe_args)
        self.assertNotIn("/c", msvc_exe_args)
        self.assertTrue(any(str(a).startswith("/Fe:") for a in msvc_exe_args))

        msvc_obj_args, _ = conformance.binchkn_cc_command("C:/VC/bin/cl.exe", cfile, work, "lib", runnable=False)
        for flag in ("/std:c11", "/O2", "/W4", "/WX", "/c"):
            self.assertIn(flag, msvc_obj_args)

        clang_exe_args, _ = conformance.binchkn_cc_command("clang", cfile, work, "spec", runnable=True)
        for flag in ("-std=c11", "-O2", "-Wall", "-Wextra", "-Wpedantic", "-Werror"):
            self.assertIn(flag, clang_exe_args)
        self.assertNotIn("-c", clang_exe_args)


if __name__ == "__main__":
    unittest.main()
