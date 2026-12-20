"""Study journal service: replay a decision spot, ask the RTA, compare with the hero's real action.

The RTA strategy is computed only once the hero's actual action has been submitted, so the flow is
"commit your decision, then compare" — a post-session learning loop.
"""

from __future__ import annotations

import threading
import uuid
from contextlib import nullcontext
from typing import Any

from poketext.study.compare import classify_hero_action, compare_with_strategy
from poketext.study.replay import ReplayError, reconstruct_street_actions


class StudyError(ValueError):
    def __init__(self, message: str, status: int = 400) -> None:
        super().__init__(message)
        self.status = status


def _cards_list(raw: Any) -> list[str]:
    if isinstance(raw, list):
        return [str(c) for c in raw]
    s = str(raw or "").replace(" ", "").replace(",", "")
    return [s[i : i + 2] for i in range(0, len(s), 2)] if len(s) % 2 == 0 else []


def build_create_payload(draft: dict[str, Any], session_id: str) -> dict[str, Any]:
    """Custom table payload (start of the street) from a builder/screenshot draft."""
    seats_in = draft.get("seats") or []
    hero_seat = int(draft.get("hero_seat", 0))
    seats = []
    for i, s in enumerate(seats_in):
        item: dict[str, Any] = {
            "player_id": str(s.get("player_id") or f"Jugador_{i + 1}")[:32],
            "controller": "human" if i == hero_seat else "manual",
            "stack_bb": max(1.0, float(s.get("stack_bb") or 100.0)),
            "is_hero": i == hero_seat,
        }
        if i == hero_seat:
            cards = _cards_list(s.get("hole_cards"))
            if len(cards) != 2:
                raise StudyError("Faltan las 2 cartas del Hero: el RTA las necesita para recomendar.")
            item["hole_cards"] = cards
        seats.append(item)
    board = _cards_list(draft.get("initial_board"))
    payload: dict[str, Any] = {
        "session_id": session_id,
        "name": str(draft.get("name") or "Estudio"),
        "small_blind": float(draft.get("small_blind") or 0.5),
        "big_blind": float(draft.get("big_blind") or 1.0),
        "ante": float(draft.get("ante") or 0.0),
        "straddle": bool(draft.get("straddle", False)),
        "rake_pct": float(draft.get("rake_pct", 0.05)),
        "rake_cap_bb": float(draft.get("rake_cap_bb", 3.0)),
        "deck_mode": "manual",
        "step_mode": False,
        "dynamic_ecosystem": False,
        "advisor_enabled": True,
        "auto_top_up": False,
        "button_seat": int(draft.get("button_seat", 0)),
        "hero_seat": hero_seat,
        "seats": seats,
    }
    if board:
        payload["initial_board"] = board
    if board and draft.get("initial_pot_bb") is not None:
        payload["initial_pot_bb"] = float(draft["initial_pot_bb"])
    return payload


def spot_snapshot(sess: dict[str, Any]) -> dict[str, Any]:
    hero_idx = int(sess["hero_seat"])
    seats = sess.get("seats") or []
    hero = seats[hero_idx]
    in_hand = [s for s in seats if s.get("in_hand")]
    others = [s for s in in_hand if s["seat"] != hero_idx]
    hero_total = float(hero["stack_bb"]) + float(hero["committed_street_bb"])
    eff = min([hero_total] + [float(o["stack_bb"]) + float(o["committed_street_bb"]) for o in others])
    return {
        "street": sess["street"],
        "board": sess.get("board") or [],
        "hero_cards": hero.get("cards") or [],
        "position": hero.get("position"),
        "pot_bb": float(sess["pot_bb"]),
        "to_call_bb": float(sess["to_call_bb"]),
        "current_bet_bb": float(sess["current_bet_bb"]),
        "hero_committed_bb": float(hero["committed_street_bb"]),
        "hero_max_commit_bb": hero_total,
        "effective_stack_bb": round(eff, 2),
        "players_in_hand": len(in_hand),
        "seats": [
            {
                "player_id": s["player_id"],
                "position": s.get("position"),
                "stack_bb": s["stack_bb"],
                "committed_street_bb": s["committed_street_bb"],
                "in_hand": s["in_hand"],
                "is_hero": s["seat"] == hero_idx,
            }
            for s in seats
        ],
        "legal_actions": sess.get("legal_actions") or [],
    }


