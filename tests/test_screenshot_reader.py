"""Tests for the post-session screenshot digitizer (no network: the Claude client is faked)."""

from __future__ import annotations

import base64
import json
import threading
import unittest
import urllib.error
import urllib.request
from types import SimpleNamespace
from typing import Any

from poketext.vision.screenshot_reader import (
    EXTRACTION_SCHEMA,
    MAX_IMAGE_BYTES,
    ScreenshotReader,
    ScreenshotReaderError,
    build_builder_draft,
    normalize_card,
)

_PNG_1PX = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)


def _seat(**kw: Any) -> dict[str, Any]:
    base = {
        "screen_position": "",
        "name": None,
        "stack": None,
        "bet": None,
        "status": "active",
        "is_hero": False,
        "is_button": False,
        "is_to_act": False,
        "hole_cards": [],
    }
    base.update(kw)
    return base


def _flop_6max_extraction() -> dict[str, Any]:
    """$0.25/$0.50, flop, button already folded; only Hero and Villa4 remain."""
    return {
        "is_poker_table": True,
        "game": {
            "variant": "nlhe",
            "format": "cash",
            "small_blind": 0.25,
            "big_blind": 0.5,
            "ante": None,
            "stack_units": "currency",
            "table_name": "Andromeda II",
        },
        "street": "flop",
        "board": ["A♥", "7d", "2c"],
        "pot": 7.5,
        "pot_includes_current_bets": True,
        "seats": [
            _seat(name="HeroNick", stack=48.5, is_hero=True, hole_cards=["A♠", "10h"]),
            _seat(name="Villa1", stack=50, status="folded"),
            _seat(name="Villa2", stack=51, status="folded", is_button=True),
            _seat(name="Villa3", stack=40, status="folded"),
            _seat(name="Villa4", stack=60, bet=3.0, is_to_act=False),
            _seat(name=None, status="empty"),
            _seat(name="Villa5", stack=22, status="sitting_out"),
        ],
        "uncertain_fields": ["seats[4].stack: digits blurred"],
        "notes": "Revisar el stack de Villa4.",
    }


class TestNormalizeCard(unittest.TestCase):
    def test_variants(self) -> None:
        self.assertEqual(normalize_card("As"), "As")
        self.assertEqual(normalize_card("a♠"), "As")
        self.assertEqual(normalize_card("10h"), "Th")
        self.assertEqual(normalize_card(" t D "), "Td")
        self.assertEqual(normalize_card("9♣"), "9c")
        self.assertIsNone(normalize_card("1x"))
        self.assertIsNone(normalize_card(""))
        self.assertIsNone(normalize_card(None))
        self.assertIsNone(normalize_card("Ahh"))


