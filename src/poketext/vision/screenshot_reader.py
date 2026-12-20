"""Post-session screenshot digitizer: poker table image -> Custom Simulator builder draft.

Flow (one image at a time, uploaded by the user; no camera stream, no screen capture):

1. ``ScreenshotReader.read`` sends the image to Claude (vision + structured JSON output)
   and gets back a raw ``extraction`` of what is visible on the table.
2. ``build_builder_draft`` (pure, deterministic, unit-tested) turns that extraction into
   the payload shape of the Custom Simulator builder: seats in clockwise order, stacks in
   big blinds rebuilt to the start of the current street, button/hero seats, board and the
   pot at the start of the street, plus the bets the user must replay by hand.
3. The web console loads the draft into the builder so the user can review and correct
   every field before creating the table.

The vision step needs the optional ``anthropic`` package (``pip install poketext[vision]``)
and Claude API credentials (``ant auth login`` or ``ANTHROPIC_API_KEY``).
"""

from __future__ import annotations

import base64
import importlib.util
import json
import os
import re
import shutil
import subprocess
import tempfile
from typing import Any

from poketext.engine.cards import card_from_str

DEFAULT_MODEL = "claude-opus-5-5"
DEFAULT_EFFORT = "high"
# "claude_code": headless Claude Code (`claude -p`) with the user's own claude.ai login — no API
# credits needed. "api": Anthropic SDK with ANTHROPIC_API_KEY / `ant auth login`. "auto" (default):
# Claude Code when the `claude` CLI is installed, otherwise the API.
DEFAULT_BACKEND = "auto"
CLAUDE_CODE_TIMEOUT_S = 300
MAX_IMAGE_BYTES = 5 * 1024 * 1024
SUPPORTED_MEDIA_TYPES = ("image/png", "image/jpeg", "image/webp", "image/gif")

_STREET_BY_BOARD_LEN = {0: "preflop", 3: "flop", 4: "turn", 5: "river"}
_BOARD_LEN_BY_STREET = {"preflop": 0, "flop": 3, "turn": 4, "river": 5}
_IN_HAND = ("active", "all_in")
_AT_TABLE = ("active", "folded", "all_in")

_NULLABLE_NUMBER = {"type": ["number", "null"]}
_NULLABLE_STRING = {"type": ["string", "null"]}
_CARD_LIST = {"type": "array", "items": {"type": "string"}}

EXTRACTION_SCHEMA: dict[str, Any] = {
    "type": "object",
    "properties": {
        "is_poker_table": {"type": "boolean"},
        "game": {
            "type": "object",
            "properties": {
                "variant": {"type": "string", "enum": ["nlhe", "plo", "other", "unknown"]},
                "format": {"type": "string", "enum": ["cash", "tournament", "unknown"]},
                "small_blind": _NULLABLE_NUMBER,
                "big_blind": _NULLABLE_NUMBER,
                "ante": _NULLABLE_NUMBER,
                "stack_units": {
                    "type": "string",
                    "enum": ["currency", "chips", "big_blinds", "unknown"],
                },
                "table_name": _NULLABLE_STRING,
                "straddle": {"type": ["boolean", "null"]},
            },
            "required": [
                "variant",
                "format",
                "small_blind",
                "big_blind",
                "ante",
                "stack_units",
                "table_name",
                "straddle",
            ],
            "additionalProperties": False,
        },
        "street": {
            "type": "string",
            "enum": ["preflop", "flop", "turn", "river", "unknown"],
        },
        "board": _CARD_LIST,
        "pot": _NULLABLE_NUMBER,
        "pot_includes_current_bets": {"type": ["boolean", "null"]},
        "hero_to_act": {"type": "boolean"},
        "call_amount": _NULLABLE_NUMBER,
        "action_buttons": {"type": "array", "items": {"type": "string"}},
        "seats": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "screen_position": {"type": "string"},
                    "name": _NULLABLE_STRING,
                    "stack": _NULLABLE_NUMBER,
                    "bet": _NULLABLE_NUMBER,
                    "status": {
                        "type": "string",
                        "enum": ["active", "folded", "all_in", "sitting_out", "empty"],
                    },
                    "is_hero": {"type": "boolean"},
                    "is_button": {"type": "boolean"},
                    "is_to_act": {"type": "boolean"},
                    "hole_cards": _CARD_LIST,
                },
                "required": [
                    "screen_position",
                    "name",
                    "stack",
                    "bet",
                    "status",
                    "is_hero",
                    "is_button",
                    "is_to_act",
                    "hole_cards",
                ],
                "additionalProperties": False,
            },
        },
        "uncertain_fields": {"type": "array", "items": {"type": "string"}},
        "notes": {"type": "string"},
    },
    "required": [
        "is_poker_table",
        "game",
        "street",
        "board",
        "pot",
        "pot_includes_current_bets",
        "hero_to_act",
        "call_amount",
        "action_buttons",
        "seats",
        "uncertain_fields",
        "notes",
    ],
    "additionalProperties": False,
}

