from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dekker_new as dn


class TemplateTests(unittest.TestCase):
    def test_all_five_templates_scaffold_cleanly(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            for tpl in dn.TEMPLATES:
                dest = tmp / f"proj_{tpl.replace('-', '_')}"
                rc = dn.main([f"demo_{tpl.replace('-', '_')}", "--template", tpl, "--dir", str(dest)])
                self.assertEqual(rc, 0, tpl)
                self.assertTrue((dest / "dekker.toml").is_file(), tpl)
                toml_text = (dest / "dekker.toml").read_text(encoding="utf-8")
                self.assertIn('edition = "2027"', toml_text)
                self.assertIn("deterministic = true", toml_text)
                self.assertIn("no_dynamic_growth = true", toml_text)
                dk_files = list(dest.rglob("*.dk"))
                self.assertGreaterEqual(len(dk_files), 1, tpl)

    def test_rejects_bad_names_and_nonempty_dest(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            self.assertEqual(dn.main(["Bad-Name", "--dir", str(tmp / "x")]), 1)
            dest = tmp / "existing"
            dest.mkdir()
            (dest / "README.txt").write_text("hi", encoding="utf-8")
            self.assertEqual(dn.main(["valid_pkg", "--dir", str(dest)]), 1)
            self.assertEqual(dn.main(["valid_pkg", "--dir", str(dest), "--force"]), 0)


if __name__ == "__main__":
    unittest.main()
