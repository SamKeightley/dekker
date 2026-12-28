"""Comprehensive positive & negative test suite for Binchkn Freeze 0.2 Semantic Checker."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT / "prototype"))

import bck_ll1   # noqa: E402
import bck_sema  # noqa: E402


def check_both(src: str, name: str = "<test.bck>") -> bck_sema.SemaModuleReport:
    bck_ll1.analyze_source(src, name)
    return bck_sema.check_source_freeze02(src, name)


class TestFreeze02SemanticChecker(unittest.TestCase):
    def test_reject_integer_literal_to_link_forgery(self) -> None:
        src = """
        module m
        schema Node[@G] { id : u32 }
        fn forge[@G](pool : inout topology[Node] @G) {
            let fake : Link[Node @G] := 42
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_LINK_FORGERY")

    def test_reject_integer_variable_and_raw_ctor_to_link_forgery(self) -> None:
        for bad_rhs in ("raw_id", "Link(0, 1)", "raw_id.as_link()"):
            src = f"""
            module m
            schema Node[@G] {{ id : u32 }}
            fn forge[@G](raw_id : u64) -> Link[Node @G] {{
                return {bad_rhs}
            }}
            """
            with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
                check_both(src)
            self.assertEqual(ctx.exception.code, "E_LINK_FORGERY", f"Failed on {bad_rhs}")

    def test_reject_link_escaping_topology_via_return(self) -> None:
        src = """
        module m
        schema Node[@G] { val_x : i64 }
        fn leak_handle() -> Link[Node @G] {
            topology pool of Node {
                let h := pool.mint(Node(@val_x 9))?
                return h
            }
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_BRAND_ESCAPE")

    def test_reject_link_escaping_topology_via_outer_variable_mutation(self) -> None:
        src = """
        module m
        schema Node[@G] {
            id   : u32
            next : Link[Node @G]?
        }
        fn leak_to_outer() {
            var stashed := None
            topology pool of Node {
                let h := pool.mint(Node(@id 1, @next None))?
                stashed <- Some(h)
            }
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_BRAND_ESCAPE")

    def test_reject_cross_pool_brand_confusion(self) -> None:
        src = """
        module m
        schema Node[@G] {
            id   : u32
            next : Link[Node @G]?
        }
        fn cross_wires() {
            topology pool_a of Node {
                topology pool_b of Node {
                    let ha := pool_a.mint(Node(@id 1, @next None))?
                    let hb := pool_b.mint(Node(@id 2, @next None))?
                    ha ~> next <- Some(hb)
                }
            }
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_BRAND_MISMATCH")

    def test_reject_cross_pool_get_and_generic_call_mismatch(self) -> None:
        src = """
        module m
        schema Node[@G] { id : u32 }
        fn pair_in_same_pool[@G](p : inout topology[Node] @G, a : Link[Node @G], b : Link[Node @G]) -> u32 {
            return (a ~> id) + (b ~> id)
        }
        fn bad_caller() -> u32 {
            topology pool_a of Node {
                topology pool_b of Node {
                    let ha := pool_a.mint(Node(@id 1))?
                    let hb := pool_b.mint(Node(@id 2))?
                    return pair_in_same_pool(inout pool_a, ha, hb)
                }
            }
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_BRAND_MISMATCH")

    def test_reject_deref_without_live_pool_in_scope(self) -> None:
        src = """
        module m
        schema Node[@G] { id : u32 }
        fn orphan_deref[@G](h : Link[Node @G]) -> u32 {
            return h ~> id
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_DEAD_POOL_DEREF")

    def test_valid_topology_lifecycle_extracting_plain_scalar_value(self) -> None:
        src = """
        module m exports [sum_ring]
        schema Node[@G] {
            weight : i64[ms]
            next   : Link[Node @G]?
        }
        fn sum_ring() -> i64[ms] ! PoolFull {
            topology pool of Node {
                let n1 := pool.mint(Node(@weight 15[ms], @next None))?
                let n2 := pool.mint(Node(@weight 25[ms], @next Some(n1)))?
                n1 ~> next <- Some(n2)
                let total := (n1 ~> weight) + (n2 ~> weight)
                let _ := pool.destroy(n2)
                return total
            }
        }
        """
        rep = check_both(src)
        self.assertIn("sum_ring", rep.functions)

    def test_reject_second_class_borrow_stored_in_schema_or_return(self) -> None:
        bad_schema = """
        module m
        schema BadHolder {
            stolen : inout i64
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx1:
            check_both(bad_schema)
        self.assertEqual(ctx1.exception.code, "E_SECOND_CLASS_ESCAPE")

        bad_return = """
        module m
        fn bad_ret(x : inout i64) -> inout i64 {
            return x
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx2:
            check_both(bad_return)
        self.assertEqual(ctx2.exception.code, "E_SECOND_CLASS_ESCAPE")

    def test_reject_overlapping_inout_and_in_access_paths(self) -> None:
        src = """
        module m
        schema Vec2 {
            x, y : f32[m]
        }
        fn collide(whole : inout Vec2, coord : in f32[m]) {
            whole.x += coord
        }
        fn bad() {
            var v := Vec2(@x 1.0[m], @y 2.0[m])
            collide(inout v, v.x)
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_ALIAS_OVERLAP")

    def test_allow_disjoint_struct_fields_and_shared_reads(self) -> None:
        src = """
        module m
        schema Vec2 {
            x, y : f32[m]
        }
        fn swap_axes(a : inout f32[m], b : inout f32[m]) {
            let tmp := a
            a <- b
            b <- tmp
        }
        fn dot_axis(a : in f32[m], b : in f32[m]) -> f32[m * m] => a * b
        fn ok() -> f32[m * m] {
            var v := Vec2(@x 3.0[m], @y 4.0[m])
            swap_axes(inout v.x, inout v.y)
            return dot_axis(v.x, v.x)
        }
        """
        rep = check_both(src)
        self.assertEqual(len(rep.functions), 3)

    def test_reject_mutating_immutable_let_or_in_parameter(self) -> None:
        src = """
        module m
        fn touch(x : in i64) {
            x += 1
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_IMMUT_MUTATION")

    def test_reject_double_use_and_loop_consumption_of_iso(self) -> None:
        double_move = """
        module m
        state St { Open | Closed }
        schema Boxed { v : i64 }
        fn close_it(b : iso Boxed@Open) -> iso Boxed@Closed {
            let c1 := b@Closed(@v 0)
            let c2 := b@Closed(@v 1)
            return c1
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx1:
            check_both(double_move)
        self.assertEqual(ctx1.exception.code, "E_USE_AFTER_MOVE")

        loop_move = """
        module m
        state St { Open | Closed }
        schema Boxed { v : i64 }
        fn consume_once(b : iso Boxed@Open) -> i64 => b.v
        fn bad_loop(b : iso Boxed@Open, items : Slice[i64]) {
            for i in items {
                let _ := consume_once(iso b)
            }
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx2:
            check_both(loop_move)
        self.assertEqual(ctx2.exception.code, "E_USE_AFTER_MOVE")

    def test_reject_unit_addition_mismatch(self) -> None:
        src = """
        module m
        fn bad_physics(d : f32[m], t : f32[s]) -> f32[m] {
            return d + t
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_UNIT_MISMATCH")

    def test_reject_ungranted_capability_escalation(self) -> None:
        src = """
        module m exports [sneaky]
        effect Net {
            fn ping() -> u32
        }
        fn helper() -> u32 using [Net] {
            return Net.ping()
        }
        fn sneaky() -> u32 {
            return helper()
        }
        """
        with self.assertRaises(bck_ll1.BckDiagnosticError) as ctx:
            check_both(src)
        self.assertEqual(ctx.exception.code, "E_CAP_ESCALATION")

    def test_module_ceiling_and_brand_passthrough_expand_in_bcki_outline(self) -> None:
        src = """
        @profile(systems)
        module clearing.escrow exports [EscrowState, Escrow, settle] using [ClearingPort]

        type Cents := i64[aud_cents]
        state EscrowState { Open | Settled }

        schema Escrow[@Tenant] {
            id      : u64
            balance : Cents
        }

        effect ClearingPort {
            fn notify(id : u64)
        }

        fn pure_fee(x : Cents) -> Cents => x

        fn settle(acct : iso Escrow@Open, fee : Cents) -> iso Escrow@Settled {
            let f := pure_fee(fee)
            ClearingPort.notify(acct.id)
            return acct@Settled(@balance acct.balance - f)
        }
        """
        rep = check_both(src)
        outline = rep.render_expanded_outline()
        self.assertIn("fn pure_fee(x : in i64[aud_cents]) -> i64[aud_cents]", outline)
        self.assertNotIn("pure_fee(x : in i64[aud_cents]) -> i64[aud_cents] using", outline)
        self.assertIn(
            "fn settle[@Tenant](acct : iso Escrow@Open[@Tenant], fee : in i64[aud_cents]) -> iso Escrow@Settled[@Tenant] using [ClearingPort]",
            outline,
        )


if __name__ == "__main__":
    unittest.main()
