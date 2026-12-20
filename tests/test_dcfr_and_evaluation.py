"""Mathematical verification of River DCFR Nash equilibrium and AIVAT Duplicate Matches."""

from __future__ import annotations

import unittest

from poketext.engine.cards import canonical_combo, card_from_str
from poketext.engine.ranges import HandRange
from poketext.engine.router import HybridDecisionRouter
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.evaluation.baselines import CallingStationBaseline, RouterAgent
from poketext.evaluation.match_runner import MatchConfig, run_duplicate_match


class TestDCFRAndEvaluation(unittest.TestCase):
    def test_clairvoyance_toy_river_exact_nash_equilibrium(self) -> None:
        """Verify DCFR hits the exact analytical Nash equilibrium of the Clairvoyance game.

        Board: 2c 3d 7h 9s Js (pot=10, stack=10, 1x pot bet only, no raises).
        OOP range: {AhAd (nuts, w=1), 4h5h (air, w=1)}
        IP range:  {KcKd (bluff-catcher, w=1)}

        Analytical Nash equilibrium:
            - OOP bets nuts 100%, bluffs air exactly 50% (1:2 bluff-to-value for pot bet)
            - IP calls bluff-catcher 50% (MDF = pot / (pot + bet) = 10 / 20 = 0.5)
            - Game value: OOP EV = 7.5, IP EV = 2.5, Exploitability = 0.0%
        """
        board = [card_from_str(c) for c in ("2c", "3d", "7h", "9s", "Js")]
        nuts = canonical_combo(card_from_str("Ah"), card_from_str("Ad"))
        air = canonical_combo(card_from_str("4h"), card_from_str("5h"))
        catcher = canonical_combo(card_from_str("Kc"), card_from_str("Kd"))

        oop_range = HandRange({nuts: 1.0, air: 1.0})
        ip_range = HandRange({catcher: 1.0})

        solver = RiverDCFRSolver(
            RiverSolverConfig(
                bet_sizes_pot=(1.0,),
                raise_sizes_pot=(),
                include_all_in=False,
                max_raises=1,
                iterations=600,
                target_exploitability_pct=0.01,
                check_every=50,
            )
        )
        res = solver.solve(
            board=board,
            oop_range=oop_range,
            ip_range=ip_range,
            pot_before_river=10.0,
            effective_stack=10.0,
            acting_player=0,
        )

        # Constant-sum invariant and exact Nash values
        self.assertAlmostEqual(res.oop_ev + res.ip_ev, 10.0, places=6)
        self.assertAlmostEqual(res.oop_ev, 7.5, delta=0.05)
        self.assertAlmostEqual(res.ip_ev, 2.5, delta=0.05)
        self.assertLess(res.exploitability_pct_pot, 0.05)

        nuts_strat, nuts_evs = res.combo_decision(nuts)
        air_strat, air_evs = res.combo_decision(air)

        # Nuts bets ~100%; Air bluffs ~50%
        bet_key = [k for k in nuts_strat if k != "check"][0]
        self.assertGreater(nuts_strat[bet_key], 0.98)
        self.assertAlmostEqual(air_strat[bet_key], 0.50, delta=0.025)
        # Nuts betting EV should be ~15.0; Air check & bluff EV should both be ~0.0 (indifference)
        self.assertAlmostEqual(nuts_evs[bet_key], 15.0, delta=0.15)
        self.assertAlmostEqual(air_evs["check"], 0.0, delta=0.1)
        self.assertAlmostEqual(air_evs[bet_key], 0.0, delta=0.15)

    def test_multi_combo_river_with_blockers_and_mid_river_facing_bet(self) -> None:
        board = [card_from_str(c) for c in ("As", "Kd", "7c", "2s", "9h")]
        dead = set(board)
        oop = HandRange.from_notation("AA,KK,QQ,76s,65s", dead_cards=dead)
        ip = HandRange.from_notation("JJ,TT,99,AJs,KQs", dead_cards=dead)

        solver = RiverDCFRSolver(
            RiverSolverConfig(
                bet_sizes_pot=(0.5, 1.0),
                raise_sizes_pot=(1.0,),
                max_raises=2,
                iterations=300,
                target_exploitability_pct=0.25,
                check_every=50,
            )
        )
        # Root at start of river (OOP acts)
        res_oop = solver.solve(
            board=board,
            oop_range=oop,
            ip_range=ip,
            pot_before_river=20.0,
            effective_stack=60.0,
            acting_player=0,
        )
        self.assertAlmostEqual(res_oop.oop_ev + res_oop.ip_ev, 20.0, places=6)
        self.assertLess(res_oop.exploitability_pct_pot, 0.30)

        # Mid-river root: OOP already bet 10 into 20, IP acts facing 10
        res_ip = solver.solve(
            board=board,
            oop_range=oop,
            ip_range=ip,
            pot_before_river=20.0,
            effective_stack=60.0,
            acting_player=1,
            c0_init=10.0,
            c1_init=0.0,
            raises_so_far=1,
        )
        self.assertAlmostEqual(res_ip.oop_ev + res_ip.ip_ev, 20.0, places=6)
        self.assertLess(res_ip.exploitability_pct_pot, 0.30)
        action_labels = {lbl for lbl, _ in res_ip.root_actions}
        self.assertIn("fold", action_labels)
        self.assertIn("call", action_labels)

    def test_duplicate_match_and_aivat_variance_reduction(self) -> None:
        hero = RouterAgent(
            HybridDecisionRouter(
                river_solver=RiverDCFRSolver(
                    RiverSolverConfig(iterations=60, time_budget_ms=150, max_combos_per_side=60)
                ),
                seed=77,
                equity_samples=80,
            ),
            agent_name="HybridTest",
        )
        villain = CallingStationBaseline(seed=88, equity_samples=60)
        cfg = MatchConfig(
            num_deals=40,
            duplicate=True,
            starting_stack_bb=100.0,
            seed=555,
            aivat_mc_samples=100,
        )
        summary, outcomes = run_duplicate_match(hero, villain, cfg)
        self.assertEqual(summary.hands, 80)
        self.assertEqual(summary.duplicate_pairs, 40)
        self.assertIsNotNone(summary.duplicate_paired)
        self.assertGreater(len(outcomes), 0)
        # AIVAT martingale control variate should materially reduce variance over raw bb/100
        self.assertGreater(summary.variance_reduction_aivat_vs_raw, 1.05)

        # Self-play symmetry check: CI should comfortably cover 0 bb/100
        p1 = CallingStationBaseline(seed=10, equity_samples=50)
        p2 = CallingStationBaseline(seed=20, equity_samples=50)
        self_sum, _ = run_duplicate_match(
            p1, p2, MatchConfig(num_deals=35, duplicate=True, seed=999, aivat_mc_samples=80)
        )
        assert self_sum.aivat_duplicate_paired is not None
        self.assertLessEqual(self_sum.aivat_duplicate_paired.ci95_low, 15.0)
        self.assertGreaterEqual(self_sum.aivat_duplicate_paired.ci95_high, -15.0)


if __name__ == "__main__":
    unittest.main()
