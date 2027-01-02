from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bcast_dual


class TestBcast128AndDualFlavour(unittest.TestCase):
    def test_16_byte_node_size_and_32_opcodes(self) -> None:
        self.assertEqual(bcast_dual.NODE_BYTES, 16)
        self.assertEqual(len(bcast_dual.OPCODES), 32)

    def test_bijective_flavour_m_and_c_digest_and_reverse_ad(self) -> None:
        self.assertEqual(bcast_dual.run_self_check(), 0)

    def test_impure_sigma_node_rejects_grad(self) -> None:
        slab = bcast_dual.BcastSlab()
        x = slab.emit("PARAM", a=0)
        impure = slab.emit("EFF_CALL", a=x, flags=0x01)
        with self.assertRaises(ValueError):
            slab.grad_reverse(impure, wrt_idx=0)


if __name__ == "__main__":
    unittest.main()
