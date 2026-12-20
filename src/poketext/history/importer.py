"""Import exported hand histories by replaying each hand through the Custom Table engine.

Replaying (instead of writing rows directly) reuses the exact persistence path of live tables:
the same node classification, sizing buckets, showdown-censoring counters and Bayesian profile
updates. The engine also validates every action, so a hand that cannot be reproduced faithfully is
reported and skipped instead of polluting the database.

Optionally, each hero decision is compared with the RTA (``review_hero_decisions``) and stored in
the study journal — a post-session leak finder over the user's own hands.
"""

from __future__ import annotations

import uuid
from typing import Any

from poketext.history.parser import ParsedHand, parse_hand_histories
from poketext.study.service import StudyError, evaluate_decision, review_record

MAX_CHUNK = 50


class HandReplayError(ValueError):
    pass


def _seat_layout(hand: ParsedHand) -> tuple[list[Any], int]:
    """Dealt-in seats in clockwise order and the button index among them."""
    seats = [s for s in sorted(hand.seats, key=lambda s: s.seat_no) if not s.sitting_out]
    if len(seats) < 2:
        raise HandReplayError("menos de 2 jugadores repartidos")
    if len(seats) > 9:
        raise HandReplayError("más de 9 jugadores")
    names = [s.name for s in seats]
    n = len(seats)

    # Derive the button from who posted the blinds (robust to dead buttons / sitting-out buttons).
    sb_poster = next((p.player for p in hand.posts if p.kind == "sb"), None)
    bb_poster = next((p.player for p in hand.posts if p.kind == "bb"), None)
    btn_idx: int | None = None
    if sb_poster in names:
        sb_idx = names.index(sb_poster)
        btn_idx = sb_idx if n == 2 else (sb_idx - 1) % n
    elif bb_poster in names:
        bb_idx = names.index(bb_poster)
        btn_idx = (bb_idx - 1) % n if n == 2 else (bb_idx - 2) % n
    if btn_idx is None:
        by_no = [s.seat_no for s in seats]
        if hand.button_seat_no in by_no:
            btn_idx = by_no.index(hand.button_seat_no)
        else:
            raise HandReplayError("no se pudo ubicar el botón")
    # Sanity: blinds must match the engine's posting order.
    expected_sb = btn_idx if n == 2 else (btn_idx + 1) % n
    expected_bb = (btn_idx + 1) % n if n == 2 else (btn_idx + 2) % n
    if sb_poster is not None and names[expected_sb] != sb_poster:
        raise HandReplayError("orden de ciegas no estándar (ciega pequeña muerta o botón muerto)")
    if bb_poster is not None and names[expected_bb] != bb_poster:
        raise HandReplayError("orden de ciegas no estándar")
    return seats, btn_idx


def _create_payload(hand: ParsedHand, seats: list[Any], btn_idx: int, opts: dict[str, Any], sid: str) -> dict[str, Any]:
    if any(p.kind == "dead" for p in hand.posts):
        raise HandReplayError("la mano tiene ciegas muertas, que el simulador no modela")
    bb = float(hand.big_blind)
    names = [s.name for s in seats]
    straddle = False
    if hand.straddle > 0:
        st_poster = next((p.player for p in hand.posts if p.kind == "straddle"), None)
        n = len(seats)
        if (
            n >= 4
            and abs(hand.straddle - 2 * bb) < 1e-9
            and st_poster in names
            and names.index(st_poster) == (btn_idx + 3) % n
        ):
            straddle = True
        else:
            raise HandReplayError("straddle no estándar (el simulador solo modela 2 bb desde UTG)")

    hero = hand.hero if hand.hero in names else None
    hero_idx = names.index(hero) if hero else 0
    known: dict[str, list[str]] = {k: list(v) for k, v in (hand.shown_cards or {}).items()}
    if hero and len(hand.hero_cards) == 2:
        known[hero] = list(hand.hero_cards)

    seat_payloads = []
    for i, s in enumerate(seats):
        stack_bb = float(s.stack) / bb
        if stack_bb < 1.0:
            raise HandReplayError(f"{s.name} tiene menos de 1 bb ({stack_bb:.2f})")
        item: dict[str, Any] = {
            "player_id": s.name[:32],
            "controller": "human" if (hero and i == hero_idx) else "manual",
            "stack_bb": stack_bb,
            "is_hero": i == hero_idx,
        }
        cards = known.get(s.name)
        if cards and len(cards) == 2:
            item["hole_cards"] = cards
        seat_payloads.append(item)

    return {
        "session_id": sid,
        "name": f"HH {hand.table_name}"[:64],
        "small_blind": float(hand.small_blind),
        "big_blind": bb,
        "ante": float(hand.ante or 0.0),
        "straddle": straddle,
        "rake_pct": float(opts.get("rake_pct", 0.05)),
        "rake_cap_bb": float(opts.get("rake_cap_bb", 3.0)),
        "deck_mode": "manual",
        "step_mode": False,
        "dynamic_ecosystem": False,
        "advisor_enabled": bool(opts.get("review_hero_decisions")) and hero is not None,
        "auto_top_up": False,
        "button_seat": btn_idx,
        "hero_seat": hero_idx,
        "seats": seat_payloads,
        "external_hand_id": hand.hand_id,
    }