def evaluate_decision(
    sess: dict[str, Any],
    hero_action: dict[str, Any],
) -> tuple[dict[str, Any], dict[str, Any], dict[str, Any]]:
    """Return (spot, advisor, comparison) for a session where the hero is to act."""
    advisor = sess.get("advisor")
    if not advisor:
        raise StudyError("El RTA no devolvió recomendación para este spot.", status=422)
    spot = spot_snapshot(sess)
    strategy = advisor.get("strategy") or {}
    try:
        hero_key = classify_hero_action(
            str(hero_action.get("action") or ""),
            None if hero_action.get("amount_bb") in (None, "") else float(hero_action["amount_bb"]),
            strategy,
            pot_bb=spot["pot_bb"],
            to_call_bb=spot["to_call_bb"],
            committed_bb=spot["hero_committed_bb"],
            current_bet_bb=spot["current_bet_bb"],
            max_commit_bb=spot["hero_max_commit_bb"],
        )
        comparison = compare_with_strategy(
            hero_key, strategy, advisor.get("action_evs"), float(sess.get("big_blind") or 1.0)
        )
    except ValueError as exc:
        raise StudyError(str(exc)) from exc
    return spot, advisor, comparison


def review_record(
    *,
    source: str,
    source_ref: str,
    spot: dict[str, Any],
    advisor: dict[str, Any],
    comparison: dict[str, Any],
    hero_action: dict[str, Any],
    notes: str = "",
) -> dict[str, Any]:
    amt = hero_action.get("amount_bb")
    return {
        "source": source,
        "source_ref": source_ref,
        "street": spot["street"],
        "position": spot.get("position"),
        "hero_cards": "".join(spot.get("hero_cards") or []),
        "board": "".join(spot.get("board") or []),
        "pot_bb": spot["pot_bb"],
        "to_call_bb": spot["to_call_bb"],
        "effective_stack_bb": spot["effective_stack_bb"],
        "players_in_hand": spot["players_in_hand"],
        "hero_action": str(hero_action.get("action") or "").lower(),
        "hero_amount_bb": None if amt in (None, "") else float(amt),
        "hero_key": comparison["hero_key"],
        "hero_freq": comparison["hero_freq"],
        "best_key": comparison["best_key"],
        "best_freq": comparison["best_freq"],
        "verdict": comparison["verdict"],
        "ev_loss_bb": comparison["ev_loss_bb"],
        "strategy_json": advisor.get("strategy") or {},
        "advisor_json": advisor,
        "spot_json": spot,
        "notes": notes,
    }


def street_is_postflop(draft: dict[str, Any]) -> bool:
    return str(draft.get("street") or "preflop") != "preflop"


