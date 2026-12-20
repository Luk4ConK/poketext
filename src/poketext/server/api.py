"""Full HTTP JSON/ACPC Decision Server + Interactive Web MVP Console backend.

Endpoints:
    GET  /                       Interactive Web MVP Dashboard (HTML5/CSS/JS)
    GET  /static/<file>          Static frontend assets
    GET  /v1/health              Service status, native C++ kernel & DB info
    GET  /v1/metrics             Live latency percentiles, tier counts, RNR stats
    POST /v1/decide              Structured GameState JSON -> DecisionResponse JSON
    POST /v1/decide/acpc         ACPC MATCHSTATE -> DecisionResponse + ACPC line
    POST /v1/table/new           Start interactive Human-vs-RTA HU cash hand
    POST /v1/table/action        Apply human action on active interactive table
    POST /v1/solve/spot          Real-time Flop/Turn/River DCFR+ / RNR / Rake solver + 13x13 grid
    GET  /v1/players             List all profiled players in SQLite
    GET  /v1/players/<id>        Full 3-level Bayesian OpponentProfile for a player
    GET  /v1/pool                Empirical pool priors & recent hands
    GET  /v1/benchmarks          List persisted benchmark runs
    POST /v1/benchmarks/run      Run live A/B Duplicate Match + AIVAT (GTO vs Safe RNR)
    POST /v1/vision/screenshot   Post-session: table screenshot -> Custom Simulator builder draft
    POST /v1/study/review        Replay a decision spot, compare the hero's real action with the RTA
    GET  /v1/study/reviews       Study journal entries + aggregate stats
    POST /v1/study/reviews/delete  Remove a journal entry
    POST /v1/history/import      Import a chunk of exported hand histories (SQLite + optional reviews)
"""

from __future__ import annotations

import json
import sys
import time
import mimetypes
import threading
import urllib.parse
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

from poketext import __version__
from poketext.engine.cards import card_from_str, card_to_str
from poketext.engine.grid import build_strategy_grid_13x13
from poketext.engine.postflop_solver import DepthLimitedPostflopSolver, PostflopDepthLimitedConfig
from poketext.engine.ranges import HandRange
from poketext.engine.router import HybridDecisionRouter
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.evaluation.baselines import (
    CallingStationBaseline,
    LooseAggressiveBaseline,
    NitBaseline,
    NonStationaryTiltBaseline,
    PokerAgent,
    RandomLegalBaseline,
    RouterAgent,
    TightAggressiveBaseline,
)
from poketext.evaluation.match_runner import MatchConfig, run_duplicate_match
from poketext.protocol.acpc import format_acpc_response, parse_acpc_matchstate
from poketext.protocol.schema import GameState
from poketext.server.custom_table import CustomTableManager
from poketext.server.table_session import InteractiveTableManager
from poketext.study.service import StudyError, StudyService
from poketext.vision.screenshot_reader import (
    ScreenshotReader,
    ScreenshotReaderError,
    vision_backend_status,
    vision_sdk_available,
)

_STATIC_DIR = Path(__file__).resolve().parent / "static"
_MAX_BODY_BYTES = 16 * 1024 * 1024


def _parse_cards_compact(text: str) -> list[int]:
    cleaned = text.replace(" ", "").replace(",", "").replace("/", "")
    if len(cleaned) % 2 != 0:
        raise ValueError(f"Invalid card string: {text!r}")
    return [card_from_str(cleaned[i : i + 2]) for i in range(0, len(cleaned), 2)]


def _make_opponent(kind: str, seed: int) -> PokerAgent:
    k = kind.lower().strip()
    if k == "tag":
        return TightAggressiveBaseline(seed=seed)
    if k == "lag":
        return LooseAggressiveBaseline(seed=seed)
    if k == "calling_station":
        return CallingStationBaseline(seed=seed)
    if k == "nit":
        return NitBaseline(seed=seed)
    if k == "tilt_drift":
        return NonStationaryTiltBaseline(switch_after_hands=40, seed=seed)
    if k == "random":
        return RandomLegalBaseline(seed=seed)
    raise ValueError(f"Unsupported opponent archetype: {kind!r}")


def _native_available() -> bool:
    try:
        from poketext.native import NATIVE_AVAILABLE

        return bool(NATIVE_AVAILABLE)
    except ImportError:
        return False