class TestBuildBuilderDraft(unittest.TestCase):
    def test_flop_spot_drops_folded_and_keeps_action_order(self) -> None:
        out = build_builder_draft(_flop_6max_extraction())
        d = out["draft"]
        self.assertEqual(d["street"], "flop")
        self.assertEqual(d["initial_board"], "Ah7d2c")
        self.assertEqual([s["player_id"] for s in d["seats"]], ["HeroNick", "Villa4"])
        # Real button folded: Hero becomes the button so Villa4 still acts first postflop.
        self.assertEqual(d["button_seat"], 0)
        self.assertEqual(d["hero_seat"], 0)
        self.assertEqual(d["seats"][0]["controller"], "human")
        self.assertEqual(d["seats"][1]["controller"], "manual")
        self.assertEqual(d["seats"][0]["hole_cards"], "AsTh")
        # Stacks rebuilt to the start of the street, in bb.
        self.assertEqual(d["seats"][0]["stack_bb"], 97.0)
        self.assertEqual(d["seats"][1]["stack_bb"], 126.0)
        # Displayed pot included Villa4's 6 bb bet -> 9 bb at the start of the flop.
        self.assertEqual(d["initial_pot_bb"], 9.0)
        self.assertEqual(
            d["pending_actions"],
            [{"seat": 1, "player_id": "Villa4", "amount_bb": 6.0, "all_in": False}],
        )
        self.assertEqual(d["deck_mode"], "manual")
        self.assertFalse(d["dynamic_ecosystem"])
        self.assertIn("Villa5", d["excluded_players"])
        self.assertIn("Villa2", d["excluded_players"])
        self.assertEqual(out["uncertain_fields"], ["seats[4].stack: digits blurred"])
        self.assertTrue(any("foldearon" in w for w in out["warnings"]))

    def test_preflop_in_big_blinds_keeps_everyone_and_skips_blinds(self) -> None:
        extraction = {
            "is_poker_table": True,
            "game": {
                "variant": "nlhe",
                "format": "cash",
                "small_blind": None,
                "big_blind": None,
                "ante": None,
                "stack_units": "big_blinds",
                "table_name": None,
            },
            "street": "preflop",
            "board": [],
            "pot": 3.5,
            "pot_includes_current_bets": True,
            "seats": [
                _seat(name="Me", stack=99, bet=1, is_hero=True, hole_cards=["Qs", "Qd"]),
                _seat(name="Btn", stack=100, is_button=True, status="folded"),
                _seat(name="Sb", stack=97.5, bet=2.5),
            ],
            "uncertain_fields": [],
            "notes": "",
        }
        d = build_builder_draft(extraction)["draft"]
        self.assertEqual(d["street"], "preflop")
        self.assertEqual(len(d["seats"]), 3)
        self.assertEqual(d["button_seat"], 1)
        self.assertEqual([s["stack_bb"] for s in d["seats"]], [100.0, 100.0, 100.0])
        self.assertIsNone(d["initial_pot_bb"])
        self.assertEqual(d["pending_actions"], [{"seat": 2, "player_id": "Sb", "amount_bb": 2.5, "all_in": False}])
        self.assertEqual(d["small_blind"], 0.5)
        self.assertEqual(d["big_blind"], 1.0)

    def test_missing_big_blind_falls_back_to_100bb_with_warning(self) -> None:
        ex = _flop_6max_extraction()
        ex["game"]["big_blind"] = None
        ex["game"]["small_blind"] = None
        out = build_builder_draft(ex)
        self.assertTrue(all(s["stack_bb"] == 100.0 for s in out["draft"]["seats"]))
        self.assertTrue(any("ciega grande" in w for w in out["warnings"]))
        # A hint from the user fixes it.
        out2 = build_builder_draft(ex, {"big_blind": 0.5})
        self.assertEqual(out2["draft"]["seats"][0]["stack_bb"], 97.0)

    def test_hero_cards_colliding_with_board_are_dropped(self) -> None:
        ex = _flop_6max_extraction()
        ex["seats"][0]["hole_cards"] = ["Ah", "Kd"]
        out = build_builder_draft(ex)
        self.assertEqual(out["draft"]["seats"][0]["hole_cards"], "")
        self.assertTrue(any("Hero" in w for w in out["warnings"]))

    def test_invalid_board_length_is_cleared(self) -> None:
        ex = _flop_6max_extraction()
        ex["board"] = ["Ah", "7d"]
        out = build_builder_draft(ex)
        self.assertEqual(out["draft"]["initial_board"], "")
        self.assertEqual(out["draft"]["street"], "preflop")

    def test_not_a_poker_table_raises(self) -> None:
        with self.assertRaises(ScreenshotReaderError) as ctx:
            build_builder_draft({"is_poker_table": False})
        self.assertEqual(ctx.exception.status, 422)

    def test_decision_point_fields_and_call_button_check(self) -> None:
        ex = _flop_6max_extraction()
        ex["hero_to_act"] = True
        ex["call_amount"] = 3.0
        ex["action_buttons"] = ["Fold", "Call 3", "Raise to 9"]
        out = build_builder_draft(ex)
        d = out["draft"]
        self.assertTrue(d["hero_to_act"])
        self.assertEqual(d["call_amount_bb"], 6.0)
        self.assertEqual([s["status"] for s in d["seats"]], ["active", "active"])
        self.assertEqual([s["street_bet_bb"] for s in d["seats"]], [0.0, 6.0])
        self.assertFalse(any("Call indica" in w for w in out["warnings"]))
        # A call button that disagrees with the bets read is flagged.
        ex["call_amount"] = 1.0
        self.assertTrue(any("Call indica" in w for w in build_builder_draft(ex)["warnings"]))
        # Not the hero's turn -> warning for the study flow.
        ex["hero_to_act"] = False
        self.assertTrue(any("no parece tomada en tu turno" in w for w in build_builder_draft(ex)["warnings"]))

    def test_straddle_and_shown_cards(self) -> None:
        extraction = {
            "is_poker_table": True,
            "game": {
                "variant": "nlhe",
                "format": "cash",
                "small_blind": 1,
                "big_blind": 2,
                "ante": None,
                "stack_units": "currency",
                "table_name": None,
                "straddle": True,
            },
            "street": "preflop",
            "board": [],
            "pot": None,
            "pot_includes_current_bets": None,
            "hero_to_act": True,
            "call_amount": 4,
            "action_buttons": [],
            "seats": [
                _seat(name="Btn", stack=200, is_button=True),
                _seat(name="Sb", stack=199, bet=1),
                _seat(name="Bb", stack=198, bet=2),
                _seat(name="Str", stack=196, bet=4, hole_cards=["Kc", "Kd"]),
                _seat(name="Me", stack=200, is_hero=True, hole_cards=["Ah", "Ad"]),
            ],
            "uncertain_fields": [],
            "notes": "",
        }
        out = build_builder_draft(extraction)
        d = out["draft"]
        self.assertTrue(d["straddle"])
        self.assertEqual(d["pending_actions"], [])  # blinds and straddle are posted by the engine
        self.assertEqual(d["seats"][3]["shown_cards"], "KcKd")
        self.assertEqual(d["seats"][3]["hole_cards"], "")

    def test_duplicate_names_get_suffix(self) -> None:
        ex = _flop_6max_extraction()
        ex["seats"][4]["name"] = "HeroNick"
        d = build_builder_draft(ex)["draft"]
        self.assertEqual([s["player_id"] for s in d["seats"]], ["HeroNick", "HeroNick_2"])


