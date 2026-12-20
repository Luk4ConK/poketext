"""Tests for the post-session study tools: street reconstruction, RTA comparison and journal API."""

from __future__ import annotations

import json
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from poketext.protocol.schema import GameState
from poketext.study.compare import classify_hero_action, compare_with_strategy
from poketext.study.replay import ReplayError, reconstruct_street_actions


def _seat(status: str, bet: float, stack: float = 100.0) -> dict[str, Any]:
    return {"status": status, "street_bet_bb": bet, "stack_bb": stack}


def _acts(actions: list[dict[str, Any]]) -> list[tuple[int, str, float]]:
    return [(a["seat"], a["action"], a["amount_bb"]) for a in actions]


class TestReconstruction(unittest.TestCase):
    def test_preflop_open_folds_to_hero(self) -> None:
        seats = [
            _seat("folded", 0),
            _seat("active", 2.5),
            _seat("folded", 0),
            _seat("active", 0),  # hero BTN
            _seat("active", 0.5),
            _seat("active", 1),
        ]
        out = reconstruct_street_actions(seats, button_seat=3, hero_seat=3, street="preflop")
        self.assertEqual(_acts(out), [(0, "fold", 0.0), (1, "raise", 2.5), (2, "fold", 0.0)])

    def test_hero_facing_three_bet_after_opening(self) -> None:
        seats = [
            _seat("folded", 0),
            _seat("folded", 0),
            _seat("active", 2.5),  # hero CO opened
            _seat("active", 8),  # BTN 3-bet
            _seat("folded", 0.5),
            _seat("folded", 1),
        ]
        out = reconstruct_street_actions(seats, button_seat=3, hero_seat=2, street="preflop")
        self.assertEqual(
            _acts(out),
            [(0, "fold", 0.0), (1, "fold", 0.0), (2, "raise", 2.5), (3, "raise", 8.0), (4, "fold", 0.0), (5, "fold", 0.0)],
        )

    def test_flop_bet_raise_reraise_uses_intermediate_bet(self) -> None:
        out = reconstruct_street_actions(
            [_seat("active", 9), _seat("active", 27)], button_seat=0, hero_seat=0, street="flop"
        )
        self.assertEqual(_acts(out), [(1, "bet", 3.0), (0, "raise", 9.0), (1, "raise", 27.0)])

    def test_first_to_act_postflop_has_no_actions(self) -> None:
        out = reconstruct_street_actions(
            [_seat("active", 0), _seat("active", 0)], button_seat=0, hero_seat=1, street="turn"
        )
        self.assertEqual(out, [])

    def test_straddle_moves_first_actor(self) -> None:
        seats = [_seat("active", 0) for _ in range(5)]
        seats[0]["street_bet_bb"] = 0  # BTN
        seats[1]["street_bet_bb"] = 0.5
        seats[2]["street_bet_bb"] = 1
        seats[3]["street_bet_bb"] = 2  # straddle
        out = reconstruct_street_actions(seats, button_seat=0, hero_seat=4, street="preflop", straddle=True)
        self.assertEqual(out, [])

    def test_inconsistent_bets_raise(self) -> None:
        # A player before the hero still facing a bet is impossible when it's the hero's turn.
        with self.assertRaises(ReplayError):
            reconstruct_street_actions(
                [_seat("active", 0), _seat("active", 5), _seat("active", 0)],
                button_seat=0,
                hero_seat=0,
                street="flop",
            )

    def test_hero_folded_raises(self) -> None:
        with self.assertRaises(ReplayError):
            reconstruct_street_actions(
                [_seat("folded", 0), _seat("active", 0)], button_seat=0, hero_seat=0, street="flop"
            )


class TestCompare(unittest.TestCase):
    STRAT = {"check": 0.3, "bet_33p": 0.5, "bet_75p": 0.15, "all_in": 0.05}

    def classify(self, action: str, amount: float | None, **kw: Any) -> str:
        args = dict(pot_bb=10.0, to_call_bb=0.0, committed_bb=0.0, current_bet_bb=0.0, max_commit_bb=90.0)
        args.update(kw)
        return classify_hero_action(action, amount, self.STRAT, **args)

    def test_bet_sizes_map_to_nearest_key(self) -> None:
        self.assertEqual(self.classify("bet", 3.0), "bet_33p")
        self.assertEqual(self.classify("bet", 8.0), "bet_75p")
        self.assertEqual(self.classify("bet", 90.0), "all_in")
        self.assertEqual(self.classify("all_in", None), "all_in")

    def test_fold_without_bet_is_check_and_check_facing_bet_errors(self) -> None:
        self.assertEqual(self.classify("fold", None), "check")
        with self.assertRaises(ValueError):
            self.classify("check", None, to_call_bb=3.0, current_bet_bb=3.0)

    def test_raise_uses_raise_keys_and_preflop_generic(self) -> None:
        strat = {"fold": 0.2, "call": 0.5, "raise_60p": 0.2, "raise_120p": 0.1}
        key = classify_hero_action(
            "raise", 15.0, strat, pot_bb=13.0, to_call_bb=3.0, committed_bb=0.0, current_bet_bb=3.0, max_commit_bb=100.0
        )
        self.assertEqual(key, "raise_60p")
        key = classify_hero_action(
            "raise", 7.5, {"raise": 0.6, "fold": 0.4}, pot_bb=4.0, to_call_bb=2.5, committed_bb=0.0,
            current_bet_bb=2.5, max_commit_bb=100.0,
        )
        self.assertEqual(key, "raise")

    def test_verdicts_and_ev_loss(self) -> None:
        evs = {"check": 2.0, "bet_33p": 3.0, "bet_75p": 2.5, "all_in": 1.0}
        self.assertEqual(compare_with_strategy("bet_33p", self.STRAT, evs, 1.0)["verdict"], "principal")
        self.assertEqual(compare_with_strategy("check", self.STRAT, evs, 1.0)["verdict"], "mixta")
        self.assertEqual(compare_with_strategy("all_in", self.STRAT, evs, 1.0)["verdict"], "poco_frecuente")
        out = compare_with_strategy("fold", self.STRAT, evs, 1.0)
        self.assertEqual(out["verdict"], "desvio")
        self.assertIsNone(out["ev_loss_bb"])
        self.assertEqual(compare_with_strategy("check", self.STRAT, evs, 0.5)["ev_loss_bb"], 2.0)


