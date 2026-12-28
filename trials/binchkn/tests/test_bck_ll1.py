"""Unit tests for Binchkn (/bin/chkn) Freeze 0.1 / v2.9 Reconciled LL(1) checker & CLI."""

from __future__ import annotations

import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT / "prototype"))

import bck_ll1  # noqa: E402


class TestBinchknFreezeReconciled(unittest.TestCase):
    def test_rosetta_and_all_six_traps(self) -> None:
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = bck_ll1.main([])
        self.assertEqual(rc, 0, buf.getvalue())
        self.assertIn("VERIFIED [Freeze 0.1 LL(1) + Freeze 0.2 Sema]: All 7 Rosetta programs and 6 syntax/security traps passed", buf.getvalue())

    def test_clean_c_brace_canonical_and_break_continue_in_loops(self) -> None:
        src = (
            "module scan exports [first_nonzero]\n"
            "fn first_nonzero(items : in Slice[i64], acc : inout i64) -> i64 {\n"
            "    for x in items {\n"
            "        when x == 0 => continue\n"
            "        when x < 0 => break\n"
            "        acc += x\n"
            "    }\n"
            "    return acc\n"
            "}\n"
        )
        res = bck_ll1.analyze_source(src, "scan.bck")
        self.assertEqual(res.decls[0].name, "first_nonzero")

        bad_break = "module m\nfn f() {\n    continue\n}\n"
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            bck_ll1.analyze_source(bad_break, "bad.bck")
        self.assertEqual(ctx.exception.code, "E_LOOP_CTRL")

    def test_agent_diag_jsonl_stays_compact(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            bad = Path(td) / "bad.bck"
            bad.write_text("module m\nfn f() {\n    let x = 42\n}\n", encoding="utf-8")
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = bck_ll1.main(["check", "--agent-diag", str(bad)])
            self.assertEqual(rc, 1)
            diag = json.loads(buf.getvalue().strip())
            self.assertEqual(diag["code"], "E_BARE_EQ")
            self.assertLess(bck_ll1.estimate_bpe_tokens(buf.getvalue()), 40)

    def test_typed_synthesis_hole_captures_must_predicates_and_error_union(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            draft = Path(td) / "draft.bck"
            draft.write_text(
                "module demo exports [compute]\n"
                "fn compute(x : i64[ms]) -> i64[ms] ! Err using [Clock]\n"
                "    require x > 0[ms]\n"
                "{\n"
                "    let now := Clock.now_mono()\n"
                "    must now >= x else fail Skew\n"
                "    return ??\n"
                "}\n",
                encoding="utf-8",
            )
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = bck_ll1.main(["check", "--hole-json", str(draft)])
            self.assertEqual(rc, 0)
            h = json.loads(buf.getvalue())["holes"][0]
            self.assertEqual(h["expected_return"], "i64[ms] ! Err")
            self.assertEqual(h["active_capabilities"], ["Clock"])
            self.assertEqual(h["proven_predicates"], ["x > 0[ms]", "now >= x"])

    def test_dual_hash_preserves_abi_hash_across_additive_since_fields(self) -> None:
        v1 = "module s exports [User]\nschema User {\n    id : u64\n}\n"
        v2 = "module s exports [User]\nschema User {\n    id : u64\n    @since(2)\n    tier : u8 := 1\n}\n"
        a1 = bck_ll1.analyze_source(v1, "v1.bck")
        a2 = bck_ll1.analyze_source(v2, "v2.bck")
        self.assertNotEqual(a1.impl_hash, a2.impl_hash)
        self.assertEqual(a1.abi_hash, a2.abi_hash)

    def test_secret_taint_rejects_branching(self) -> None:
        leaky = (
            "module auth\n"
            "fn bad(token : secret u64) -> bool {\n"
            "    let derived := token + 1\n"
            "    when derived == 10 => return true\n"
            "    return false\n"
            "}\n"
        )
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            bck_ll1.analyze_source(leaky, "auth.bck")
        self.assertEqual(ctx.exception.code, "E_SECRET_BRANCH")

    def test_fmt_heal_and_ast_patch(self) -> None:
        sloppy = "module m\nfn f(a : bool, b : bool) -> i32 {\n    let x = 10;\n    when (a && b) || not a => return x;\n    return 0;\n}\n"
        healed = bck_ll1.heal_c_muscle_memory(sloppy)
        self.assertEqual(bck_ll1.analyze_source(healed).module_name, "m")

        patched = bck_ll1.patch_ast_symbol(healed, "f", "fn f(a : bool, b : bool) -> i32 => 1\n")
        self.assertIn("=> 1", patched)


if __name__ == "__main__":
    unittest.main()
