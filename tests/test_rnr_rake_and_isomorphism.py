"""Tests for 1,755 Isomorphic Flops, Rake-aware DCFR+, Exact RNR Proofs, and Flop/Turn solving."""

from __future__ import annotations

import itertools
import unittest

from poketext.engine.cards import canonical_combo, card_from_str
from poketext.engine.grid import build_strategy_grid_13x13
from poketext.engine.isomorphism import canonicalize_flop
from poketext.engine.postflop_solver import DepthLimitedPostflopSolver, PostflopDepthLimitedConfig
from poketext.engine.preflop import PreflopEngine
from poketext.engine.ranges import HandRange
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.protocol.schema import ActionEvent, ActionType, GameState, LegalAction, SeatState, Street


class TestRNRRakeAndIsomorphism(unittest.TestCase):
    def test_exact_1755_isomorphic_flops_exhaustive(self) -> None:
        """Exhaustively verify all C(52,3) = 22,100 flops collapse to EXACTLY 1,755 classes."""
        keys = {canonicalize_flop(f).key for f in itertools.combinations(range(52), 3)}
        self.assertEqual(len(keys), 1755)

        # Verify suit-isomorphic flops share the exact same key and round-trip combos losslessly
        f1 = canonicalize_flop([card_from_str("As"), card_from_str("Ks"), card_from_str("2d")])
        f2 = canonicalize_flop([card_from_str("Ah"), card_from_str("Kh"), card_from_str("2c")])
        self.assertEqual(f1.key, f2.key)
        self.assertEqual(f1.texture, "two_tone")
        combo = canonical_combo(card_from_str("Qs"), card_from_str("Js"))
        self.assertEqual(f1.unmap_combo(f1.map_combo(combo)), combo)

    def test_exact_rnr_exploits_overfolder_and_calling_station_on_clairvoyance(self) -> None:
        """Prove DCFR+ RNR mathematically shifts bluffing in the optimal direction."""
        board = [card_from_str(c) for c in ("2c", "3d", "7h", "9s", "Js")]
        nuts = canonical_combo(card_from_str("Ah"), card_from_str("Ad"))
        air = canonical_combo(card_from_str("4h"), card_from_str("5h"))
        catcher = canonical_combo(card_from_str("Kc"), card_from_str("Kd"))

        oop_r = HandRange({nuts: 1.0, air: 1.0})
        ip_r = HandRange({catcher: 1.0})
        solver = RiverDCFRSolver(
            RiverSolverConfig(
                bet_sizes_pot=(1.0,),
                raise_sizes_pot=(),
                include_all_in=False,
                max_raises=1,
                iterations=500,
                target_exploitability_pct=0.02,
                check_every=50,
            )
        )

        # 1. Pure GTO baseline (rnr_p = 0)
        res_gto = solver.solve(board, oop_r, ip_r, 10.0, 10.0, acting_player=0, rnr_p=0.0)
        gto_air_bet = res_gto.combo_decision(air)[0]["bet_100p"]
        self.assertAlmostEqual(gto_air_bet, 0.50, delta=0.025)
        self.assertAlmostEqual(res_gto.oop_ev, 7.5, delta=0.05)

        # 2. Over-folding Nit (folds 90%, calls 10%) with rnr_p = 0.65 -> OOP should bluff ~100%!
        res_nit = solver.solve(
            board,
            oop_r,
            ip_r,
            10.0,
            10.0,
            acting_player=0,
            rnr_p=0.65,
            villain_action_bias={"fold": 0.90, "call": 0.10},
        )
        nit_air_bet = res_nit.combo_decision(air)[0]["bet_100p"]
        self.assertGreater(nit_air_bet, 0.95)
        # Exact analytical RNR value: P(call) = 0.65*0.10 + 0.35*1.0 = 0.415 -> EV = 0.5*(14.15 + 1.70) = 7.925
        self.assertAlmostEqual(res_nit.oop_ev, 7.925, delta=0.03)
        self.assertIsNotNone(res_nit.gto_safety_exploitability_pct)

        # 3. Calling Station (folds 10%, calls 90%) with rnr_p = 0.65 -> OOP should stop bluffing (~0%)!
        res_cs = solver.solve(
            board,
            oop_r,
            ip_r,
            10.0,
            10.0,
            acting_player=0,
            rnr_p=0.65,
            villain_action_bias={"fold": 0.10, "call": 0.90},
        )
        cs_air_bet = res_cs.combo_decision(air)[0]["bet_100p"]
        cs_nuts_bet = res_cs.combo_decision(nuts)[0]["bet_100p"]
        self.assertLess(cs_air_bet, 0.05)
        self.assertGreater(cs_nuts_bet, 0.98)
        # Exact analytical RNR value: P(call) = 0.65*0.90 + 0.35*0.0 = 0.585 -> EV = 0.5*15.85 = 7.925
        self.assertAlmostEqual(res_cs.oop_ev, 7.925, delta=0.03)

    def test_rake_aware_dcfr_reduces_total_ev_and_converges(self) -> None:
        board = [card_from_str(c) for c in ("As", "Kd", "7c", "2s", "9h")]
        dead = set(board)
        oop = HandRange.from_notation("AA,KK,76s,65s", dead_cards=dead)
        ip = HandRange.from_notation("QQ,JJ,TT,AJs", dead_cards=dead)
        solver = RiverDCFRSolver(
            RiverSolverConfig(iterations=250, target_exploitability_pct=0.2, check_every=50)
        )
        res_raked = solver.solve(
            board, oop, ip, 20.0, 40.0, acting_player=0, rake_pct=0.05, rake_cap=3.0
        )
        # Sum of EVs must be strictly less than unraked pot (20.0) by expected rake
        self.assertLess(res_raked.oop_ev + res_raked.ip_ev, 19.5)
        self.assertLess(res_raked.exploitability_pct_pot, 0.35)

    def test_depth_limited_flop_isomorphic_cache_and_turn_grid(self) -> None:
        dl = DepthLimitedPostflopSolver(
            PostflopDepthLimitedConfig(
                flop_iterations=80,
                turn_iterations=80,
                flop_runouts=80,
                max_combos_per_side=30,
                time_budget_ms=3000,
            )
        )
        b_flop1 = [card_from_str(c) for c in ("As", "Ks", "2d")]
        b_flop2 = [card_from_str(c) for c in ("Ah", "Kh", "2c")]  # Suit-isomorphic!
        oop1 = HandRange.from_notation("AA,KK,QQ,76s", dead_cards=set(b_flop1))
        ip1 = HandRange.from_notation("JJ,TT,AJs,KQs", dead_cards=set(b_flop1))
        oop2 = HandRange.from_notation("AA,KK,QQ,76s", dead_cards=set(b_flop2))
        ip2 = HandRange.from_notation("JJ,TT,AJs,KQs", dead_cards=set(b_flop2))

        res1, k1, hit1 = dl.solve_flop(b_flop1, oop1, ip1, 10.0, 40.0, acting_player=0, range_tag="t1")
        res2, k2, hit2 = dl.solve_flop(b_flop2, oop2, ip2, 10.0, 40.0, acting_player=0, range_tag="t1")
        self.assertEqual(k1, k2)
        self.assertFalse(hit1)
        self.assertTrue(hit2)
        self.assertLess(res1.exploitability_pct_pot, 1.0)

        # Turn solve + 13x13 grid
        b_turn = [card_from_str(c) for c in ("As", "Ks", "2d", "7c")]
        res_t = dl.solve_turn(
            b_turn,
            HandRange.from_notation("AA,KK,QQ,76s", dead_cards=set(b_turn)),
            HandRange.from_notation("JJ,TT,AJs,KQs", dead_cards=set(b_turn)),
            15.0,
            40.0,
            acting_player=0,
        )
        grid = build_strategy_grid_13x13(res_t)
        self.assertEqual(len(grid), 13)
        self.assertEqual(len(grid[0]), 13)
        self.assertTrue(grid[0][0]["in_range"])  # AA is at (0, 0)

    def test_preflop_rake_and_bunching_adjustments(self) -> None:
        pf = PreflopEngine()
        seats = (
            SeatState(0, "p0", 99.0, 1.0, 1.0, True, False),
            SeatState(1, "p1", 97.5, 2.5, 2.5, True, False),
        )
        legal = (
            LegalAction(ActionType.FOLD, 0.0, 0.0),
            LegalAction(ActionType.CALL, 2.5, 2.5),
            LegalAction(ActionType.RAISE, 8.0, 100.0),
        )
        actions = (ActionEvent(Street.PREFLOP, 1, ActionType.RAISE, 2.5),)
        st_no_rake = GameState(
            hand_id="pf1",
            street=Street.PREFLOP,
            hero_seat=0,
            button_seat=1,
            hole_cards=("9s", "8s"),
            board=(),
            seats=seats,
            actions=actions,
            legal_actions=legal,
            rake_pct=0.0,
        )
        st_high_rake = GameState(
            hand_id="pf2",
            street=Street.PREFLOP,
            hero_seat=0,
            button_seat=1,
            hole_cards=("9s", "8s"),
            board=(),
            seats=seats,
            actions=actions,
            legal_actions=legal,
            rake_pct=0.06,
        )
        d0 = pf.evaluate(st_no_rake)
        d6 = pf.evaluate(st_high_rake)
        self.assertGreater(d0.strategy.get("call", 0.0), d6.strategy.get("call", 0.0))


if __name__ == "__main__":
    unittest.main()