class _FakeMessages:
    def __init__(self, payload: dict[str, Any] | None, stop_reason: str = "end_turn") -> None:
        self.payload = payload
        self.stop_reason = stop_reason
        self.calls: list[dict[str, Any]] = []

    def create(self, **kwargs: Any) -> Any:
        self.calls.append(kwargs)
        content = [SimpleNamespace(type="text", text=json.dumps(self.payload))] if self.payload else []
        return SimpleNamespace(
            stop_reason=self.stop_reason,
            content=content,
            model=kwargs["model"],
            usage=SimpleNamespace(input_tokens=1200, output_tokens=300),
        )


def _fake_client(payload: dict[str, Any] | None, stop_reason: str = "end_turn") -> Any:
    msgs = _FakeMessages(payload, stop_reason)
    return SimpleNamespace(beta=SimpleNamespace(messages=msgs)), msgs


class TestScreenshotReader(unittest.TestCase):
    def test_read_sends_image_and_schema(self) -> None:
        client, msgs = _fake_client(_flop_6max_extraction())
        reader = ScreenshotReader(client=client, model="claude-opus-5-5", effort="high")
        out = reader.digitize(base64.b64encode(_PNG_1PX).decode(), "image/png", {"big_blind": 0.5})
        self.assertEqual(out["draft"]["initial_pot_bb"], 9.0)
        self.assertEqual(out["usage"]["input_tokens"], 1200)
        call = msgs.calls[0]
        self.assertEqual(call["model"], "claude-opus-5-5")
        self.assertEqual(call["output_config"]["format"]["schema"], EXTRACTION_SCHEMA)
        self.assertEqual(call["output_config"]["effort"], "high")
        self.assertEqual(call["fallbacks"], "default")
        blocks = call["messages"][0]["content"]
        self.assertEqual(blocks[0]["type"], "image")
        self.assertEqual(blocks[0]["source"]["media_type"], "image/png")
        self.assertIn("0.5", blocks[1]["text"])

    def test_refusal_is_reported(self) -> None:
        client, _ = _fake_client(None, stop_reason="refusal")
        reader = ScreenshotReader(client=client)
        with self.assertRaises(ScreenshotReaderError):
            reader.read(_PNG_1PX, "image/png")

    def test_decode_image_validation(self) -> None:
        with self.assertRaises(ScreenshotReaderError):
            ScreenshotReader.decode_image(base64.b64encode(_PNG_1PX).decode(), "image/bmp")
        with self.assertRaises(ScreenshotReaderError):
            ScreenshotReader.decode_image("not base64!!", "image/png")
        big = base64.b64encode(b"\0" * (MAX_IMAGE_BYTES + 1)).decode()
        with self.assertRaises(ScreenshotReaderError) as ctx:
            ScreenshotReader.decode_image(big, "image/png")
        self.assertEqual(ctx.exception.status, 413)
        data_url = "data:image/png;base64," + base64.b64encode(_PNG_1PX).decode()
        self.assertEqual(ScreenshotReader.decode_image(data_url, "image/png"), _PNG_1PX)

    def test_schema_is_strict(self) -> None:
        def check(node: dict[str, Any]) -> None:
            if node.get("type") == "object":
                self.assertFalse(node.get("additionalProperties", True))
                self.assertEqual(set(node["required"]), set(node["properties"]))
                for child in node["properties"].values():
                    check(child)
            if node.get("type") == "array":
                check(node["items"])

        check(EXTRACTION_SCHEMA)