class DecisionHTTPServer(ThreadingHTTPServer):
    """ThreadingHTTPServer carrying router, SQLite DB, OpponentModeler, and Table Manager."""

    # Disable SO_REUSEADDR on Windows so two servers can NEVER silently dual-bind the same port!
    allow_reuse_address = False

    def __init__(
        self,
        server_address: tuple[str, int],
        router: HybridDecisionRouter,
        db: Any | None = None,
        opponent_modeler: Any | None = None,
    ) -> None:
        self.router = router
        self.db = db
        self.opponent_modeler = opponent_modeler or router.opponent_modeler
        self.router_lock = threading.Lock()
        advisor_router = HybridDecisionRouter(
            preflop_engine=router.preflop,
            river_solver=router.river_solver,
            postflop_solver=router.postflop_solver,
            opponent_modeler=self.opponent_modeler,
            enable_rnr=False,
            enable_depth_limited_postflop=True,
            sampling_mode="mixed",
            seed=777,
        )
        self.table_manager = InteractiveTableManager(
            ai_router=router,
            advisor_router=advisor_router,
            db=db,
            seed=2026,
        )
        self.custom_table_manager = CustomTableManager(
            ai_router=router,
            advisor_router=advisor_router,
            db=db,
            opponent_modeler=self.opponent_modeler,
            seed=2026,
        )
        self.screenshot_reader = ScreenshotReader()
        # Private table manager for study replays / hand-history imports (never listed as live tables).
        self.study_table_manager = CustomTableManager(
            ai_router=router,
            advisor_router=advisor_router,
            db=db,
            opponent_modeler=self.opponent_modeler,
            seed=4242,
        )
        self.study_service = StudyService(self.study_table_manager, db, lock=self.router_lock)
        super().__init__(server_address, _DecisionRequestHandler)


