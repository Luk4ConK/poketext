"""Compare the hero's actual decision with the RTA mixed strategy (post-session study)."""

from __future__ import annotations

import math
import re
from typing import Any

HERO_ACTIONS = ("fold", "check", "call", "bet", "raise", "all_in")

VERDICT_LABELS = {
    "principal": "Coincide con la jugada principal",
    "mixta": "Jugada válida dentro de una estrategia mixta",
    "poco_frecuente": "Jugada poco frecuente para el RTA",
    "desvio": "Desvío: el RTA casi nunca la elige",
}

_SIZED_KEY = re.compile(r"^(bet|raise)_(\d+)p$")


def _key_fraction(key: str) -> float | None:
    m = _SIZED_KEY.match(key)
    return int(m.group(2)) / 100.0 if m else None


def classify_hero_action(
    action: str,
    amount_bb: float | None,
    strategy: dict[str, float],
    *,
    pot_bb: float,
    to_call_bb: float,
    committed_bb: float,
    current_bet_bb: float,
    max_commit_bb: float,
) -> str:
    """Map a real action (``amount_bb`` = total committed on the street) to a strategy key."""
    act = (action or "").strip().lower().replace("-", "_").replace(" ", "_")
    if act in ("allin", "all"):
        act = "all_in"
    if act not in HERO_ACTIONS:
        raise ValueError(f"Acción desconocida: {action!r}. Usá fold, check, call, bet, raise o all_in.")

    if act == "fold":
        return "check" if to_call_bb <= 1e-9 else "fold"
    if act == "check":
        if to_call_bb > 1e-9:
            raise ValueError("No se puede pasar (check) con una apuesta pendiente: elegí fold, call o raise.")
        return "check"
    if act == "call":
        if to_call_bb <= 1e-9:
            return "check"
        return "call"

    # Aggressive actions
    target = max_commit_bb if act == "all_in" else float(amount_bb or 0.0)
    if target <= 0:
        raise ValueError("Indicá el monto total de tu apuesta o subida en esta calle (en bb).")
    is_all_in = act == "all_in" or target >= max_commit_bb - 1e-6
    if is_all_in and "all_in" in strategy:
        return "all_in"

    if to_call_bb <= 1e-9:
        frac = (min(target, max_commit_bb) - committed_bb) / max(pot_bb, 1e-9)
        prefix = "bet"
    else:
        frac = (min(target, max_commit_bb) - current_bet_bb) / max(pot_bb + to_call_bb, 1e-9)
        prefix = "raise"

    sized = [(k, _key_fraction(k)) for k in strategy if _key_fraction(k) is not None]
    same_kind = [(k, f) for k, f in sized if k.startswith(prefix)] or sized
    if same_kind and frac > 0:
        return min(same_kind, key=lambda kf: abs(math.log(max(frac, 1e-3) / kf[1])))[0]
    # Preflop engine uses unsized "raise" (or "bet") keys.
    for generic in (prefix, "raise", "bet"):
        if generic in strategy:
            return generic
    if "all_in" in strategy:
        return "all_in"
    return prefix


def compare_with_strategy(
    hero_key: str,
    strategy: dict[str, float],
    action_evs: dict[str, float] | None,
    big_blind: float,
) -> dict[str, Any]:
    strat = {k: float(v) for k, v in (strategy or {}).items()}
    if not strat:
        raise ValueError("El RTA no devolvió una estrategia para este spot.")
    best_key = max(strat, key=strat.get)
    hero_freq = strat.get(hero_key, 0.0)
    if hero_key == best_key or hero_freq >= 0.5:
        verdict = "principal"
    elif hero_freq >= 0.15:
        verdict = "mixta"
    elif hero_freq >= 0.03:
        verdict = "poco_frecuente"
    else:
        verdict = "desvio"

    ev_loss_bb: float | None = None
    evs = {k: float(v) for k, v in (action_evs or {}).items()}
    if evs and hero_key in evs and big_blind > 0:
        ev_loss_bb = round(max(0.0, (max(evs.values()) - evs[hero_key]) / big_blind), 3)

    return {
        "hero_key": hero_key,
        "hero_freq": round(hero_freq, 4),
        "best_key": best_key,
        "best_freq": round(strat[best_key], 4),
        "verdict": verdict,
        "verdict_label": VERDICT_LABELS[verdict],
        "ev_loss_bb": ev_loss_bb,
    }
