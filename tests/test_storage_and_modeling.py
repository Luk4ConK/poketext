"""Comprehensive tests for persistent SQLite storage and 3-Level Bayesian Opponent Modeler."""

from __future__ import annotations

import json
import math
import random
import tempfile
import threading
import unittest
from pathlib import Path

from poketext.modeling.opponent import (
    ARCHETYPE_NAMES,
    ARCHETYPES,
    GTO_BASELINE,
    NODE_ACTIONS,
    OpponentModeler,
)
from poketext.storage.db import (
    CANONICAL_NODES,
    EWMA_DECAY,
    SIZING_BUCKETS,
    STRENGTH_SCORES,
    PokerDatabase,
    normalize_action_group,
    sizing_bucket_for_frac,
)


def _sample_action(probs: dict[str, float], rng: random.Random) -> str:
    r = rng.random()
    cum = 0.0
    items = list(probs.items())
    for act, p in items[:-1]:
        cum += p
        if r <= cum:
            return act
    return items[-1][0]


def _simulate_hands_from_policy(
    db: PokerDatabase,
    player_id: str,
    policy: dict[str, dict[str, float]],
    num_hands: int,
    seed: int = 1234,
    hand_id_prefix: str = "h",
    hero_net_per_hand: float = 0.0,
    pot_bb: float = 10.0,
) -> None:
    """Record synthetic multi-street hands sampled from a per-node action policy."""
    rng = random.Random(seed)
    for i in range(num_hands):
        actions: list[dict] = []
        # Alternate preflop RFI vs facing open
        pf_node = "preflop_rfi" if (i % 2 == 0) else "preflop_vs_open"
        pf_act = _sample_action(policy[pf_node], rng)
        actions.append(
            {
                "player_id": player_id,
                "street": "preflop",
                "node_key": pf_node,
                "action": pf_act,
                "bet_frac_pot": 2.5 if pf_act == "raise" else 0.0,
                "effective_spr": 20.0,
                "decision_time_ms": 600.0 + rng.uniform(-100.0, 200.0),
                "is_hero": False,
            }
        )

        saw_flop = pf_act != "fold"
        final_street = "preflop"
        went_to_showdown = False
        board: list[str] = []

        # Occasionally face a 3-bet when raising preflop
        if pf_node == "preflop_rfi" and pf_act == "raise" and (i % 3 == 0):
            act3 = _sample_action(policy["preflop_vs_3bet"], rng)
            actions.append(
                {
                    "player_id": player_id,
                    "street": "preflop",
                    "node_key": "preflop_vs_3bet",
                    "action": act3,
                    "bet_frac_pot": 2.2 if act3 == "raise" else 0.0,
                    "effective_spr": 8.0,
                    "decision_time_ms": 800.0,
                    "is_hero": False,
                }
            )
            if act3 == "fold":
                saw_flop = False

        if saw_flop:
            final_street = "flop"
            board = ["As", "Kd", "7c"]
            flop_node = "flop_cbet" if pf_act == "raise" else "flop_vs_cbet"
            f_act = _sample_action(policy[flop_node], rng)
            actions.append(
                {
                    "player_id": player_id,
                    "street": "flop",
                    "node_key": flop_node,
                    "action": f_act,
                    "bet_frac_pot": 0.55 if f_act in ("bet", "raise") else 0.0,
                    "effective_spr": 6.0,
                    "decision_time_ms": 700.0,
                    "is_hero": False,
                }
            )

            if f_act != "fold":
                final_street = "turn"
                board = ["As", "Kd", "7c", "2s"]
                turn_node = "turn_barrel" if f_act in ("bet", "raise") else "turn_vs_bet"
                t_act = _sample_action(policy[turn_node], rng)
                actions.append(
                    {
                        "player_id": player_id,
                        "street": "turn",
                        "node_key": turn_node,
                        "action": t_act,
                        "bet_frac_pot": 0.75 if t_act in ("bet", "raise") else 0.0,
                        "effective_spr": 3.0,
                        "decision_time_ms": 900.0,
                        "is_hero": False,
                    }
                )

                if t_act != "fold":
                    final_street = "river"
                    board = ["As", "Kd", "7c", "2s", "9h"]
                    river_node = "river_bet" if t_act in ("bet", "raise") else "river_vs_bet"
                    r_act = _sample_action(policy[river_node], rng)
                    actions.append(
                        {
                            "player_id": player_id,
                            "street": "river",
                            "node_key": river_node,
                            "action": r_act,
                            "bet_frac_pot": 0.85 if r_act in ("bet", "raise") else 0.0,
                            "effective_spr": 1.5,
                            "decision_time_ms": 1100.0,
                            "is_hero": False,
                        }
                    )
                    if r_act != "fold":
                        went_to_showdown = True

        db.record_hand(
            hand_id=f"{hand_id_prefix}_{player_id}_{i}",
            table_id="tbl_sim",
            deal_id=i,
            board=board,
            pot_bb=pot_bb,
            rake_bb=0.0,
            final_street=final_street,
            went_to_showdown=went_to_showdown,
            hero_id="hero",
            villain_id=player_id,
            hero_net_bb=hero_net_per_hand,
            all_in_ev_bb=hero_net_per_hand,
            aivat_net_bb=hero_net_per_hand,
            actions=actions,
            saw_flop_players=["hero", player_id] if saw_flop else [],
            won_showdown_players=[player_id] if (went_to_showdown and i % 2 == 0) else [],
        )


