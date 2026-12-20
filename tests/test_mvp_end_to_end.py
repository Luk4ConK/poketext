"""End-to-end MVP integration test covering HTTP UI, Table Session, Solver Lab, SQLite, Modeler, and A/B Benchmarks."""

from __future__ import annotations

import json
import tempfile
import threading
import unittest
import urllib.request
from pathlib import Path

from poketext.engine.postflop_solver import DepthLimitedPostflopSolver, PostflopDepthLimitedConfig
from poketext.engine.router import HybridDecisionRouter
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.modeling.opponent import OpponentModeler
from poketext.server.api import create_decision_server
from poketext.storage.db import PokerDatabase


class TestMVPEndToEnd(unittest.TestCase):
    def test_full_mvp_server_and_workflows(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            db_path = Path(tmpdir) / "mvp_test.db"
            db = PokerDatabase(db_path)
            modeler = OpponentModeler(db)
            router = HybridDecisionRouter(
                river_solver=RiverDCFRSolver(
                    RiverSolverConfig(iterations=80, time_budget_ms=300, max_combos_per_side=60)
                ),
                postflop_solver=DepthLimitedPostflopSolver(
                    PostflopDepthLimitedConfig(
                        flop_iterations=50,
                        turn_iterations=60,
                        flop_runouts=60,
                        max_combos_per_side=45,
                        time_budget_ms=300,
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
            thread = threading.Thread(target=srv.serve_forever, daemon=True)
            thread.start()
            base = f"http://127.0.0.1:{port}"

            try:
                # 1. Static Web MVP assets
                with urllib.request.urlopen(f"{base}/", timeout=5) as r:
                    html = r.read().decode("utf-8")
                self.assertIn("Poketext", html)
                for asset in ("styles.css", "app.js"):
                    with urllib.request.urlopen(f"{base}/static/{asset}", timeout=5) as r:
                        self.assertEqual(r.status, 200)
                        self.assertGreater(len(r.read()), 100)

                # 2. Health check
                with urllib.request.urlopen(f"{base}/v1/health", timeout=5) as r:
                    health = json.loads(r.read().decode("utf-8"))
                self.assertEqual(health["status"], "ok")
                self.assertTrue(health["db_connected"])
                self.assertTrue(health["rnr_enabled"])

                # 3. Play an interactive hand to completion and verify SQLite player profiling
                req_new = urllib.request.Request(
                    f"{base}/v1/table/new",
                    data=json.dumps(
                        {
                            "human_id": "Human_Test",
                            "starting_stack_bb": 100.0,
                            "rake_pct": 0.05,
                            "advisor_enabled": True,
                        }
                    ).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req_new, timeout=10) as r:
                    tbl = json.loads(r.read().decode("utf-8"))
                sid = tbl["session_id"]

                guard = 0
                while not tbl["finished"] and guard < 15:
                    guard += 1
                    legals = tbl["legal_actions"]
                    self.assertTrue(len(legals) > 0)
                    # Pick check or call to advance to showdown cleanly
                    pick = next(
                        (la for la in legals if la["action"] in ("check", "call")),
                        legals[0],
                    )
                    req_act = urllib.request.Request(
                        f"{base}/v1/table/action",
                        data=json.dumps(
                            {
                                "session_id": sid,
                                "action": pick["action"],
                                "amount": pick["min_amount"],
                            }
                        ).encode("utf-8"),
                        headers={"Content-Type": "application/json"},
                        method="POST",
                    )
                    with urllib.request.urlopen(req_act, timeout=10) as r:
                        tbl = json.loads(r.read().decode("utf-8"))
                self.assertTrue(tbl["finished"])

                with urllib.request.urlopen(f"{base}/v1/players/Human_Test", timeout=5) as r:
                    prof = json.loads(r.read().decode("utf-8"))
                self.assertEqual(prof["player_id"], "Human_Test")
                self.assertGreaterEqual(prof["hands_played"], 1)
                self.assertAlmostEqual(sum(prof["archetype_probs"].values()), 1.0, places=3)

                # 4. Solver Lab endpoint (River RNR vs GTO comparison + 13x13 grid)
                solve_payload = {
                    "board": "AsKd7c2s9h",
                    "oop_range": "AA,KK,QQ,76s,65s",
                    "ip_range": "JJ,TT,99,AJs,KQs",
                    "pot": 20.0,
                    "effective_stack": 40.0,
                    "acting_player": 0,
                    "bet_sizes": [0.5, 1.0],
                    "rake_pct": 0.05,
                    "rake_cap": 3.0,
                    "rnr_p": 0.55,
                    "villain_bias": {"fold": 0.80, "call": 0.15, "raise": 0.05},
                    "compare_gto_vs_rnr": True,
                    "iterations": 120,
                }
                req_solve = urllib.request.Request(
                    f"{base}/v1/solve/spot",
                    data=json.dumps(solve_payload).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req_solve, timeout=15) as r:
                    solved = json.loads(r.read().decode("utf-8"))
                self.assertEqual(solved["street"], "river")
                self.assertEqual(len(solved["grid_13x13"]), 13)
                self.assertIn("gto_comparison", solved)
                self.assertIsNotNone(solved["gto_safety_exploitability_pct"])

                # 5. Benchmark A/B endpoint
                req_bench = urllib.request.Request(
                    f"{base}/v1/benchmarks/run",
                    data=json.dumps(
                        {
                            "opponent": "calling_station",
                            "deals": 12,
                            "rake_pct": 0.05,
                            "ab_compare_rnr": True,
                            "seed": 123,
                        }
                    ).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req_bench, timeout=45) as r:
                    bench = json.loads(r.read().decode("utf-8"))
                self.assertIn("arm_a_gto", bench)
                self.assertIn("arm_b_rnr", bench)
                self.assertEqual(bench["arm_a_gto"]["hands"], 24)
                self.assertEqual(bench["arm_b_rnr"]["hands"], 24)

                with urllib.request.urlopen(f"{base}/v1/benchmarks", timeout=5) as r:
                    saved = json.loads(r.read().decode("utf-8"))
                self.assertGreaterEqual(len(saved["benchmarks"]), 2)
            finally:
                srv.shutdown()
                srv.server_close()
                db.close()


if __name__ == "__main__":
    unittest.main()
