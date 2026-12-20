"""2-to-9 Player Custom Cash Table & 100% Manual Live Hand Simulator.

Supports:
- Dynamic 2..9 seats (HU, 3-max, 6-max, 9-max) with live add/remove/edit players.
- Heterogeneous stacks per seat, blinds, antes, optional straddle, rake & rake cap.
- Exact multi-way side-pot showdown settlement (zero rake on uncalled bets).
- Per-seat controllers: human, manual (step-by-step live replication), ai_rta,
  and calibrated bot archetypes (tag, lag, calling_station, nit, tilt).
- Auto deck OR 100% manual card entry (hero hole cards, street-by-street Flop/Turn/River,
  and optional showdown card reveal) with strict duplicate-card prevention.
- Mid-hand custom starting spots (start directly on Flop/Turn/River with custom pot/board).
- Action undo stack, live RTA advisor with multi-opponent Bayesian profiles, and
  automatic SQLite persistence for every seat on the table.
"""

from __future__ import annotations

import copy
import random
import time
import uuid
from dataclasses import dataclass, field
from typing import Any

from poketext.engine.cards import card_from_str, card_to_str, evaluate_hand, hand_category_name
from poketext.engine.router import HybridDecisionRouter, classify_node_key
from poketext.evaluation.baselines import (
    CallingStationBaseline,
    LooseAggressiveBaseline,
    NitBaseline,
    NonStationaryTiltBaseline,
    PokerAgent,
    TightAggressiveBaseline,
)
from poketext.protocol.schema import (
    ActionEvent,
    ActionType,
    DecisionResponse,
    GameState,
    LegalAction,
    SeatState,
    Street,
)

_STREETS = (Street.PREFLOP, Street.FLOP, Street.TURN, Street.RIVER)

VALID_CONTROLLERS = (
    "human",
    "manual",
    "ai_rta",
    "bot_tag",
    "bot_lag",
    "bot_calling_station",
    "bot_nit",
    "bot_tilt",
)


def _parse_card_list(cards: list[str] | str | None) -> list[int]:
    if not cards:
        return []
    if isinstance(cards, str):
        cleaned = cards.replace(" ", "").replace(",", "").replace("/", "")
        if not cleaned:
            return []
        if len(cleaned) % 2 != 0:
            raise ValueError(f"Invalid card string: {cards!r}")
        return [card_from_str(cleaned[i : i + 2]) for i in range(0, len(cleaned), 2)]
    return [card_from_str(str(c)) for c in cards if str(c).strip()]


def _strength_bucket(hole: tuple[int, int], board: list[int]) -> str:
    if len(board) < 3:
        return "medium_value"
    score = evaluate_hand((*hole, *board))
    cat = score >> 20
    if cat >= 2:
        return "strong_nuts"
    if cat == 1:
        pair_rank = (score >> 16) & 0xF
        top_board = max(c >> 2 for c in board)
        return "medium_value" if pair_rank >= top_board else "bluff_catcher"
    return "air"


def _position_labels(n: int) -> list[str]:
    table = {
        2: ["BTN", "BB"],
        3: ["BTN", "SB", "BB"],
        4: ["BTN", "SB", "BB", "CO"],
        5: ["BTN", "SB", "BB", "HJ", "CO"],
        6: ["BTN", "SB", "BB", "UTG", "HJ", "CO"],
        7: ["BTN", "SB", "BB", "UTG", "LJ", "HJ", "CO"],
        8: ["BTN", "SB", "BB", "UTG", "UTG+1", "LJ", "HJ", "CO"],
        9: ["BTN", "SB", "BB", "UTG", "UTG+1", "MP", "LJ", "HJ", "CO"],
    }
    return table.get(n, ["BTN", "SB", "BB"] + [f"EP{i}" for i in range(1, max(1, n - 2))])


_ECOSYSTEM_POOL: tuple[tuple[str, str], ...] = (
    ("Shark_MDQ", "ai_rta"),
    ("Reg_Latam", "bot_tag"),
    ("Agro_BA", "bot_lag"),
    ("Fish_Rec88", "bot_calling_station"),
    ("Nit_Rock99", "bot_nit"),
    ("Tilt_Maniac", "bot_tilt"),
    ("Grinder_CO", "bot_tag"),
    ("Loose_Whale", "bot_calling_station"),
    ("Blitz_3Bet", "bot_lag"),
    ("Solver_BotX", "ai_rta"),
    ("Casual_AR", "bot_calling_station"),
    ("Solid_VPIP", "bot_tag"),
    ("Steam_Pro", "bot_tilt"),
    ("Tight_Ace", "bot_nit"),
)


@dataclass
class CustomSeatRuntime:
    seat: int
    player_id: str
    controller: str  # human | manual | ai_rta | bot_*
    initial_stack_bb: float = 100.0
    stack: float = 100.0
    committed_street: float = 0.0
    committed_total: float = 0.0
    in_hand: bool = True
    all_in: bool = False
    hole_cards: tuple[int, int] | None = None
    manual_hole_cards: tuple[int, int] | None = None  # Explicitly assigned by user
    net_bb_last_hand: float = 0.0
    total_net_bb: float = 0.0
    last_action_label: str = ""
    # Live non-blocking online cash-game seat lifecycle
    sitting_out: bool = False
    waiting_for_next_hand: bool = False
    leave_after_hand: bool = False
    pending_rebuy_bb: float = 0.0
    pending_set_stack_bb: float | None = None
    pending_replacement: dict[str, Any] | None = None
    hands_sat_out: int = 0


@dataclass
class CustomTableSession:
    session_id: str
    name: str
    small_blind: float = 0.5
    big_blind: float = 1.0
    ante: float = 0.0
    straddle: bool = False
    rake_pct: float = 0.05
    rake_cap_bb: float = 3.0
    no_flop_no_drop: bool = True
    deck_mode: str = "auto"  # "auto" | "manual"
    step_mode: bool = False  # True -> opponents act 1 action per /step call (realistic live pace)
    dynamic_ecosystem: bool = False  # True -> live room bot joins/leaves/swaps/rebuys/sits-out continuously
    advisor_enabled: bool = True
    auto_top_up: bool = False
    button_seat: int = 0
    hero_seat: int = 0
    hand_number: int = 0
    seats: list[CustomSeatRuntime] = field(default_factory=list)
    active_hand_seats: list[int] = field(default_factory=list)
    street_idx: int = 0
    board: list[int] = field(default_factory=list)
    preset_board: list[int] = field(default_factory=list)
    remaining_deck: list[int] = field(default_factory=list)
    dead_pot_bonus: float = 0.0  # Optional custom initial pot for mid-hand setups
    actor: int | None = None
    acted_this_street: set[int] = field(default_factory=set)
    last_raise_delta: float = 1.0
    actions: list[ActionEvent] = field(default_factory=list)
    action_logs: list[dict[str, Any]] = field(default_factory=list)
    awaiting_cards: str | None = None  # None | "hero_cards" | "flop" | "turn" | "river" | "showdown"
    finished: bool = False
    winner_summary: str = ""
    rake_bb: float = 0.0
    side_pots_summary: list[dict[str, Any]] = field(default_factory=list)
    last_advisor_decision: dict[str, Any] | None = None
    last_ai_telemetry: dict[int, dict[str, Any]] = field(default_factory=dict)
    turn_started_ts: float = field(default_factory=time.perf_counter)
    undo_stack: list[dict[str, Any]] = field(default_factory=list)
    event_seq: int = 0
    event_feed: list[dict[str, Any]] = field(default_factory=list)
    last_acted_seat: int | None = None
    last_stack_deltas: dict[int, float] = field(default_factory=dict)
    pending_rules: dict[str, Any] = field(default_factory=dict)
    state_version: int = 0
    # Set when replaying an imported hand history: persisted as the SQLite hand_id (dedup key).
    external_hand_id: str | None = None

    @property
    def street(self) -> Street:
        return _STREETS[self.street_idx]

    @property
    def game_type(self) -> str:
        n = len(self.active_hand_seats) if self.active_hand_seats else len(self.seats)
        if n <= 2:
            return "nlhe_hu"
        if n <= 6:
            return "nlhe_6max"
        return "nlhe_9max"

    def used_cards(self) -> set[int]:
        used = set(self.board) | set(self.preset_board)
        for s in self.seats:
            if s.hole_cards:
                used.add(s.hole_cards[0])
                used.add(s.hole_cards[1])
            if s.manual_hole_cards:
                used.add(s.manual_hole_cards[0])
                used.add(s.manual_hole_cards[1])
        return used

    def position_of(self, seat_idx: int) -> str:
        if not (0 <= seat_idx < len(self.seats)):
            return "?"
        s = self.seats[seat_idx]
        if self.active_hand_seats:
            if seat_idx in self.active_hand_seats:
                m = len(self.active_hand_seats)
                labels = _position_labels(m)
                btn_pos = (
                    self.active_hand_seats.index(self.button_seat)
                    if self.button_seat in self.active_hand_seats
                    else 0
                )
                my_pos = self.active_hand_seats.index(seat_idx)
                return labels[(my_pos - btn_pos) % m]
            if s.waiting_for_next_hand:
                return "WAIT"
            if s.sitting_out:
                return "OUT"
        if s.sitting_out:
            return "OUT"
        if s.waiting_for_next_hand:
            return "WAIT"
        n = len(self.seats)
        labels = _position_labels(n)
        rel = (seat_idx - self.button_seat) % n
        return labels[rel]

    def current_bet(self) -> float:
        return max((s.committed_street for s in self.seats), default=0.0)

    def pot_total(self) -> float:
        return round(self.dead_pot_bonus + sum(s.committed_total for s in self.seats), 6)


CUSTOM_PRESETS: dict[str, dict[str, Any]] = {
    "live_6max_autopilot": {
        "name": "6-Max En Vivo (Bot Simulador Continuo + RTA)",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "ante": 0.0,
        "straddle": False,
        "rake_pct": 0.05,
        "rake_cap_bb": 3.0,
        "deck_mode": "auto",
        "step_mode": True,
        "dynamic_ecosystem": True,
        "advisor_enabled": True,
        "auto_top_up": False,
        "button_seat": 0,
        "hero_seat": 0,
        "seats": [
            {"player_id": "Human_Hero", "controller": "human", "stack_bb": 100.0},
            {"player_id": "Poketext_RTA", "controller": "ai_rta", "stack_bb": 120.0},
            {"player_id": "LAG_Baseline", "controller": "bot_lag", "stack_bb": 150.0},
            {"player_id": "CallingStation_Baseline", "controller": "bot_calling_station", "stack_bb": 75.0},
            {"player_id": "TAG_Baseline", "controller": "bot_tag", "stack_bb": 105.0},
            {"player_id": "Nit_Baseline", "controller": "bot_nit", "stack_bb": 90.0},
        ],
    },
    "hu_100bb": {
        "name": "Heads-Up 100bb (Humano vs Poketext RTA)",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "ante": 0.0,
        "straddle": False,
        "rake_pct": 0.05,
        "rake_cap_bb": 3.0,
        "deck_mode": "auto",
        "advisor_enabled": True,
        "button_seat": 0,
        "hero_seat": 0,
        "seats": [
            {"player_id": "Human_Hero", "controller": "human", "stack_bb": 100.0},
            {"player_id": "Poketext_RTA", "controller": "ai_rta", "stack_bb": 100.0},
        ],
    },
    "sixmax_mixed": {
        "name": "6-Max Cash Mixto (Stacks Variados + 5% Rake)",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "ante": 0.0,
        "straddle": False,
        "rake_pct": 0.05,
        "rake_cap_bb": 3.0,
        "deck_mode": "auto",
        "advisor_enabled": True,
        "button_seat": 0,
        "hero_seat": 0,
        "seats": [
            {"player_id": "Human_Hero", "controller": "human", "stack_bb": 100.0},
            {"player_id": "Poketext_RTA", "controller": "ai_rta", "stack_bb": 120.0},
            {"player_id": "LAG_Baseline", "controller": "bot_lag", "stack_bb": 150.0},
            {"player_id": "CallingStation_Baseline", "controller": "bot_calling_station", "stack_bb": 65.0},
            {"player_id": "TAG_Baseline", "controller": "bot_tag", "stack_bb": 100.0},
            {"player_id": "Nit_Baseline", "controller": "bot_nit", "stack_bb": 85.0},
        ],
    },
    "sixmax_manual": {
        "name": "6-Max 100% Manual (Simulador de Mesa Real)",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "ante": 0.0,
        "straddle": False,
        "rake_pct": 0.05,
        "rake_cap_bb": 3.0,
        "deck_mode": "manual",
        "advisor_enabled": True,
        "button_seat": 0,
        "hero_seat": 0,
        "seats": [
            {"player_id": "Hero_MesaReal", "controller": "human", "stack_bb": 100.0},
            {"player_id": "Jugador_SB", "controller": "manual", "stack_bb": 100.0},
            {"player_id": "Jugador_BB", "controller": "manual", "stack_bb": 115.0},
            {"player_id": "Jugador_UTG", "controller": "manual", "stack_bb": 95.0},
            {"player_id": "Jugador_HJ", "controller": "manual", "stack_bb": 140.0},
            {"player_id": "Jugador_CO", "controller": "manual", "stack_bb": 80.0},
        ],
    },
    "ninemax_fullring": {
        "name": "9-Max Full Ring (100bb + Ante 0.1bb)",
        "small_blind": 0.5,
        "big_blind": 1.0,
        "ante": 0.1,
        "straddle": False,
        "rake_pct": 0.05,
        "rake_cap_bb": 3.0,
        "deck_mode": "auto",
        "advisor_enabled": True,
        "button_seat": 0,
        "hero_seat": 0,
        "seats": [
            {"player_id": "Human_Hero", "controller": "human", "stack_bb": 100.0},
            {"player_id": "Poketext_RTA", "controller": "ai_rta", "stack_bb": 100.0},
            {"player_id": "TAG_Baseline", "controller": "bot_tag", "stack_bb": 110.0},
            {"player_id": "Nit_Baseline", "controller": "bot_nit", "stack_bb": 90.0},
            {"player_id": "CallingStation_Baseline", "controller": "bot_calling_station", "stack_bb": 55.0},
            {"player_id": "LAG_Baseline", "controller": "bot_lag", "stack_bb": 160.0},
            {"player_id": "Reg_MP", "controller": "bot_tag", "stack_bb": 100.0},
            {"player_id": "Loose_LJ", "controller": "bot_calling_station", "stack_bb": 75.0},
            {"player_id": "Agro_CO", "controller": "bot_lag", "stack_bb": 125.0},
        ],
    },
}