class TestStorageAndModeling(unittest.TestCase):
    def test_sqlite_persistence_ewma_censoring_and_benchmarks(self) -> None:
        """Verify file-backed WAL SQLite persistence, exact EWMA decay, showdown censoring, and benchmarks."""
        self.assertEqual(sizing_bucket_for_frac(0.25), "small")
        self.assertEqual(sizing_bucket_for_frac(0.50), "medium")
        self.assertEqual(sizing_bucket_for_frac(0.90), "large")
        self.assertEqual(sizing_bucket_for_frac(1.35), "overbet")

        self.assertEqual(normalize_action_group("all_in", "river_bet"), "bet")
        self.assertEqual(normalize_action_group("all_in", "river_vs_bet"), "raise")
        self.assertEqual(normalize_action_group("all_in", "preflop_vs_3bet"), "raise")
        self.assertEqual(normalize_action_group("bet_75p", "flop_cbet"), "bet")
        self.assertEqual(normalize_action_group("raise_100p", "flop_vs_cbet"), "raise")

        with tempfile.TemporaryDirectory() as tmpdir:
            db_file = Path(tmpdir) / "nested" / "poketext_test.db"
            db = PokerDatabase(db_file)

            db.upsert_table(
                table_id="cash_100nl",
                game_type="nlhe_hu",
                small_blind=0.5,
                big_blind=1.0,
                ante=0.0,
                rake_pct=0.05,
                rake_cap_bb=3.0,
                no_flop_no_drop=True,
            )
            # Upsert update should overwrite cleanly
            db.upsert_table(
                table_id="cash_100nl",
                game_type="nlhe_6max",
                small_blind=0.5,
                big_blind=1.0,
                rake_pct=0.04,
                rake_cap_bb=2.5,
            )

            # Verify exact EWMA decay across 3 actions at (villain_a, flop_vs_cbet):
            # Step 1: fold -> fold_ewma = 1.0
            # Step 2: call -> fold_ewma = 0.96, call_ewma = 1.0
            # Step 3: fold -> fold_ewma = 0.96^2 + 1.0 = 1.9216, call_ewma = 0.96
            seq = ["fold", "call", "fold"]
            for idx, act in enumerate(seq):
                db.record_hand(
                    hand_id=f"ewma_h{idx}",
                    table_id="cash_100nl",
                    deal_id=idx,
                    board=["Ah", "Kd", "2c"],
                    pot_bb=12.0,
                    rake_bb=0.5,
                    final_street="flop",
                    went_to_showdown=False,
                    hero_id="hero",
                    villain_id="villain_a",
                    hero_net_bb=6.0 if act == "fold" else -6.0,
                    all_in_ev_bb=6.0 if act == "fold" else -6.0,
                    aivat_net_bb=5.5,
                    actions=[
                        {
                            "player_id": "villain_a",
                            "street": "flop",
                            "node_key": "flop_vs_cbet",
                            "action": act,
                            "bet_frac_pot": 0.0,
                            "effective_spr": 7.0,
                            "decision_time_ms": 500.0,
                            "is_hero": False,
                        }
                    ],
                )

            # Duplicate hand_id should be ignored idempotently
            db.record_hand(
                hand_id="ewma_h0",
                table_id="cash_100nl",
                deal_id=0,
                board=["Ah", "Kd", "2c"],
                pot_bb=12.0,
                rake_bb=0.5,
                final_street="flop",
                went_to_showdown=False,
                hero_id="hero",
                villain_id="villain_a",
                hero_net_bb=6.0,
                all_in_ev_bb=6.0,
                aivat_net_bb=5.5,
                actions=[
                    {
                        "player_id": "villain_a",
                        "street": "flop",
                        "node_key": "flop_vs_cbet",
                        "action": "fold",
                        "is_hero": False,
                    }
                ],
            )

            snap = db.get_player_snapshot("villain_a")
            fvsc = snap["node_stats"]["flop_vs_cbet"]
            self.assertAlmostEqual(fvsc["fold"]["count_total"], 2.0, places=6)
            self.assertAlmostEqual(fvsc["call"]["count_total"], 1.0, places=6)
            self.assertAlmostEqual(
                fvsc["fold"]["count_ewma"],
                EWMA_DECAY**2 + 1.0,
                places=6,
            )
            self.assertAlmostEqual(fvsc["call"]["count_ewma"], EWMA_DECAY, places=6)

            # Verify showdown censoring and sizing tells threshold (tell_flag only when shown_count >= 5)
            # Record 4 shown strong_nuts overbets + 6 censored overbets (caused_fold=True)
            for i in range(4):
                db.record_hand(
                    hand_id=f"sd_ob_{i}",
                    table_id="cash_100nl",
                    deal_id=100 + i,
                    board=["As", "Ks", "Qs", "2d", "3c"],
                    pot_bb=45.0,
                    rake_bb=2.0,
                    final_street="river",
                    went_to_showdown=True,
                    hero_id="hero",
                    villain_id="villain_ob",
                    hero_net_bb=-22.5,
                    all_in_ev_bb=-22.5,
                    aivat_net_bb=-20.0,
                    actions=[
                        {
                            "player_id": "villain_ob",
                            "street": "river",
                            "node_key": "river_bet",
                            "action": "all_in",
                            "bet_frac_pot": 1.50,
                            "effective_spr": 1.5,
                            "decision_time_ms": 1400.0,
                            "is_hero": False,
                            "caused_fold": False,
                        }
                    ],
                    showdowns=[
                        {
                            "player_id": "villain_ob",
                            "hole_cards": "JsTs",
                            "strength_bucket": "strong_nuts",
                            "final_bet_frac": 1.50,
                        }
                    ],
                )
            for i in range(6):
                db.record_hand(
                    hand_id=f"cens_ob_{i}",
                    table_id="cash_100nl",
                    deal_id=200 + i,
                    board=["As", "Ks", "Qs", "2d", "3c"],
                    pot_bb=20.0,
                    rake_bb=1.0,
                    final_street="river",
                    went_to_showdown=False,
                    hero_id="hero",
                    villain_id="villain_ob",
                    hero_net_bb=-10.0,
                    all_in_ev_bb=-10.0,
                    aivat_net_bb=-10.0,
                    actions=[
                        {
                            "player_id": "villain_ob",
                            "street": "river",
                            "node_key": "river_bet",
                            "action": "bet",
                            "bet_frac_pot": 1.40,
                            "effective_spr": 1.5,
                            "decision_time_ms": 1200.0,
                            "is_hero": False,
                            "caused_fold": True,
                        }
                    ],
                )

            modeler = OpponentModeler(db)
            prof_4 = modeler.get_profile("villain_ob")
            ob_4 = prof_4.sizing_tells["overbet"]
            self.assertEqual(ob_4.total_bets, 10)
            self.assertEqual(ob_4.shown_count, 4)
            self.assertEqual(ob_4.censored_count, 6)
            self.assertAlmostEqual(ob_4.censoring_rate, 0.6, places=6)
            self.assertIsNone(ob_4.tell_flag)  # Must stay None below 5 showdowns!

            # Add 5th shown strong_nuts overbet -> tell_flag should activate
            db.record_hand(
                hand_id="sd_ob_4",
                table_id="cash_100nl",
                deal_id=104,
                board=["As", "Ks", "Qs", "2d", "3c"],
                pot_bb=45.0,
                rake_bb=2.0,
                final_street="river",
                went_to_showdown=True,
                hero_id="hero",
                villain_id="villain_ob",
                hero_net_bb=-22.5,
                all_in_ev_bb=-22.5,
                aivat_net_bb=-20.0,
                actions=[
                    {
                        "player_id": "villain_ob",
                        "street": "river",
                        "node_key": "river_bet",
                        "action": "bet",
                        "bet_frac_pot": 1.50,
                        "effective_spr": 1.5,
                        "decision_time_ms": 1350.0,
                        "is_hero": False,
                    }
                ],
                showdowns=[
                    {
                        "player_id": "villain_ob",
                        "hole_cards": "AhAc",
                        "strength_bucket": "strong_nuts",
                        "final_bet_frac": 1.50,
                    }
                ],
            )
            prof_5 = modeler.get_profile("villain_ob")
            ob_5 = prof_5.sizing_tells["overbet"]
            self.assertEqual(ob_5.total_bets, 11)
            self.assertEqual(ob_5.shown_count, 5)
            self.assertEqual(ob_5.censored_count, 6)
            self.assertAlmostEqual(ob_5.censoring_rate, 6.0 / 11.0, places=6)
            self.assertAlmostEqual(ob_5.avg_shown_strength or 0.0, STRENGTH_SCORES["strong_nuts"], places=6)
            self.assertEqual(ob_5.tell_flag, "value_heavy")

            # Verify benchmark runs storage
            run_id = db.record_benchmark_run(
                name="ab_gto_vs_rnr",
                summary={
                    "hero_name": "HybridRNR",
                    "villain_name": "CallingStation",
                    "hands": 200,
                    "aivat": {"bb_per_100": 14.2},
                },
            )
            self.assertGreater(run_id, 0)

            # Close and reopen DB from disk to confirm full durability
            db.close()
            db2 = PokerDatabase(db_file)
            try:
                runs = db2.list_benchmark_runs(limit=5)
                self.assertEqual(len(runs), 1)
                self.assertEqual(runs[0]["id"], run_id)
                self.assertEqual(runs[0]["name"], "ab_gto_vs_rnr")
                self.assertEqual(runs[0]["hands"], 200)
                self.assertAlmostEqual(runs[0]["summary"]["aivat"]["bb_per_100"], 14.2, places=4)

                recent = db2.get_recent_hands(limit=5)
                self.assertEqual(len(recent), 5)
                self.assertIsInstance(recent[0]["board"], list)

                players = db2.list_players()
                pids = {p["player_id"] for p in players}
                self.assertIn("villain_a", pids)
                self.assertIn("villain_ob", pids)

                pool = db2.get_pool_priors()
                self.assertIn("flop_vs_cbet", pool)
                self.assertAlmostEqual(sum(pool["flop_vs_cbet"].values()), 1.0, places=6)
                self.assertIn("river_bet", pool)
                # all_in on river_bet normalized cleanly to 'bet'
                self.assertAlmostEqual(pool["river_bet"]["bet"], 1.0, places=6)
            finally:
                db2.close()

    def test_thread_safe_concurrent_writes_and_reads(self) -> None:
        """Verify PokerDatabase + OpponentModeler handle concurrent multithreaded access safely."""
        db = PokerDatabase(":memory:")
        modeler = OpponentModeler(db)
        errors: list[Exception] = []

        def worker(tid: int) -> None:
            try:
                for i in range(20):
                    db.record_hand(
                        hand_id=f"t{tid}_h{i}",
                        table_id="tbl_conc",
                        deal_id=tid * 100 + i,
                        board=["As", "7d", "2c"],
                        pot_bb=8.0,
                        rake_bb=0.0,
                        final_street="flop",
                        went_to_showdown=False,
                        hero_id="hero",
                        villain_id="shared_villain",
                        hero_net_bb=2.0,
                        all_in_ev_bb=2.0,
                        aivat_net_bb=2.0,
                        actions=[
                            {
                                "player_id": "shared_villain",
                                "street": "flop",
                                "node_key": "flop_vs_cbet",
                                "action": "fold" if i % 2 == 0 else "call",
                                "is_hero": False,
                            }
                        ],
                    )
                    _ = modeler.get_rnr_guidance("shared_villain", "flop_vs_cbet")
            except Exception as exc:  # pragma: no cover
                errors.append(exc)

        threads = [threading.Thread(target=worker, args=(t,)) for t in range(4)]
        for th in threads:
            th.start()
        for th in threads:
            th.join()

        self.assertEqual(errors, [])
        snap = db.get_player_snapshot("shared_villain")
        self.assertEqual(snap["hands_played"], 80)
        self.assertAlmostEqual(
            snap["node_stats"]["flop_vs_cbet"]["fold"]["count_total"]
            + snap["node_stats"]["flop_vs_cbet"]["call"]["count_total"],
            80.0,
            places=6,
        )
        db.close()

    def test_archetype_classification_and_hud_stats(self) -> None:
        """Verify Level-1 Dirichlet-Multinomial classifies Loose_Passive, Nit, LAG, GTO_Reg, TAG, Maniac."""
        # Sanity-check archetype table integrity
        self.assertEqual(set(ARCHETYPES.keys()), set(ARCHETYPE_NAMES))
        for arch, nodes in ARCHETYPES.items():
            self.assertEqual(set(nodes.keys()), set(CANONICAL_NODES))
            for nk, probs in nodes.items():
                self.assertEqual(set(probs.keys()), set(NODE_ACTIONS[nk]))
                self.assertAlmostEqual(sum(probs.values()), 1.0, places=6, msg=f"{arch}:{nk}")

        db = PokerDatabase(":memory:")
        modeler = OpponentModeler(db)

        cases = [
            ("p_lp", "Loose_Passive", 90, 101),
            ("p_nit", "Nit", 90, 202),
            ("p_lag", "LAG", 100, 303),
            ("p_gto", "GTO_Reg", 130, 404),
            ("p_tag", "TAG", 130, 505),
            ("p_maniac", "Maniac", 80, 606),
        ]

        profiles = {}
        for pid, expected_arch, n_hands, seed in cases:
            _simulate_hands_from_policy(db, pid, ARCHETYPES[expected_arch], n_hands, seed=seed)
            prof = modeler.get_profile(pid)
            profiles[expected_arch] = prof
            self.assertEqual(
                prof.dominant_archetype,
                expected_arch,
                msg=f"Expected {expected_arch}, got {prof.dominant_archetype} ({prof.archetype_probs})",
            )
            self.assertAlmostEqual(sum(prof.archetype_probs.values()), 1.0, places=6)
            self.assertGreater(prof.archetype_probs[expected_arch], 0.50)

            # JSON serializability of full profile and all dataclasses
            encoded = json.dumps(prof.to_dict())
            self.assertIn(expected_arch, encoded)
            self.assertEqual(set(prof.sizing_tells.keys()), set(SIZING_BUCKETS))
            self.assertEqual(
                set(prof.hud_stats.keys()),
                {
                    "vpip",
                    "pfr",
                    "vpip_pfr_gap",
                    "three_bet",
                    "fold_to_3bet",
                    "flop_cbet",
                    "fold_to_flop_cbet",
                    "wtsd",
                    "agg_freq",
                },
            )

        # HUD structural checks across archetypes
        self.assertGreater(profiles["Loose_Passive"].hud_stats["vpip_pfr_gap"], 0.30)
        self.assertLess(profiles["Nit"].hud_stats["vpip"], 0.25)
        self.assertGreater(profiles["LAG"].hud_stats["agg_freq"], profiles["Loose_Passive"].hud_stats["agg_freq"])
        self.assertGreater(profiles["Maniac"].hud_stats["three_bet"], profiles["Nit"].hud_stats["three_bet"])
        db.close()

    def test_confidence_scheduled_safe_rnr_gate(self) -> None:
        """Verify RNR gate stays at 0.0 on tiny samples / GTO players and unlocks > 0.2 on real leaks."""
        db = PokerDatabase(":memory:")
        modeler = OpponentModeler(db, prior_strength=18.0, p_max=0.65, kl_budget=0.25)

        # 1. Unknown player (0 hands) -> rnr_p == 0.0
        g_unknown = modeler.get_rnr_guidance("ghost", "flop_vs_cbet")
        self.assertEqual(g_unknown.rnr_p, 0.0)
        self.assertEqual(g_unknown.dominant_archetype, "GTO_Reg")
        self.assertEqual(g_unknown.gto_reference, GTO_BASELINE["flop_vs_cbet"])
        json.dumps(g_unknown.to_dict())

        # 2. Tiny sample size (5 hands of 100% fold to flop c-bet) -> rnr_p == 0.0
        for i in range(5):
            db.record_hand(
                hand_id=f"tiny_{i}",
                table_id="tbl",
                deal_id=i,
                board=["Ah", "Kd", "2c"],
                pot_bb=10.0,
                rake_bb=0.0,
                final_street="flop",
                went_to_showdown=False,
                hero_id="hero",
                villain_id="tiny_sample",
                hero_net_bb=5.0,
                all_in_ev_bb=5.0,
                aivat_net_bb=5.0,
                actions=[
                    {
                        "player_id": "tiny_sample",
                        "street": "flop",
                        "node_key": "flop_vs_cbet",
                        "action": "fold",
                        "is_hero": False,
                    }
                ],
            )
        g_tiny = modeler.get_rnr_guidance("tiny_sample", "flop_vs_cbet")
        self.assertEqual(g_tiny.rnr_p, 0.0)
        self.assertLessEqual(g_tiny.confidence_gap, 0.0)

        # 3. GTO-like player over 120 hands -> rnr_p == 0.0 across nodes
        _simulate_hands_from_policy(db, "gto_pro", GTO_BASELINE, num_hands=120, seed=777)
        for nk in ("preflop_rfi", "preflop_vs_open", "flop_cbet", "flop_vs_cbet"):
            g_gto = modeler.get_rnr_guidance("gto_pro", nk)
            self.assertEqual(
                g_gto.rnr_p,
                0.0,
                msg=f"GTO player should not trigger RNR on {nk}: {g_gto}",
            )

        # 4. Persistent leak: 80% fold to flop c-bet over 70 opportunities -> unlocks rnr_p > 0.2
        rng = random.Random(999)
        for i in range(70):
            r = rng.random()
            act = "fold" if r < 0.80 else ("call" if r < 0.96 else "raise")
            db.record_hand(
                hand_id=f"leak_{i}",
                table_id="tbl",
                deal_id=1000 + i,
                board=["Qs", "8d", "3c"],
                pot_bb=12.0,
                rake_bb=0.0,
                final_street="flop",
                went_to_showdown=False,
                hero_id="hero",
                villain_id="overfolder",
                hero_net_bb=6.0 if act == "fold" else -2.0,
                all_in_ev_bb=4.0,
                aivat_net_bb=4.0,
                actions=[
                    {
                        "player_id": "overfolder",
                        "street": "flop",
                        "node_key": "flop_vs_cbet",
                        "action": act,
                        "is_hero": False,
                    }
                ],
            )
        g_leak = modeler.get_rnr_guidance("overfolder", "flop_vs_cbet")
        self.assertGreater(g_leak.rnr_p, 0.20)
        self.assertLessEqual(g_leak.rnr_p, 0.65)
        self.assertGreater(g_leak.confidence_gap, 0.0)
        self.assertGreater(g_leak.villain_posterior["fold"], 0.65)

        # 5. Tight KL budget scales down rnr_p strictly, and 0.0 budget disables RNR
        g_tight_kl = modeler.get_rnr_guidance("overfolder", "flop_vs_cbet", kl_budget_remaining=0.05)
        self.assertGreater(g_tight_kl.rnr_p, 0.0)
        self.assertLess(g_tight_kl.rnr_p, g_leak.rnr_p)
        self.assertIn("kl_budget_scaled", g_tight_kl.reason)

        g_zero_kl = modeler.get_rnr_guidance("overfolder", "flop_vs_cbet", kl_budget_remaining=0.0)
        self.assertEqual(g_zero_kl.rnr_p, 0.0)
        db.close()

    def test_drift_detector_tilt_tightening_and_gear_shift(self) -> None:
        """Verify drift detection for tight-passive -> maniacal tilt, tightening down, and gear-shift damping."""
        db = PokerDatabase(":memory:")
        modeler = OpponentModeler(db)

        # Stationary Nit should NOT trigger a drift alert
        _simulate_hands_from_policy(db, "steady_nit", ARCHETYPES["Nit"], num_hands=100, seed=111)
        steady_prof = modeler.get_profile("steady_nit")
        self.assertIsNone(steady_prof.drift_alert)

        # Player shifts from tight-passive (75 hands) -> maniacal aggression (30 hands + big pot loss)
        tight_passive_policy = {
            "preflop_rfi": {"fold": 0.80, "call": 0.14, "raise": 0.06},
            "preflop_vs_open": {"fold": 0.72, "call": 0.25, "raise": 0.03},
            "preflop_vs_3bet": {"fold": 0.75, "call": 0.22, "raise": 0.03},
            "flop_cbet": {"check": 0.72, "bet": 0.28},
            "flop_vs_cbet": {"fold": 0.62, "call": 0.35, "raise": 0.03},
            "turn_barrel": {"check": 0.75, "bet": 0.25},
            "turn_vs_bet": {"fold": 0.64, "call": 0.33, "raise": 0.03},
            "river_bet": {"check": 0.78, "bet": 0.22},
            "river_vs_bet": {"fold": 0.68, "call": 0.30, "raise": 0.02},
        }
        _simulate_hands_from_policy(
            db,
            "tilter",
            tight_passive_policy,
            num_hands=75,
            seed=222,
            hand_id_prefix="phase1",
            hero_net_per_hand=0.5,
            pot_bb=8.0,
        )
        # Simulate losing two big pots then going full Maniac in recent EWMA hands
        _simulate_hands_from_policy(
            db,
            "tilter",
            ARCHETYPES["Maniac"],
            num_hands=30,
            seed=333,
            hand_id_prefix="phase2",
            hero_net_per_hand=35.0,  # villain loses 35bb/hand -> big_pots_lost & negative recent_net_bb_ewma
            pot_bb=70.0,
        )
        tilt_prof = modeler.get_profile("tilter")
        self.assertEqual(tilt_prof.drift_alert, "tilt_aggression_spike")
        self.assertGreater(tilt_prof.max_drift_score, 0.25)
        self.assertGreater(tilt_prof.big_pots_lost, 0)
        self.assertLess(tilt_prof.recent_net_bb_ewma, -25.0)
        # EWMA aggression at preflop_rfi should be far higher than long-term cumulative
        rfi_post = tilt_prof.node_posteriors["preflop_rfi"]
        self.assertGreater(rfi_post.ewma["raise"], rfi_post.cumulative["raise"] + 0.08)

        # Pure action-only shift (no big pot losses): tight-passive -> maniacal aggression
        _simulate_hands_from_policy(
            db,
            "action_tilter",
            tight_passive_policy,
            num_hands=75,
            seed=222,
            hand_id_prefix="ap1",
            hero_net_per_hand=0.0,
            pot_bb=8.0,
        )
        _simulate_hands_from_policy(
            db,
            "action_tilter",
            ARCHETYPES["Maniac"],
            num_hands=45,
            seed=333,
            hand_id_prefix="ap2",
            hero_net_per_hand=0.0,
            pot_bb=8.0,
        )
        action_tilt_prof = modeler.get_profile("action_tilter")
        self.assertEqual(action_tilt_prof.drift_alert, "tilt_aggression_spike")
        self.assertGreater(action_tilt_prof.max_drift_score, 0.30)

        # Player shifts from Maniac (75 hands) -> Nit (30 hands) -> tightening_down
        _simulate_hands_from_policy(
            db,
            "tightener",
            ARCHETYPES["Maniac"],
            num_hands=75,
            seed=444,
            hand_id_prefix="t1",
        )
        _simulate_hands_from_policy(
            db,
            "tightener",
            ARCHETYPES["Nit"],
            num_hands=30,
            seed=555,
            hand_id_prefix="t2",
        )
        tight_prof = modeler.get_profile("tightener")
        self.assertEqual(tight_prof.drift_alert, "tightening_down")
        self.assertGreater(tight_prof.max_drift_score, 0.30)

        # Lateral gear shift: switches flop_vs_cbet from high-fold to high-call (no net agg spike / tightening)
        for i in range(70):
            db.record_hand(
                hand_id=f"gs_1_{i}",
                table_id="tbl",
                deal_id=i,
                board=["Td", "7s", "2c"],
                pot_bb=10.0,
                rake_bb=0.0,
                final_street="flop",
                went_to_showdown=False,
                hero_id="hero",
                villain_id="shifter",
                hero_net_bb=1.0,
                all_in_ev_bb=1.0,
                aivat_net_bb=1.0,
                actions=[
                    {
                        "player_id": "shifter",
                        "street": "flop",
                        "node_key": "flop_vs_cbet",
                        "action": "fold" if (i % 10 < 8) else ("call" if i % 10 == 8 else "raise"),
                        "is_hero": False,
                    }
                ],
            )
        for i in range(30):
            db.record_hand(
                hand_id=f"gs_2_{i}",
                table_id="tbl",
                deal_id=100 + i,
                board=["Td", "7s", "2c"],
                pot_bb=10.0,
                rake_bb=0.0,
                final_street="flop",
                went_to_showdown=False,
                hero_id="hero",
                villain_id="shifter",
                hero_net_bb=0.0,
                all_in_ev_bb=0.0,
                aivat_net_bb=0.0,
                actions=[
                    {
                        "player_id": "shifter",
                        "street": "flop",
                        "node_key": "flop_vs_cbet",
                        "action": "call" if (i % 10 < 9) else "raise",
                        "is_hero": False,
                    }
                ],
            )
        gs_prof = modeler.get_profile("shifter")
        self.assertEqual(gs_prof.drift_alert, "gear_shift")

        # Verify 0.5x gear_shift damping in get_rnr_guidance when deviation clears ci95_radius
        gs_node = gs_prof.node_posteriors["flop_vs_cbet"]
        g_gs = modeler.get_rnr_guidance("shifter", "flop_vs_cbet", kl_budget_remaining=10.0)
        if gs_node.tv_distance > gs_node.ci95_radius:
            expected_undamped = min(
                modeler.p_max,
                max(0.0, (gs_node.tv_distance - gs_node.ci95_radius) / 0.25) * modeler.p_max,
            )
            self.assertAlmostEqual(g_gs.rnr_p, 0.5 * expected_undamped, places=6)
            self.assertIn("gear_shift_damped", g_gs.reason)
        db.close()


if __name__ == "__main__":
    unittest.main()