class TestDeadMoneyInGameState(unittest.TestCase):
    def test_pot_includes_dead_money_and_roundtrips(self) -> None:
        data = {
            "hand_id": "x",
            "street": "flop",
            "hero_seat": 0,
            "button_seat": 1,
            "hole_cards": ["As", "Ks"],
            "board": ["Ah", "7d", "2c"],
            "seats": [
                {"seat": 0, "player_id": "H", "stack": 97, "committed_street": 0, "committed_total": 0},
                {"seat": 1, "player_id": "V", "stack": 100, "committed_street": 3, "committed_total": 3},
            ],
            "dead_money": 10.0,
        }
        st = GameState.from_dict(data)
        self.assertEqual(st.pot, 13.0)
        self.assertEqual(GameState.from_dict(st.to_dict()).dead_money, 10.0)


class TestStudyApi(unittest.TestCase):
    def test_review_endpoint_records_journal_entry(self) -> None:
        from poketext.server.api import create_decision_server
        from poketext.storage.db import PokerDatabase

        with tempfile.TemporaryDirectory() as tmp:
            db = PokerDatabase(Path(tmp) / "study.db")
            srv = create_decision_server(host="127.0.0.1", port=0, db=db)
            port = srv.server_address[1]
            t = threading.Thread(target=srv.serve_forever, daemon=True)
            t.start()
            base = f"http://127.0.0.1:{port}"

            def call(path: str, body: dict[str, Any] | None = None) -> dict[str, Any]:
                req = urllib.request.Request(
                    f"{base}{path}",
                    data=None if body is None else json.dumps(body).encode("utf-8"),
                    headers={"Content-Type": "application/json"},
                    method="GET" if body is None else "POST",
                )
                with urllib.request.urlopen(req, timeout=60) as r:
                    return json.loads(r.read().decode("utf-8"))

            draft = {
                "small_blind": 0.25,
                "big_blind": 0.5,
                "button_seat": 0,
                "hero_seat": 0,
                "street": "flop",
                "initial_board": "Ah7d2c",
                "initial_pot_bb": 9.0,
                "seats": [
                    {"player_id": "HeroNick", "stack_bb": 97, "hole_cards": "AsTh", "status": "active", "street_bet_bb": 0},
                    {"player_id": "Villa4", "stack_bb": 126, "status": "active", "street_bet_bb": 6},
                ],
            }
            try:
                res = call("/v1/study/review", {"draft": draft, "hero_action": {"action": "call"}, "notes": "test"})
                self.assertEqual(res["replayed_actions"], [{"seat": 1, "action": "bet", "amount_bb": 6.0}])
                self.assertEqual(res["spot"]["pot_bb"], 15.0)
                self.assertEqual(res["spot"]["to_call_bb"], 6.0)
                self.assertEqual(res["comparison"]["hero_key"], "call")
                self.assertIn(res["comparison"]["verdict"], ("principal", "mixta", "poco_frecuente", "desvio"))
                self.assertEqual(res["warnings"], [])

                journal = call("/v1/study/reviews")
                self.assertEqual(journal["summary"]["total"], 1)
                entry = journal["reviews"][0]
                self.assertEqual(entry["hero_cards"], "AsTh")
                self.assertEqual(entry["notes"], "test")
                self.assertEqual(entry["source"], "screenshot")

                # A study replay never leaves a table behind in the live Custom tab.
                sessions = call("/v1/custom-table/sessions")
                self.assertEqual(sessions.get("sessions", []), [])

                with self.assertRaises(urllib.error.HTTPError) as ctx:
                    call("/v1/study/review", {"draft": draft, "hero_action": {"action": "check"}})
                self.assertEqual(ctx.exception.code, 400)

                self.assertTrue(call("/v1/study/reviews/delete", {"id": entry["id"]})["deleted"])
                self.assertEqual(call("/v1/study/reviews")["summary"]["total"], 0)
            finally:
                srv.shutdown()
                srv.server_close()
                db.close()


if __name__ == "__main__":
    unittest.main()
