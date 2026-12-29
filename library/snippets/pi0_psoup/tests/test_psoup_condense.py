from pathlib import Path
import shutil
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "prototype"))

import psoup_condense as ps


class Pi0PsoupCondensationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        psoup_text = (ROOT / "isa" / "x86_64_core.psoup").read_text(encoding="utf-8")
        cls.catalog = ps.parse_psoup_catalog(psoup_text)
        cls.engine = ps.Pi0Condenser(cls.catalog)

    def test_catalog_has_at_least_25_rules_and_pinned_regs(self) -> None:
        self.assertGreaterEqual(len(self.catalog.rules), 25)
        self.assertEqual(self.catalog.pinned_regs, frozenset({"r14", "r15"}))

    def test_c11_signed_overflow_bubbles_up_and_elides_when_bounded(self) -> None:
        s_raw = ps.SoupState(
            regs={"rdi": ps.ValAtom("p", ptr_block=("B", 0)), "esi": ps.ValAtom("d")},
            mem={("B", 0, 4): ps.MemSliceDroplet("B", 0, 4, "RW", ps.ValAtom("v0"))},
        )
        mol_raw = self.engine.condense(
            "raw_c",
            s_raw,
            [
                ("mov_r32_m32", ("eax", "rdi", 0)),
                ("add_r32_r32", ("eax", "esi")),
                ("ret", ()),
            ],
            c11_strict_ub=True,
        )
        self.assertEqual(len(mol_raw.c11_ub_obligations), 1)
        self.assertIn("C11_SIGNED_OVERFLOW_UB", mol_raw.c11_ub_obligations[0])

        s_bnd = ps.SoupState(
            regs={"rdi": ps.ValAtom("p", ptr_block=("B", 0)), "esi": ps.ValAtom("d", bounds=ps.Interval32(-50, 50))},
            mem={("B", 0, 4): ps.MemSliceDroplet("B", 0, 4, "RW", ps.ValAtom("v0", bounds=ps.Interval32(0, 500)))},
        )
        mol_bnd = self.engine.condense(
            "bounded_c",
            s_bnd,
            [
                ("mov_r32_m32", ("eax", "rdi", 0)),
                ("add_r32_r32", ("eax", "esi")),
                ("jo_cold_trap", (".L_trap",)),
                ("ret", ()),
            ],
            c11_strict_ub=True,
        )
        self.assertEqual(mol_bnd.c11_ub_obligations, ())
        self.assertEqual(len(mol_bnd.elidable_guards), 1)

    def test_secret_constant_time_enforcement_and_volatile_wipe_gate(self) -> None:
        s_branch = ps.SoupState(
            regs={
                "eax": ps.ValAtom("KeyA", taint=ps.SecTaint.SECRET),
                "esi": ps.ValAtom("KeyB", taint=ps.SecTaint.PUBLIC),
            }
        )
        with self.assertRaises(ps.PsoupVerificationError) as ctx1:
            self.engine.condense(
                "bad_branch",
                s_branch,
                [
                    ("cmp_r32_r32", ("eax", "esi")),
                    ("jc_cold_fail", (".L_mismatch",)),
                ],
            )
        self.assertEqual(ctx1.exception.code, "E_SECRET_ISA_LEAK")

        s_div = ps.SoupState(
            regs={
                "eax": ps.ValAtom("SecretNonce", taint=ps.SecTaint.SECRET),
                "ecx": ps.ValAtom("7", bounds=ps.Interval32(7, 7)),
            }
        )
        with self.assertRaises(ps.PsoupVerificationError) as ctx2:
            self.engine.condense("bad_idiv", s_div, [("idiv_r32", ("ecx",))])
        self.assertEqual(ctx2.exception.code, "E_SECRET_ISA_LEAK")

        s_ct_ok = ps.SoupState(
            regs={
                "rsp": ps.ValAtom("sp", ptr_block=("StackFrame", 0)),
                "eax": ps.ValAtom("SecA", taint=ps.SecTaint.SECRET),
                "esi": ps.ValAtom("SecB", taint=ps.SecTaint.SECRET),
            },
            mem={("StackFrame", 0, 4): ps.MemSliceDroplet("StackFrame", 0, 4, "RW", ps.ValAtom("0"))},
        )
        with self.assertRaises(ps.PsoupVerificationError) as ctx3:
            self.engine.condense(
                "unwiped_secret",
                s_ct_ok,
                [
                    ("mov_m32_r32", ("rsp", 0, "eax")),
                    ("ret", ()),
                ],
            )
        self.assertEqual(ctx3.exception.code, "E_UNWIPED_SECRET_SLOT")

        s_ct_clean = ps.SoupState(
            regs={
                "rsp": ps.ValAtom("sp", ptr_block=("StackFrame", 0)),
                "eax": ps.ValAtom("SecA", taint=ps.SecTaint.SECRET),
                "esi": ps.ValAtom("SecB", taint=ps.SecTaint.SECRET),
            },
            mem={("StackFrame", 0, 4): ps.MemSliceDroplet("StackFrame", 0, 4, "RW", ps.ValAtom("0"))},
        )
        mol_ct = self.engine.condense(
            "clean_ct_op",
            s_ct_clean,
            [
                ("cmp_r32_r32", ("eax", "esi")),
                ("cmovcc_r32_r32", ("ZF", "eax", "esi")),
                ("mov_m32_r32", ("rsp", 0, "eax")),
                ("mov_zero_volatile_m32", ("rsp", 0)),
                ("xor_r32_r32", ("eax", "eax")),
                ("ret", ()),
            ],
        )
        self.assertTrue(mol_ct.ct_clean)
        self.assertEqual(mol_ct.final_regs["eax"].taint, ps.SecTaint.PUBLIC)

    def test_simd_masked_soa_fma_and_non_temporal_streaming(self) -> None:
        s_simd = ps.SoupState(
            regs={
                "rdi": ps.ValAtom("col_px", ptr_block=("Col_Px", 0)),
                "rsi": ps.ValAtom("col_vx", ptr_block=("Col_Vx", 0)),
                "rdx": ps.ValAtom("col_out", ptr_block=("Col_Out", 0)),
                "ecx": ps.ValAtom("raw_idx"),
                "ymm2": ps.ValAtom("vec_dt"),
            },
            block_capacities={"Col_Px": 4096, "Col_Vx": 4096, "Col_Out": 4096},
        )
        mol = self.engine.condense(
            "verlet_simd_step",
            s_simd,
            [
                ("sub_r15_fuel_jle", (20, ".L_yield")),
                ("and_r32_imm", ("ecx", 127)),
                ("vmovaps_ymm_m256_masked", ("ymm0", "rdi", "ecx")),
                ("vmovaps_ymm_m256_masked", ("ymm1", "rsi", "ecx")),
                ("vfmadd231ps_ymm", ("ymm0", "ymm1", "ymm2")),
                ("vmovntps_m256_ymm", ("rdx", "ecx", "ymm0")),
                ("ret", ()),
            ],
            enforce_menhir_fuel=True,
        )
        self.assertEqual(mol.spectre_masked_loads, 2)
        self.assertEqual(mol.rfo_streaming_blocks, ("Col_Out",))
        self.assertEqual(
            mol.final_regs["ymm0"].expr,
            "vfma(vec8(Col_Vx[(raw_idx & 0x7F)]), vec_dt, vec8(Col_Px[(raw_idx & 0x7F)]))",
        )

    def test_pinned_register_protection_and_c11_header_layout(self) -> None:
        s = ps.SoupState(regs={"eax": ps.ValAtom("1")})
        with self.assertRaises(ps.PsoupVerificationError) as ctx:
            self.engine.condense("clobber_r15", s, [("mov_r64_r64", ("r15", "eax"))])
        self.assertEqual(ctx.exception.code, "E_PINNED_REG_CLOBBER")

        cc = shutil.which("clang") or shutil.which("gcc") or shutil.which("cc")
        if cc:
            hdr = ROOT / "poc" / "pi0_thunk_summary.h"
            proc = subprocess.run(
                [cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-fsyntax-only", str(hdr)],
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)


if __name__ == "__main__":
    unittest.main()