SYSTEM_PROMPT = """You digitize a single image of an online No-Limit Hold'em table so a player can \
review the hand later in a study simulator. The image is either a screenshot or a phone photo of a \
monitor (expect glare, moiré, perspective and blur). Report only what is visible; never guess hidden \
information.

Seats
- List every seat position around the table in clockwise order (the direction the action moves), \
starting with the hero seat (the player whose hole cards are face up, usually bottom center). If no \
hero is visible, start at the bottom-most seat.
- Include empty seats with status "empty" and players marked as away or sitting out with status \
"sitting_out", so the clockwise order stays intact.
- status "folded": cards mucked or greyed out in this hand. "all_in": stack shows 0 or an all-in badge.
- stack: the chips behind (not counting the bet in front of the player). bet: the chips in front of \
the player on the current street only, or null when there is none.
- is_button: the seat with the dealer button. is_to_act: the seat with the active turn timer or highlight.
- hole_cards: only face-up cards (hero, or players who showed their hand).

Numbers
- Write amounts as plain numbers in the units shown on screen ("$1.25" -> 1.25, "12.5 BB" -> 12.5, \
"1.2K" -> 1200). stack_units: "big_blinds" when the client displays amounts in BB, "currency" for \
money, "chips" for play or tournament chips.
- small_blind, big_blind and ante come from the table title or info bar, in the same units as the stacks \
when possible; use null when not visible.
- pot: the pot amount displayed. pot_includes_current_bets: true if that figure already includes the \
bets in front of players on this street (a "Total pot" label usually means true), false if it is only \
the pot collected before this street, null if you cannot tell.

Hero's decision
- The image is usually taken right before the hero acts. hero_to_act: true when the hero's action \
buttons are visible or the hero's turn timer is running.
- action_buttons: the button labels exactly as shown (e.g. "Fold", "Call 1.50", "Raise to 6"). \
call_amount: the amount on the Call button (the amount to call, not the total), null if there is no \
Call button.
- straddle: true if a straddle was posted this hand, false if clearly not, null if unknown.

Cards
- Format every card as rank + suit: ranks A K Q J T 9 8 7 6 5 4 3 2 (write "10" as "T"), suits \
s h d c. Many clients use four colors (spades black, hearts red, diamonds blue, clubs green); read \
the suit symbol first and use the color only to confirm.
- board: the community cards in order. street follows the number of board cards.

Quality
- uncertain_fields: list every value you are not sure about with a short path and reason, e.g. \
"seats[2].stack: digits blurred" or "board[1]: suit unclear".
- notes: one or two short sentences in Spanish with anything the reviewer should check.
- If the image is not a poker table, set is_poker_table to false and leave the rest empty or null."""


class ScreenshotReaderError(Exception):
    """Error with an HTTP status hint for the API layer."""

    def __init__(self, message: str, status: int = 400) -> None:
        super().__init__(message)
        self.status = status


# --------------------------------------------------------------------------------------
# Pure normalization helpers (no network, fully unit-tested)
# --------------------------------------------------------------------------------------

_SUIT_ALIASES = {
    "s": "s",
    "h": "h",
    "d": "d",
    "c": "c",
    "♠": "s",
    "♤": "s",
    "♥": "h",
    "♡": "h",
    "♦": "d",
    "♢": "d",
    "♣": "c",
    "♧": "c",
}


def normalize_card(raw: Any) -> str | None:
    """Return a canonical ``"As"``-style card or ``None`` when it cannot be parsed."""
    if not isinstance(raw, str):
        return None
    s = raw.strip().replace(" ", "")
    if not s:
        return None
    if s.startswith("10"):
        s = "T" + s[2:]
    if len(s) != 2:
        return None
    rank = s[0].upper()
    suit = _SUIT_ALIASES.get(s[1].lower()) or _SUIT_ALIASES.get(s[1])
    if suit is None:
        return None
    card = f"{rank}{suit}"
    try:
        card_from_str(card)
    except ValueError:
        return None
    return card