class _DecisionRequestHandler(BaseHTTPRequestHandler):
    server: DecisionHTTPServer  # type: ignore[assignment]

    def log_message(self, format: str, *args: Any) -> None:
        return

    def _send_json(self, status: HTTPStatus, payload: dict[str, Any] | list[Any]) -> None:
        body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(int(status))
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Access-Control-Allow-Origin", "*")
        self.end_headers()
        self.wfile.write(body)

    def _send_file(self, file_path: Path) -> None:
        if not file_path.is_file():
            self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Static asset not found: {file_path.name}"})
            return
        data = file_path.read_bytes()
        mime, _ = mimetypes.guess_type(str(file_path))
        content_type = mime or "application/octet-stream"
        if content_type.startswith("text/") or content_type == "application/javascript":
            content_type += "; charset=utf-8"
        self.send_response(int(HTTPStatus.OK))
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _read_body(self) -> bytes:
        length = int(self.headers.get("Content-Length", "0"))
        if length <= 0:
            return b""
        if length > _MAX_BODY_BYTES:
            raise ValueError(f"Request body too large ({length} bytes)")
        return self.rfile.read(length)

    def do_OPTIONS(self) -> None:  # noqa: N802
        self.send_response(int(HTTPStatus.NO_CONTENT))
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.end_headers()

    def do_GET(self) -> None:  # noqa: N802
        parsed = urllib.parse.urlparse(self.path)
        path = parsed.path

        if path in ("/", "/index.html"):
            self._send_file(_STATIC_DIR / "index.html")
            return

        if path.startswith("/static/"):
            rel = path[len("/static/") :]
            if "/" in rel or "\\" in rel or ".." in rel:
                self._send_json(HTTPStatus.FORBIDDEN, {"error": "Invalid static path"})
                return
            self._send_file(_STATIC_DIR / rel)
            return

        if path == "/v1/health":
            self._send_json(
                HTTPStatus.OK,
                {
                    "status": "ok",
                    "version": __version__,
                    "sampling_mode": self.server.router.sampling_mode,
                    "native_cpp_available": _native_available(),
                    "rnr_enabled": self.server.router.enable_rnr,
                    "depth_limited_postflop": self.server.router.enable_depth_limited_postflop,
                    "external_backend": self.server.router.external_backend.name,
                    "external_backend_available": self.server.router.external_backend.is_available(),
                    "db_connected": self.server.db is not None,
                    "vision_sdk_available": vision_sdk_available(),
                    "vision": vision_backend_status(),
                    "flop_cache_hits": self.server.router.postflop_solver.cache_hits,
                    "flop_cache_misses": self.server.router.postflop_solver.cache_misses,
                },
            )
            return

        if path == "/v1/metrics":
            with self.server.router_lock:
                summary = self.server.router.metrics.summary()
                summary["flop_cache_hits"] = self.server.router.postflop_solver.cache_hits
                summary["flop_cache_misses"] = self.server.router.postflop_solver.cache_misses
                summary["native_cpp_available"] = _native_available()
            self._send_json(HTTPStatus.OK, summary)
            return

        if path == "/v1/players":
            if self.server.db is None or self.server.opponent_modeler is None:
                self._send_json(HTTPStatus.OK, {"players": []})
                return
            raw_players = self.server.db.list_players()
            enriched = []
            for row in raw_players:
                pid = row["player_id"]
                prof = self.server.opponent_modeler.get_profile(pid)
                enriched.append(
                    {
                        "player_id": pid,
                        "hands_played": prof.hands_played,
                        "dominant_archetype": prof.dominant_archetype,
                        "archetype_probs": prof.archetype_probs,
                        "hud_stats": prof.hud_stats,
                        "drift_alert": prof.drift_alert,
                        "session_net_bb": prof.session_net_bb,
                    }
                )
            self._send_json(HTTPStatus.OK, {"players": enriched})
            return

        if path.startswith("/v1/players/"):
            pid = urllib.parse.unquote(path[len("/v1/players/") :]).strip()
            if not pid or self.server.opponent_modeler is None:
                self._send_json(HTTPStatus.NOT_FOUND, {"error": "Player modeler not available"})
                return
            prof = self.server.opponent_modeler.get_profile(pid)
            data = prof.to_dict()
            # Enrich each node posterior with its live Level-3 Confidence-Scheduled RNR weight
            for nk, ndata in data.get("node_posteriors", {}).items():
                g = self.server.opponent_modeler.get_rnr_guidance(pid, nk)
                ndata["rnr_p"] = round(g.rnr_p, 4)
                ndata["rnr_reason"] = g.reason
                ndata["confidence_gap"] = round(g.confidence_gap, 4)
            self._send_json(HTTPStatus.OK, data)
            return

        if path == "/v1/pool":
            if self.server.db is None:
                self._send_json(HTTPStatus.OK, {"pool_priors": {}, "recent_hands": []})
                return
            self._send_json(
                HTTPStatus.OK,
                {
                    "pool_priors": self.server.db.get_pool_priors(),
                    "recent_hands": self.server.db.get_recent_hands(limit=25),
                },
            )
            return

        if path == "/v1/study/reviews":
            q = urllib.parse.parse_qs(parsed.query)
            try:
                limit = int((q.get("limit") or ["100"])[0])
                out = self.server.study_service.list_reviews(
                    limit=max(1, min(500, limit)), source=(q.get("source") or [None])[0]
                )
            except StudyError as exc:
                self._send_json(HTTPStatus(exc.status), {"error": str(exc)})
                return
            except ValueError as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
                return
            self._send_json(HTTPStatus.OK, out)
            return

        if path == "/v1/benchmarks":
            if self.server.db is None:
                self._send_json(HTTPStatus.OK, {"benchmarks": []})
                return
            self._send_json(HTTPStatus.OK, {"benchmarks": self.server.db.list_benchmark_runs(limit=30)})
            return

        if path == "/v1/custom-table/presets":
            self._send_json(
                HTTPStatus.OK,
                {"presets": self.server.custom_table_manager.list_presets()},
            )
            return

        if path == "/v1/custom-table/sessions":
            with self.server.router_lock:
                sessions = self.server.custom_table_manager.list_sessions()
            self._send_json(HTTPStatus.OK, {"sessions": sessions})
            return

        if path.startswith("/v1/custom-table/"):
            sid = urllib.parse.unquote(path[len("/v1/custom-table/") :]).strip()
            try:
                with self.server.router_lock:
                    data = self.server.custom_table_manager.get_session(sid)
                self._send_json(HTTPStatus.OK, data)
            except KeyError as exc:
                self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
            return

        self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Unknown route: {path}"})

    def do_POST(self) -> None:  # noqa: N802
        try:
            raw = self._read_body()
        except ValueError as exc:
            self.close_connection = True
            self._send_json(HTTPStatus.REQUEST_ENTITY_TOO_LARGE, {"error": str(exc)})
            return
        path = urllib.parse.urlparse(self.path).path

        if path == "/v1/vision/screenshot":
            self._handle_vision_screenshot(raw)
            return

        if path.startswith("/v1/study/") or path.startswith("/v1/history/"):
            self._handle_study(path, raw)
            return

        if path == "/v1/decide":
            try:
                data = json.loads(raw.decode("utf-8"))
                state = GameState.from_dict(data)
            except (ValueError, KeyError, TypeError, json.JSONDecodeError) as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"Invalid GameState: {exc}"})
                return
            try:
                with self.server.router_lock:
                    resp = self.server.router.decide(state)
            except Exception as exc:  # pragma: no cover
                self._send_json(HTTPStatus.INTERNAL_SERVER_ERROR, {"error": str(exc)})
                return
            self._send_json(HTTPStatus.OK, resp.to_dict())
            return

        if path == "/v1/decide/acpc":
            try:
                text = raw.decode("utf-8").strip()
                if text.startswith("{"):
                    payload = json.loads(text)
                    line = str(payload["matchstate"])
                    sb = float(payload.get("small_blind", 50.0))
                    bb = float(payload.get("big_blind", 100.0))
                    stack = float(payload.get("starting_stack", 20000.0))
                    budget = int(payload.get("time_budget_ms", 5000))
                else:
                    line = text
                    sb, bb, stack, budget = 50.0, 100.0, 20000.0, 5000
                state = parse_acpc_matchstate(
                    line, small_blind=sb, big_blind=bb, starting_stack=stack, time_budget_ms=budget
                )
            except (ValueError, KeyError, TypeError, json.JSONDecodeError) as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"Invalid ACPC input: {exc}"})
                return
            try:
                with self.server.router_lock:
                    resp = self.server.router.decide(state)
                acpc_line = format_acpc_response(line, state, resp)
            except Exception as exc:  # pragma: no cover
                self._send_json(HTTPStatus.INTERNAL_SERVER_ERROR, {"error": str(exc)})
                return
            out = resp.to_dict()
            out["acpc_response"] = acpc_line
            self._send_json(HTTPStatus.OK, out)
            return

        if path == "/v1/table/new":
            try:
                payload = json.loads(raw.decode("utf-8")) if raw else {}
                with self.server.router_lock:
                    result = self.server.table_manager.start_hand(
                        human_id=str(payload.get("human_id", "Human_Pro")),
                        starting_stack_bb=float(payload.get("starting_stack_bb", 100.0)),
                        rake_pct=float(payload.get("rake_pct", 0.05)),
                        rake_cap_bb=float(payload.get("rake_cap_bb", 3.0)),
                        advisor_enabled=bool(payload.get("advisor_enabled", True)),
                        session_id=payload.get("session_id"),
                    )
            except Exception as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"Failed to start hand: {exc}"})
                return
            self._send_json(HTTPStatus.OK, result)
            return

        if path == "/v1/table/action":
            try:
                payload = json.loads(raw.decode("utf-8"))
                with self.server.router_lock:
                    result = self.server.table_manager.apply_human_action(
                        session_id=str(payload["session_id"]),
                        action=str(payload["action"]),
                        amount=float(payload.get("amount", 0.0)),
                        advisor_enabled=payload.get("advisor_enabled"),
                    )
            except Exception as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"Action rejected: {exc}"})
                return
            self._send_json(HTTPStatus.OK, result)
            return

        if path == "/v1/solve/spot":
            try:
                payload = json.loads(raw.decode("utf-8"))
                out = self._handle_solve_spot(payload)
            except Exception as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"Solve failed: {exc}"})
                return
            self._send_json(HTTPStatus.OK, out)
            return

        if path == "/v1/benchmarks/run":
            try:
                payload = json.loads(raw.decode("utf-8")) if raw else {}
                out = self._handle_run_benchmark(payload)
            except Exception as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"Benchmark failed: {exc}"})
                return
            self._send_json(HTTPStatus.OK, out)
            return

        if path.startswith("/v1/custom-table/"):
            try:
                payload = json.loads(raw.decode("utf-8")) if raw else {}
                with self.server.router_lock:
                    mgr = self.server.custom_table_manager
                    if path == "/v1/custom-table/create":
                        out = mgr.create_table(payload)
                    elif path == "/v1/custom-table/next-hand":
                        out = mgr.next_hand(str(payload["session_id"]), payload)
                    elif path == "/v1/custom-table/action":
                        out = mgr.apply_action(
                            session_id=str(payload["session_id"]),
                            action=str(payload["action"]),
                            amount=float(payload.get("amount", 0.0)),
                            advisor_enabled=payload.get("advisor_enabled"),
                            decision_time_ms=(
                                None
                                if payload.get("decision_time_ms") is None
                                else float(payload["decision_time_ms"])
                            ),
                            expected_seat=(
                                None
                                if payload.get("expected_seat") is None
                                else int(payload["expected_seat"])
                            ),
                        )
                    elif path == "/v1/custom-table/step":
                        out = mgr.step_simulation(
                            session_id=str(payload["session_id"]),
                            auto_next_hand=bool(payload.get("auto_next_hand", False)),
                            simulate_manual=bool(payload.get("simulate_manual", False)),
                        )
                    elif path == "/v1/custom-table/options":
                        out = mgr.update_options(str(payload["session_id"]), payload)
                    elif path == "/v1/custom-table/live-patch":
                        out = mgr.live_patch(str(payload["session_id"]), payload)
                    elif path == "/v1/custom-table/undo":
                        out = mgr.undo(str(payload["session_id"]))
                    elif path == "/v1/custom-table/cards":
                        out = mgr.set_cards(str(payload["session_id"]), payload)
                    elif path == "/v1/custom-table/showdown":
                        out = mgr.resolve_showdown(str(payload["session_id"]), payload)
                    elif path == "/v1/custom-table/players/add":
                        out = mgr.add_player(str(payload["session_id"]), payload)
                    elif path == "/v1/custom-table/players/remove":
                        out = mgr.remove_player(
                            str(payload["session_id"]),
                            int(payload["seat"]),
                            redeal=bool(payload.get("redeal", False)),
                            fold_if_acting=bool(payload.get("fold_if_acting", False)),
                        )
                    elif path == "/v1/custom-table/players/sit-out":
                        out = mgr.set_sit_out(
                            str(payload["session_id"]),
                            int(payload["seat"]),
                            sitting_out=bool(payload.get("sitting_out", True)),
                            fold_if_acting=bool(payload.get("fold_if_acting", False)),
                        )
                    elif path == "/v1/custom-table/players/rebuy":
                        out = mgr.rebuy_player(
                            str(payload["session_id"]),
                            int(payload["seat"]),
                            add_bb=(
                                None if payload.get("add_bb") is None else float(payload["add_bb"])
                            ),
                            set_stack_bb=(
                                None
                                if payload.get("set_stack_bb") is None
                                else float(payload["set_stack_bb"])
                            ),
                            apply_mode=str(payload.get("apply_mode", "next_hand")),
                        )
                    elif path == "/v1/custom-table/players/swap":
                        out = mgr.swap_player(
                            str(payload["session_id"]),
                            int(payload["seat"]),
                            player_id=str(payload["player_id"]),
                            controller=payload.get("controller"),
                            stack_bb=(
                                None
                                if payload.get("stack_bb") is None
                                else float(payload["stack_bb"])
                            ),
                            apply_mode=str(payload.get("apply_mode", "next_hand")),
                        )
                    elif path == "/v1/custom-table/players/update":
                        out = mgr.update_player(
                            str(payload["session_id"]),
                            int(payload["seat"]),
                            payload,
                        )
                    else:
                        self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Unknown route: {path}"})
                        return
            except KeyError as exc:
                self._send_json(HTTPStatus.NOT_FOUND, {"error": str(exc)})
                return
            except Exception as exc:
                self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
                return
            self._send_json(HTTPStatus.OK, out)
            return

        self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Unknown route: {path}"})

    def _handle_study(self, path: str, raw: bytes) -> None:
        try:
            payload = json.loads(raw.decode("utf-8")) if raw else {}
            if not isinstance(payload, dict):
                raise ValueError("JSON object expected")
        except (ValueError, UnicodeDecodeError) as exc:
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"JSON inválido: {exc}"})
            return
        svc = self.server.study_service
        try:
            if path == "/v1/study/review":
                draft = payload.get("draft")
                hero_action = payload.get("hero_action")
                if not isinstance(draft, dict) or not isinstance(hero_action, dict):
                    raise StudyError("Faltan 'draft' y 'hero_action'.")
                out = svc.review_spot(
                    draft,
                    hero_action,
                    source=str(payload.get("source") or "screenshot")[:32],
                    source_ref=str(payload.get("source_ref") or "")[:120],
                    notes=str(payload.get("notes") or "")[:2000],
                )
            elif path == "/v1/study/reviews/delete":
                out = svc.delete_review(int(payload["id"]))
            elif path == "/v1/history/import":
                from poketext.history.importer import import_hand_histories

                out = import_hand_histories(svc, payload)
            else:
                self._send_json(HTTPStatus.NOT_FOUND, {"error": f"Unknown route: {path}"})
                return
        except StudyError as exc:
            self._send_json(HTTPStatus(exc.status), {"error": str(exc)})
            return
        except (KeyError, TypeError, ValueError) as exc:
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": str(exc)})
            return
        self._send_json(HTTPStatus.OK, out)

    def _handle_vision_screenshot(self, raw: bytes) -> None:
        try:
            payload = json.loads(raw.decode("utf-8")) if raw else {}
            if not isinstance(payload, dict):
                raise ValueError("JSON object expected")
        except (ValueError, UnicodeDecodeError) as exc:
            self._send_json(HTTPStatus.BAD_REQUEST, {"error": f"JSON inválido: {exc}"})
            return
        hints = payload.get("hints") if isinstance(payload.get("hints"), dict) else {}
        t0 = time.monotonic()

        def log(outcome: str) -> None:
            sys.stderr.write(
                f"[{time.strftime('%H:%M:%S')}] vision/screenshot {len(raw) // 1024} KB "
                f"{payload.get('media_type')} -> {outcome} ({time.monotonic() - t0:.1f}s)\n"
            )
            sys.stderr.flush()

        try:
            # Network-bound: deliberately NOT under router_lock so the tables keep running.
            out = self.server.screenshot_reader.digitize(
                image_base64=str(payload.get("image_base64") or ""),
                media_type=str(payload.get("media_type") or ""),
                hints=hints,
            )
        except ScreenshotReaderError as exc:
            log(f"{exc.status} {exc}")
            self._send_json(HTTPStatus(exc.status), {"error": str(exc)})
            return
        except Exception as exc:  # pragma: no cover - defensive
            log(f"500 {type(exc).__name__}: {exc}")
            self._send_json(HTTPStatus.INTERNAL_SERVER_ERROR, {"error": f"Error al leer la captura: {exc}"})
            return
        log(f"200 {out.get('backend')}")
        self._send_json(HTTPStatus.OK, out)

    def _handle_solve_spot(self, payload: dict[str, Any]) -> dict[str, Any]:
        board = _parse_cards_compact(str(payload["board"]))
        if len(board) not in (3, 4, 5):
            raise ValueError("Board must contain 3 (Flop), 4 (Turn), or 5 (River) cards")
        if len(set(board)) != len(board):
            raise ValueError(f"Duplicate cards in board: {payload['board']!r}")
        dead = set(board)
        oop = HandRange.from_notation(str(payload["oop_range"]), dead_cards=dead)
        ip = HandRange.from_notation(str(payload["ip_range"]), dead_cards=dead)
        pot = float(payload.get("pot", 20.0))
        stack = float(payload.get("effective_stack", 40.0))
        acting = int(payload.get("acting_player", 0))
        bet_sizes = tuple(float(x) for x in payload.get("bet_sizes", [0.5, 1.0]))
        rake_pct = float(payload.get("rake_pct", 0.0))
        rake_cap = float(payload.get("rake_cap", 0.0))
        rnr_p = float(payload.get("rnr_p", 0.0))
        villain_bias = payload.get("villain_bias")
        iterations = int(payload.get("iterations", 250))
        compare_gto = bool(payload.get("compare_gto_vs_rnr", False))

        def _run_once(p_val: float, bias_val: dict[str, float] | None):
            iso_key = None
            cache_hit = False
            if len(board) == 5:
                st = "river"
                solver = RiverDCFRSolver(
                    RiverSolverConfig(
                        bet_sizes_pot=bet_sizes,
                        iterations=iterations,
                        target_exploitability_pct=0.15,
                        time_budget_ms=4000,
                        max_combos_per_side=160,
                    )
                )
                res = solver.solve(
                    board=board,
                    oop_range=oop,
                    ip_range=ip,
                    pot_before_river=pot,
                    effective_stack=stack,
                    acting_player=acting,
                    rake_pct=rake_pct,
                    rake_cap=rake_cap,
                    rnr_p=p_val,
                    villain_action_bias=bias_val,
                )
            elif len(board) == 4:
                st = "turn"
                dl = DepthLimitedPostflopSolver(
                    PostflopDepthLimitedConfig(
                        turn_bet_sizes_pot=bet_sizes,
                        turn_iterations=min(iterations, 220),
                        max_combos_per_side=120,
                        time_budget_ms=4000,
                    )
                )
                res = dl.solve_turn(
                    board4=board,
                    oop_range=oop,
                    ip_range=ip,
                    pot_before_turn=pot,
                    effective_stack=stack,
                    acting_player=acting,
                    rake_pct=rake_pct,
                    rake_cap=rake_cap,
                    rnr_p=p_val,
                    villain_action_bias=bias_val,
                )
            else:
                st = "flop"
                dl = DepthLimitedPostflopSolver(
                    PostflopDepthLimitedConfig(
                        flop_bet_sizes_pot=bet_sizes,
                        flop_iterations=min(iterations, 180),
                        max_combos_per_side=100,
                        flop_runouts=1176 if _native_available() else 200,
                        time_budget_ms=4000,
                    )
                )
                res, iso_key, cache_hit = dl.solve_flop(
                    board3=board,
                    oop_range=oop,
                    ip_range=ip,
                    pot_before_flop=pot,
                    effective_stack=stack,
                    acting_player=acting,
                    rake_pct=rake_pct,
                    rake_cap=rake_cap,
                    rnr_p=p_val,
                    villain_action_bias=bias_val,
                )
            return st, res, iso_key, cache_hit

        street, res, iso_key, cache_hit = _run_once(rnr_p, villain_bias)
        out: dict[str, Any] = {
            "street": street,
            "board": [card_to_str(c) for c in board],
            "isomorphic_flop": iso_key,
            "cache_hit": cache_hit,
            "pot": pot,
            "effective_stack": stack,
            "acting_player": acting,
            "oop_combos": len(res.oop_combos),
            "ip_combos": len(res.ip_combos),
            "oop_ev": round(res.oop_ev, 4),
            "ip_ev": round(res.ip_ev, 4),
            "exploitability_pct_pot": round(res.exploitability_pct_pot, 4),
            "gto_safety_exploitability_pct": (
                None
                if res.gto_safety_exploitability_pct is None
                else round(res.gto_safety_exploitability_pct, 4)
            ),
            "rnr_p": round(res.rnr_p, 4),
            "rake_pct": rake_pct,
            "iterations_run": res.iterations_run,
            "latency_ms": round(res.latency_ms, 2),
            "root_actions": [lbl for lbl, _ in res.root_actions],
            "aggregate_strategy": {k: round(v, 4) for k, v in res.aggregate_strategy().items()},
            "grid_13x13": build_strategy_grid_13x13(res),
        }

        if compare_gto and rnr_p > 0.0 and villain_bias:
            _, gto_res, _, _ = _run_once(0.0, None)
            hero_ev_rnr = res.oop_ev if acting == 0 else res.ip_ev
            hero_ev_gto = gto_res.oop_ev if acting == 0 else gto_res.ip_ev
            out["gto_comparison"] = {
                "gto_oop_ev": round(gto_res.oop_ev, 4),
                "gto_ip_ev": round(gto_res.ip_ev, 4),
                "gto_exploitability_pct_pot": round(gto_res.exploitability_pct_pot, 4),
                "gto_aggregate_strategy": {
                    k: round(v, 4) for k, v in gto_res.aggregate_strategy().items()
                },
                "rnr_ev_delta_chips": round(hero_ev_rnr - hero_ev_gto, 4),
                "rnr_ev_delta_pct_pot": round(100.0 * (hero_ev_rnr - hero_ev_gto) / pot, 3),
            }
        return out

    def _handle_run_benchmark(self, payload: dict[str, Any]) -> dict[str, Any]:
        opponent_kind = str(payload.get("opponent", "calling_station"))
        deals = max(10, min(200, int(payload.get("deals", 40))))
        rake_pct = float(payload.get("rake_pct", 0.05))
        rake_cap_bb = float(payload.get("rake_cap_bb", 3.0))
        seed = int(payload.get("seed", 2026))
        ab_mode = bool(payload.get("ab_compare_rnr", True))

        # Arm A: Pure GTO DCFR+
        gto_router = HybridDecisionRouter(
            river_solver=RiverDCFRSolver(
                RiverSolverConfig(iterations=100, time_budget_ms=250, max_combos_per_side=70)
            ),
            postflop_solver=DepthLimitedPostflopSolver(
                PostflopDepthLimitedConfig(
                    flop_iterations=60,
                    turn_iterations=80,
                    flop_runouts=90,
                    max_combos_per_side=50,
                    time_budget_ms=250,
                )
            ),
            enable_rnr=False,
            enable_depth_limited_postflop=True,
            seed=seed,
            equity_samples=100,
        )
        arm_a_hero = RouterAgent(gto_router, agent_name="Poketext_GTO_Pure")
        villain_a = _make_opponent(opponent_kind, seed=seed + 100)
        cfg_a = MatchConfig(
            num_deals=deals,
            duplicate=True,
            rake_pct=rake_pct,
            rake_cap_bb=rake_cap_bb,
            seed=seed,
            aivat_mc_samples=120,
            table_id=f"bench_gto_{opponent_kind}_{seed}",
        )
        sum_a, _ = run_duplicate_match(arm_a_hero, villain_a, cfg_a, db=None)
        res_out: dict[str, Any] = {"arm_a_gto": sum_a.to_dict()}

        if self.server.db is not None:
            self.server.db.record_benchmark_run(
                name=f"GTO vs {opponent_kind} ({deals * 2}h)",
                summary=sum_a.to_dict(),
            )

        if ab_mode and self.server.db is not None and self.server.opponent_modeler is not None:
            # Arm B: Adaptive Bayesian RNR (persists live hands into DB so modeler adapts online!)
            rnr_router = HybridDecisionRouter(
                river_solver=RiverDCFRSolver(
                    RiverSolverConfig(iterations=100, time_budget_ms=250, max_combos_per_side=70)
                ),
                postflop_solver=DepthLimitedPostflopSolver(
                    PostflopDepthLimitedConfig(
                        flop_iterations=60,
                        turn_iterations=80,
                        flop_runouts=90,
                        max_combos_per_side=50,
                        time_budget_ms=250,
                    )
                ),
                opponent_modeler=self.server.opponent_modeler,
                enable_rnr=True,
                enable_depth_limited_postflop=True,
                seed=seed,
                equity_samples=100,
            )
            arm_b_hero = RouterAgent(rnr_router, agent_name="Poketext_Adaptive_RNR")
            villain_b = _make_opponent(opponent_kind, seed=seed + 100)
            cfg_b = MatchConfig(
                num_deals=deals,
                duplicate=True,
                rake_pct=rake_pct,
                rake_cap_bb=rake_cap_bb,
                seed=seed,
                aivat_mc_samples=120,
                table_id=f"bench_rnr_{opponent_kind}_{seed}",
            )
            sum_b, _ = run_duplicate_match(arm_b_hero, villain_b, cfg_b, db=self.server.db)
            b_dict = sum_b.to_dict()
            b_dict["rnr_activations"] = rnr_router.metrics.rnr_activations
            res_out["arm_b_rnr"] = b_dict
            res_out["villain_profile_after_match"] = self.server.opponent_modeler.get_profile(
                villain_b.name
            ).to_dict()
            self.server.db.record_benchmark_run(
                name=f"Adaptive RNR vs {opponent_kind} ({deals * 2}h)",
                summary=b_dict,
            )

        return res_out


def create_decision_server(
    host: str = "127.0.0.1",
    port: int = 8080,
    router: HybridDecisionRouter | None = None,
    db: Any | None = None,
    opponent_modeler: Any | None = None,
) -> DecisionHTTPServer:
    return DecisionHTTPServer(
        (host, port),
        router=router or HybridDecisionRouter(),
        db=db,
        opponent_modeler=opponent_modeler,
    )


def run_server(
    host: str = "127.0.0.1",
    port: int = 8080,
    router: HybridDecisionRouter | None = None,
    db: Any | None = None,
    opponent_modeler: Any | None = None,
) -> None:
    srv = create_decision_server(
        host=host, port=port, router=router, db=db, opponent_modeler=opponent_modeler
    )
    actual_host, actual_port = srv.server_address
    print(f"Poketext MVP Console & Decision API listening on http://{actual_host}:{actual_port}")
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        srv.server_close()
