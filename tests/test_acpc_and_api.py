"""Integration tests for ACPC parser/formatter and HTTP Decision API server."""

from __future__ import annotations

import json
import threading
import unittest
import urllib.error
import urllib.request

from poketext.engine.router import HybridDecisionRouter
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.protocol.acpc import format_acpc_response, parse_acpc_matchstate
from poketext.protocol.schema import ActionType, Street
from poketext.server.api import create_decision_server


class TestACPCAndServer(unittest.TestCase):
    def test_acpc_parse_preflop_and_river(self) -> None:
        # Seat 1 (BTN/SB) opens on hand 7 with AsKd
        line_pf = "MATCHSTATE:1:7::|AsKd"
        st_pf = parse_acpc_matchstate(line_pf, small_blind=50, big_blind=100, starting_stack=20000)
        self.assertEqual(st_pf.street, Street.PREFLOP)
        self.assertEqual(st_pf.hero_seat, 1)
        self.assertEqual(st_pf.pot, 150.0)
        self.assertEqual(st_pf.to_call, 50.0)
        self.assertEqual(st_pf.hole_cards, ("As", "Kd"))

        # River state: BTN raised to 300, BB called; flop checked through; turn checked through; river OOP acts
        line_rv = "MATCHSTATE:0:12:r300c/cc/cc/:QhQd|/AsKd7c/2s/9h"
        st_rv = parse_acpc_matchstate(line_rv, small_blind=50, big_blind=100, starting_stack=20000)
        self.assertEqual(st_rv.street, Street.RIVER)
        self.assertEqual(st_rv.hero_seat, 0)
        self.assertEqual(st_rv.pot, 600.0)
        self.assertEqual(st_rv.to_call, 0.0)
        self.assertEqual(st_rv.board, ("As", "Kd", "7c", "2s", "9h"))

        router = HybridDecisionRouter(
            river_solver=RiverDCFRSolver(RiverSolverConfig(iterations=80, max_combos_per_side=80))
        )
        decision = router.decide(st_rv)
        self.assertEqual(decision.engine_tier, "dcfr_river_solver")
        acpc_out = format_acpc_response(line_rv, st_rv, decision)
        self.assertTrue(acpc_out.startswith(line_rv + ":"))

    def test_http_decision_server_endpoints(self) -> None:
        router = HybridDecisionRouter(
            river_solver=RiverDCFRSolver(RiverSolverConfig(iterations=100, max_combos_per_side=80)),
            sampling_mode="argmax",
        )
        srv = create_decision_server(host="127.0.0.1", port=0, router=router)
        port = srv.server_address[1]
        thread = threading.Thread(target=srv.serve_forever, daemon=True)
        thread.start()
        base = f"http://127.0.0.1:{port}"

        try:
            # 1. GET /v1/health
            with urllib.request.urlopen(f"{base}/v1/health", timeout=5) as r:
                health = json.loads(r.read().decode("utf-8"))
            self.assertEqual(health["status"], "ok")

            # 2. POST /v1/decide (River HU -> should invoke dcfr_river_solver)
            payload = {
                "hand_id": "srv_river_1",
                "game_type": "nlhe_hu",
                "street": "river",
                "hero_seat": 0,
                "button_seat": 1,
                "hole_cards": ["As", "Ah"],
                "board": ["Ac", "Kd", "7c", "2s", "9h"],
                "small_blind": 0.5,
                "big_blind": 1.0,
                "seats": [
                    {
                        "seat": 0,
                        "player_id": "hero",
                        "stack": 80.0,
                        "committed_street": 0.0,
                        "committed_total": 20.0,
                        "in_hand": True,
                        "all_in": False,
                    },
                    {
                        "seat": 1,
                        "player_id": "villain",
                        "stack": 80.0,
                        "committed_street": 0.0,
                        "committed_total": 20.0,
                        "in_hand": True,
                        "all_in": False,
                    },
                ],
                "actions": [
                    {"street": "preflop", "seat": 1, "action": "raise", "amount": 2.5},
                    {"street": "preflop", "seat": 0, "action": "call", "amount": 2.5},
                ],
                "legal_actions": [
                    {"action": "check", "min_amount": 0.0, "max_amount": 0.0},
                    {"action": "bet", "min_amount": 1.0, "max_amount": 80.0},
                ],
                "time_budget_ms": 3000,
            }
            req = urllib.request.Request(
                f"{base}/v1/decide",
                data=json.dumps(payload).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=10) as r:
                dec = json.loads(r.read().decode("utf-8"))
            self.assertEqual(dec["engine_tier"], "dcfr_river_solver")
            self.assertIn(dec["recommended_action"], {a.value for a in ActionType})
            self.assertIsNotNone(dec["exploitability_pct_pot"])
            self.assertLess(dec["exploitability_pct_pot"], 1.0)

            # 3. POST /v1/decide/acpc
            acpc_req = urllib.request.Request(
                f"{base}/v1/decide/acpc",
                data=json.dumps({"matchstate": "MATCHSTATE:1:42::|AsAh"}).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(acpc_req, timeout=5) as r:
                acpc_dec = json.loads(r.read().decode("utf-8"))
            self.assertEqual(acpc_dec["engine_tier"], "preflop_lookup")
            self.assertEqual(acpc_dec["recommended_action"], "raise")
            self.assertIn("MATCHSTATE:1:42::|AsAh:r", acpc_dec["acpc_response"])

            # 4. GET /v1/metrics
            with urllib.request.urlopen(f"{base}/v1/metrics", timeout=5) as r:
                metrics = json.loads(r.read().decode("utf-8"))
            self.assertEqual(metrics["total_requests"], 2)

            # 5. Invalid payload -> 400
            bad_req = urllib.request.Request(
                f"{base}/v1/decide",
                data=b'{"street":"river","hole_cards":["As"]}',
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with self.assertRaises(urllib.error.HTTPError) as ctx:
                urllib.request.urlopen(bad_req, timeout=5)
            self.assertEqual(ctx.exception.code, 400)
        finally:
            srv.shutdown()
            srv.server_close()


if __name__ == "__main__":
    unittest.main()