def _num(value: Any) -> float | None:
    if isinstance(value, bool) or value is None:
        return None
    try:
        out = float(value)
    except (TypeError, ValueError):
        return None
    if out != out or out < 0:  # NaN or negative
        return None
    return out


def _clean_name(raw: Any, fallback: str) -> str:
    name = re.sub(r"\s+", " ", str(raw or "")).strip()
    return (name or fallback)[:32]


def _round_bb(x: float) -> float:
    return round(x + 0.0, 2)


def build_builder_draft(
    extraction: dict[str, Any],
    hints: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Map a vision ``extraction`` to a Custom Simulator builder draft.

    Returns ``{"draft": {...}, "warnings": [...], "uncertain_fields": [...], "notes": str}``.
    ``draft`` mirrors the builder/``/v1/custom-table/create`` payload, plus review-only
    keys (``street``, ``pending_actions``, ``excluded_players``).
    """
    hints = hints or {}
    warnings: list[str] = []

    if not extraction.get("is_poker_table", False):
        raise ScreenshotReaderError(
            "La imagen no parece una mesa de póker. Probá con una captura más nítida y completa.",
            status=422,
        )

    game = extraction.get("game") or {}
    variant = game.get("variant") or "unknown"
    if variant in ("plo", "other"):
        warnings.append(
            f"La captura parece ser {variant.upper()}, pero el simulador solo modela No-Limit Hold'em."
        )
    if game.get("format") == "tournament":
        warnings.append(
            "Parece una mesa de torneo: el simulador es de cash game (sin ICM ni estructura de ciegas)."
        )

    # ---- Stakes and unit conversion -------------------------------------------------
    units = str(hints.get("stack_units") or game.get("stack_units") or "unknown")
    sb = _num(hints.get("small_blind")) or _num(game.get("small_blind"))
    bb = _num(hints.get("big_blind")) or _num(game.get("big_blind"))
    ante = _num(hints.get("ante")) if hints.get("ante") is not None else _num(game.get("ante"))
    straddle = bool(hints.get("straddle")) if hints.get("straddle") is not None else bool(game.get("straddle"))

    if units == "big_blinds":
        factor: float | None = 1.0
        bb = bb or 1.0
        sb = sb or bb / 2.0
    elif bb and bb > 0:
        factor = 1.0 / bb
        sb = sb or bb / 2.0
    else:
        factor = None
        sb, bb = 0.5, 1.0
        warnings.append(
            "No se pudo leer la ciega grande: los stacks quedan en 100 bb. Cargá el valor de la BB y volvé a analizar."
        )

    def to_bb(amount: float | None) -> float | None:
        if amount is None or factor is None:
            return None
        return amount * factor

    # ---- Board ------------------------------------------------------------------------
    used: set[str] = set()
    board: list[str] = []
    for raw in extraction.get("board") or []:
        card = normalize_card(raw)
        if card is None:
            warnings.append(f"Carta del board ilegible ({raw!r}): revisala a mano.")
            continue
        if card in used:
            warnings.append(f"Carta repetida en el board ({card}).")
            continue
        used.add(card)
        board.append(card)
    if len(board) not in _STREET_BY_BOARD_LEN:
        warnings.append(
            f"El board tiene {len(board)} cartas legibles; el simulador necesita 0, 3, 4 o 5. Se cargó vacío."
        )
        board = []
        used.clear()
    street = _STREET_BY_BOARD_LEN[len(board)]
    seen_street = extraction.get("street")
    if seen_street in _BOARD_LEN_BY_STREET and seen_street != street:
        warnings.append(
            f"La calle detectada ({seen_street}) no coincide con las cartas del board ({street}); se usa {street}."
        )

    # ---- Seats at the table (clockwise) -----------------------------------------------
    raw_seats = [s for s in (extraction.get("seats") or []) if isinstance(s, dict)]
    at_table = [s for s in raw_seats if s.get("status") in _AT_TABLE]
    sitting_out = [s for s in raw_seats if s.get("status") == "sitting_out"]
    excluded: list[str] = [_clean_name(s.get("name"), "?") for s in sitting_out]
    if sitting_out:
        warnings.append(
            f"Se excluyeron {len(sitting_out)} jugadores ausentes / sit-out: {', '.join(excluded)}."
        )
    if len(at_table) < 2:
        raise ScreenshotReaderError(
            "Se detectaron menos de 2 jugadores en la mano: no se puede armar la mesa.",
            status=422,
        )
    if len(at_table) > 9:
        warnings.append("Se detectaron más de 9 jugadores; se usan los primeros 9.")
        at_table = at_table[:9]

    n_all = len(at_table)
    hero_all = next((i for i, s in enumerate(at_table) if s.get("is_hero")), None)
    if hero_all is None:
        hero_all = next(
            (i for i, s in enumerate(at_table) if len(s.get("hole_cards") or []) == 2), None
        )
    if hero_all is None:
        hero_all = 0
        warnings.append("No se identificó al Hero: se asignó el primer asiento. Corregilo en el builder.")

    btn_all = next((i for i, s in enumerate(at_table) if s.get("is_button")), None)
    if btn_all is None:
        btn_all = 0
        warnings.append("No se vio el botón de dealer: se asignó el primer asiento. Corregilo en el builder.")

    # ---- Postflop: keep only players still in the hand ---------------------------------
    keep = list(range(n_all))
    dead_bets = 0.0
    if street != "preflop":
        in_hand = [i for i in range(n_all) if at_table[i].get("status") in _IN_HAND]
        if len(in_hand) >= 2:
            folded = [i for i in range(n_all) if i not in in_hand]
            if folded:
                names = [_clean_name(at_table[i].get("name"), f"Asiento {i + 1}") for i in folded]
                excluded.extend(names)
                warnings.append(
                    f"Spot postflop: se excluyeron {len(folded)} jugadores que ya foldearon ({', '.join(names)}). "
                    "El orden de acción entre los que siguen se mantiene."
                )
                for i in folded:
                    dead_bets += to_bb(_num(at_table[i].get("bet"))) or 0.0
            # The button among remaining players is the last one at or before the real button,
            # so the first postflop actor stays the same as in the real hand.
            btn_remaining = next(
                (btn_all - k) % n_all for k in range(n_all) if (btn_all - k) % n_all in in_hand
            )
            keep = in_hand
            btn_all = btn_remaining
            if hero_all not in in_hand:
                warnings.append("El Hero ya foldeó en esta mano: se asignó Hero al primer jugador restante.")
                hero_all = in_hand[0]
        else:
            warnings.append(
                "No quedó claro quién sigue en la mano postflop: se cargaron todos los jugadores."
            )

    seats_src = [at_table[i] for i in keep]
    button_seat = keep.index(btn_all)
    hero_seat = keep.index(hero_all)
    n = len(seats_src)

    # ---- Build seat payloads -----------------------------------------------------------
    seats: list[dict[str, Any]] = []
    names_seen: set[str] = set()
    for idx, s in enumerate(seats_src):
        base = _clean_name(s.get("name"), "Hero" if idx == hero_seat else f"Jugador_{idx + 1}")
        name = base
        k = 2
        while name.lower() in names_seen:
            name = f"{base[:29]}_{k}"
            k += 1
        names_seen.add(name.lower())

        stack_bb = to_bb(_num(s.get("stack")))
        bet_bb = to_bb(_num(s.get("bet"))) or 0.0
        if stack_bb is None:
            if factor is not None:
                warnings.append(f"Stack ilegible para {name}: se cargó 100 bb.")
            start_bb = 100.0
        else:
            start_bb = stack_bb + bet_bb
        if start_bb < 1.0:
            warnings.append(
                f"{name} figura con {start_bb:.2f} bb (all-in en una calle anterior); el simulador exige al menos 1 bb."
            )
            start_bb = 1.0

        hole = ""
        shown = ""
        if idx == hero_seat:
            cards = [normalize_card(c) for c in (s.get("hole_cards") or [])]
            valid = [c for c in cards if c]
            if len(cards) == 2 and len(valid) == 2 and valid[0] != valid[1] and not (set(valid) & used):
                hole = "".join(valid)
                used.update(valid)
            elif cards:
                warnings.append(
                    f"Cartas del Hero ilegibles o repetidas ({s.get('hole_cards')}): cargalas a mano."
                )
        elif s.get("hole_cards"):
            cards = [normalize_card(c) for c in (s.get("hole_cards") or [])]
            valid = [c for c in cards if c]
            if len(valid) == 2 and valid[0] != valid[1] and not (set(valid) & used):
                shown = "".join(valid)
                used.update(valid)
                warnings.append(f"{name} mostró {shown}: queda anotado para el showdown.")

        seats.append(
            {
                "player_id": name,
                "controller": "human" if idx == hero_seat else "manual",
                "stack_bb": _round_bb(start_bb),
                "hole_cards": hole,
                "shown_cards": shown,
                "status": "all_in" if s.get("status") == "all_in" else (
                    "folded" if s.get("status") == "folded" else "active"
                ),
                "street_bet_bb": _round_bb(bet_bb),
                "_bet_bb": bet_bb,
                "_all_in": s.get("status") == "all_in",
            }
        )

    # ---- Pot at the start of the street ----------------------------------------------
    initial_pot_bb: float | None = None
    if street != "preflop":
        pot_bb = to_bb(_num(extraction.get("pot")))
        live_bets = sum(st["_bet_bb"] for st in seats)
        if pot_bb is None:
            if factor is not None:
                warnings.append("No se pudo leer el pozo: el simulador usará 6 bb por defecto. Corregilo.")
        else:
            includes = extraction.get("pot_includes_current_bets")
            start_pot = pot_bb
            if includes is True:
                start_pot = pot_bb - live_bets - dead_bets
            elif includes is None and (live_bets + dead_bets) > 0:
                warnings.append(
                    "No queda claro si el pozo mostrado incluye las apuestas de esta calle; se asumió que no. Revisalo."
                )
            if dead_bets > 0:
                start_pot += dead_bets
                warnings.append(
                    f"Se sumaron {dead_bets:.2f} bb de apuestas de jugadores que foldearon como dinero muerto al pozo."
                )
            if start_pot < 0:
                warnings.append("El pozo calculado dio negativo; revisá el pozo y las apuestas.")
                start_pot = 0.0
            initial_pot_bb = _round_bb(start_pot)

    # ---- Bets to replay by hand on the current street ---------------------------------
    pending: list[dict[str, Any]] = []
    if n >= 2:
        str_seat = -1
        if street == "preflop":
            sb_seat = button_seat if n == 2 else (button_seat + 1) % n
            bb_seat = (button_seat + 1) % n if n == 2 else (button_seat + 2) % n
            first = (bb_seat + 1) % n
            if straddle and n >= 4:
                str_seat = (button_seat + 3) % n
                first = (str_seat + 1) % n
        else:
            sb_seat = bb_seat = -1
            first = (button_seat + 1) % n
        sb_bb = (sb * factor) if factor else 0.5
        for k in range(n):
            idx = (first + k) % n
            st = seats[idx]
            bet = st["_bet_bb"]
            if bet <= 1e-9:
                continue
            if idx == sb_seat and abs(bet - sb_bb) < 1e-6:
                continue
            if idx == bb_seat and abs(bet - 1.0) < 1e-6:
                continue
            if idx == str_seat and abs(bet - 2.0) < 1e-6:
                continue
            pending.append(
                {
                    "seat": idx,
                    "player_id": st["player_id"],
                    "amount_bb": _round_bb(bet),
                    "all_in": bool(st["_all_in"]),
                }
            )
    hero_to_act = bool(extraction.get("hero_to_act", False))
    call_amount_bb = to_bb(_num(extraction.get("call_amount")))
    if not hero_to_act:
        warnings.append(
            "La captura no parece tomada en tu turno: para comparar con el RTA usá una captura justo antes de actuar."
        )
    elif call_amount_bb is not None and seats:
        hero_st = seats[hero_seat]
        max_bet = max(st["_bet_bb"] for st in seats)
        expected = max(0.0, max_bet - hero_st["_bet_bb"])
        behind = hero_st["stack_bb"] - hero_st["_bet_bb"]
        expected = min(expected, max(0.0, behind))
        if abs(expected - call_amount_bb) > 0.05 + 0.02 * call_amount_bb:
            warnings.append(
                f"El botón Call indica {call_amount_bb:.2f} bb, pero las apuestas leídas dan {expected:.2f} bb. "
                "Revisá las apuestas de la calle."
            )

    for st in seats:
        st.pop("_bet_bb", None)
        st.pop("_all_in", None)

    table_name = _clean_name(game.get("table_name"), "")
    draft = {
        "name": f"Captura {n}J" + (f" · {table_name}" if table_name else ""),
        "small_blind": round(sb, 4),
        "big_blind": round(bb, 4),
        "ante": round(ante or 0.0, 4),
        "straddle": straddle,
        "deck_mode": "manual",
        "step_mode": False,
        "dynamic_ecosystem": False,
        "advisor_enabled": True,
        "auto_top_up": False,
        "button_seat": button_seat,
        "hero_seat": hero_seat,
        "seats": seats,
        "initial_board": "".join(board),
        "initial_pot_bb": initial_pot_bb,
        "street": street,
        "pending_actions": pending,
        "excluded_players": excluded,
        "hero_to_act": hero_to_act,
        "call_amount_bb": None if call_amount_bb is None else _round_bb(call_amount_bb),
        "action_buttons": [str(b)[:40] for b in (extraction.get("action_buttons") or [])][:8],
    }
    return {
        "draft": draft,
        "warnings": warnings,
        "uncertain_fields": [str(x) for x in (extraction.get("uncertain_fields") or [])],
        "notes": str(extraction.get("notes") or ""),
    }


# --------------------------------------------------------------------------------------
# Claude vision call
# --------------------------------------------------------------------------------------


def vision_sdk_available() -> bool:
    """Cheap check (no import) used by /v1/health."""
    return importlib.util.find_spec("anthropic") is not None


def claude_code_binary() -> str | None:
    """Path of the Claude Code CLI (``POKETEXT_CLAUDE_BIN`` overrides the PATH lookup)."""
    override = os.environ.get("POKETEXT_CLAUDE_BIN")
    if override:
        return override if os.path.exists(override) or shutil.which(override) else None
    return shutil.which("claude")


def resolve_backend(requested: str | None = None, *, has_client: bool = False) -> str:
    choice = (requested or os.environ.get("POKETEXT_VISION_BACKEND") or DEFAULT_BACKEND).strip().lower()
    if choice in ("claude_code", "claude-code", "cli", "subscription"):
        return "claude_code"
    if choice in ("api", "sdk"):
        return "api"
    if has_client:
        return "api"
    return "claude_code" if claude_code_binary() else "api"


def vision_backend_status() -> dict[str, Any]:
    backend = resolve_backend()
    return {
        "backend": backend,
        "available": bool(claude_code_binary()) if backend == "claude_code" else vision_sdk_available(),
    }


def _claude_code_error(text: str) -> ScreenshotReaderError:
    low = text.lower()
    if any(k in low for k in ("/login", "not logged in", "log in", "authenticat", "oauth", "credential")):
        return ScreenshotReaderError(
            "Claude Code no tiene una sesión iniciada. Abrí una terminal, ejecutá `claude` y usá /login "
            "con tu cuenta de claude.ai.",
            status=503,
        )
    if any(k in low for k in ("usage limit", "rate limit", "limit reached", "429", "overloaded")):
        return ScreenshotReaderError(
            "Se alcanzó el límite de uso de tu plan de Claude; probá de nuevo más tarde.", status=429
        )
    return ScreenshotReaderError(f"Claude Code no pudo leer la captura: {text[:300]}", status=502)


def read_with_claude_code(
    image_bytes: bytes,
    media_type: str,
    user_text: str,
    *,
    model: str,
    effort: str,
    binary: str | None = None,
    timeout_s: float = CLAUDE_CODE_TIMEOUT_S,
) -> dict[str, Any]:
    """One headless Claude Code turn: image in, schema-validated extraction out.

    Runs with no tools, no MCP servers and no saved session, from a temp directory so no project
    CLAUDE.md is loaded. API-key variables are removed from the child's environment so Claude Code
    authenticates with the user's claude.ai login (subscription) instead of billing an API account.
    """
    exe = binary or claude_code_binary()
    if not exe:
        raise ScreenshotReaderError(
            "No se encontró Claude Code (`claude`). Instalalo o definí POKETEXT_CLAUDE_BIN.", status=503
        )
    cmd = [
        exe,
        "-p",
        "--input-format", "stream-json",
        "--output-format", "stream-json",
        "--verbose",
        "--tools", "",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--model", model,
        "--effort", effort,
        "--system-prompt", SYSTEM_PROMPT,
        "--json-schema", json.dumps(EXTRACTION_SCHEMA, separators=(",", ":")),
    ]
    message = {
        "type": "user",
        "message": {
            "role": "user",
            "content": [
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": media_type,
                        "data": base64.standard_b64encode(image_bytes).decode("ascii"),
                    },
                },
                {"type": "text", "text": user_text},
            ],
        },
    }
    env = {k: v for k, v in os.environ.items() if k not in ("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN")}
    try:
        proc = subprocess.run(
            cmd,
            input=json.dumps(message) + "\n",
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout_s,
            cwd=tempfile.gettempdir(),
            env=env,
        )
    except subprocess.TimeoutExpired as exc:
        raise ScreenshotReaderError("Claude Code tardó demasiado en leer la captura.", status=504) from exc
    except OSError as exc:
        raise ScreenshotReaderError(f"No se pudo ejecutar Claude Code: {exc}", status=503) from exc

    result: dict[str, Any] | None = None
    model_used = model
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if event.get("type") == "system" and event.get("subtype") == "init" and event.get("model"):
            model_used = event["model"]
        elif event.get("type") == "result":
            result = event
    if result is None:
        raise _claude_code_error((proc.stderr or proc.stdout or f"código de salida {proc.returncode}").strip())
    if result.get("is_error") or result.get("subtype") != "success":
        raise _claude_code_error(str(result.get("result") or result.get("subtype") or "error desconocido"))
    if result.get("stop_reason") == "refusal":
        raise ScreenshotReaderError("El modelo no procesó esta imagen.", status=422)

    extraction = result.get("structured_output")
    if extraction is None:
        try:
            extraction = json.loads(result.get("result") or "")
        except json.JSONDecodeError as exc:
            raise ScreenshotReaderError("La respuesta del modelo no fue JSON válido.", status=502) from exc
    if not isinstance(extraction, dict):
        raise ScreenshotReaderError("La respuesta del modelo no tiene el formato esperado.", status=502)
    usage = result.get("usage") or {}
    return {
        "extraction": extraction,
        "model": model_used,
        "backend": "claude_code",
        "usage": {"input_tokens": usage.get("input_tokens"), "output_tokens": usage.get("output_tokens")},
    }


def _map_api_error(exc: Exception) -> Exception:
    """Translate Anthropic SDK errors into user-facing ScreenshotReaderErrors."""
    if isinstance(exc, TypeError) and "authentication" in str(exc).lower():
        # Raised by the SDK before any network call when no credentials are configured.
        return ScreenshotReaderError(
            "No hay credenciales de Claude configuradas. Ejecutá `ant auth login` o definí "
            "ANTHROPIC_API_KEY y reiniciá el servidor.",
            status=503,
        )
    try:
        import anthropic
    except ImportError:
        return exc
    msg = getattr(exc, "message", None) or str(exc)
    if isinstance(exc, anthropic.AuthenticationError):
        return ScreenshotReaderError(
            "Sin credenciales válidas de Claude. Ejecutá `ant auth login` o definí ANTHROPIC_API_KEY "
            "y reiniciá el servidor.",
            status=503,
        )
    if isinstance(exc, anthropic.PermissionDeniedError):
        return ScreenshotReaderError(f"La cuenta de Claude no tiene permiso para este modelo: {msg}", status=503)
    if isinstance(exc, anthropic.RateLimitError):
        return ScreenshotReaderError("Límite de uso de la API alcanzado; probá de nuevo en un minuto.", status=429)
    if isinstance(exc, anthropic.BadRequestError):
        return ScreenshotReaderError(f"La API rechazó la imagen: {msg}")
    if isinstance(exc, anthropic.APIStatusError):
        return ScreenshotReaderError(f"Error de la API de Claude ({exc.status_code}): {msg}", status=502)
    if isinstance(exc, anthropic.APIConnectionError):
        return ScreenshotReaderError("No se pudo conectar con la API de Claude. Revisá la conexión.", status=502)
    if isinstance(exc, anthropic.AnthropicError):
        # e.g. no credentials found at all when the client was built
        return ScreenshotReaderError(f"Claude API: {msg}", status=503)
    return exc


class ScreenshotReader:
    """Reads one table image with Claude and returns the raw structured extraction."""

    def __init__(
        self,
        client: Any | None = None,
        model: str | None = None,
        effort: str | None = None,
        backend: str | None = None,
    ) -> None:
        self._client = client
        self.backend = resolve_backend(backend, has_client=client is not None)
        self.model = model or os.environ.get("POKETEXT_VISION_MODEL") or DEFAULT_MODEL
        self.effort = effort or os.environ.get("POKETEXT_VISION_EFFORT") or DEFAULT_EFFORT

    def _get_client(self) -> Any:
        if self._client is None:
            try:
                import anthropic
            except ImportError as exc:
                raise ScreenshotReaderError(
                    "Falta el SDK de Claude. Instalalo con: pip install anthropic", status=503
                ) from exc
            self._client = anthropic.Anthropic()
        return self._client

    @staticmethod
    def decode_image(image_base64: str, media_type: str) -> bytes:
        media_type = (media_type or "").lower().strip()
        if media_type not in SUPPORTED_MEDIA_TYPES:
            raise ScreenshotReaderError(
                f"Formato de imagen no soportado ({media_type or 'desconocido'}). Usá PNG, JPEG, WEBP o GIF."
            )
        data = image_base64 or ""
        if data.startswith("data:"):
            data = data.split(",", 1)[-1]
        try:
            raw = base64.b64decode(data, validate=True)
        except (ValueError, TypeError) as exc:
            raise ScreenshotReaderError("La imagen no es base64 válido.") from exc
        if not raw:
            raise ScreenshotReaderError("La imagen está vacía.")
        if len(raw) > MAX_IMAGE_BYTES:
            raise ScreenshotReaderError(
                f"La imagen pesa {len(raw) / 1e6:.1f} MB; el máximo es {MAX_IMAGE_BYTES / 1e6:.0f} MB.",
                status=413,
            )
        return raw

    def read(
        self,
        image_bytes: bytes,
        media_type: str,
        hints: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        hints = hints or {}
        hint_lines = []
        if _num(hints.get("big_blind")):
            hint_lines.append(f"The user says the big blind is {hints['big_blind']} (screen units).")
        if _num(hints.get("small_blind")):
            hint_lines.append(f"The user says the small blind is {hints['small_blind']}.")
        if hints.get("hero_name"):
            hint_lines.append(f"The hero's screen name is {str(hints['hero_name'])[:40]!r}.")
        user_text = "Digitize this table." + ("\n" + "\n".join(hint_lines) if hint_lines else "")

        if self.backend == "claude_code":
            return read_with_claude_code(
                image_bytes, media_type, user_text, model=self.model, effort=self.effort
            )

        client = self._get_client()
        try:
            response = client.beta.messages.create(
                model=self.model,
                max_tokens=16000,
                betas=["server-side-fallback-2026-07-01"],
                fallbacks="default",
                system=SYSTEM_PROMPT,
                output_config={
                    "effort": self.effort,
                    "format": {"type": "json_schema", "schema": EXTRACTION_SCHEMA},
                },
                messages=[
                    {
                        "role": "user",
                        "content": [
                            {
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": media_type,
                                    "data": base64.standard_b64encode(image_bytes).decode("ascii"),
                                },
                            },
                            {"type": "text", "text": user_text},
                        ],
                    }
                ],
            )
        except Exception as exc:
            raise _map_api_error(exc) from exc

        if response.stop_reason == "refusal":
            raise ScreenshotReaderError("El modelo no procesó esta imagen.", status=422)
        if response.stop_reason == "max_tokens":
            raise ScreenshotReaderError("La respuesta quedó cortada; probá con otra captura.", status=502)

        text = next((b.text for b in response.content if getattr(b, "type", "") == "text"), "")
        try:
            extraction = json.loads(text)
        except json.JSONDecodeError as exc:
            raise ScreenshotReaderError("La respuesta del modelo no fue JSON válido.", status=502) from exc
        if not isinstance(extraction, dict):
            raise ScreenshotReaderError("La respuesta del modelo no tiene el formato esperado.", status=502)

        usage = getattr(response, "usage", None)
        return {
            "extraction": extraction,
            "model": getattr(response, "model", self.model),
            "backend": "api",
            "usage": {
                "input_tokens": getattr(usage, "input_tokens", None),
                "output_tokens": getattr(usage, "output_tokens", None),
            },
        }

    def digitize(
        self,
        image_base64: str,
        media_type: str,
        hints: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Full pipeline used by the HTTP endpoint and the CLI."""
        raw = self.decode_image(image_base64, media_type)
        result = self.read(raw, media_type.lower().strip(), hints)
        out = build_builder_draft(result["extraction"], hints)
        out["extraction"] = result["extraction"]
        out["model"] = result["model"]
        out["usage"] = result["usage"]
        out["backend"] = result.get("backend", "api")
        return out
