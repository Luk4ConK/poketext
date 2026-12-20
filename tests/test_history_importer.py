"""Integration tests: exported hand histories replayed through the Custom Table engine."""

from __future__ import annotations

import json
import tempfile
import threading
import unittest
import urllib.request
from pathlib import Path
from typing import Any

import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))

from poketext.history.importer import import_hand_histories  # noqa: E402
from test_hand_history_parser import (  # noqa: E402
    GG_ANTE_STRADDLE,
    GG_SHOWDOWN,
    PS_DEAD_BLIND,
    PS_SHOWDOWN,
    PS_TOURNAMENT,
)


class _Env:
    def __init__(self) -> None:
        from poketext.server.api import create_decision_server
        from poketext.storage.db import PokerDatabase

        self.tmp = tempfile.TemporaryDirectory()
        self.db = PokerDatabase(Path(self.tmp.name) / "hh.db")
        self.srv = create_decision_server(host="127.0.0.1", port=0, db=self.db)
        self.svc = self.srv.study_service

    def close(self) -> None:
        self.srv.server_close()
        self.db.close()
        self.tmp.cleanup()


class TestHistoryImporter(unittest.TestCase):
    def setUp(self) -> None:
        self.env = _Env()

    def tearDown(self) -> None:
        self.env.close()

    def _import(self, text: str, **kw: Any) -> dict[str, Any]:
        return import_hand_histories(self.env.svc, {"text": text, **kw})

    def test_pokerstars_showdown_hand_is_replayed_and_deduplicated(self) -> None:
        out = self._import(PS_SHOWDOWN)
        self.assertEqual(out["total_hands"], 1, out)
        self.assertEqual(out["imported"], 1, out["results"])
        self.assertEqual(out["heroes"], ["Hero"])
        self.assertEqual(out["sites"], ["pokerstars"])
        self.assertTrue(self.env.db.hand_exists("PS-254123456789"))
        # The hero won a showdown: net result must be positive in bb.
        self.assertGreater(out["results"][0]["hero_net_bb"], 0)
        # No study table is left behind.
        self.assertEqual(self.env.svc.manager.sessions, {})

        again = self._import(PS_SHOWDOWN)
        self.assertEqual(again["duplicates"], 1)
        self.assertEqual(again["imported"], 0)

    def test_gg_ante_and_utg_straddle(self) -> None:
        out = self._import(GG_ANTE_STRADDLE)
        self.assertEqual(out["imported"], 1, out["results"])
        self.assertTrue(self.env.db.hand_exists("GG-RC1234567890"))

    def test_gg_all_in_showdown(self) -> None:
        out = self._import(GG_SHOWDOWN)
        self.assertEqual(out["imported"], 1, out["results"])

    def test_review_hero_decisions_fills_the_journal(self) -> None:
        out = self._import(PS_SHOWDOWN, review_hero_decisions=True)
        self.assertEqual(out["imported"], 1, out["results"])
        # Hero acts 5 times: preflop call x2, flop bet, turn bet, river bet.
        self.assertEqual(out["reviews_created"], 5, out["results"])
        reviews = self.env.db.list_study_reviews(limit=50, source="hand_history")
        self.assertEqual(len(reviews), 5)
        refs = sorted(r["source_ref"] for r in reviews)
        self.assertEqual(refs[0], "PS-254123456789#1")
        streets = sorted(r["street"] for r in reviews)
        self.assertEqual(streets, ["flop", "preflop", "preflop", "river", "turn"])
        first = next(r for r in reviews if r["source_ref"].endswith("#1"))
        self.assertEqual(first["hero_cards"], "AhKd")
        self.assertEqual(first["hero_key"], "call")

    def test_unsupported_hands_are_reported_not_imported(self) -> None:
        text = "\n\n\n".join([PS_TOURNAMENT, PS_DEAD_BLIND, PS_SHOWDOWN])
        out = self._import(text)
        self.assertEqual(out["total_hands"], 2)
        self.assertEqual(len(out["parse_errors"]), 1)  # tournament
        self.assertEqual(out["imported"], 1)
        self.assertEqual(out["failed"], 1)
        failed = next(r for r in out["results"] if r["status"] == "failed")
        self.assertIn("ciegas muertas", failed["error"])
        self.assertFalse(self.env.db.hand_exists(failed["hand_id"]))

    def test_chunking_with_offset(self) -> None:
        text = "\n\n\n".join([PS_SHOWDOWN, GG_ANTE_STRADDLE, GG_SHOWDOWN])
        first = self._import(text, limit=2)
        self.assertEqual(first["total_hands"], 3)
        self.assertEqual(first["next_offset"], 2)
        second = self._import(text, offset=2, limit=2)
        self.assertIsNone(second["next_offset"])
        self.assertEqual(second["parse_errors"], [])
        self.assertEqual(first["imported"] + second["imported"], 3)


class TestHistoryImportApi(unittest.TestCase):
    def test_endpoint(self) -> None:
        env = _Env()
        t = threading.Thread(target=env.srv.serve_forever, daemon=True)
        t.start()
        base = f"http://127.0.0.1:{env.srv.server_address[1]}"
        try:
            req = urllib.request.Request(
                f"{base}/v1/history/import",
                data=json.dumps({"text": GG_SHOWDOWN, "review_hero_decisions": True}).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=120) as r:
                out = json.loads(r.read().decode("utf-8"))
            self.assertEqual(out["imported"], 1, out)
            self.assertGreaterEqual(out["reviews_created"], 2)
            with urllib.request.urlopen(f"{base}/v1/study/reviews?source=hand_history", timeout=60) as r:
                journal = json.loads(r.read().decode("utf-8"))
            self.assertEqual(journal["summary"]["total"], out["reviews_created"])
        finally:
            env.srv.shutdown()
            env.close()


if __name__ == "__main__":
    unittest.main()
