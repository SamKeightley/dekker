import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "prototype"))
import bck_ll1 as ll1


class UnifiedPrecisionCBraceTests(unittest.TestCase):
    def test_all_rosetta_and_dekker_modules_parse_strictly(self):
        files = sorted(list((ROOT / "rosetta").glob("*.bck")) + list((ROOT / "rosetta").glob("*.dk")))
        self.assertEqual(len(files), 8)
        for fp in files:
            rep = ll1.parse_source(fp.read_text(encoding="utf-8"), fp.name)
            self.assertGreater(rep.token_count, 10, fp.name)
            self.assertTrue(rep.outline_lines, fp.name)

    def test_case_folded_field_punning(self):
        src = (ROOT / "rosetta/04_wire_parser.bck").read_text(encoding="utf-8")
        rep = ll1.parse_source(src, "04_wire_parser.bck")
        self.assertEqual(
            rep.case_folded_puns,
            [("Version", "version"), ("Flags", "flags"), ("Seq", "seq"), ("Body", "body")],
        )

    def test_synthesis_hole_context_in_dekker_module(self):
        src = (ROOT / "rosetta/08_dekker_physics.dk").read_text(encoding="utf-8")
        rep = ll1.parse_source(src, "08_dekker_physics.dk")
        self.assertEqual(len(rep.holes), 1)
        h = rep.holes[0]
        self.assertEqual(h.fn_name, "PendingImpulse")
        self.assertIn("require mass > 0.0[kg]", h.proven_facts)

    def test_same_line_and_allman_braces_both_parse(self):
        src = (
            "module Demo exports [A, B]\n"
            "fn A() -> u32 {\n    return 1\n}\n"
            "fn B() -> u32\n{\n    return 2\n}\n"
        )
        rep = ll1.parse_source(src, "braces.bck")
        self.assertEqual(len(rep.outline_lines), 3)

    def test_negative_safety_traps(self):
        traps = [
            ("Bare '=' trap", "module T\nfn F() {\n    let x = 1\n}\n", "E_BARE_EQ"),
            ("Semicolon trap", "module T\nfn F() {\n    let x := 1;\n}\n", "E_SEMICOLON"),
            ("Mixed and/or trap", "module T\nfn F(a : bool, b : bool, c : bool) -> bool {\n    return a and b or c\n}\n", "E_AMBIGUOUS_BOOL"),
            ("Chained comparison trap", "module T\nfn F(x : u32) -> bool {\n    return 0 < x < 10\n}\n", "E_CHAINED_CMP"),
            ("ISR arena allocation trap", "module T\n@isr(@maxStack 128)\nfn H() {\n    arena {\n        let x := 1\n    }\n}\n", "E_ISR_ALLOC"),
            ("ISR par async trap", "module T\n@isr(@maxStack 128)\nfn H() {\n    par {\n        branch a := Work()\n    }\n}\n", "E_ISR_ASYNC"),
            ("Secret timing-branch trap", "module T\nfn CheckKey(k : secret u64) -> bool {\n    must k == 7 else return false\n    return true\n}\n", "E_SECRET_BRANCH"),
            ("Break outside loop trap", "module T\nfn F() {\n    break\n}\n", "E_LOOP_CTRL"),
            ("Legacy [Attr] trap", "module T\n[StrictEpoch]\nregion Bodies {\n    Px : f32\n}\n", "E_LEGACY_ATTR"),
        ]
        for label, src, expected_code in traps:
            with self.subTest(label=label):
                with self.assertRaises(ll1.BckDiagnosticError) as ctx:
                    ll1.parse_source(src, "trap.bck")
                self.assertEqual(ctx.exception.code, expected_code)
                parsed = json.loads(ctx.exception.to_agent_json())
                self.assertEqual(parsed["code"], expected_code)


if __name__ == "__main__":
    unittest.main()