def replay_hand(svc: Any, hand: ParsedHand, opts: dict[str, Any]) -> dict[str, Any]:
    """Replay one parsed hand; returns a result dict (never raises for per-hand problems)."""
    mgr = svc.manager
    db = svc.db
    sid = f"hh_{uuid.uuid4().hex[:10]}"
    result: dict[str, Any] = {"hand_id": hand.hand_id, "status": "failed", "reviews": 0, "warnings": list(hand.warnings)}
    review = bool(opts.get("review_hero_decisions"))
    try:
        seats, btn_idx = _seat_layout(hand)
        payload = _create_payload(hand, seats, btn_idx, opts, sid)
        names = [s.name for s in seats]
        bb = float(hand.big_blind)
        hero_idx = payload["hero_seat"] if payload["seats"][payload["hero_seat"]]["controller"] == "human" else None
        board = list(hand.board)

        with svc.lock:
            sess = mgr.create_table(payload)

            def deal_pending(s: dict[str, Any]) -> dict[str, Any]:
                for _ in range(4):
                    target = s.get("awaiting_cards")
                    if target not in ("flop", "turn", "river"):
                        return s
                    have = len(s.get("board") or [])
                    need = 3 if target == "flop" else 1
                    cards = board[have : have + need]
                    if len(cards) != need:
                        raise HandReplayError(f"faltan cartas del {target} en el historial")
                    s = mgr.set_cards(sid, {"target": target, "cards": cards})
                return s

            decision_no = 0
            for a in hand.actions:
                sess = deal_pending(sess)
                if sess.get("finished"):
                    raise HandReplayError(f"la mano terminó antes de la acción de {a.player} ({a.action})")
                if a.player not in names:
                    raise HandReplayError(f"jugador desconocido {a.player}")
                idx = names.index(a.player)
                if sess.get("street") != a.street:
                    raise HandReplayError(
                        f"desfase de calle: el simulador está en {sess.get('street')} y la acción es de {a.street}"
                    )
                if review and hero_idx is not None and idx == hero_idx and sess.get("actor_seat") == idx:
                    decision_no += 1
                    ref = f"{hand.hand_id}#{decision_no}"
                    if not db.study_review_exists("hand_history", ref):
                        hero_action = {"action": a.action, "amount_bb": a.amount_to / bb if a.amount_to else None}
                        if a.all_in and a.action in ("bet", "raise"):
                            hero_action["action"] = "all_in"
                        try:
                            spot, advisor, comparison = evaluate_decision(sess, hero_action)
                            db.record_study_review(
                                review_record(
                                    source="hand_history",
                                    source_ref=ref,
                                    spot=spot,
                                    advisor=advisor,
                                    comparison=comparison,
                                    hero_action=hero_action,
                                )
                            )
                            result["reviews"] += 1
                        except StudyError as exc:
                            result["warnings"].append(f"decisión {decision_no}: {exc}")
                try:
                    sess = mgr.apply_action(
                        sid,
                        a.action,
                        float(a.amount_to),
                        expected_seat=idx,
                        decision_time_ms=0.0,
                    )
                except ValueError as exc:
                    raise HandReplayError(f"acción rechazada ({a.player} {a.action}): {exc}") from exc

            for _ in range(6):
                if sess.get("finished"):
                    break
                sess = deal_pending(sess)
                if sess.get("finished"):
                    break
                if sess.get("awaiting_cards") == "showdown" or (
                    sess.get("actor_seat") is None and not sess.get("awaiting_cards")
                ):
                    seat_cards = {}
                    for i, nm in enumerate(names):
                        cards = (hand.shown_cards or {}).get(nm) or (
                            hand.hero_cards if nm == hand.hero else None
                        )
                        if cards and len(cards) == 2:
                            seat_cards[str(i)] = list(cards)
                    alive = [s for s in sess["seats"] if s.get("in_hand")]
                    unknown = [s for s in alive if str(s["seat"]) not in seat_cards]
                    body: dict[str, Any] = {"seat_cards": seat_cards}
                    if unknown:
                        winners = [nm for nm, amt in (hand.collected or {}).items() if amt > 0 and nm in names]
                        if winners:
                            top = max(winners, key=lambda nm: hand.collected[nm])
                            body["winner_seat"] = names.index(top)
                            result["warnings"].append("showdown con cartas no mostradas: se asignó el pozo al ganador del historial")
                    sess = mgr.resolve_showdown(sid, body)
                elif sess.get("actor_seat") is not None:
                    raise HandReplayError("el historial terminó pero el simulador espera otra acción")
            if not sess.get("finished"):
                raise HandReplayError("la mano no se pudo cerrar")
            result["status"] = "imported"
            result["hero_net_bb"] = next(
                (s["net_bb_last_hand"] for s in sess["seats"] if s["is_hero"]), None
            )
    except HandReplayError as exc:
        result["error"] = str(exc)
    except ValueError as exc:
        result["error"] = f"el simulador rechazó la mano: {exc}"
    finally:
        mgr.sessions.pop(sid, None)
    return result