class CustomTableManager:
    """Manages customizable 2..9-seat tables, manual simulators, and live RTA guidance."""

    def __init__(
        self,
        ai_router: HybridDecisionRouter,
        advisor_router: HybridDecisionRouter | None = None,
        db: Any | None = None,
        opponent_modeler: Any | None = None,
        seed: int = 2026,
    ) -> None:
        self.ai_router = ai_router
        self.advisor_router = advisor_router or ai_router
        self.db = db
        self.opponent_modeler = opponent_modeler or ai_router.opponent_modeler
        self.rng = random.Random(seed)
        self.sessions: dict[str, CustomTableSession] = {}
        self._bot_cache: dict[tuple[str, int], PokerAgent] = {}

    def _get_bot(self, controller: str, seat_idx: int) -> PokerAgent:
        key = (controller, seat_idx)
        if key not in self._bot_cache:
            s = 1000 + seat_idx * 37
            if controller == "bot_tag":
                self._bot_cache[key] = TightAggressiveBaseline(seed=s, equity_samples=90)
            elif controller == "bot_lag":
                self._bot_cache[key] = LooseAggressiveBaseline(seed=s, equity_samples=90)
            elif controller == "bot_calling_station":
                self._bot_cache[key] = CallingStationBaseline(seed=s, equity_samples=80)
            elif controller == "bot_nit":
                self._bot_cache[key] = NitBaseline(seed=s, equity_samples=80)
            elif controller == "bot_tilt":
                self._bot_cache[key] = NonStationaryTiltBaseline(
                    switch_after_hands=20, seed=s, equity_samples=80
                )
            else:
                self._bot_cache[key] = TightAggressiveBaseline(seed=s, equity_samples=90)
        return self._bot_cache[key]

    def list_presets(self) -> dict[str, dict[str, Any]]:
        return copy.deepcopy(CUSTOM_PRESETS)

    def list_sessions(self) -> list[dict[str, Any]]:
        out: list[dict[str, Any]] = []
        for sess in self.sessions.values():
            active_cnt = sum(1 for s in sess.seats if not s.sitting_out)
            out.append(
                {
                    "session_id": sess.session_id,
                    "name": sess.name,
                    "game_type": sess.game_type,
                    "num_seats": len(sess.seats),
                    "active_seats": active_cnt,
                    "hand_number": sess.hand_number,
                    "street": sess.street.value,
                    "pot_bb": round(sess.pot_total() / sess.big_blind, 2),
                    "step_mode": sess.step_mode,
                    "dynamic_ecosystem": sess.dynamic_ecosystem,
                    "finished": sess.finished,
                    "state_version": sess.state_version,
                }
            )
        return out

    @staticmethod
    def _touch(sess: CustomTableSession) -> None:
        sess.state_version += 1

    @staticmethod
    def _resolve_seat_idx(sess: CustomTableSession, item: dict[str, Any]) -> int:
        if "seat" in item and item["seat"] is not None:
            idx = int(item["seat"])
            if not (0 <= idx < len(sess.seats)):
                raise ValueError(f"Invalid seat index: {idx}")
            return idx
        match_pid = str(item.get("match_player_id") or "").strip()
        if match_pid:
            for s in sess.seats:
                if s.player_id == match_pid:
                    return s.seat
            raise ValueError(f"Unknown match_player_id: {match_pid!r}")
        raise ValueError("Missing 'seat' or 'match_player_id'")

    def _sync_db_table(self, sess: CustomTableSession) -> None:
        if self.db is not None:
            self.db.upsert_table(
                table_id=sess.session_id,
                game_type=sess.game_type,
                small_blind=sess.small_blind,
                big_blind=sess.big_blind,
                ante=sess.ante,
                rake_pct=sess.rake_pct,
                rake_cap_bb=sess.rake_cap_bb,
            )

    def create_table(self, payload: dict[str, Any]) -> dict[str, Any]:
        """Create and immediately deal hand #1 of a custom 2..9-player table."""
        preset_key = payload.get("preset")
        cfg = copy.deepcopy(CUSTOM_PRESETS[preset_key]) if preset_key in CUSTOM_PRESETS else {}
        cfg.update({k: v for k, v in payload.items() if v is not None})

        raw_seats = cfg.get("seats") or CUSTOM_PRESETS["sixmax_mixed"]["seats"]
        if not (2 <= len(raw_seats) <= 9):
            raise ValueError(f"Custom table requires 2 to 9 players, got {len(raw_seats)}")

        bb = max(0.01, float(cfg.get("big_blind", 1.0)))
        sb = max(0.0, float(cfg.get("small_blind", bb * 0.5)))
        ante = max(0.0, float(cfg.get("ante", 0.0)))
        straddle = bool(cfg.get("straddle", False))
        rake_pct = max(0.0, min(0.25, float(cfg.get("rake_pct", 0.05))))
        rake_cap_bb = max(0.0, float(cfg.get("rake_cap_bb", 3.0)))
        deck_mode = str(cfg.get("deck_mode", "auto")).lower()
        if deck_mode not in ("auto", "manual"):
            raise ValueError("deck_mode must be 'auto' or 'manual'")

        used_manual_cards: set[int] = set()
        preset_board = _parse_card_list(cfg.get("initial_board"))
        if len(preset_board) not in (0, 3, 4, 5):
            raise ValueError("initial_board must have 0, 3, 4, or 5 cards")
        if len(set(preset_board)) != len(preset_board):
            raise ValueError("Duplicate cards in initial_board")
        used_manual_cards.update(preset_board)

        seats: list[CustomSeatRuntime] = []
        hero_seat = int(cfg.get("hero_seat", 0))
        for idx, sdata in enumerate(raw_seats):
            ctrl = str(sdata.get("controller", "manual")).lower()
            if ctrl not in VALID_CONTROLLERS:
                raise ValueError(f"Invalid controller {ctrl!r}; expected one of {VALID_CONTROLLERS}")
            stack_bb = max(1.0, float(sdata.get("stack_bb", 100.0)))
            hc_list = _parse_card_list(sdata.get("hole_cards"))
            if hc_list:
                if len(hc_list) != 2 or hc_list[0] == hc_list[1]:
                    raise ValueError(f"Seat {idx} hole_cards must be 2 distinct cards")
                if hc_list[0] in used_manual_cards or hc_list[1] in used_manual_cards:
                    raise ValueError(f"Seat {idx} hole_cards collide with another assigned card")
                used_manual_cards.update(hc_list)
                manual_hc: tuple[int, int] | None = (hc_list[0], hc_list[1])
            else:
                manual_hc = None

            pid = str(sdata.get("player_id") or f"Player_{idx + 1}").strip()
            if sdata.get("is_hero"):
                hero_seat = idx
            seats.append(
                CustomSeatRuntime(
                    seat=idx,
                    player_id=pid,
                    controller=ctrl,
                    initial_stack_bb=stack_bb,
                    stack=stack_bb * bb,
                    manual_hole_cards=manual_hc,
                    sitting_out=bool(sdata.get("sitting_out", False)),
                )
            )

        n = len(seats)
        button_seat = int(cfg.get("button_seat", 0)) % n
        hero_seat = hero_seat % n
        sid = str(cfg.get("session_id") or f"ctbl_{uuid.uuid4().hex[:8]}")

        sess = CustomTableSession(
            session_id=sid,
            name=str(cfg.get("name", f"Mesa Custom {n}-Max")),
            small_blind=sb,
            big_blind=bb,
            ante=ante,
            straddle=straddle,
            rake_pct=rake_pct,
            rake_cap_bb=rake_cap_bb,
            deck_mode=deck_mode,
            step_mode=bool(cfg.get("step_mode", False)),
            dynamic_ecosystem=bool(cfg.get("dynamic_ecosystem", False)),
            advisor_enabled=bool(cfg.get("advisor_enabled", True)),
            auto_top_up=bool(cfg.get("auto_top_up", False)),
            button_seat=button_seat,
            hero_seat=hero_seat,
            seats=seats,
            preset_board=preset_board,
            external_hand_id=(str(cfg["external_hand_id"]) if cfg.get("external_hand_id") else None),
        )
        self.sessions[sid] = sess

        if self.db is not None:
            self.db.upsert_table(
                table_id=sid,
                game_type=sess.game_type,
                small_blind=sb,
                big_blind=bb,
                ante=ante,
                rake_pct=rake_pct,
                rake_cap_bb=rake_cap_bb,
            )

        raw_init_pot = cfg.get("initial_pot_bb")
        initial_pot_bb = None if raw_init_pot is None else float(raw_init_pot)
        self._start_hand(sess, rotate_button=False, initial_pot_bb=initial_pot_bb)
        return self.serialize_session(sess)

    def get_session(self, session_id: str) -> dict[str, Any]:
        sess = self._require(session_id)
        return self.serialize_session(sess)

    def next_hand(self, session_id: str, payload: dict[str, Any] | None = None) -> dict[str, Any]:
        sess = self._require(session_id)
        opts = payload or {}
        if "deck_mode" in opts and opts["deck_mode"] in ("auto", "manual"):
            sess.deck_mode = opts["deck_mode"]
        if "step_mode" in opts:
            sess.step_mode = bool(opts["step_mode"])
        if "advisor_enabled" in opts:
            sess.advisor_enabled = bool(opts["advisor_enabled"])
        if "auto_top_up" in opts:
            sess.auto_top_up = bool(opts["auto_top_up"])
        if "rake_pct" in opts:
            sess.rake_pct = max(0.0, min(0.25, float(opts["rake_pct"])))
        if "ante" in opts:
            sess.ante = max(0.0, float(opts["ante"]))
        if "straddle" in opts:
            sess.straddle = bool(opts["straddle"])

        # Clear single-hand manual assignments unless re-provided in opts
        for s in sess.seats:
            s.manual_hole_cards = None
        sess.preset_board = _parse_card_list(opts.get("initial_board"))
        if "seat_cards" in opts and isinstance(opts["seat_cards"], dict):
            used = set(sess.preset_board)
            for k, v in opts["seat_cards"].items():
                idx = int(k)
                hc = _parse_card_list(v)
                if len(hc) == 2 and hc[0] != hc[1] and hc[0] not in used and hc[1] not in used:
                    sess.seats[idx].manual_hole_cards = (hc[0], hc[1])
                    used.update(hc)

        rotate = bool(opts.get("rotate_button", True))
        if "button_seat" in opts and opts["button_seat"] is not None:
            sess.button_seat = int(opts["button_seat"]) % len(sess.seats)
            rotate = False
        raw_ip = opts.get("initial_pot_bb")
        self._start_hand(
            sess,
            rotate_button=rotate,
            initial_pot_bb=None if raw_ip is None else float(raw_ip),
        )
        return self.serialize_session(sess)

    def add_player(self, session_id: str, payload: dict[str, Any]) -> dict[str, Any]:
        """Dynamically add a new player seat (up to 9 seats) WITHOUT interrupting an active hand."""
        sess = self._require(session_id)
        if len(sess.seats) >= 9:
            raise ValueError("Maximum of 9 seats reached")
        ctrl = str(payload.get("controller", "manual")).lower()
        if ctrl not in VALID_CONTROLLERS:
            raise ValueError(f"Invalid controller: {ctrl!r}")
        stack_bb = max(1.0, float(payload.get("stack_bb", 100.0)))
        new_idx = len(sess.seats)
        pid = str(payload.get("player_id") or f"Jugador_{new_idx + 1}").strip()

        hc_list = _parse_card_list(payload.get("hole_cards"))
        manual_hc = None
        if hc_list:
            used = sess.used_cards()
            if len(hc_list) != 2 or hc_list[0] == hc_list[1] or hc_list[0] in used or hc_list[1] in used:
                raise ValueError("Invalid or duplicate hole_cards for new player")
            manual_hc = (hc_list[0], hc_list[1])

        sit_out = bool(payload.get("sitting_out", False))
        redeal = bool(payload.get("redeal", False))
        wait_next = (not sess.finished) and (not redeal) and (not sit_out)

        new_seat = CustomSeatRuntime(
            seat=new_idx,
            player_id=pid,
            controller=ctrl,
            initial_stack_bb=stack_bb,
            stack=stack_bb * sess.big_blind,
            in_hand=False,  # never disrupts an in-progress hand
            manual_hole_cards=manual_hc,
            sitting_out=sit_out,
            waiting_for_next_hand=wait_next,
            last_action_label="Sit-Out" if sit_out else ("Próx. mano" if wait_next else ""),
        )
        sess.seats.append(new_seat)
        sess.undo_stack = []
        self._push_event(
            sess,
            "seat_join",
            f"{pid} se sentó en Asiento #{new_idx + 1} ({stack_bb:.1f} bb)"
            + (" · entra en próxima mano" if wait_next else ""),
            seat=new_idx,
        )
        self._touch(sess)
        if redeal:
            self._start_hand(sess, rotate_button=False)
        return self.serialize_session(sess)

    def _remove_seat_now(self, sess: CustomTableSession, seat_idx: int) -> str:
        removed = sess.seats.pop(seat_idx)
        for i, s in enumerate(sess.seats):
            s.seat = i
        if sess.button_seat == seat_idx:
            sess.button_seat = seat_idx % len(sess.seats)
        elif sess.button_seat > seat_idx:
            sess.button_seat -= 1
        if sess.hero_seat == seat_idx:
            sess.hero_seat = 0
        elif sess.hero_seat > seat_idx:
            sess.hero_seat -= 1
        sess.active_hand_seats = [
            (idx - 1 if idx > seat_idx else idx)
            for idx in sess.active_hand_seats
            if idx != seat_idx
        ]
        sess.undo_stack = []
        return removed.player_id

    def remove_player(
        self,
        session_id: str,
        seat_idx: int,
        redeal: bool = False,
        fold_if_acting: bool = False,
    ) -> dict[str, Any]:
        """Remove a seat from the table (minimum 2 seats). Non-blocking during an active hand by default."""
        sess = self._require(session_id)
        if not (0 <= seat_idx < len(sess.seats)):
            raise ValueError(f"Invalid seat index: {seat_idx}")
        if len(sess.seats) <= 2:
            raise ValueError("Table requires at least 2 players")

        target = sess.seats[seat_idx]
        if not redeal and not sess.finished:
            # Ensure at least 2 seats will remain after scheduled departures
            staying = sum(1 for s in sess.seats if not s.leave_after_hand and s.seat != seat_idx)
            if staying < 2:
                raise ValueError("Table must keep at least 2 players for the next hand")
            target.leave_after_hand = True
            self._push_event(
                sess,
                "seat_leave_queued",
                f"{target.player_id} dejará la mesa al terminar la mano",
                seat=seat_idx,
            )
            if fold_if_acting and sess.actor == seat_idx and target.in_hand and sess.awaiting_cards is None:
                cur_bet = sess.current_bet()
                act = ActionType.FOLD if cur_bet > target.committed_street + 1e-9 else ActionType.CHECK
                self._execute_action(sess, seat_idx, act, 0.0, 0.0)
                self._advance_turns(sess)
            self._touch(sess)
            return self.serialize_session(sess)

        removed_pid = self._remove_seat_now(sess, seat_idx)
        self._push_event(sess, "seat_leave", f"{removed_pid} dejó la mesa")
        self._touch(sess)
        if redeal:
            self._start_hand(sess, rotate_button=False)
        return self.serialize_session(sess)

    def set_sit_out(
        self,
        session_id: str,
        seat_idx: int,
        sitting_out: bool,
        fold_if_acting: bool = False,
    ) -> dict[str, Any]:
        """Toggle Sit-Out for a seat live without stopping or resetting the active hand."""
        sess = self._require(session_id)
        if not (0 <= seat_idx < len(sess.seats)):
            raise ValueError(f"Invalid seat index: {seat_idx}")
        s = sess.seats[seat_idx]
        s.sitting_out = bool(sitting_out)
        if s.sitting_out:
            s.waiting_for_next_hand = False
            if not s.in_hand or sess.finished:
                s.last_action_label = "Sit-Out"
            self._push_event(
                sess,
                "sit_out",
                f"{s.player_id} pasó a Sit-Out" + (" (al cierre)" if s.in_hand and not sess.finished else ""),
                seat=seat_idx,
            )
            if fold_if_acting and not sess.finished and sess.actor == seat_idx and s.in_hand and sess.awaiting_cards is None:
                cur_bet = sess.current_bet()
                act = ActionType.FOLD if cur_bet > s.committed_street + 1e-9 else ActionType.CHECK
                self._execute_action(sess, seat_idx, act, 0.0, 0.0)
                self._advance_turns(sess)
        else:
            s.hands_sat_out = 0
            if not sess.finished and not s.in_hand:
                s.waiting_for_next_hand = True
                s.last_action_label = "Próx. mano"
            else:
                if s.last_action_label == "Sit-Out":
                    s.last_action_label = ""
            self._push_event(
                sess,
                "sit_in",
                f"{s.player_id} vuelve a la mesa" + (" (entra próxima mano)" if s.waiting_for_next_hand else ""),
                seat=seat_idx,
            )
        self._touch(sess)
        return self.serialize_session(sess)

    def rebuy_player(
        self,
        session_id: str,
        seat_idx: int,
        add_bb: float | None = None,
        set_stack_bb: float | None = None,
        apply_mode: str = "next_hand",
    ) -> dict[str, Any]:
        """Add chips or set stack for a seat live without interrupting the hand."""
        sess = self._require(session_id)
        if not (0 <= seat_idx < len(sess.seats)):
            raise ValueError(f"Invalid seat index: {seat_idx}")
        if add_bb is None and set_stack_bb is None:
            raise ValueError("rebuy_player requires 'add_bb' or 'set_stack_bb'")

        s = sess.seats[seat_idx]
        mode = str(apply_mode or "next_hand").lower()
        immediate = (mode == "immediate") or sess.finished or (not s.in_hand)

        if immediate:
            old_bb = s.stack / sess.big_blind
            if set_stack_bb is not None:
                target_bb = max(0.0, float(set_stack_bb))
                s.stack = round(target_bb * sess.big_blind, 4)
                if target_bb >= 1.0:
                    s.initial_stack_bb = target_bb
                s.pending_set_stack_bb = None
                s.pending_rebuy_bb = 0.0
            if add_bb is not None:
                delta = float(add_bb)
                s.stack = round(max(0.0, s.stack + delta * sess.big_blind), 4)
                s.pending_rebuy_bb = 0.0
            if s.in_hand and not sess.finished:
                s.all_in = s.stack <= 1e-9
            new_bb = s.stack / sess.big_blind
            delta_bb = round(new_bb - old_bb, 2)
            sess.last_stack_deltas[seat_idx] = delta_bb
            sess.undo_stack = []
            self._push_event(
                sess,
                "rebuy",
                f"{s.player_id} ajusta stack en vivo ({old_bb:.1f} → {new_bb:.1f} bb)",
                seat=seat_idx,
                delta_bb=delta_bb,
            )
            if not sess.finished and sess.awaiting_cards is None:
                self._refresh_advisor(sess)
        else:
            if set_stack_bb is not None:
                s.pending_set_stack_bb = max(1.0, float(set_stack_bb))
                s.pending_rebuy_bb = 0.0
                msg = f"{s.player_id} fijará stack a {s.pending_set_stack_bb:.1f} bb en próxima mano"
            else:
                s.pending_rebuy_bb = round(s.pending_rebuy_bb + float(add_bb or 0.0), 3)
                msg = f"{s.player_id} recarga {s.pending_rebuy_bb:+.1f} bb programada (próx. mano)"
            self._push_event(sess, "rebuy_queued", msg, seat=seat_idx)

        self._touch(sess)
        return self.serialize_session(sess)

    def swap_player(
        self,
        session_id: str,
        seat_idx: int,
        player_id: str,
        controller: str | None = None,
        stack_bb: float | None = None,
        apply_mode: str = "next_hand",
    ) -> dict[str, Any]:
        """Swap the player occupying a seat without stopping or resetting the table."""
        sess = self._require(session_id)
        if not (0 <= seat_idx < len(sess.seats)):
            raise ValueError(f"Invalid seat index: {seat_idx}")
        new_pid = str(player_id or "").strip()
        if not new_pid:
            raise ValueError("swap_player requires non-empty 'player_id'")
        s = sess.seats[seat_idx]
        new_ctrl = str(controller or s.controller).lower()
        if new_ctrl not in VALID_CONTROLLERS:
            raise ValueError(f"Invalid controller: {new_ctrl!r}")
        new_stack_bb = None if stack_bb is None else max(1.0, float(stack_bb))

        mode = str(apply_mode or "next_hand").lower()
        immediate = (mode == "immediate") or sess.finished or (not s.in_hand)
        if immediate:
            old_pid = s.player_id
            s.player_id = new_pid
            s.controller = new_ctrl
            s.total_net_bb = 0.0
            s.net_bb_last_hand = 0.0
            s.leave_after_hand = False
            s.pending_replacement = None
            s.hands_sat_out = 0
            if new_stack_bb is not None:
                s.initial_stack_bb = new_stack_bb
                s.stack = round(new_stack_bb * sess.big_blind, 4)
                if s.in_hand and not sess.finished:
                    s.all_in = s.stack <= 1e-9
            sess.undo_stack = []
            self._push_event(
                sess,
                "seat_swap",
                f"Asiento #{seat_idx + 1}: {old_pid} → {new_pid} ({new_ctrl}, {s.stack / sess.big_blind:.1f} bb)",
                seat=seat_idx,
            )
            if not sess.finished and sess.awaiting_cards is None:
                self._advance_turns(sess)
        else:
            s.pending_replacement = {
                "player_id": new_pid,
                "controller": new_ctrl,
                "stack_bb": new_stack_bb,
            }
            s.leave_after_hand = False
            self._push_event(
                sess,
                "seat_swap_queued",
                f"Asiento #{seat_idx + 1}: {new_pid} relevará a {s.player_id} en próxima mano",
                seat=seat_idx,
            )
        self._touch(sess)
        return self.serialize_session(sess)

    def _apply_rules_dict(
        self,
        sess: CustomTableSession,
        rules: dict[str, Any],
        apply_mode: str = "next_hand",
    ) -> list[str]:
        changes: list[str] = []
        if "name" in rules and str(rules["name"]).strip():
            sess.name = str(rules["name"]).strip()
            changes.append(f"name={sess.name}")
        if "step_mode" in rules:
            sess.step_mode = bool(rules["step_mode"])
            changes.append(f"step_mode={sess.step_mode}")
        if "dynamic_ecosystem" in rules:
            sess.dynamic_ecosystem = bool(rules["dynamic_ecosystem"])
            changes.append(f"dynamic_ecosystem={sess.dynamic_ecosystem}")
        if "advisor_enabled" in rules:
            sess.advisor_enabled = bool(rules["advisor_enabled"])
            changes.append(f"advisor_enabled={sess.advisor_enabled}")
        if "auto_top_up" in rules:
            sess.auto_top_up = bool(rules["auto_top_up"])
            changes.append(f"auto_top_up={sess.auto_top_up}")
        if "deck_mode" in rules and str(rules["deck_mode"]).lower() in ("auto", "manual"):
            sess.deck_mode = str(rules["deck_mode"]).lower()
            changes.append(f"deck_mode={sess.deck_mode}")
        if "hero_autopilot" in rules:
            hero = sess.seats[sess.hero_seat]
            hero.controller = "ai_rta" if bool(rules["hero_autopilot"]) else "human"
            if hero.controller == "ai_rta" and hero.hole_cards is None and hero.in_hand and len(sess.remaining_deck) >= 2:
                hero.hole_cards = (sess.remaining_deck.pop(), sess.remaining_deck.pop())
                if sess.awaiting_cards == "hero_cards":
                    sess.awaiting_cards = None
            changes.append(f"hero_autopilot={hero.controller == 'ai_rta'}")

        structural_keys = ("small_blind", "big_blind", "ante", "straddle", "rake_pct", "rake_cap_bb", "no_flop_no_drop")
        struct_patch: dict[str, Any] = {}
        for k in structural_keys:
            if k in rules and rules[k] is not None:
                if k == "big_blind":
                    struct_patch[k] = max(0.01, float(rules[k]))
                elif k == "small_blind":
                    struct_patch[k] = max(0.0, float(rules[k]))
                elif k == "ante":
                    struct_patch[k] = max(0.0, float(rules[k]))
                elif k == "rake_pct":
                    struct_patch[k] = max(0.0, min(0.25, float(rules[k])))
                elif k == "rake_cap_bb":
                    struct_patch[k] = max(0.0, float(rules[k]))
                else:
                    struct_patch[k] = bool(rules[k])

        if struct_patch:
            immediate = (str(apply_mode or "next_hand").lower() == "immediate") or sess.finished
            if immediate:
                for k, v in struct_patch.items():
                    setattr(sess, k, v)
                    sess.pending_rules.pop(k, None)
                    changes.append(f"{k}={v}")
                sess.last_raise_delta = max(sess.last_raise_delta, sess.big_blind)
                self._sync_db_table(sess)
                self._push_event(
                    sess,
                    "table_rule",
                    f"Reglas actualizadas en vivo: SB/BB {sess.small_blind:g}/{sess.big_blind:g} · Ante {sess.ante:g} · Rake {sess.rake_pct * 100:.1f}%",
                )
            else:
                sess.pending_rules.update(struct_patch)
                for k, v in struct_patch.items():
                    changes.append(f"queued:{k}={v}")
                self._push_event(
                    sess,
                    "table_rule_queued",
                    f"Cambio de reglas programado para próxima mano ({', '.join(struct_patch.keys())})",
                )
        return changes

    def live_patch(self, session_id: str, payload: dict[str, Any]) -> dict[str, Any]:
        """Atomic non-blocking live mutation endpoint for external or built-in bots."""
        sess = self._require(session_id)
        default_mode = str(payload.get("apply_mode", "next_hand")).lower()
        applied_changes: list[str] = []

        # 1. Table rules & simulator toggles
        rules = payload.get("rules")
        if isinstance(rules, dict) and rules:
            applied_changes.extend(self._apply_rules_dict(sess, rules, apply_mode=default_mode))

        # 2. Per-seat live updates (stack, rebuy, controller, name, sit_out, leave_after_hand, hero)
        for item in payload.get("update_seats") or []:
            if not isinstance(item, dict):
                continue
            idx = self._resolve_seat_idx(sess, item)
            mode = str(item.get("apply_mode", default_mode)).lower()
            s = sess.seats[idx]
            if "player_id" in item and str(item["player_id"]).strip():
                s.player_id = str(item["player_id"]).strip()
                applied_changes.append(f"seat[{idx}].player_id={s.player_id}")
            if "controller" in item and item["controller"] is not None:
                ctrl = str(item["controller"]).lower()
                if ctrl not in VALID_CONTROLLERS:
                    raise ValueError(f"Invalid controller: {ctrl!r}")
                s.controller = ctrl
                applied_changes.append(f"seat[{idx}].controller={ctrl}")
            if item.get("is_hero"):
                sess.hero_seat = idx
                applied_changes.append(f"hero_seat={idx}")
            if "stack_bb" in item and item["stack_bb"] is not None:
                self.rebuy_player(session_id, idx, set_stack_bb=float(item["stack_bb"]), apply_mode=mode)
                applied_changes.append(f"seat[{idx}].stack_bb={item['stack_bb']}({mode})")
            elif "add_bb" in item and item["add_bb"] is not None:
                self.rebuy_player(session_id, idx, add_bb=float(item["add_bb"]), apply_mode=mode)
                applied_changes.append(f"seat[{idx}].add_bb={item['add_bb']}({mode})")
            if "sitting_out" in item and item["sitting_out"] is not None:
                self.set_sit_out(
                    session_id,
                    idx,
                    bool(item["sitting_out"]),
                    fold_if_acting=bool(item.get("fold_if_acting", False)),
                )
                applied_changes.append(f"seat[{idx}].sitting_out={bool(item['sitting_out'])}")
            if "leave_after_hand" in item and item["leave_after_hand"] is not None:
                if bool(item["leave_after_hand"]):
                    self.remove_player(
                        session_id,
                        idx,
                        redeal=False,
                        fold_if_acting=bool(item.get("fold_if_acting", False)),
                    )
                else:
                    s.leave_after_hand = False
                applied_changes.append(f"seat[{idx}].leave_after_hand={bool(item['leave_after_hand'])}")

        # 3. Seat swaps (replace player occupying a seat)
        for item in payload.get("swap_seats") or []:
            if not isinstance(item, dict):
                continue
            idx = self._resolve_seat_idx(sess, item)
            mode = str(item.get("apply_mode", default_mode)).lower()
            self.swap_player(
                session_id,
                idx,
                player_id=str(item["player_id"]),
                controller=item.get("controller"),
                stack_bb=item.get("stack_bb"),
                apply_mode=mode,
            )
            applied_changes.append(f"seat[{idx}].swap={item['player_id']}({mode})")

        # 4. Removals (descending order so immediate between-hand removals never shift indices)
        raw_removes = payload.get("remove_seats") or []
        resolved_removes: list[tuple[int, bool]] = []
        for entry in raw_removes:
            if isinstance(entry, dict):
                resolved_removes.append(
                    (self._resolve_seat_idx(sess, entry), bool(entry.get("fold_if_acting", False)))
                )
            else:
                idx = int(entry)
                if not (0 <= idx < len(sess.seats)):
                    raise ValueError(f"Invalid seat index: {idx}")
                resolved_removes.append((idx, False))
        for idx, fold_act in sorted(resolved_removes, key=lambda x: x[0], reverse=True):
            self.remove_player(session_id, idx, redeal=False, fold_if_acting=fold_act)
            applied_changes.append(f"remove_seat[{idx}]")

        # 5. Additions (always non-blocking inside live_patch!)
        for item in payload.get("add_players") or []:
            if not isinstance(item, dict):
                continue
            add_cfg = dict(item)
            add_cfg["redeal"] = False
            self.add_player(session_id, add_cfg)
            applied_changes.append(f"add_player={add_cfg.get('player_id', 'auto')}")

        if not sess.finished and sess.awaiting_cards is None:
            if not sess.step_mode:
                self._advance_turns(sess)
            else:
                self._refresh_advisor(sess)
        self._touch(sess)
        out = self.serialize_session(sess)
        out["applied_changes"] = applied_changes
        return out

    def update_player(self, session_id: str, seat_idx: int, payload: dict[str, Any]) -> dict[str, Any]:
        """Edit player name, controller, stack, sit-out, hero flag, or assign exact hero cards live."""
        sess = self._require(session_id)
        if not (0 <= seat_idx < len(sess.seats)):
            raise ValueError(f"Invalid seat index: {seat_idx}")
        s = sess.seats[seat_idx]
        apply_mode = str(payload.get("apply_mode", "immediate")).lower()

        if "player_id" in payload and str(payload["player_id"]).strip():
            old_pid = s.player_id
            s.player_id = str(payload["player_id"]).strip()
            if s.player_id != old_pid:
                self._push_event(
                    sess, "seat_edit", f"Asiento #{seat_idx + 1}: {old_pid} renombrado a {s.player_id}", seat=seat_idx
                )
        if "controller" in payload:
            ctrl = str(payload["controller"]).lower()
            if ctrl not in VALID_CONTROLLERS:
                raise ValueError(f"Invalid controller: {ctrl!r}")
            s.controller = ctrl
        if "stack_bb" in payload and payload["stack_bb"] is not None:
            new_bb = max(1.0, float(payload["stack_bb"]))
            if apply_mode == "next_hand" and s.in_hand and not sess.finished:
                self.rebuy_player(session_id, seat_idx, set_stack_bb=new_bb, apply_mode="next_hand")
            else:
                old_bb = s.stack / sess.big_blind
                s.initial_stack_bb = new_bb
                if sess.finished or len(sess.actions) == 0:
                    s.stack = max(0.0, new_bb * sess.big_blind - s.committed_total)
                else:
                    s.stack = new_bb * sess.big_blind
                    s.all_in = s.stack <= 1e-9
                if abs(s.stack / sess.big_blind - old_bb) > 1e-4:
                    self._push_event(
                        sess,
                        "rebuy",
                        f"{s.player_id} stack actualizado ({old_bb:.1f} → {s.stack / sess.big_blind:.1f} bb)",
                        seat=seat_idx,
                        delta_bb=round(s.stack / sess.big_blind - old_bb, 2),
                    )
        elif "add_bb" in payload and payload["add_bb"] is not None:
            self.rebuy_player(session_id, seat_idx, add_bb=float(payload["add_bb"]), apply_mode=apply_mode)

        if "sitting_out" in payload and payload["sitting_out"] is not None:
            self.set_sit_out(session_id, seat_idx, bool(payload["sitting_out"]))
        if payload.get("is_hero"):
            sess.hero_seat = seat_idx

        if "hole_cards" in payload:
            if seat_idx != sess.hero_seat and not sess.finished:
                raise ValueError(
                    "No se pueden asignar ni ver cartas de rivales durante una mano activa"
                )
            hc_list = _parse_card_list(payload["hole_cards"])
            if not hc_list:
                s.manual_hole_cards = None
                if sess.deck_mode == "manual":
                    s.hole_cards = None
            else:
                if len(hc_list) != 2 or hc_list[0] == hc_list[1]:
                    raise ValueError("hole_cards must contain 2 distinct cards")
                public_used = set(sess.board) | set(sess.preset_board)
                if hc_list[0] in public_used or hc_list[1] in public_used:
                    raise ValueError("Assigned hole cards collide with board cards")
                self._reclaim_hidden_cards(sess, hc_list, exclude_seat=seat_idx)
                s.manual_hole_cards = (hc_list[0], hc_list[1])
                s.hole_cards = (hc_list[0], hc_list[1])
                sess.remaining_deck = [c for c in sess.remaining_deck if c not in hc_list]

        # If we were waiting for hero cards and hero now has cards, resume!
        if sess.awaiting_cards == "hero_cards" and sess.seats[sess.hero_seat].hole_cards is not None:
            sess.awaiting_cards = None
            self._advance_turns(sess)
        elif not sess.finished and sess.awaiting_cards is None:
            self._advance_turns(sess)
        self._touch(sess)
        return self.serialize_session(sess)

    def update_options(self, session_id: str, payload: dict[str, Any]) -> dict[str, Any]:
        """Update live table simulation options & rules (step_mode, ecosystem, advisor, auto_top_up, blinds/rake)."""
        sess = self._require(session_id)
        mode = str(payload.get("apply_mode", "next_hand")).lower()
        self._apply_rules_dict(sess, payload, apply_mode=mode)

        if not sess.finished and sess.awaiting_cards is None:
            if not sess.step_mode:
                self._advance_turns(sess)
            else:
                self._refresh_advisor(sess)
        self._touch(sess)
        return self.serialize_session(sess)

    def step_simulation(
        self,
        session_id: str,
        auto_next_hand: bool = False,
        simulate_manual: bool = False,
    ) -> dict[str, Any]:
        """Advance the live table by EXACTLY ONE realistic opponent/bot decision or next hand."""
        sess = self._require(session_id)

        if sess.finished:
            if auto_next_hand:
                self._start_hand(sess, rotate_button=True)
            return self.serialize_session(sess)

        if sess.awaiting_cards is not None:
            if simulate_manual and sess.awaiting_cards in ("hero_cards", "flop", "turn", "river"):
                return self.set_cards(sess.session_id, {"target": sess.awaiting_cards, "auto_deal": True})
            if simulate_manual and sess.awaiting_cards == "showdown":
                return self.resolve_showdown(sess.session_id, {"auto_fill": True})
            return self.serialize_session(sess)

        if sess.actor is None:
            return self.serialize_session(sess)

        cur_seat = sess.seats[sess.actor]
        is_bot = cur_seat.controller not in ("human", "manual")
        can_auto_sim_manual = simulate_manual and cur_seat.controller == "manual"
        if not is_bot and not can_auto_sim_manual:
            self._refresh_advisor(sess)
            return self.serialize_session(sess)

        # Ensure simulated seat has hidden cards if it was previously manual
        if cur_seat.hole_cards is None:
            avail = [c for c in range(52) if c not in sess.used_cards()]
            picked = self.rng.sample(avail, 2)
            cur_seat.hole_cards = (picked[0], picked[1])
            sess.remaining_deck = [c for c in sess.remaining_deck if c not in picked]

        state = self._build_state_for_seat(sess, cur_seat.seat)
        if cur_seat.controller == "ai_rta":
            dec: DecisionResponse = self.ai_router.decide(state)
        else:
            bot_ctrl = cur_seat.controller if is_bot else "bot_tag"
            bot = self._get_bot(bot_ctrl, cur_seat.seat)
            dec = bot.act(state)

        sess.last_ai_telemetry[cur_seat.seat] = dec.to_dict()
        # If Hero is running on Autopilot (ai_rta), surface their live decision in the RTA panel!
        if cur_seat.seat == sess.hero_seat and sess.advisor_enabled:
            sess.last_advisor_decision = dec.to_dict()

        self._execute_action(
            sess, cur_seat.seat, dec.recommended_action, dec.amount, dec.latency_ms
        )

        # Optional organic mid-hand online room traffic (non-blocking: new player sits waiting,
        # folded player queues rebuy or marks leave_after_hand, etc.)
        if sess.dynamic_ecosystem and not sess.finished and sess.awaiting_cards is None:
            self._maybe_run_midhand_ecosystem(sess)

        # If next actor is Hero (human), immediately compute Hero's RTA advice so UI shows it right away
        if not sess.finished and sess.awaiting_cards is None and sess.actor is not None:
            nxt = sess.seats[sess.actor]
            if nxt.seat == sess.hero_seat and nxt.controller in ("human", "manual"):
                sess.turn_started_ts = time.perf_counter()
                self._refresh_advisor(sess)

        self._touch(sess)
        return self.serialize_session(sess)

    def _pick_ecosystem_player(self, sess: CustomTableSession) -> tuple[str, str]:
        seated_names = {s.player_id for s in sess.seats}
        available = [pair for pair in _ECOSYSTEM_POOL if pair[0] not in seated_names]
        if available:
            return self.rng.choice(available)
        base_name, ctrl = self.rng.choice(_ECOSYSTEM_POOL)
        suffix = self.rng.randint(10, 99)
        return f"{base_name}_{suffix}", ctrl

    def _maybe_run_midhand_ecosystem(self, sess: CustomTableSession) -> None:
        """Emit realistic, non-blocking mid-hand online room events without interrupting play."""
        if self.rng.random() > 0.14:
            return
        # Option 1: A new player joins an open seat and waits for next hand
        if len(sess.seats) < 9 and self.rng.random() < 0.45:
            pid, ctrl = self._pick_ecosystem_player(sess)
            stack_bb = float(self.rng.choice([50, 65, 80, 100, 115, 130, 150]))
            self.add_player(
                sess.session_id,
                {"player_id": pid, "controller": ctrl, "stack_bb": stack_bb, "redeal": False},
            )
            return

        # Option 2: A folded non-hero opponent adjusts stack, marks leave_after_hand, or sits out
        folded_opps = [
            s
            for s in sess.seats
            if s.seat != sess.hero_seat
            and not s.in_hand
            and not s.sitting_out
            and not s.waiting_for_next_hand
            and not s.leave_after_hand
        ]
        if not folded_opps:
            return
        opp = self.rng.choice(folded_opps)
        roll = self.rng.random()
        if roll < 0.45 and opp.stack < 140.0 * sess.big_blind:
            add_bb = float(self.rng.choice([20, 25, 40, 50]))
            self.rebuy_player(sess.session_id, opp.seat, add_bb=add_bb, apply_mode="immediate")
        elif roll < 0.72 and len(sess.seats) > 3:
            staying = sum(1 for x in sess.seats if not x.leave_after_hand and x.seat != opp.seat)
            if staying >= 3:
                self.remove_player(sess.session_id, opp.seat, redeal=False)
        else:
            active_remaining = sum(1 for x in sess.seats if not x.sitting_out and x.seat != opp.seat)
            if active_remaining >= 3:
                self.set_sit_out(sess.session_id, opp.seat, True)

    def _run_ecosystem_between_hands(self, sess: CustomTableSession) -> None:
        """Organic between-hand cash-game lobby churn (joins, departures, sit-outs, top-ups, swaps)."""
        # 1. Long-sitting-out opponents either return or leave
        for s in list(sess.seats):
            if s.seat == sess.hero_seat or not s.sitting_out:
                continue
            if s.hands_sat_out >= 2:
                if len(sess.seats) > 3 and self.rng.random() < 0.45:
                    pid = self._remove_seat_now(sess, s.seat)
                    self._push_event(sess, "seat_leave", f"{pid} dejó la mesa tras Sit-Out")
                else:
                    s.sitting_out = False
                    s.hands_sat_out = 0
                    self._push_event(sess, "sit_in", f"{s.player_id} vuelve al juego", seat=s.seat)

        # 2. Busted or short opponents (<20bb) rebuy or get swapped by a new player
        for s in list(sess.seats):
            if s.seat == sess.hero_seat or s.sitting_out:
                continue
            if s.stack < 20.0 * sess.big_blind:
                if self.rng.random() < 0.50:
                    new_pid, new_ctrl = self._pick_ecosystem_player(sess)
                    new_bb = float(self.rng.choice([60, 80, 100, 120, 150]))
                    old_pid = s.player_id
                    s.player_id = new_pid
                    s.controller = new_ctrl
                    s.initial_stack_bb = new_bb
                    s.stack = new_bb * sess.big_blind
                    s.total_net_bb = 0.0
                    s.net_bb_last_hand = 0.0
                    self._push_event(
                        sess,
                        "seat_swap",
                        f"{old_pid} salió short · entra {new_pid} ({new_bb:.0f} bb)",
                        seat=s.seat,
                    )
                else:
                    old_bb = s.stack / sess.big_blind
                    target_bb = float(self.rng.choice([80, 100, 120]))
                    s.initial_stack_bb = target_bb
                    s.stack = target_bb * sess.big_blind
                    self._push_event(
                        sess,
                        "rebuy",
                        f"{s.player_id} recarga ({old_bb:.1f} → {target_bb:.0f} bb)",
                        seat=s.seat,
                        delta_bb=round(target_bb - old_bb, 2),
                    )

        # 3. Organic random churn (0-1 room event per hand boundary)
        roll = self.rng.random()
        non_hero = [s for s in sess.seats if s.seat != sess.hero_seat]
        if roll < 0.28 and len(sess.seats) < 9:
            pid, ctrl = self._pick_ecosystem_player(sess)
            stack_bb = float(self.rng.choice([50, 75, 100, 125, 160]))
            new_idx = len(sess.seats)
            sess.seats.append(
                CustomSeatRuntime(
                    seat=new_idx,
                    player_id=pid,
                    controller=ctrl,
                    initial_stack_bb=stack_bb,
                    stack=stack_bb * sess.big_blind,
                    in_hand=True,
                )
            )
            self._push_event(
                sess, "seat_join", f"{pid} se incorporó a la mesa ({stack_bb:.0f} bb)", seat=new_idx
            )
        elif roll < 0.48 and len(sess.seats) > 3 and non_hero:
            leaver = self.rng.choice(non_hero)
            pid = self._remove_seat_now(sess, leaver.seat)
            self._push_event(sess, "seat_leave", f"{pid} dejó la mesa")
        elif roll < 0.66 and non_hero:
            opp = self.rng.choice(non_hero)
            if opp.sitting_out:
                opp.sitting_out = False
                opp.hands_sat_out = 0
                self._push_event(sess, "sit_in", f"{opp.player_id} regresa del Sit-Out", seat=opp.seat)
            else:
                active_cnt = sum(1 for x in sess.seats if not x.sitting_out)
                if active_cnt >= 4:
                    opp.sitting_out = True
                    self._push_event(sess, "sit_out", f"{opp.player_id} se pone en Sit-Out", seat=opp.seat)
        elif roll < 0.82 and non_hero:
            opp = self.rng.choice([x for x in non_hero if not x.sitting_out] or non_hero)
            if self.rng.random() < 0.55 and opp.stack < 180.0 * sess.big_blind:
                add_bb = float(self.rng.choice([25, 40, 50]))
                old_bb = opp.stack / sess.big_blind
                opp.stack = round(opp.stack + add_bb * sess.big_blind, 4)
                self._push_event(
                    sess,
                    "rebuy",
                    f"{opp.player_id} agrega fichas ({old_bb:.1f} → {opp.stack / sess.big_blind:.1f} bb)",
                    seat=opp.seat,
                    delta_bb=add_bb,
                )
            else:
                new_pid, new_ctrl = self._pick_ecosystem_player(sess)
                new_bb = float(self.rng.choice([70, 100, 125, 150]))
                old_pid = opp.player_id
                opp.player_id = new_pid
                opp.controller = new_ctrl
                opp.initial_stack_bb = new_bb
                opp.stack = new_bb * sess.big_blind
                opp.total_net_bb = 0.0
                opp.net_bb_last_hand = 0.0
                opp.sitting_out = False
                self._push_event(
                    sess,
                    "seat_swap",
                    f"Asiento #{opp.seat + 1}: {old_pid} salió · entra {new_pid} ({new_bb:.0f} bb)",
                    seat=opp.seat,
                )

        # Guarantee at least 2 active (non-sitting-out) players in ecosystem mode
        active_seats = [s for s in sess.seats if not s.sitting_out]
        if len(active_seats) < 2:
            for s in sess.seats:
                if s.sitting_out:
                    s.sitting_out = False
                    s.hands_sat_out = 0
                    active_seats.append(s)
                    if len(active_seats) >= 2:
                        break

    def _reclaim_hidden_cards(
        self,
        sess: CustomTableSession,
        desired: list[int],
        exclude_seat: int = -1,
    ) -> None:
        """If a user manually enters a card currently held by an unrevealed bot, silently swap it."""
        want = set(desired)
        used_all = sess.used_cards() | want
        avail = [c for c in range(52) if c not in used_all]
        self.rng.shuffle(avail)
        for other in sess.seats:
            if other.seat == exclude_seat or other.hole_cards is None:
                continue
            c0, c1 = other.hole_cards
            if c0 in want or c1 in want:
                nc0 = avail.pop() if c0 in want else c0
                nc1 = avail.pop() if c1 in want else c1
                other.hole_cards = (nc0, nc1)
                if other.manual_hole_cards is not None:
                    other.manual_hole_cards = (nc0, nc1)

    def _push_event(
        self,
        sess: CustomTableSession,
        kind: str,
        text: str,
        seat: int | None = None,
        delta_bb: float = 0.0,
    ) -> None:
        sess.event_seq += 1
        entry: dict[str, Any] = {
            "seq": sess.event_seq,
            "kind": kind,
            "hand_number": sess.hand_number,
            "street": sess.street.value,
            "seat": seat,
            "player_id": sess.seats[seat].player_id if (seat is not None and 0 <= seat < len(sess.seats)) else None,
            "position": sess.position_of(seat) if (seat is not None and 0 <= seat < len(sess.seats)) else None,
            "delta_bb": round(delta_bb, 2),
            "stack_after_bb": (
                round(sess.seats[seat].stack / sess.big_blind, 2)
                if (seat is not None and 0 <= seat < len(sess.seats))
                else None
            ),
            "pot_bb": round(sess.pot_total() / sess.big_blind, 2),
            "text": text,
        }
        sess.event_feed.append(entry)
        if len(sess.event_feed) > 40:
            sess.event_feed.pop(0)

    def set_cards(self, session_id: str, payload: dict[str, Any]) -> dict[str, Any]:
        """Set manual hero cards, manual Flop/Turn/River board cards, or auto-deal the pending street."""
        sess = self._require(session_id)
        auto_deal = bool(payload.get("auto_deal", False))
        target = str(payload.get("target") or sess.awaiting_cards or "").lower()

        if target == "hero_cards":
            hero = sess.seats[sess.hero_seat]
            if auto_deal:
                avail = [c for c in range(52) if c not in sess.used_cards()]
                picked = self.rng.sample(avail, 2)
                hero.hole_cards = (picked[0], picked[1])
            else:
                cards = _parse_card_list(payload.get("cards"))
                if len(cards) != 2 or cards[0] == cards[1]:
                    raise ValueError("Hero requires 2 distinct cards")
                public_used = set(sess.board) | set(sess.preset_board)
                if cards[0] in public_used or cards[1] in public_used:
                    raise ValueError("Selected hero cards already on the board")
                self._reclaim_hidden_cards(sess, cards, exclude_seat=sess.hero_seat)
                hero.hole_cards = (cards[0], cards[1])
                hero.manual_hole_cards = hero.hole_cards
            sess.awaiting_cards = None
            self._advance_turns(sess)
            self._touch(sess)
            return self.serialize_session(sess)

        if target in ("flop", "turn", "river"):
            needed = 3 if target == "flop" else 1
            expected_before = 0 if target == "flop" else (3 if target == "turn" else 4)
            if len(sess.board) != expected_before:
                raise ValueError(
                    f"Cannot deal {target}: board currently has {len(sess.board)} cards"
                )
            hero_c = sess.seats[sess.hero_seat].hole_cards
            public_used = set(sess.board) | (set(hero_c) if hero_c else set())
            if auto_deal:
                avail = [c for c in range(52) if c not in sess.used_cards()]
                new_cards = self.rng.sample(avail, needed)
            else:
                new_cards = _parse_card_list(payload.get("cards"))
                if len(new_cards) != needed or len(set(new_cards)) != needed:
                    raise ValueError(f"{target} requires {needed} distinct card(s)")
                if any(c in public_used for c in new_cards):
                    raise ValueError("One or more selected board cards are already in use")
                self._reclaim_hidden_cards(sess, new_cards)
            sess.board.extend(new_cards)
            sess.remaining_deck = [c for c in sess.remaining_deck if c not in new_cards]
            sess.awaiting_cards = None
            self._push_event(
                sess,
                "street",
                f"{target.upper()}: {' '.join(card_to_str(c) for c in new_cards)}",
            )
            self._begin_postflop_street_or_runout(sess)
            self._touch(sess)
            return self.serialize_session(sess)

        raise ValueError(f"Unexpected card target: {target!r}")

    def apply_action(
        self,
        session_id: str,
        action: str,
        amount: float = 0.0,
        advisor_enabled: bool | None = None,
        decision_time_ms: float | None = None,
        expected_seat: int | None = None,
    ) -> dict[str, Any]:
        """Apply an action for the currently acting human/manual seat (with optional bot sync guard & timing)."""
        sess = self._require(session_id)
        if advisor_enabled is not None:
            sess.advisor_enabled = advisor_enabled
        if sess.finished or sess.awaiting_cards is not None or sess.actor is None:
            return self.serialize_session(sess)
        if expected_seat is not None and sess.actor != int(expected_seat):
            raise ValueError(
                f"Seat mismatch: expected actor seat {expected_seat}, but current actor is seat {sess.actor}"
            )

        # Save snapshot for Undo (exclude nested undo_stack!)
        snap = self._make_undo_snapshot(sess)
        sess.undo_stack.append(snap)
        if len(sess.undo_stack) > 40:
            sess.undo_stack.pop(0)

        decision_ms = (
            max(0.0, float(decision_time_ms))
            if decision_time_ms is not None
            else (time.perf_counter() - sess.turn_started_ts) * 1000.0
        )
        act_type = ActionType(action.lower())
        self._execute_action(sess, sess.actor, act_type, float(amount), decision_ms)
        self._advance_turns(sess)
        self._touch(sess)
        return self.serialize_session(sess)

    def undo(self, session_id: str) -> dict[str, Any]:
        """Revert the table back to before the last manual/human action."""
        sess = self._require(session_id)
        if not sess.undo_stack:
            return self.serialize_session(sess)
        snap = sess.undo_stack.pop()
        self._restore_undo_snapshot(sess, snap)
        self._refresh_advisor(sess)
        self._touch(sess)
        return self.serialize_session(sess)

    def resolve_showdown(self, session_id: str, payload: dict[str, Any]) -> dict[str, Any]:
        """Reveal manual opponent cards at showdown (or auto-deal hidden cards) and settle pots."""
        sess = self._require(session_id)
        if sess.finished:
            return self.serialize_session(sess)

        seat_cards = payload.get("seat_cards") or {}
        auto_fill = bool(payload.get("auto_fill", False))
        manual_winner = payload.get("winner_seat")

        used = sess.used_cards()
        for seat_str, card_val in seat_cards.items():
            idx = int(seat_str)
            if not (0 <= idx < len(sess.seats)):
                continue
            hc = _parse_card_list(card_val)
            if len(hc) == 2 and hc[0] != hc[1]:
                cur = sess.seats[idx].hole_cards
                other_used = used - (set(cur) if cur else set())
                if hc[0] in other_used or hc[1] in other_used:
                    raise ValueError(f"Duplicate showdown cards for seat {idx}")
                sess.seats[idx].hole_cards = (hc[0], hc[1])
                used.update(hc)

        if manual_winner is not None:
            self._finish_hand(sess, forced_winner_seat=int(manual_winner))
            return self.serialize_session(sess)

        # Ensure full 5-card board
        if len(sess.board) < 5:
            avail = [c for c in range(52) if c not in used]
            draw = self.rng.sample(avail, 5 - len(sess.board))
            sess.board.extend(draw)
            used.update(draw)

        # Fill any still-hidden active opponent cards if auto_fill requested
        missing = [s for s in sess.seats if s.in_hand and s.hole_cards is None]
        if missing:
            if not auto_fill:
                raise ValueError(
                    f"Missing hole cards for active seat(s): {[s.seat for s in missing]}. "
                    "Reveal cards or set auto_fill=true."
                )
            avail = [c for c in range(52) if c not in used]
            for s in missing:
                pair = self.rng.sample(avail, 2)
                s.hole_cards = (pair[0], pair[1])
                avail = [c for c in avail if c not in pair]
                used.update(pair)

        sess.awaiting_cards = None
        self._finish_hand(sess)
        self._touch(sess)
        return self.serialize_session(sess)

    def _require(self, session_id: str) -> CustomTableSession:
        if session_id not in self.sessions:
            raise KeyError(f"Unknown custom table session_id: {session_id}")
        return self.sessions[session_id]

    def _make_undo_snapshot(self, sess: CustomTableSession) -> dict[str, Any]:
        return {
            "seats": copy.deepcopy(sess.seats),
            "street_idx": sess.street_idx,
            "board": list(sess.board),
            "remaining_deck": list(sess.remaining_deck),
            "actor": sess.actor,
            "acted_this_street": set(sess.acted_this_street),
            "last_raise_delta": sess.last_raise_delta,
            "actions": list(sess.actions),
            "action_logs": copy.deepcopy(sess.action_logs),
            "awaiting_cards": sess.awaiting_cards,
            "finished": sess.finished,
            "winner_summary": sess.winner_summary,
            "rake_bb": sess.rake_bb,
            "side_pots_summary": copy.deepcopy(sess.side_pots_summary),
            "last_ai_telemetry": copy.deepcopy(sess.last_ai_telemetry),
        }

    def _restore_undo_snapshot(self, sess: CustomTableSession, snap: dict[str, Any]) -> None:
        sess.seats = snap["seats"]
        sess.street_idx = snap["street_idx"]
        sess.board = snap["board"]
        sess.remaining_deck = snap["remaining_deck"]
        sess.actor = snap["actor"]
        sess.acted_this_street = snap["acted_this_street"]
        sess.last_raise_delta = snap["last_raise_delta"]
        sess.actions = snap["actions"]
        sess.action_logs = snap["action_logs"]
        sess.awaiting_cards = snap["awaiting_cards"]
        sess.finished = snap["finished"]
        sess.winner_summary = snap["winner_summary"]
        sess.rake_bb = snap["rake_bb"]
        sess.side_pots_summary = snap["side_pots_summary"]
        sess.last_ai_telemetry = snap["last_ai_telemetry"]
        sess.turn_started_ts = time.perf_counter()

    def _start_hand(
        self,
        sess: CustomTableSession,
        rotate_button: bool = True,
        initial_pot_bb: float | None = None,
    ) -> None:
        # 1. Apply any queued table rules (blinds/ante/straddle/rake) seamlessly between hands
        if sess.pending_rules:
            applied_keys = list(sess.pending_rules.keys())
            for k, v in sess.pending_rules.items():
                setattr(sess, k, v)
            sess.pending_rules.clear()
            self._sync_db_table(sess)
            self._push_event(
                sess,
                "table_rule",
                f"Nuevas reglas activas ({', '.join(applied_keys)}): SB/BB {sess.small_blind:g}/{sess.big_blind:g} · Ante {sess.ante:g} · Rake {sess.rake_pct * 100:.1f}%",
            )

        # 2. Apply queued departures (leave_after_hand) cleanly while keeping >= 2 seats
        button_was_removed = False
        for idx in range(len(sess.seats) - 1, -1, -1):
            if sess.seats[idx].leave_after_hand:
                if len(sess.seats) > 2:
                    if idx == sess.button_seat:
                        button_was_removed = True
                    removed_pid = self._remove_seat_now(sess, idx)
                    self._push_event(sess, "seat_leave", f"{removed_pid} dejó la mesa")
                else:
                    sess.seats[idx].leave_after_hand = False

        # 3. Apply queued seat replacements (pending_replacement)
        for s in sess.seats:
            if s.pending_replacement is not None:
                rep = s.pending_replacement
                old_pid = s.player_id
                s.player_id = str(rep["player_id"])
                s.controller = str(rep["controller"])
                if rep.get("stack_bb") is not None:
                    new_bb = max(1.0, float(rep["stack_bb"]))
                    s.initial_stack_bb = new_bb
                    s.stack = round(new_bb * sess.big_blind, 4)
                s.total_net_bb = 0.0
                s.net_bb_last_hand = 0.0
                s.sitting_out = False
                s.waiting_for_next_hand = False
                s.hands_sat_out = 0
                s.pending_rebuy_bb = 0.0
                s.pending_set_stack_bb = None
                s.pending_replacement = None
                self._push_event(
                    sess,
                    "seat_swap",
                    f"Asiento #{s.seat + 1}: {old_pid} → {s.player_id} ({s.stack / sess.big_blind:.1f} bb)",
                    seat=s.seat,
                )

        # 4. Apply queued stack adjustments (pending_set_stack_bb / pending_rebuy_bb)
        for s in sess.seats:
            if s.pending_set_stack_bb is not None:
                old_bb = s.stack / sess.big_blind
                target_bb = max(1.0, float(s.pending_set_stack_bb))
                s.initial_stack_bb = target_bb
                s.stack = round(target_bb * sess.big_blind, 4)
                s.pending_set_stack_bb = None
                s.pending_rebuy_bb = 0.0
                self._push_event(
                    sess,
                    "rebuy",
                    f"{s.player_id} fija stack ({old_bb:.1f} → {target_bb:.1f} bb)",
                    seat=s.seat,
                    delta_bb=round(target_bb - old_bb, 2),
                )
            elif abs(s.pending_rebuy_bb) > 1e-9:
                old_bb = s.stack / sess.big_blind
                delta = float(s.pending_rebuy_bb)
                s.stack = round(max(sess.big_blind, s.stack + delta * sess.big_blind), 4)
                s.pending_rebuy_bb = 0.0
                self._push_event(
                    sess,
                    "rebuy",
                    f"{s.player_id} recarga ({old_bb:.1f} → {s.stack / sess.big_blind:.1f} bb)",
                    seat=s.seat,
                    delta_bb=round(s.stack / sess.big_blind - old_bb, 2),
                )

        # 5. Mid-hand joiners enter the new hand cleanly
        for s in sess.seats:
            s.waiting_for_next_hand = False

        # 6. Run organic online room ecosystem churn between hands (if enabled)
        if sess.dynamic_ecosystem and sess.hand_number >= 1:
            self._run_ecosystem_between_hands(sess)

        # 7. Determine active (non-sitting-out) seats
        active_seats = [s.seat for s in sess.seats if not s.sitting_out]
        for s in sess.seats:
            if s.sitting_out:
                s.hands_sat_out += 1
            else:
                s.hands_sat_out = 0

        if len(active_seats) < 2:
            sess.active_hand_seats = []
            sess.finished = True
            sess.actor = None
            sess.awaiting_cards = None
            sess.last_advisor_decision = None
            sess.winner_summary = (
                "Mesa en pausa: se requieren al menos 2 jugadores activos (quita Sit-Out o agrega jugadores)"
            )
            if not sess.event_feed or sess.event_feed[-1].get("kind") != "table_pause":
                self._push_event(sess, "table_pause", sess.winner_summary)
                self._touch(sess)
            return

        sess.hand_number += 1
        sess.active_hand_seats = list(active_seats)
        m = len(active_seats)

        # Rotate button strictly among active_seats
        if sess.button_seat not in active_seats:
            after = [idx for idx in active_seats if idx >= sess.button_seat]
            sess.button_seat = after[0] if after else active_seats[0]
        elif rotate_button and sess.hand_number > 1 and not button_was_removed:
            btn_pos = active_seats.index(sess.button_seat)
            sess.button_seat = active_seats[(btn_pos + 1) % m]

        sess.actions = []
        sess.action_logs = []
        sess.undo_stack = []
        sess.finished = False
        sess.winner_summary = ""
        sess.rake_bb = 0.0
        sess.side_pots_summary = []
        sess.last_advisor_decision = None
        sess.last_ai_telemetry = {}
        sess.awaiting_cards = None
        sess.last_acted_seat = None
        sess.last_stack_deltas = {}
        sess.dead_pot_bonus = (
            max(0.0, initial_pot_bb * sess.big_blind) if initial_pot_bb is not None else 0.0
        )

        # Reset seat state & realistic auto-rebuy for busted / short bot stacks
        active_set = set(active_seats)
        for s in sess.seats:
            s.committed_street = 0.0
            s.committed_total = 0.0
            s.all_in = False
            s.net_bb_last_hand = 0.0
            if s.seat not in active_set:
                s.in_hand = False
                s.hole_cards = None
                s.last_action_label = "Sit-Out"
                continue

            needs_top_up = sess.auto_top_up or s.stack < sess.big_blind or (
                s.controller not in ("human", "manual") and s.stack < 25.0 * sess.big_blind
            )
            if needs_top_up and s.stack < s.initial_stack_bb * sess.big_blind - 1e-6:
                old_bb = s.stack / sess.big_blind
                s.stack = s.initial_stack_bb * sess.big_blind
                if sess.hand_number > 1:
                    self._push_event(
                        sess,
                        "rebuy",
                        f"{s.player_id} recarga stack ({old_bb:.1f} → {s.initial_stack_bb:.1f} bb)",
                        seat=s.seat,
                        delta_bb=s.initial_stack_bb - old_bb,
                    )
            s.in_hand = True
            s.hole_cards = s.manual_hole_cards
            s.last_action_label = ""

        # Prepare deck excluding any preset board / manual seat cards
        used = set(sess.preset_board)
        for s in sess.seats:
            if s.in_hand and s.hole_cards:
                used.update(s.hole_cards)
        deck = [c for c in range(52) if c not in used]
        self.rng.shuffle(deck)

        # Deal hole cards ONLY to active seats in the hand
        if sess.deck_mode == "auto":
            for s in sess.seats:
                if s.in_hand and s.hole_cards is None:
                    s.hole_cards = (deck.pop(), deck.pop())
        else:
            for s in sess.seats:
                if s.in_hand and s.hole_cards is None and s.controller not in ("human", "manual"):
                    s.hole_cards = (deck.pop(), deck.pop())

        sess.remaining_deck = deck

        # Mid-hand custom setup (if initial_board has 3/4/5 cards) vs standard Preflop start
        if len(sess.preset_board) in (3, 4, 5):
            sess.board = list(sess.preset_board)
            sess.street_idx = {3: 1, 4: 2, 5: 3}[len(sess.preset_board)]
            if initial_pot_bb is None:
                sess.dead_pot_bonus = 6.0 * sess.big_blind
            sess.acted_this_street = set()
            sess.last_raise_delta = sess.big_blind
            sess.actor = self._first_postflop_actor(sess)
        else:
            sess.board = []
            sess.street_idx = 0
            # Post Antes (only active seats!)
            if sess.ante > 0.0:
                for idx in active_seats:
                    s = sess.seats[idx]
                    paid = min(s.stack, sess.ante)
                    s.stack -= paid
                    s.committed_total += paid
                    if s.stack <= 1e-9:
                        s.stack = 0.0
                        s.all_in = True

            # Post Blinds strictly across active_seats (HU: BTN=SB, other=BB; 3+: BTN+1=SB, BTN+2=BB)
            btn_pos = active_seats.index(sess.button_seat)
            sb_seat = active_seats[btn_pos] if m == 2 else active_seats[(btn_pos + 1) % m]
            bb_seat = active_seats[(btn_pos + 1) % 2] if m == 2 else active_seats[(btn_pos + 2) % m]
            self._post_blind(sess.seats[sb_seat], sess.small_blind, "SB")
            self._post_blind(sess.seats[bb_seat], sess.big_blind, "BB")

            last_forced = bb_seat
            if sess.straddle and m >= 4:
                str_seat = active_seats[(btn_pos + 3) % m]
                self._post_blind(sess.seats[str_seat], 2.0 * sess.big_blind, "STR")
                last_forced = str_seat

            sess.acted_this_street = set()
            sess.last_raise_delta = sess.big_blind
            sess.actor = self._next_able_seat(sess, last_forced)

        self._push_event(
            sess,
            "hand_start",
            f"Mano #{sess.hand_number} ({m} activos) · BTN: {sess.seats[sess.button_seat].player_id}",
            seat=sess.button_seat,
        )
        self._touch(sess)

        # In manual deck mode, prompt for Hero's hole cards ONLY if Hero is active in this hand
        if (
            sess.deck_mode == "manual"
            and sess.seats[sess.hero_seat].in_hand
            and sess.seats[sess.hero_seat].hole_cards is None
        ):
            sess.awaiting_cards = "hero_cards"
            return

        if sess.actor is None and not sess.finished:
            self._begin_postflop_street_or_runout(sess)
            return

        self._advance_turns(sess)

    @staticmethod
    def _post_blind(seat: CustomSeatRuntime, amount: float, label: str) -> None:
        paid = min(seat.stack, amount)
        seat.stack -= paid
        seat.committed_street += paid
        seat.committed_total += paid
        seat.last_action_label = f"{label} {paid:.2g}"
        if seat.stack <= 1e-9:
            seat.stack = 0.0
            seat.all_in = True

    @staticmethod
    def _next_able_seat(sess: CustomTableSession, from_seat: int) -> int | None:
        n = len(sess.seats)
        for step in range(1, n + 1):
            idx = (from_seat + step) % n
            s = sess.seats[idx]
            if s.in_hand and not s.all_in:
                return idx
        return None

    @staticmethod
    def _first_postflop_actor(sess: CustomTableSession) -> int | None:
        n = len(sess.seats)
        # Postflop order starts left of BTN (in HU, that's BB = (btn+1)%2!)
        return CustomTableManager._next_able_seat(sess, sess.button_seat)

    def _build_state_for_seat(self, sess: CustomTableSession, seat_idx: int) -> GameState:
        s = sess.seats[seat_idx]
        cur_bet = sess.current_bet()
        to_call = max(0.0, cur_bet - s.committed_street)
        max_commit_street = s.committed_street + s.stack
        other_able = any(o.in_hand and not o.all_in and o.seat != seat_idx for o in sess.seats)

        legal: list[LegalAction] = []
        if to_call > 1e-9:
            legal.append(LegalAction(ActionType.FOLD, 0.0, 0.0))
            call_target = s.committed_street + min(to_call, s.stack)
            legal.append(LegalAction(ActionType.CALL, call_target, call_target))
            if s.stack > to_call + 1e-9 and other_able:
                min_raise = min(max_commit_street, cur_bet + max(sess.big_blind, sess.last_raise_delta))
                legal.append(LegalAction(ActionType.RAISE, min_raise, max_commit_street))
        else:
            legal.append(LegalAction(ActionType.CHECK, 0.0, 0.0))
            if s.stack > 1e-9 and other_able:
                min_bet = min(max_commit_street, sess.big_blind)
                legal.append(LegalAction(ActionType.BET, min_bet, max_commit_street))

        hole = s.hole_cards
        hole_strs = (card_to_str(hole[0]), card_to_str(hole[1])) if hole else ("As", "Kd")
        seat_states = tuple(
            SeatState(
                seat=st.seat,
                player_id=st.player_id,
                stack=round(st.stack, 4),
                committed_street=round(st.committed_street, 4),
                committed_total=round(st.committed_total, 4),
                in_hand=st.in_hand,
                all_in=st.all_in,
            )
            for st in sess.seats
        )
        return GameState(
            hand_id=f"{sess.session_id}_h{sess.hand_number}",
            game_type=sess.game_type,
            street=sess.street,
            hero_seat=seat_idx,
            button_seat=sess.button_seat,
            hole_cards=hole_strs,
            board=tuple(card_to_str(c) for c in sess.board),
            seats=seat_states,
            actions=tuple(sess.actions),
            legal_actions=tuple(legal),
            small_blind=sess.small_blind,
            big_blind=sess.big_blind,
            ante=sess.ante,
            rake_pct=sess.rake_pct,
            rake_cap=sess.rake_cap_bb * sess.big_blind,
            dead_money=round(sess.dead_pot_bonus, 6),
        )

    def _execute_action(
        self,
        sess: CustomTableSession,
        seat_idx: int,
        act: ActionType,
        amount: float,
        decision_ms: float,
    ) -> None:
        s = sess.seats[seat_idx]
        stack_before = s.stack
        state_before = self._build_state_for_seat(sess, seat_idx)
        node_key = classify_node_key(state_before)
        pot_before = max(sess.big_blind, sess.pot_total())
        eff_spr = state_before.effective_stack / pot_before

        cur_bet = sess.current_bet()
        to_call = max(0.0, cur_bet - s.committed_street)
        max_commit_street = s.committed_street + s.stack
        bet_frac = 0.0

        if act == ActionType.FOLD:
            if to_call <= 1e-9:
                act = ActionType.CHECK
            else:
                s.in_hand = False
                s.last_action_label = "Fold"
                sess.last_acted_seat = seat_idx
                sess.last_stack_deltas = {}
                sess.actions.append(ActionEvent(sess.street, seat_idx, ActionType.FOLD, 0.0))
                sess.action_logs.append(
                    {
                        "player_id": s.player_id,
                        "street": sess.street.value,
                        "node_key": node_key,
                        "action": "fold",
                        "bet_frac_pot": 0.0,
                        "effective_spr": round(eff_spr, 3),
                        "decision_time_ms": round(decision_ms, 2),
                        "is_hero": seat_idx == sess.hero_seat,
                        "caused_fold": False,
                    }
                )
                self._push_event(
                    sess,
                    "action",
                    f"{s.player_id} ({sess.position_of(seat_idx)}): Fold",
                    seat=seat_idx,
                    delta_bb=0.0,
                )
                # Check if only 1 player remains -> mark last bettor as causing fold & settle!
                alive = [x for x in sess.seats if x.in_hand]
                if len(alive) == 1:
                    for prev in reversed(sess.action_logs[:-1]):
                        if prev["action"] in ("bet", "raise", "all_in"):
                            prev["caused_fold"] = True
                            break
                    self._finish_hand(sess)
                    return
                self._advance_after_single_action(sess, seat_idx)
                return

        if act == ActionType.CHECK:
            s.last_action_label = "Check"
            sess.actions.append(ActionEvent(sess.street, seat_idx, ActionType.CHECK, 0.0))
            sess.acted_this_street.add(seat_idx)
            logged_act = "check"
        elif act == ActionType.CALL:
            add = min(to_call, s.stack)
            s.stack -= add
            s.committed_street += add
            s.committed_total += add
            if s.stack <= 1e-9:
                s.stack = 0.0
                s.all_in = True
                s.last_action_label = f"All-In ({s.committed_street / sess.big_blind:.1f}bb)"
            else:
                s.last_action_label = f"Call {add / sess.big_blind:.1f}bb"
            sess.actions.append(ActionEvent(sess.street, seat_idx, ActionType.CALL, s.committed_street))
            sess.acted_this_street.add(seat_idx)
            logged_act = "call"
        else:
            # BET / RAISE / ALL_IN with legal minimum enforcement
            if act == ActionType.ALL_IN:
                target = max_commit_street
            elif to_call <= 1e-9:
                min_bet = min(max_commit_street, s.committed_street + sess.big_blind)
                target = max(min_bet, min(max_commit_street, amount))
            else:
                min_raise = min(max_commit_street, cur_bet + max(sess.big_blind, sess.last_raise_delta))
                target = max(min_raise, min(max_commit_street, amount))

            if to_call > 1e-9 and target <= cur_bet + 1e-9:
                add = min(to_call, s.stack)
                s.stack -= add
                s.committed_street += add
                s.committed_total += add
                if s.stack <= 1e-9:
                    s.stack = 0.0
                    s.all_in = True
                s.last_action_label = f"Call {add / sess.big_blind:.1f}bb"
                sess.actions.append(ActionEvent(sess.street, seat_idx, ActionType.CALL, s.committed_street))
                sess.acted_this_street.add(seat_idx)
                logged_act = "call"
            else:
                add = target - s.committed_street
                bet_frac = add / pot_before
                raise_inc = max(0.0, target - cur_bet)
                full_raise = to_call <= 1e-9 or raise_inc >= sess.last_raise_delta - 1e-9
                if full_raise and raise_inc > 0:
                    sess.last_raise_delta = max(sess.last_raise_delta, raise_inc)
                s.stack -= add
                s.committed_street = target
                s.committed_total += add
                if s.stack <= 1e-9:
                    s.stack = 0.0
                    s.all_in = True
                    ev_act = ActionType.ALL_IN
                    s.last_action_label = f"All-In {target / sess.big_blind:.1f}bb"
                else:
                    ev_act = ActionType.BET if to_call <= 1e-9 else ActionType.RAISE
                    verb = "Bet" if ev_act == ActionType.BET else "Raise"
                    s.last_action_label = f"{verb} {target / sess.big_blind:.1f}bb"
                sess.actions.append(ActionEvent(sess.street, seat_idx, ev_act, s.committed_street))
                if full_raise:
                    sess.acted_this_street = {seat_idx}
                else:
                    sess.acted_this_street.add(seat_idx)
                logged_act = ev_act.value

        sess.action_logs.append(
            {
                "player_id": s.player_id,
                "street": sess.street.value,
                "node_key": node_key,
                "action": logged_act,
                "bet_frac_pot": round(bet_frac, 4),
                "effective_spr": round(eff_spr, 3),
                "decision_time_ms": round(decision_ms, 2),
                "is_hero": seat_idx == sess.hero_seat,
                "caused_fold": False,
            }
        )
        delta_bb = (s.stack - stack_before) / sess.big_blind
        sess.last_acted_seat = seat_idx
        sess.last_stack_deltas = {seat_idx: round(delta_bb, 2)} if abs(delta_bb) > 1e-6 else {}
        self._push_event(
            sess,
            "action",
            f"{s.player_id} ({sess.position_of(seat_idx)}): {s.last_action_label} · Stack {s.stack / sess.big_blind:.1f}bb",
            seat=seat_idx,
            delta_bb=delta_bb,
        )
        self._advance_after_single_action(sess, seat_idx)

    def _betting_round_complete(self, sess: CustomTableSession) -> bool:
        alive = [s for s in sess.seats if s.in_hand]
        if len(alive) <= 1:
            return True
        cur_bet = sess.current_bet()
        able = [s for s in alive if not s.all_in]
        if len(able) == 0:
            return True
        # If only 1 player is not all-in AND has matched the current bet, betting is closed
        if len(able) == 1 and abs(able[0].committed_street - cur_bet) < 1e-9:
            return True
        return all(
            (s.seat in sess.acted_this_street and abs(s.committed_street - cur_bet) < 1e-9)
            for s in able
        )

    def _advance_after_single_action(self, sess: CustomTableSession, last_seat: int) -> None:
        alive = [s for s in sess.seats if s.in_hand]
        if len(alive) <= 1:
            self._finish_hand(sess)
            return

        if not self._betting_round_complete(sess):
            sess.actor = self._next_able_seat(sess, last_seat)
            return

        # Street betting finished -> transition to next street or showdown!
        if sess.street_idx >= 3:
            self._enter_showdown_or_finish(sess)
            return

        sess.street_idx += 1
        for s in sess.seats:
            s.committed_street = 0.0
        sess.acted_this_street = set()
        sess.last_raise_delta = sess.big_blind

        expected_len = sess.street.expected_board_len
        if len(sess.board) < expected_len:
            if sess.deck_mode == "manual":
                # Use preset_board if user pre-filled it, otherwise pause & ask user for street cards!
                if len(sess.preset_board) >= expected_len:
                    sess.board = list(sess.preset_board[:expected_len])
                else:
                    sess.actor = None
                    sess.awaiting_cards = sess.street.value
                    sess.last_advisor_decision = None
                    return
            else:
                needed = expected_len - len(sess.board)
                if len(sess.preset_board) >= expected_len:
                    new_cards = list(sess.preset_board[len(sess.board) : expected_len])
                    sess.board = list(sess.preset_board[:expected_len])
                else:
                    new_cards = [sess.remaining_deck.pop() for _ in range(needed)]
                    sess.board.extend(new_cards)
                self._push_event(
                    sess,
                    "street",
                    f"{sess.street.value.upper()}: {' '.join(card_to_str(c) for c in new_cards)} · Bote {sess.pot_total() / sess.big_blind:.1f}bb",
                )

        self._begin_postflop_street_or_runout(sess)

    def _begin_postflop_street_or_runout(self, sess: CustomTableSession) -> None:
        able = [s for s in sess.seats if s.in_hand and not s.all_in]
        if len(able) <= 1:
            # All-in runout: deal remaining streets (asking user if manual mode)
            if sess.street_idx < 3:
                sess.street_idx += 1
                expected_len = sess.street.expected_board_len
                if len(sess.board) < expected_len:
                    if sess.deck_mode == "manual" and len(sess.preset_board) < expected_len:
                        sess.actor = None
                        sess.awaiting_cards = sess.street.value
                        sess.last_advisor_decision = None
                        return
                    if len(sess.preset_board) >= expected_len:
                        sess.board = list(sess.preset_board[:expected_len])
                    else:
                        while len(sess.board) < expected_len:
                            sess.board.append(sess.remaining_deck.pop())
                self._begin_postflop_street_or_runout(sess)
                return
            self._enter_showdown_or_finish(sess)
            return

        sess.actor = self._first_postflop_actor(sess)
        self._advance_turns(sess)

    def _enter_showdown_or_finish(self, sess: CustomTableSession) -> None:
        alive = [s for s in sess.seats if s.in_hand]
        missing = [s for s in alive if s.hole_cards is None]
        if len(alive) >= 2 and missing and sess.deck_mode == "manual":
            sess.actor = None
            sess.awaiting_cards = "showdown"
            sess.last_advisor_decision = None
            return
        self._finish_hand(sess)

    def _advance_turns(self, sess: CustomTableSession) -> None:
        if sess.step_mode:
            # Step-by-step live pace: do NOT fast-forward bot opponents invisibly;
            # pause on the current actor so the live simulator steps 1 action at a time!
            if not sess.finished and sess.awaiting_cards is None and sess.actor is not None:
                cur_seat = sess.seats[sess.actor]
                if cur_seat.controller in ("human", "manual"):
                    sess.turn_started_ts = time.perf_counter()
                    self._refresh_advisor(sess)
            return

        guard = 0
        while not sess.finished and sess.awaiting_cards is None and sess.actor is not None and guard < 40:
            guard += 1
            cur_seat = sess.seats[sess.actor]
            if cur_seat.controller in ("human", "manual"):
                sess.turn_started_ts = time.perf_counter()
                self._refresh_advisor(sess)
                return

            state = self._build_state_for_seat(sess, cur_seat.seat)
            if cur_seat.controller == "ai_rta":
                dec: DecisionResponse = self.ai_router.decide(state)
            else:
                bot = self._get_bot(cur_seat.controller, cur_seat.seat)
                dec = bot.act(state)
            sess.last_ai_telemetry[cur_seat.seat] = dec.to_dict()
            self._execute_action(
                sess, cur_seat.seat, dec.recommended_action, dec.amount, dec.latency_ms
            )

    def _refresh_advisor(self, sess: CustomTableSession) -> None:
        if sess.finished or sess.awaiting_cards is not None or sess.actor is None:
            sess.last_advisor_decision = None
            return
        if not sess.advisor_enabled:
            sess.last_advisor_decision = None
            return
        cur = sess.seats[sess.actor]
        # Strict fog-of-war: live RTA advice is ONLY computed for Hero's own cards!
        if cur.seat == sess.hero_seat and cur.hole_cards is not None:
            st = self._build_state_for_seat(sess, cur.seat)
            adv = self.advisor_router.decide(st)
            sess.last_advisor_decision = adv.to_dict()
        else:
            sess.last_advisor_decision = None

    def _finish_hand(
        self,
        sess: CustomTableSession,
        forced_winner_seat: int | None = None,
    ) -> None:
        sess.finished = True
        sess.actor = None
        sess.awaiting_cards = None
        sess.last_advisor_decision = None

        alive = [s for s in sess.seats if s.in_hand]
        payouts = {s.seat: 0.0 for s in sess.seats}
        side_pots_summary: list[dict[str, Any]] = []
        won_sd_players: list[str] = []

        if len(alive) == 1:
            winner = alive[0]
            # Exact called-pot rake calculation (never rake uncalled bet!)
            commits = sorted((s.committed_total for s in sess.seats), reverse=True)
            second_highest = commits[1] if len(commits) >= 2 else 0.0
            uncalled = max(0.0, winner.committed_total - second_highest)
            pot_total = sess.pot_total()
            called_pot = max(0.0, pot_total - uncalled)
            rake = 0.0
            if sess.rake_pct > 0.0 and (sess.street_idx > 0 or not sess.no_flop_no_drop):
                cap = sess.rake_cap_bb * sess.big_blind if sess.rake_cap_bb > 0 else called_pot
                rake = min(called_pot * sess.rake_pct, cap)
            sess.rake_bb = rake / sess.big_blind
            payouts[winner.seat] = pot_total - rake
            sess.winner_summary = (
                f"{winner.player_id} ({sess.position_of(winner.seat)}) gana por fold "
                f"(+{(pot_total - rake) / sess.big_blind:.2f} bb)"
            )
            went_sd = False
        else:
            went_sd = True
            # Exact multi-way side-pot layering built over LIVE players' commitment levels
            # so dead money from a folded player who contributed more than any live player is NEVER dropped.
            live_levels = sorted({s.committed_total for s in alive if s.committed_total > 1e-9})
            contested_slices: list[tuple[float, list[CustomSeatRuntime]]] = []
            prev = 0.0
            for lvl in live_levels:
                slice_amt = sum(max(0.0, min(s.committed_total, lvl) - prev) for s in sess.seats)
                eligible = [s for s in alive if s.committed_total >= lvl - 1e-9]
                if len(eligible) == 1:
                    # Uncalled bet -> returned directly with 0 rake
                    payouts[eligible[0].seat] += slice_amt
                elif len(eligible) >= 2 and slice_amt > 1e-9:
                    contested_slices.append((slice_amt, eligible))
                prev = lvl

            # Folded dead-money excess above max live commitment + custom dead_pot_bonus goes to Main Pot
            max_live = live_levels[-1] if live_levels else 0.0
            folded_excess = sum(
                max(0.0, s.committed_total - max_live) for s in sess.seats if not s.in_hand
            )
            extra_dead = sess.dead_pot_bonus + folded_excess
            if extra_dead > 1e-9:
                if contested_slices:
                    amt0, elig0 = contested_slices[0]
                    contested_slices[0] = (amt0 + extra_dead, elig0)
                else:
                    contested_slices.append((extra_dead, alive))

            total_called_pot = sum(amt for amt, _ in contested_slices)
            rake = 0.0
            if sess.rake_pct > 0.0 and (sess.street_idx > 0 or not sess.no_flop_no_drop):
                cap = sess.rake_cap_bb * sess.big_blind if sess.rake_cap_bb > 0 else total_called_pot
                rake = min(total_called_pot * sess.rake_pct, cap)
            sess.rake_bb = rake / sess.big_blind

            scores: dict[int, int] = {}
            if len(sess.board) == 5:
                for s in alive:
                    if s.hole_cards is not None:
                        scores[s.seat] = evaluate_hand((*s.hole_cards, *sess.board))

            win_descriptions: list[str] = []
            for p_idx, (slice_amt, eligible) in enumerate(contested_slices):
                slice_rake = rake * (slice_amt / total_called_pot) if total_called_pot > 1e-9 else 0.0
                net_slice = slice_amt - slice_rake
                if forced_winner_seat is not None and any(s.seat == forced_winner_seat for s in eligible):
                    winners = [s for s in eligible if s.seat == forced_winner_seat]
                    hand_desc = "ganador manual"
                elif all(s.seat in scores for s in eligible):
                    best = max(scores[s.seat] for s in eligible)
                    winners = [s for s in eligible if scores[s.seat] == best]
                    hand_desc = hand_category_name(best)
                else:
                    winners = list(eligible)
                    hand_desc = "empate (cartas ocultas)"

                share = net_slice / len(winners)
                for w in winners:
                    payouts[w.seat] += share
                    if w.player_id not in won_sd_players:
                        won_sd_players.append(w.player_id)
                pot_name = "Main Pot" if p_idx == 0 else f"Side Pot #{p_idx}"
                w_names = ", ".join(w.player_id for w in winners)
                side_pots_summary.append(
                    {
                        "name": pot_name,
                        "amount_bb": round(net_slice / sess.big_blind, 2),
                        "winners": [w.player_id for w in winners],
                        "hand": hand_desc,
                    }
                )
                win_descriptions.append(
                    f"{pot_name} ({net_slice / sess.big_blind:.1f}bb): {w_names} ({hand_desc})"
                )
            sess.winner_summary = " | ".join(win_descriptions)
            sess.side_pots_summary = side_pots_summary

        # Clear undo stack once hand finishes so persisted SQLite state cannot diverge from memory
        sess.undo_stack = []

        # Apply payouts to stacks & compute per-seat net bb
        win_deltas: dict[int, float] = {}
        for s in sess.seats:
            s.stack = round(s.stack + payouts[s.seat], 4)
            net_bb = (payouts[s.seat] - s.committed_total) / sess.big_blind
            s.net_bb_last_hand = round(net_bb, 3)
            s.total_net_bb = round(s.total_net_bb + net_bb, 3)
            if payouts[s.seat] > 1e-6:
                win_deltas[s.seat] = round(payouts[s.seat] / sess.big_blind, 2)
        sess.last_stack_deltas = win_deltas
        self._push_event(sess, "hand_end", sess.winner_summary)
        self._touch(sess)

        # Persist full multi-player hand & showdowns to SQLite
        if self.db is not None:
            hero = sess.seats[sess.hero_seat]
            # Primary villain id for hand summary header (first non-hero active or seat != hero)
            non_hero = [s for s in sess.seats if s.seat != sess.hero_seat]
            villain_id = non_hero[0].player_id if non_hero else "Table"
            showdowns: list[dict[str, Any]] = []
            if went_sd and len(sess.board) >= 3:
                for s in alive:
                    if s.hole_cards is None:
                        continue
                    last_bet = 0.0
                    for a in reversed(sess.action_logs):
                        if a["player_id"] == s.player_id and a["action"] in ("bet", "raise", "all_in"):
                            last_bet = a["bet_frac_pot"]
                            break
                    showdowns.append(
                        {
                            "player_id": s.player_id,
                            "hole_cards": card_to_str(s.hole_cards[0]) + card_to_str(s.hole_cards[1]),
                            "strength_bucket": _strength_bucket(s.hole_cards, sess.board),
                            "final_bet_frac": last_bet,
                        }
                    )
            saw_flop = [s.player_id for s in sess.seats if sess.street_idx > 0 and (s.in_hand or any(a["player_id"] == s.player_id and a["street"] != "preflop" for a in sess.action_logs))]
            self.db.record_hand(
                hand_id=(
                    sess.external_hand_id
                    if sess.external_hand_id and sess.hand_number == 1
                    else f"{sess.session_id}_h{sess.hand_number}_{uuid.uuid4().hex[:6]}"
                ),
                table_id=sess.session_id,
                deal_id=sess.hand_number,
                board=[card_to_str(c) for c in sess.board],
                pot_bb=sess.pot_total() / sess.big_blind,
                rake_bb=sess.rake_bb,
                final_street=sess.street.value,
                went_to_showdown=went_sd,
                hero_id=hero.player_id,
                villain_id=villain_id,
                hero_net_bb=hero.net_bb_last_hand,
                all_in_ev_bb=hero.net_bb_last_hand,
                aivat_net_bb=hero.net_bb_last_hand,
                actions=sess.action_logs,
                showdowns=showdowns,
                saw_flop_players=saw_flop,
                won_showdown_players=won_sd_players,
            )

    def serialize_session(self, sess: CustomTableSession) -> dict[str, Any]:
        cur_bet = sess.current_bet()
        legal_actions: list[dict[str, Any]] = []
        to_call_bb = 0.0
        if not sess.finished and sess.awaiting_cards is None and sess.actor is not None:
            st = self._build_state_for_seat(sess, sess.actor)
            legal_actions = [la.to_dict() for la in st.legal_actions]
            to_call_bb = round(st.to_call / sess.big_blind, 2)

        # Strict realistic fog-of-war: NEVER reveal opponent hole cards during active play!
        # Only Hero sees their own cards; opponents flip ONLY at showdown (finished & >=2 in_hand).
        alive_count = sum(1 for x in sess.seats if x.in_hand)
        visible_used_cards: set[int] = set(sess.board)
        seat_dicts: list[dict[str, Any]] = []
        for s in sess.seats:
            reveal = (s.seat == sess.hero_seat) or (
                sess.finished and s.in_hand and alive_count >= 2
            )
            if s.hole_cards is not None and reveal:
                cards_out = [card_to_str(s.hole_cards[0]), card_to_str(s.hole_cards[1])]
                visible_used_cards.add(s.hole_cards[0])
                visible_used_cards.add(s.hole_cards[1])
            elif (
                (s.hole_cards is not None or s.in_hand)
                and not s.sitting_out
                and not s.waiting_for_next_hand
            ):
                cards_out = ["??", "??"]
            else:
                cards_out = None

            prof_brief: dict[str, Any] | None = None
            if self.opponent_modeler is not None:
                try:
                    p = self.opponent_modeler.get_profile(s.player_id)
                    prof_brief = {
                        "hands_played": p.hands_played,
                        "dominant_archetype": p.dominant_archetype,
                        "vpip": round(p.hud_stats.get("vpip", 0.0), 3),
                        "pfr": round(p.hud_stats.get("pfr", 0.0), 3),
                        "drift_alert": p.drift_alert,
                    }
                except Exception:
                    prof_brief = None

            seat_dicts.append(
                {
                    "seat": s.seat,
                    "player_id": s.player_id,
                    "controller": s.controller,
                    "position": sess.position_of(s.seat),
                    "is_button": s.seat == sess.button_seat,
                    "is_hero": s.seat == sess.hero_seat,
                    "is_actor": (not sess.finished and sess.actor == s.seat),
                    "just_acted": (sess.last_acted_seat == s.seat),
                    "last_stack_delta_bb": sess.last_stack_deltas.get(s.seat, 0.0),
                    "stack_bb": round(s.stack / sess.big_blind, 2),
                    "initial_stack_bb": round(s.initial_stack_bb, 2),
                    "committed_street_bb": round(s.committed_street / sess.big_blind, 2),
                    "committed_total_bb": round(s.committed_total / sess.big_blind, 2),
                    "in_hand": s.in_hand,
                    "all_in": s.all_in,
                    "sitting_out": s.sitting_out,
                    "waiting_for_next_hand": s.waiting_for_next_hand,
                    "leave_after_hand": s.leave_after_hand,
                    "pending_rebuy_bb": round(s.pending_rebuy_bb, 2),
                    "pending_set_stack_bb": (
                        None if s.pending_set_stack_bb is None else round(s.pending_set_stack_bb, 2)
                    ),
                    "pending_replacement": (
                        copy.deepcopy(s.pending_replacement) if s.pending_replacement else None
                    ),
                    "hands_sat_out": s.hands_sat_out,
                    "cards": cards_out,
                    "has_known_cards": bool(reveal and s.hole_cards is not None),
                    "net_bb_last_hand": round(s.net_bb_last_hand, 2),
                    "total_net_bb": round(s.total_net_bb, 2),
                    "last_action_label": s.last_action_label,
                    "profile": prof_brief,
                    "ai_telemetry": sess.last_ai_telemetry.get(s.seat),
                }
            )

        pending_bot_step = (
            not sess.finished
            and sess.awaiting_cards is None
            and sess.actor is not None
            and sess.seats[sess.actor].controller not in ("human", "manual")
        )
        active_seats_count = sum(1 for x in sess.seats if not x.sitting_out)
        dealt_count = len(sess.active_hand_seats) if sess.active_hand_seats else active_seats_count

        return {
            "session_id": sess.session_id,
            "name": sess.name,
            "game_type": sess.game_type,
            "num_seats": len(sess.seats),
            "active_seats": active_seats_count,
            "active_hand_seats": list(sess.active_hand_seats),
            "hand_number": sess.hand_number,
            "street": sess.street.value,
            "small_blind": sess.small_blind,
            "big_blind": sess.big_blind,
            "ante": sess.ante,
            "straddle": sess.straddle,
            "straddle_active": bool(sess.straddle and dealt_count >= 4),
            "rake_pct": sess.rake_pct,
            "rake_cap_bb": sess.rake_cap_bb,
            "deck_mode": sess.deck_mode,
            "step_mode": sess.step_mode,
            "dynamic_ecosystem": sess.dynamic_ecosystem,
            "pending_rules": copy.deepcopy(sess.pending_rules),
            "state_version": sess.state_version,
            "pending_bot_step": pending_bot_step,
            "hero_autopilot": sess.seats[sess.hero_seat].controller == "ai_rta",
            "advisor_enabled": sess.advisor_enabled,
            "auto_top_up": sess.auto_top_up,
            "button_seat": sess.button_seat,
            "hero_seat": sess.hero_seat,
            "actor_seat": sess.actor,
            "actor_player_id": sess.seats[sess.actor].player_id if sess.actor is not None else None,
            "actor_controller": sess.seats[sess.actor].controller if sess.actor is not None else None,
            "last_acted_seat": sess.last_acted_seat,
            "board": [card_to_str(c) for c in sess.board],
            "used_cards": sorted(card_to_str(c) for c in visible_used_cards),
            "pot_bb": round(sess.pot_total() / sess.big_blind, 2),
            "current_bet_bb": round(cur_bet / sess.big_blind, 2),
            "to_call_bb": to_call_bb,
            "rake_bb": round(sess.rake_bb, 3),
            "awaiting_cards": sess.awaiting_cards,
            "finished": sess.finished,
            "can_undo": len(sess.undo_stack) > 0,
            "winner_summary": sess.winner_summary,
            "side_pots": sess.side_pots_summary,
            "seats": seat_dicts,
            "legal_actions": legal_actions,
            "actions": [a.to_dict() for a in sess.actions],
            "event_feed": list(sess.event_feed),
            "advisor": sess.last_advisor_decision,
        }
