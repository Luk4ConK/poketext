"""Unit & integration tests for 2-to-9 player Custom Tables, Side Pots, Manual Deck, Undo, and Live RTA."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from poketext.engine.postflop_solver import DepthLimitedPostflopSolver, PostflopDepthLimitedConfig
from poketext.engine.router import HybridDecisionRouter
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.modeling.opponent import OpponentModeler
from poketext.server.custom_table import CustomTableManager
from poketext.storage.db import PokerDatabase


def _make_manager(db: PokerDatabase | None = None) -> CustomTableManager:
    modeler = OpponentModeler(db) if db is not None else None
    router = HybridDecisionRouter(
        river_solver=RiverDCFRSolver(
            RiverSolverConfig(iterations=60, time_budget_ms=180, max_combos_per_side=50)
        ),
        postflop_solver=DepthLimitedPostflopSolver(
            PostflopDepthLimitedConfig(
                flop_iterations=40,
                turn_iterations=50,
                flop_runouts=50,
                max_combos_per_side=40,
                time_budget_ms=180,
            )
        ),
        opponent_modeler=modeler,
        enable_rnr=True,
        enable_depth_limited_postflop=True,
        seed=2026,
    )
    return CustomTableManager(
        ai_router=router,
        advisor_router=router,
        db=db,
        opponent_modeler=modeler,
        seed=2026,
    )


class TestCustomMultiPlayerTable(unittest.TestCase):
    def test_dynamic_add_remove_up_to_9_players_and_positions(self) -> None:
        mgr = _make_manager()
        tbl = mgr.create_table({"preset": "hu_100bb"})
        sid = tbl["session_id"]
        self.assertEqual(tbl["num_seats"], 2)

        # Dynamically add players up to 9-max
        for i in range(3, 10):
            tbl = mgr.add_player(
                sid,
                {
                    "player_id": f"Added_{i}",
                    "controller": "bot_tag",
                    "stack_bb": 100.0 + i * 5.0,
                    "redeal": True,
                },
            )
            self.assertEqual(tbl["num_seats"], i)

        positions = [s["position"] for s in tbl["seats"]]
        self.assertEqual(positions, ["BTN", "SB", "BB", "UTG", "UTG+1", "MP", "LJ", "HJ", "CO"])

        # Reject 10th player
        with self.assertRaises(ValueError):
            mgr.add_player(sid, {"player_id": "TooMany", "controller": "manual"})

        # Remove a seat -> 8 players
        tbl = mgr.remove_player(sid, 4, redeal=True)
        self.assertEqual(tbl["num_seats"], 8)

    def test_100_percent_manual_6max_simulation_board_undo_showdown_and_db(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            db = PokerDatabase(Path(tmpdir) / "custom_test.db")
            mgr = _make_manager(db)
            try:
                tbl = mgr.create_table({"preset": "sixmax_manual"})
                sid = tbl["session_id"]
                self.assertEqual(tbl["num_seats"], 6)
                self.assertEqual(tbl["deck_mode"], "manual")
                # Must pause waiting for Hero's manual cards!
                self.assertEqual(tbl["awaiting_cards"], "hero_cards")

                # Assign Hero exact cards AsKs
                tbl = mgr.set_cards(sid, {"target": "hero_cards", "cards": ["As", "Ks"]})
                self.assertIsNone(tbl["awaiting_cards"])
                self.assertEqual(tbl["seats"][0]["cards"], ["As", "Ks"])
                # UTG (seat 3) acts first preflop in 6-max when BTN=0!
                self.assertEqual(tbl["actor_seat"], 3)

                # UTG raises to 3bb, HJ folds, CO folds, Hero (BTN) calls, SB folds, BB folds -> HU Flop!
                tbl = mgr.apply_action(sid, "raise", 3.0)
                self.assertEqual(tbl["actor_seat"], 4)
                # Test Undo!
                tbl = mgr.undo(sid)
                self.assertEqual(tbl["actor_seat"], 3)
                # Re-apply UTG raise 3bb
                tbl = mgr.apply_action(sid, "raise", 3.0)
                tbl = mgr.apply_action(sid, "fold", 0.0)  # HJ
                tbl = mgr.apply_action(sid, "fold", 0.0)  # CO
                # Now Hero (seat 0, BTN) acts — live RTA advisor MUST be populated!
                self.assertEqual(tbl["actor_seat"], 0)
                self.assertIsNotNone(tbl["advisor"])
                self.assertEqual(tbl["advisor"]["engine_tier"], "preflop_lookup")

                tbl = mgr.apply_action(sid, "call", 3.0)  # Hero calls
                tbl = mgr.apply_action(sid, "fold", 0.0)  # SB folds
                tbl = mgr.apply_action(sid, "fold", 0.0)  # BB folds

                # Street advances to Flop -> pauses awaiting manual flop cards!
                self.assertEqual(tbl["street"], "flop")
                self.assertEqual(tbl["awaiting_cards"], "flop")

                # Enter exact manual flop: Ah 7d 2c (reject duplicate As!)
                with self.assertRaises(ValueError):
                    mgr.set_cards(sid, {"target": "flop", "cards": ["As", "7d", "2c"]})
                tbl = mgr.set_cards(sid, {"target": "flop", "cards": ["Ah", "7d", "2c"]})
                self.assertIsNone(tbl["awaiting_cards"])
                self.assertEqual(tbl["board"], ["Ah", "7d", "2c"])

                # Postflop HU (BTN vs UTG): UTG (seat 3) acts first OOP!
                self.assertEqual(tbl["actor_seat"], 3)
                tbl = mgr.apply_action(sid, "check", 0.0)
                # Hero (BTN) acts with live Flop DCFR+ advisor!
                self.assertEqual(tbl["actor_seat"], 0)
                self.assertIsNotNone(tbl["advisor"])
                self.assertEqual(tbl["advisor"]["engine_tier"], "flop_depth_limited_dcfr")

                # Check down to showdown
                tbl = mgr.apply_action(sid, "check", 0.0)  # Flop ends -> awaits turn
                self.assertEqual(tbl["awaiting_cards"], "turn")
                tbl = mgr.set_cards(sid, {"target": "turn", "cards": ["9s"]})
                tbl = mgr.apply_action(sid, "check", 0.0)
                tbl = mgr.apply_action(sid, "check", 0.0)  # Turn ends -> awaits river
                self.assertEqual(tbl["awaiting_cards"], "river")
                tbl = mgr.set_cards(sid, {"target": "river", "cards": ["3d"]})
                tbl = mgr.apply_action(sid, "check", 0.0)
                self.assertEqual(tbl["advisor"]["engine_tier"], "dcfr_river_solver")
                tbl = mgr.apply_action(sid, "check", 0.0)

                # Showdown reached with UTG cards still hidden -> awaits manual reveal!
                self.assertEqual(tbl["awaiting_cards"], "showdown")
                tbl = mgr.resolve_showdown(sid, {"seat_cards": {"3": ["Qh", "Qd"]}})
                self.assertTrue(tbl["finished"])
                self.assertGreater(tbl["seats"][0]["net_bb_last_hand"], 0.0)
                self.assertIn("Hero_MesaReal", tbl["winner_summary"])

                # Verify SQLite persisted actions & showdown for UTG!
                snap = db.get_player_snapshot("Jugador_UTG")
                self.assertGreaterEqual(snap["hands_played"], 1)
            finally:
                db.close()

    def test_exact_3way_side_pot_settlement_with_unequal_stacks(self) -> None:
        """Verify 3-way all-in side pots with short stack winning Main Pot and medium stack winning Side Pot."""
        mgr = _make_manager()
        tbl = mgr.create_table(
            {
                "name": "SidePot Test",
                "deck_mode": "manual",
                "rake_pct": 0.0,
                "button_seat": 0,
                "hero_seat": 0,
                "initial_board": ["2c", "5d", "9h", "Js", "3c"],
                "initial_pot_bb": 0.0,
                "seats": [
                    # Seat 0 (BTN): short stack 20bb, holds Aces (wins Main Pot 60bb!)
                    {"player_id": "Short_AA", "controller": "human", "stack_bb": 20.0, "hole_cards": ["As", "Ah"]},
                    # Seat 1 (SB): medium stack 50bb, holds Kings (wins Side Pot 60bb!)
                    {"player_id": "Med_KK", "controller": "manual", "stack_bb": 50.0, "hole_cards": ["Ks", "Kh"]},
                    # Seat 2 (BB): deep stack 100bb, holds Queens (loses both, gets 50bb uncalled back!)
                    {"player_id": "Deep_QQ", "controller": "manual", "stack_bb": 100.0, "hole_cards": ["Qs", "Qh"]},
                ],
            }
        )
        sid = tbl["session_id"]
        # Everyone goes all-in on the river! (Postflop order: SB(1), BB(2), BTN(0))
        self.assertEqual(tbl["actor_seat"], 1)
        tbl = mgr.apply_action(sid, "all_in", 50.0)
        tbl = mgr.apply_action(sid, "all_in", 100.0)
        tbl = mgr.apply_action(sid, "call", 20.0)
        self.assertTrue(tbl["finished"])
        # Main pot = 20*3 = 60bb -> Short_AA (stack 60bb, net +40bb)
        # Side pot = 30*2 = 60bb -> Med_KK (stack 60bb, net +10bb)
        # Uncalled 50bb returned -> Deep_QQ (stack 50bb, net -50bb)
        self.assertAlmostEqual(tbl["seats"][0]["stack_bb"], 60.0, places=2)
        self.assertAlmostEqual(tbl["seats"][1]["stack_bb"], 60.0, places=2)
        self.assertAlmostEqual(tbl["seats"][2]["stack_bb"], 50.0, places=2)
        self.assertEqual(len(tbl["side_pots"]), 2)
        # Undo stack must be cleared once hand finishes
        self.assertFalse(tbl["can_undo"])

    def test_folded_biggest_contributor_dead_money_manual_sidepot_and_straddle_flag(self) -> None:
        """Verify Codex QA edge cases: folded excess dead money, manual side-pot winner, and 3-handed straddle."""
        mgr = _make_manager()
        # 3-handed table with straddle=True must report straddle_active=False
        t3 = mgr.create_table(
            {
                "deck_mode": "manual",
                "rake_pct": 0.0,
                "straddle": True,
                "initial_board": ["2c", "5d", "9h", "Js", "3c"],
                "initial_pot_bb": 0.0,
                "seats": [
                    {"player_id": "P0_Short", "controller": "human", "stack_bb": 20.0, "hole_cards": ["As", "Ah"]},
                    {"player_id": "P1_Med", "controller": "manual", "stack_bb": 50.0},
                    {"player_id": "P2_Deep", "controller": "manual", "stack_bb": 100.0},
                ],
            }
        )
        self.assertFalse(t3["straddle_active"])
        sid = t3["session_id"]
        # P1 all-in 50, P2 all-in 100, P0 calls 20 -> awaits showdown with hidden P1 & P2 cards
        mgr.apply_action(sid, "all_in", 50.0)
        mgr.apply_action(sid, "all_in", 100.0)
        t3 = mgr.apply_action(sid, "call", 20.0)
        self.assertEqual(t3["awaiting_cards"], "showdown")
        # Force P0_Short as manual winner: P0 is NOT eligible for Side Pot #1 (P1 vs P2), must not crash!
        t3 = mgr.resolve_showdown(sid, {"winner_seat": 0})
        self.assertTrue(t3["finished"])
        # Exact chip conservation: 20 + 50 + 100 = 170bb preserved across stacks!
        self.assertAlmostEqual(sum(s["stack_bb"] for s in t3["seats"]), 170.0, places=2)

        # Now test folded highest contributor dead money (P2 commits 80 then folds to a raise? Simulate via direct commit):
        t_fold = mgr.create_table(
            {
                "deck_mode": "manual",
                "rake_pct": 0.0,
                "initial_board": ["2c", "5d", "9h", "Js", "3c"],
                "initial_pot_bb": 0.0,
                "seats": [
                    {"player_id": "L0", "controller": "human", "stack_bb": 50.0, "hole_cards": ["As", "Ah"]},
                    {"player_id": "L1", "controller": "manual", "stack_bb": 50.0, "hole_cards": ["Ks", "Kh"]},
                    {"player_id": "F2", "controller": "manual", "stack_bb": 100.0, "hole_cards": ["4c", "4d"]},
                ],
            }
        )
        sess = mgr.sessions[t_fold["session_id"]]
        sess.seats[0].committed_total, sess.seats[0].stack = 50.0, 0.0
        sess.seats[1].committed_total, sess.seats[1].stack = 50.0, 0.0
        sess.seats[2].committed_total, sess.seats[2].stack, sess.seats[2].in_hand = 100.0, 0.0, False
        mgr._finish_hand(sess)
        # All 200bb (including F2's 50bb excess above live cap) must go to L0 (zero chips lost!)
        self.assertAlmostEqual(sess.seats[0].stack, 200.0, places=2)
        self.assertAlmostEqual(sum(s.stack for s in sess.seats), 200.0, places=2)

    def test_strict_fog_of_war_and_continuous_step_simulation(self) -> None:
        """Verify opponents' cards are NEVER revealed before showdown and step_simulation advances 1 action at a time."""
        mgr = _make_manager()
        tbl = mgr.create_table({"preset": "live_6max_autopilot"})
        sid = tbl["session_id"]
        self.assertTrue(tbl["step_mode"])
        self.assertTrue(tbl["pending_bot_step"])

        # Hero sees own 2 real cards; EVERY opponent MUST show hidden ['??', '??']!
        for s in tbl["seats"]:
            if s["is_hero"]:
                self.assertEqual(len(s["cards"]), 2)
                self.assertNotEqual(s["cards"], ["??", "??"])
            else:
                self.assertEqual(s["cards"], ["??", "??"])
                self.assertFalse(s["has_known_cards"])

        # Assigning cards to an opponent mid-hand must be rejected!
        with self.assertRaises(ValueError):
            mgr.update_player(sid, 1, {"hole_cards": ["2c", "2d"]})

        # Step 1 opponent action at a time -> verify exactly 1 action appended per step
        prev_actions = len(tbl["actions"])
        tbl = mgr.step_simulation(sid)
        self.assertEqual(len(tbl["actions"]), prev_actions + 1)
        self.assertIsNotNone(tbl["last_acted_seat"])
        self.assertGreaterEqual(len(tbl["event_feed"]), 2)

        # Toggle Hero Autopilot ON and step continuously through at least 1 complete hand + auto next hand!
        tbl = mgr.update_options(sid, {"hero_autopilot": True})
        self.assertTrue(tbl["hero_autopilot"])
        saw_finish = False
        for _ in range(60):
            tbl = mgr.step_simulation(sid, auto_next_hand=True)
            if tbl["finished"]:
                saw_finish = True
            if tbl["hand_number"] >= 2:
                break
        self.assertTrue(saw_finish or tbl["hand_number"] >= 2)
        self.assertGreaterEqual(tbl["hand_number"], 2)

    def test_custom_table_http_endpoints_end_to_end(self) -> None:
        """Verify all /v1/custom-table/* HTTP routes work cleanly against DecisionHTTPServer."""
        import json
        import threading
        import urllib.request
        from poketext.server.api import create_decision_server

        with tempfile.TemporaryDirectory() as tmpdir:
            db = PokerDatabase(Path(tmpdir) / "http_custom.db")
            modeler = OpponentModeler(db)
            router = HybridDecisionRouter(
                river_solver=RiverDCFRSolver(
                    RiverSolverConfig(iterations=50, time_budget_ms=150, max_combos_per_side=45)
                ),
                postflop_solver=DepthLimitedPostflopSolver(
                    PostflopDepthLimitedConfig(
                        flop_iterations=35,
                        turn_iterations=40,
                        flop_runouts=40,
                        max_combos_per_side=35,
                        time_budget_ms=150,
                    )
                ),
                opponent_modeler=modeler,
                enable_rnr=True,
                enable_depth_limited_postflop=True,
                seed=2026,
            )
            srv = create_decision_server(
                host="127.0.0.1", port=0, router=router, db=db, opponent_modeler=modeler
            )
            port = srv.server_address[1]
            t = threading.Thread(target=srv.serve_forever, daemon=True)
            t.start()
            base = f"http://127.0.0.1:{port}"

            def post(path: str, body: dict) -> dict:
                req = urllib.request.Request(
                    f"{base}{path}",
                    data=json.dumps(body).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req, timeout=15) as r:
                    return json.loads(r.read().decode("utf-8"))

            try:
                with urllib.request.urlopen(f"{base}/v1/custom-table/presets", timeout=5) as r:
                    presets = json.loads(r.read().decode("utf-8"))["presets"]
                self.assertIn("sixmax_manual", presets)
                self.assertIn("ninemax_fullring", presets)

                # Create 6-max manual table
                tbl = post("/v1/custom-table/create", {"preset": "sixmax_manual"})
                sid = tbl["session_id"]
                self.assertEqual(tbl["num_seats"], 6)
                self.assertEqual(tbl["awaiting_cards"], "hero_cards")

                # Add 7th player dynamically!
                tbl = post(
                    "/v1/custom-table/players/add",
                    {"session_id": sid, "player_id": "Extra_7", "controller": "manual", "stack_bb": 130.0, "redeal": True},
                )
                self.assertEqual(tbl["num_seats"], 7)

                # Update seat 1 name & stack
                tbl = post(
                    "/v1/custom-table/players/update",
                    {"session_id": sid, "seat": 1, "player_id": "Shark_SB", "stack_bb": 200.0},
                )
                self.assertEqual(tbl["seats"][1]["player_id"], "Shark_SB")

                # Auto-deal hero cards & fold everyone to Hero -> quick hand finish
                tbl = post("/v1/custom-table/cards", {"session_id": sid, "target": "hero_cards", "auto_deal": True})
                self.assertIsNone(tbl["awaiting_cards"])

                # Apply one action then undo
                actor_before = tbl["actor_seat"]
                tbl = post("/v1/custom-table/action", {"session_id": sid, "action": "fold", "amount": 0.0})
                self.assertTrue(tbl["can_undo"])
                tbl = post("/v1/custom-table/undo", {"session_id": sid})
                self.assertEqual(tbl["actor_seat"], actor_before)

                # Remove 7th player -> back to 6
                tbl = post("/v1/custom-table/players/remove", {"session_id": sid, "seat": 6, "redeal": True})
                self.assertEqual(tbl["num_seats"], 6)

                # Rotate next hand in auto mode
                tbl = post("/v1/custom-table/next-hand", {"session_id": sid, "deck_mode": "auto"})
                self.assertEqual(tbl["button_seat"], 1)

                # Verify new live-replication HTTP endpoints: /sessions, /live-patch, /sit-out, /rebuy, /swap
                with urllib.request.urlopen(f"{base}/v1/custom-table/sessions", timeout=5) as r:
                    sess_list = json.loads(r.read().decode("utf-8"))["sessions"]
                self.assertTrue(any(x["session_id"] == sid for x in sess_list))

                hand_before = tbl["hand_number"]
                patched = post(
                    "/v1/custom-table/live-patch",
                    {
                        "session_id": sid,
                        "apply_mode": "next_hand",
                        "rules": {"ante": 0.2, "rake_pct": 0.04},
                        "add_players": [{"player_id": "Bot_Joiner", "controller": "bot_lag", "stack_bb": 140.0}],
                        "update_seats": [{"seat": 2, "add_bb": 25.0}],
                    },
                )
                # Active hand MUST NOT be interrupted or reset!
                self.assertEqual(patched["hand_number"], hand_before)
                self.assertEqual(patched["num_seats"], 7)
                self.assertTrue(patched["seats"][6]["waiting_for_next_hand"])
                self.assertAlmostEqual(patched["pending_rules"]["ante"], 0.2, places=3)
                self.assertGreater(patched["state_version"], tbl["state_version"])

                # Direct seat lifecycle endpoints
                so = post("/v1/custom-table/players/sit-out", {"session_id": sid, "seat": 3, "sitting_out": True})
                self.assertTrue(so["seats"][3]["sitting_out"])
                self.assertEqual(so["hand_number"], hand_before)

                rb = post(
                    "/v1/custom-table/players/rebuy",
                    {"session_id": sid, "seat": 4, "set_stack_bb": 175.0, "apply_mode": "immediate"},
                )
                self.assertAlmostEqual(rb["seats"][4]["stack_bb"], 175.0, places=2)
                self.assertEqual(rb["hand_number"], hand_before)

                sw = post(
                    "/v1/custom-table/players/swap",
                    {
                        "session_id": sid,
                        "seat": 5,
                        "player_id": "Swapped_Reg",
                        "controller": "bot_tag",
                        "stack_bb": 120.0,
                        "apply_mode": "next_hand",
                    },
                )
                self.assertEqual(sw["hand_number"], hand_before)
                # Next hand applies queued ante, joiner, sit-out, and swap seamlessly!
                nxt = post("/v1/custom-table/next-hand", {"session_id": sid})
                self.assertEqual(nxt["hand_number"], hand_before + 1)
                self.assertAlmostEqual(nxt["ante"], 0.2, places=3)
                self.assertEqual(nxt["pending_rules"], {})
                self.assertEqual(nxt["seats"][5]["player_id"], "Swapped_Reg")
                self.assertFalse(nxt["seats"][6]["waiting_for_next_hand"])
                self.assertFalse(nxt["seats"][3]["in_hand"])  # Sit-out seat skipped!
                self.assertEqual(nxt["seats"][3]["position"], "OUT")
            finally:
                srv.shutdown()
                srv.server_close()
                db.close()

    def test_non_blocking_mid_hand_mutations_and_seat_lifecycle(self) -> None:
        """Verify live mid-hand add/remove/sit-out/rebuy/swap/rules NEVER interrupt an active hand."""
        mgr = _make_manager()
        tbl = mgr.create_table(
            {
                "preset": "sixmax_mixed",
                "step_mode": True,
                "dynamic_ecosystem": False,
            }
        )
        sid = tbl["session_id"]
        h0 = tbl["hand_number"]
        v0 = tbl["state_version"]
        self.assertEqual(tbl["num_seats"], 6)

        # Step once so hand #1 is clearly underway
        tbl = mgr.step_simulation(sid)
        self.assertEqual(tbl["hand_number"], h0)
        actions_before = len(tbl["actions"])

        # 1. Add player mid-hand -> NEVER resets hand; sits waiting for next hand
        tbl = mgr.add_player(sid, {"player_id": "MidJoin_7", "controller": "bot_lag", "stack_bb": 130.0})
        self.assertEqual(tbl["hand_number"], h0)
        self.assertEqual(len(tbl["actions"]), actions_before)
        self.assertEqual(tbl["num_seats"], 7)
        self.assertTrue(tbl["seats"][6]["waiting_for_next_hand"])
        self.assertFalse(tbl["seats"][6]["in_hand"])
        self.assertEqual(tbl["seats"][6]["position"], "WAIT")

        # 2. Remove player mid-hand (default redeal=False) -> queues leave_after_hand without breaking hand!
        tbl = mgr.remove_player(sid, 5)
        self.assertEqual(tbl["hand_number"], h0)
        self.assertEqual(tbl["num_seats"], 7)  # Seat indices remain stable mid-hand!
        self.assertTrue(tbl["seats"][5]["leave_after_hand"])

        # 3. Sit-out seat 4, rebuy seat 2 (queued) & seat 6 (immediate since waiting), swap seat 3 (queued)
        patched = mgr.live_patch(
            sid,
            {
                "apply_mode": "next_hand",
                "rules": {"small_blind": 1.0, "big_blind": 2.0, "ante": 0.25, "straddle": True},
                "update_seats": [
                    {"seat": 4, "sitting_out": True},
                    {"seat": 2, "add_bb": 40.0},
                    {"seat": 6, "stack_bb": 160.0},  # waiting -> applies immediately!
                ],
                "swap_seats": [
                    {"seat": 3, "player_id": "Fresh_Whale", "controller": "bot_calling_station", "stack_bb": 85.0}
                ],
            },
        )
        self.assertEqual(patched["hand_number"], h0)
        self.assertEqual(len(patched["actions"]), actions_before)
        self.assertGreater(patched["state_version"], v0)
        self.assertAlmostEqual(patched["seats"][6]["stack_bb"], 160.0, places=2)
        self.assertTrue(patched["seats"][4]["sitting_out"])
        self.assertEqual(patched["seats"][3]["pending_replacement"]["player_id"], "Fresh_Whale")
        self.assertEqual(patched["pending_rules"]["big_blind"], 2.0)

        # Verify expected_seat guard & custom decision_time_ms on apply_action
        if patched["actor_seat"] is not None:
            wrong_seat = (patched["actor_seat"] + 1) % patched["num_seats"]
            with self.assertRaises(ValueError):
                mgr.apply_action(sid, "fold", 0.0, expected_seat=wrong_seat)
            # Apply action with explicit timing tell
            actor_now = patched["actor_seat"]
            act_res = mgr.apply_action(sid, "fold", 0.0, decision_time_ms=3450.0, expected_seat=actor_now)
            self.assertEqual(act_res["hand_number"], h0)
            self.assertAlmostEqual(mgr.sessions[sid].action_logs[-1]["decision_time_ms"], 3450.0, places=1)

        # 4. Transition to Hand #2 -> EVERY queued mutation applies atomically!
        h2 = mgr.next_hand(sid)
        self.assertEqual(h2["hand_number"], h0 + 1)
        self.assertEqual(h2["num_seats"], 6)  # Seat 5 left cleanly!
        self.assertAlmostEqual(h2["small_blind"], 1.0, places=3)
        self.assertAlmostEqual(h2["big_blind"], 2.0, places=3)
        self.assertAlmostEqual(h2["ante"], 0.25, places=3)
        self.assertTrue(h2["straddle_active"])  # 5 active seats >= 4!
        self.assertEqual(h2["pending_rules"], {})
        # Seat 3 swapped to Fresh_Whale, seat 4 sitting out & NOT dealt cards, MidJoin_7 now seated at index 5 & dealt!
        self.assertEqual(h2["seats"][3]["player_id"], "Fresh_Whale")
        self.assertTrue(h2["seats"][4]["sitting_out"])
        self.assertFalse(h2["seats"][4]["in_hand"])
        self.assertIsNone(h2["seats"][4]["cards"])
        self.assertEqual(h2["seats"][4]["position"], "OUT")
        self.assertEqual(h2["seats"][5]["player_id"], "MidJoin_7")
        self.assertTrue(h2["seats"][5]["in_hand"])
        self.assertFalse(h2["seats"][5]["waiting_for_next_hand"])

    def test_dynamic_ecosystem_bot_multi_hand_stability(self) -> None:
        """Verify dynamic_ecosystem runs 10+ continuous hands with organic churn, 2..9 seats, Hero intact."""
        mgr = _make_manager()
        tbl = mgr.create_table(
            {
                "preset": "live_6max_autopilot",
                "dynamic_ecosystem": True,
                "step_mode": True,
            }
        )
        sid = tbl["session_id"]
        tbl = mgr.update_options(sid, {"hero_autopilot": True})
        self.assertTrue(tbl["dynamic_ecosystem"])

        seen_events: set[str] = set()
        for _ in range(320):
            tbl = mgr.step_simulation(sid, auto_next_hand=True)
            self.assertGreaterEqual(tbl["num_seats"], 2)
            self.assertLessEqual(tbl["num_seats"], 9)
            self.assertEqual(tbl["seats"][tbl["hero_seat"]]["player_id"], "Human_Hero")
            for ev in tbl["event_feed"]:
                seen_events.add(ev["kind"])
            if tbl["hand_number"] >= 10:
                break

        self.assertGreaterEqual(tbl["hand_number"], 10)
        # Should have emitted at least one room lifecycle event (join/leave/swap/sit_out/rebuy)
        lifecycle_kinds = {"seat_join", "seat_leave", "seat_swap", "sit_out", "sit_in", "rebuy"}
        self.assertTrue(seen_events & lifecycle_kinds, f"Expected ecosystem events, got {seen_events}")


if __name__ == "__main__":
    unittest.main()