class TestVisionEndpointToCustomTable(unittest.TestCase):
    def test_screenshot_draft_creates_playable_flop_spot(self) -> None:
        from poketext.server.api import create_decision_server

        srv = create_decision_server(host="127.0.0.1", port=0)
        client, _ = _fake_client(_flop_6max_extraction())
        srv.screenshot_reader = ScreenshotReader(client=client)
        port = srv.server_address[1]
        t = threading.Thread(target=srv.serve_forever, daemon=True)
        t.start()
        base = f"http://127.0.0.1:{port}"

        def post(path: str, body: dict[str, Any]) -> dict[str, Any]:
            req = urllib.request.Request(
                f"{base}{path}",
                data=json.dumps(body).encode("utf-8"),
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=30) as r:
                return json.loads(r.read().decode("utf-8"))

        try:
            res = post(
                "/v1/vision/screenshot",
                {"image_base64": base64.b64encode(_PNG_1PX).decode(), "media_type": "image/png"},
            )
            d = res["draft"]

            # Same payload the web builder sends to create the table.
            seats = []
            for i, s in enumerate(d["seats"]):
                item = {
                    "player_id": s["player_id"],
                    "controller": s["controller"],
                    "stack_bb": s["stack_bb"],
                    "is_hero": i == d["hero_seat"],
                }
                if s["hole_cards"]:
                    item["hole_cards"] = [s["hole_cards"][:2], s["hole_cards"][2:]]
                seats.append(item)
            sess = post(
                "/v1/custom-table/create",
                {
                    "name": d["name"],
                    "small_blind": d["small_blind"],
                    "big_blind": d["big_blind"],
                    "deck_mode": d["deck_mode"],
                    "step_mode": d["step_mode"],
                    "dynamic_ecosystem": d["dynamic_ecosystem"],
                    "button_seat": d["button_seat"],
                    "hero_seat": d["hero_seat"],
                    "seats": seats,
                    "initial_board": [d["initial_board"][i : i + 2] for i in range(0, 6, 2)],
                    "initial_pot_bb": d["initial_pot_bb"],
                },
            )
            self.assertEqual(sess["street"], "flop")
            self.assertEqual(sess["board"], ["Ah", "7d", "2c"])
            self.assertEqual(sess["pot_bb"], 9.0)
            self.assertEqual(sess["actor_player_id"], "Villa4")

            # Bad request surfaces a readable 400.
            with self.assertRaises(urllib.error.HTTPError) as ctx:
                post("/v1/vision/screenshot", {"image_base64": "", "media_type": "image/bmp"})
            self.assertEqual(ctx.exception.code, 400)
        finally:
            srv.shutdown()
            srv.server_close()



class TestClaudeCodeBackend(unittest.TestCase):
    """The subscription backend shells out to `claude -p`; the subprocess is faked here."""

    def _run(self, stdout: str, returncode: int = 0):
        from unittest import mock

        from poketext.vision import screenshot_reader as sr

        captured: dict = {}

        def fake_run(cmd, **kw):
            captured["cmd"] = cmd
            captured["env"] = kw.get("env")
            captured["input"] = kw.get("input")
            return mock.Mock(stdout=stdout, stderr="", returncode=returncode)

        with mock.patch.dict("os.environ", {"ANTHROPIC_API_KEY": "sk-test"}), mock.patch.object(
            sr.subprocess, "run", side_effect=fake_run
        ):
            reader = sr.ScreenshotReader(backend="claude_code")
            out = sr.read_with_claude_code(
                b"\x89PNG", "image/png", "Digitize this table.", model=reader.model, effort=reader.effort, binary="claude"
            )
        return out, captured

    def test_structured_output_and_subscription_env(self) -> None:
        import json as _json

        lines = [
            _json.dumps({"type": "system", "subtype": "init", "model": "claude-opus-5-5"}),
            _json.dumps(
                {
                    "type": "result",
                    "subtype": "success",
                    "is_error": False,
                    "structured_output": {"is_poker_table": True},
                    "usage": {"input_tokens": 10, "output_tokens": 20},
                }
            ),
        ]
        out, cap = self._run("\n".join(lines))
        self.assertEqual(out["extraction"], {"is_poker_table": True})
        self.assertEqual(out["backend"], "claude_code")
        self.assertNotIn("ANTHROPIC_API_KEY", cap["env"])  # must use the claude.ai login, not the API
        self.assertIn("--json-schema", cap["cmd"])
        self.assertEqual(cap["cmd"][cap["cmd"].index("--tools") + 1], "")
        msg = json.loads(cap["input"])
        self.assertEqual(msg["message"]["content"][0]["type"], "image")

    def test_login_error_maps_to_503(self) -> None:
        import json as _json

        from poketext.vision.screenshot_reader import ScreenshotReaderError

        line = _json.dumps({"type": "result", "subtype": "success", "is_error": True, "result": "Not logged in · Please run /login"})
        with self.assertRaises(ScreenshotReaderError) as ctx:
            self._run(line)
        self.assertEqual(ctx.exception.status, 503)
        self.assertIn("/login", str(ctx.exception))

    def test_injected_client_keeps_api_backend(self) -> None:
        from poketext.vision.screenshot_reader import ScreenshotReader

        self.assertEqual(ScreenshotReader(client=object()).backend, "api")

if __name__ == "__main__":
    unittest.main()