def import_hand_histories(svc: Any, payload: dict[str, Any]) -> dict[str, Any]:
    """Import one chunk of hands. The client loops with ``next_offset`` to show progress."""
    db = svc._require_db()
    text = str(payload.get("text") or "")
    if not text.strip():
        raise StudyError("El archivo está vacío.")
    offset = max(0, int(payload.get("offset", 0)))
    limit = max(1, min(MAX_CHUNK, int(payload.get("limit", 20))))
    opts = {
        "review_hero_decisions": bool(payload.get("review_hero_decisions", False)),
        "rake_pct": max(0.0, min(0.25, float(payload.get("rake_pct", 0.05)))),
        "rake_cap_bb": max(0.0, float(payload.get("rake_cap_bb", 3.0))),
    }

    hands, parse_errors = parse_hand_histories(text)
    chunk = hands[offset : offset + limit]
    results = []
    for hand in chunk:
        if db.hand_exists(hand.hand_id):
            results.append({"hand_id": hand.hand_id, "status": "duplicate", "reviews": 0, "warnings": []})
            continue
        results.append(replay_hand(svc, hand, opts))

    next_offset = offset + len(chunk)
    heroes = sorted({h.hero for h in hands if h.hero})
    return {
        "total_hands": len(hands),
        "offset": offset,
        "next_offset": next_offset if next_offset < len(hands) else None,
        "parse_errors": parse_errors if offset == 0 else [],
        "heroes": heroes,
        "sites": sorted({h.site for h in hands}),
        "imported": sum(1 for r in results if r["status"] == "imported"),
        "duplicates": sum(1 for r in results if r["status"] == "duplicate"),
        "failed": sum(1 for r in results if r["status"] == "failed"),
        "reviews_created": sum(r.get("reviews", 0) for r in results),
        "results": results,
    }
