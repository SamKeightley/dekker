from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import primordial_soup_engine as pse


class TestPrimordialSoupEngine(unittest.TestCase):
    def test_four_emergent_molecules_condense_cleanly(self) -> None:
        mols = [
            pse.condense_masked_handle_deref(),
            pse.condense_carry_flag_must_guard(),
            pse.condense_s0_loop_scratch_rewind(),
            pse.condense_nontemporal_soa_stream(),
        ]
        self.assertEqual([m.code_bytes for m in mols], [10, 6, 10, 4])
        self.assertTrue(all(m.ct_clean and m.spatial_proven for m in mols))
        self.assertTrue(all(len(m.disassembled_asm) >= 1 for m in mols))

    def test_rejection_filter_covers_exceptions_aliasing_and_secret_div(self) -> None:
        rejected = pse.audit_rejected_high_level_antipatterns()
        self.assertEqual(len(rejected), 3)


if __name__ == "__main__":
    unittest.main()