class StudyService:
    """Owns a private CustomTableManager so study replays never show up as live tables."""

    def __init__(self, manager: Any, db: Any | None, lock: Any | None = None) -> None:
        self.manager = manager
        self.db = db
        self.lock = lock or threading.Lock()

    def _require_db(self) -> Any:
        if self.db is None:
            raise StudyError("El servidor no tiene base de datos: inicialo con --db.", status=503)
        return self.db

    def replay_to_decision(self, draft: dict[str, Any]) -> tuple[dict[str, Any], list[dict[str, Any]]]:
        """Create the spot and replay the street up to the hero's decision (caller holds the lock)."""
        sid = f"study_{uuid.uuid4().hex[:10]}"
        payload = build_create_payload(draft, sid)
        street = str(draft.get("street") or "preflop")
        seats = draft.get("seats") or []
        try:
            actions = reconstruct_street_actions(
                [
                    {
                        "status": s.get("status") or "active",
                        "street_bet_bb": s.get("street_bet_bb") or 0.0,
                        "stack_bb": s.get("stack_bb") or 100.0,
                    }
                    for s in seats
                ],
                button_seat=payload["button_seat"],
                hero_seat=payload["hero_seat"],
                street=street,
                small_blind_bb=payload["small_blind"] / payload["big_blind"],
                straddle=payload["straddle"],
            )
        except ReplayError as exc:
            raise StudyError(f"No se pudo reconstruir la calle: {exc}") from exc

        try:
            sess = self.manager.create_table(payload)
            if sess.get("street") != street:
                raise StudyError(
                    f"El board cargado corresponde a {sess.get('street')}, pero el spot es {street}."
                )
            bb = payload["big_blind"]
            for a in actions:
                sess = self.manager.apply_action(
                    sid,
                    a["action"],
                    a["amount_bb"] * bb,
                    expected_seat=a["seat"],
                    decision_time_ms=0.0,
                )
            if sess.get("finished") or sess.get("street") != street or sess.get("actor_seat") != payload["hero_seat"]:
                raise StudyError(
                    "Al reproducir las apuestas la mano no quedó en tu decisión. Revisá estados y apuestas de la calle."
                )
            return sess, actions
        except StudyError:
            self.manager.sessions.pop(sid, None)
            raise
        except ValueError as exc:
            self.manager.sessions.pop(sid, None)
            raise StudyError(f"El simulador rechazó el spot: {exc}") from exc

    def review_spot(
        self,
        draft: dict[str, Any],
        hero_action: dict[str, Any],
        *,
        source: str = "screenshot",
        source_ref: str = "",
        notes: str = "",
    ) -> dict[str, Any]:
        db = self._require_db()
        lock = self.lock if self.lock is not None else nullcontext()
        with lock:
            sess, actions = self.replay_to_decision(draft)
            try:
                spot, advisor, comparison = evaluate_decision(sess, hero_action)
            finally:
                self.manager.sessions.pop(sess["session_id"], None)
        warnings: list[str] = []
        seats_in = draft.get("seats") or []
        hero_i = int(draft.get("hero_seat", 0))
        if seats_in and 0 <= hero_i < len(seats_in):
            bets = [float(x.get("street_bet_bb") or 0.0) for x in seats_in]
            behind = float(seats_in[hero_i].get("stack_bb") or 0.0) - bets[hero_i]
            expected_call = max(0.0, min(max(bets) - bets[hero_i], behind))
            if street_is_postflop(draft) or max(bets) > 0:
                if abs(expected_call - spot["to_call_bb"]) > 0.05:
                    warnings.append(
                        f"El monto a pagar reconstruido ({spot['to_call_bb']:.2f} bb) difiere de las apuestas cargadas "
                        f"({expected_call:.2f} bb): el simulador ajustó algún monto al mínimo legal."
                    )
        record = review_record(
            source=source,
            source_ref=source_ref or sess["session_id"],
            spot=spot,
            advisor=advisor,
            comparison=comparison,
            hero_action=hero_action,
            notes=notes,
        )
        review_id = db.record_study_review(record)
        return {
            "id": review_id,
            "spot": spot,
            "advisor": advisor,
            "comparison": comparison,
            "replayed_actions": actions,
            "hero_action": hero_action,
            "warnings": warnings,
        }

    def list_reviews(self, limit: int = 100, source: str | None = None) -> dict[str, Any]:
        db = self._require_db()
        return {"reviews": db.list_study_reviews(limit=limit, source=source), "summary": db.study_summary()}

    def delete_review(self, review_id: int) -> dict[str, Any]:
        db = self._require_db()
        return {"deleted": db.delete_study_review(review_id)}
