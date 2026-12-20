"""Rebuild the action of the current street from a single snapshot taken at the hero's decision.

A screenshot only shows each player's final bet on the street, not the order of the actions.
``reconstruct_street_actions`` produces one legal sequence that ends with the hero to act; the
Custom Table engine then replays it and rejects anything inconsistent, so a wrong guess can never
silently produce a corrupted spot.
"""

from __future__ import annotations

from typing import Any

_EPS = 1e-6


class ReplayError(ValueError):
    """The snapshot cannot be turned into a legal sequence ending at the hero's decision."""


def forced_bets(
    n: int,
    button_seat: int,
    street: str,
    small_blind_bb: float,
    straddle: bool,
) -> tuple[dict[int, float], int]:
    """Blinds posted automatically by the engine and the first seat to act (indices in 0..n-1)."""
    if street != "preflop":
        return {}, (button_seat + 1) % n
    if n == 2:
        sb_seat, bb_seat = button_seat, (button_seat + 1) % n
    else:
        sb_seat, bb_seat = (button_seat + 1) % n, (button_seat + 2) % n
    posted = {sb_seat: small_blind_bb, bb_seat: 1.0}
    last = bb_seat
    if straddle and n >= 4:
        last = (button_seat + 3) % n
        posted[last] = 2.0
    return posted, (last + 1) % n


def reconstruct_street_actions(
    seats: list[dict[str, Any]],
    *,
    button_seat: int,
    hero_seat: int,
    street: str,
    small_blind_bb: float = 0.5,
    straddle: bool = False,
) -> list[dict[str, Any]]:
    """Return ``[{"seat", "action", "amount_bb"}]`` leading to the hero's decision.

    ``seats[i]`` needs ``status`` (active | folded | all_in), ``street_bet_bb`` (final bet in front of
    the player on this street) and ``stack_bb`` (stack at the start of the street, bet included).
    ``amount_bb`` is the total committed on the street after the action, like the engine expects.
    """
    n = len(seats)
    if n < 2:
        raise ReplayError("Se necesitan al menos 2 jugadores.")
    if not (0 <= hero_seat < n):
        raise ReplayError("Asiento del Hero inválido.")
    if seats[hero_seat].get("status") == "folded":
        raise ReplayError("El Hero figura foldeado: no hay decisión para estudiar.")

    posted, first = forced_bets(n, button_seat, street, small_blind_bb, straddle)
    stack = [max(0.0, float(s.get("stack_bb") or 0.0)) for s in seats]
    committed = [min(stack[i], posted.get(i, 0.0)) for i in range(n)]
    final = []
    for i, s in enumerate(seats):
        f = max(0.0, float(s.get("street_bet_bb") or 0.0))
        f = min(max(f, committed[i]), stack[i]) if stack[i] > 0 else f
        final.append(f)
    status = [str(s.get("status") or "active") for s in seats]

    cur = max(committed)
    last_delta = 1.0
    acted: set[int] = set()
    out_of_hand: set[int] = set()
    actions: list[dict[str, Any]] = []

    def push(seat: int, action: str, amount: float = 0.0) -> None:
        actions.append({"seat": seat, "action": action, "amount_bb": round(amount, 4)})
        acted.add(seat)

    def raise_to(seat: int, target: float) -> None:
        nonlocal cur, last_delta
        if target > cur + _EPS:
            push(seat, "bet" if cur <= _EPS else "raise", target)
            last_delta = max(last_delta, target - cur) if street == "preflop" else max(1.0, target - cur)
            cur = target
        elif abs(target - cur) <= _EPS:
            push(seat, "call", target)
        elif status[seat] == "all_in" or target >= stack[seat] - _EPS:
            push(seat, "call", target)  # all-in for less than the current bet
        else:
            raise ReplayError(
                f"Asiento {seat}: su apuesta ({target:g} bb) es menor a la apuesta vigente ({cur:g} bb) "
                "y no está all-in. Revisá las apuestas."
            )
        committed[seat] = target

    def next_target(seat: int) -> float:
        """Final bet, or an intermediate level when someone else must raise in between."""
        lower = [
            final[q]
            for q in range(n)
            if q != seat
            and q not in out_of_hand
            and committed[q] < final[q] - _EPS
            and cur + _EPS < final[q] < final[seat] - _EPS
        ]
        if not lower:
            return final[seat]
        nxt = min(lower)
        # Smaller first bet so the later raise to ``nxt`` is a legal (min-)raise.
        x = min(max(nxt / 3.0, cur + max(1.0, last_delta if cur > _EPS else 1.0)), (nxt + cur) / 2.0)
        if x <= cur + _EPS or x >= nxt - _EPS:
            raise ReplayError("Las apuestas de la calle no permiten una secuencia de subidas válida.")
        return round(x, 4)

    idx = first
    for _ in range(10 * n):
        p = idx
        idx = (idx + 1) % n
        if p in out_of_hand:
            continue
        if p == hero_seat:
            if committed[p] >= final[p] - _EPS:
                if committed[p] >= stack[p] - _EPS and stack[p] > 0:
                    raise ReplayError("El Hero ya está all-in: no le queda decisión.")
                return actions
            raise_to(p, next_target(p))
            continue
        if committed[p] >= stack[p] - _EPS and p in acted:
            continue  # all-in, nothing left to do
        if committed[p] < final[p] - _EPS:
            raise_to(p, next_target(p))
            continue
        if status[p] == "folded":
            if cur > committed[p] + _EPS:
                push(p, "fold")
                out_of_hand.add(p)
            elif p not in acted:
                push(p, "check")
            else:
                raise ReplayError(f"Asiento {seat_label(p)} figura foldeado sin apuesta a la que foldear.")
            continue
        if p not in acted and cur <= committed[p] + _EPS:
            push(p, "check")
            continue
        if cur > committed[p] + _EPS:
            raise ReplayError(
                f"Asiento {seat_label(p)} todavía debería actuar antes que el Hero frente a {cur:g} bb. "
                "Revisá estados y apuestas."
            )
    raise ReplayError("No se pudo reconstruir la secuencia de acciones de la calle.")


def seat_label(idx: int) -> str:
    return f"#{idx}"
