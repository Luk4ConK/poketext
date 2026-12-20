"""Strict API-native data contracts for game state and solver decisions."""

from __future__ import annotations

from dataclasses import dataclass, field
from enum import Enum
from typing import Any


class Street(str, Enum):
    PREFLOP = "preflop"
    FLOP = "flop"
    TURN = "turn"
    RIVER = "river"

    @property
    def expected_board_len(self) -> int:
        return {
            Street.PREFLOP: 0,
            Street.FLOP: 3,
            Street.TURN: 4,
            Street.RIVER: 5,
        }[self]


class ActionType(str, Enum):
    FOLD = "fold"
    CHECK = "check"
    CALL = "call"
    BET = "bet"
    RAISE = "raise"
    ALL_IN = "all_in"


@dataclass(frozen=True)
class ActionEvent:
    street: Street
    seat: int
    action: ActionType
    amount: float = 0.0  # Additional chips put in or raise-to amount depending on convention; normalized as total street commitment when bet/raise.

    def to_dict(self) -> dict[str, Any]:
        return {
            "street": self.street.value,
            "seat": self.seat,
            "action": self.action.value,
            "amount": self.amount,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> ActionEvent:
        return cls(
            street=Street(data["street"]),
            seat=int(data["seat"]),
            action=ActionType(data["action"]),
            amount=float(data.get("amount", 0.0)),
        )


@dataclass(frozen=True)
class LegalAction:
    action: ActionType
    min_amount: float = 0.0
    max_amount: float = 0.0

    def to_dict(self) -> dict[str, Any]:
        return {
            "action": self.action.value,
            "min_amount": self.min_amount,
            "max_amount": self.max_amount,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> LegalAction:
        return cls(
            action=ActionType(data["action"]),
            min_amount=float(data.get("min_amount", 0.0)),
            max_amount=float(data.get("max_amount", data.get("min_amount", 0.0))),
        )


@dataclass(frozen=True)
class SeatState:
    seat: int
    player_id: str
    stack: float
    committed_street: float = 0.0
    committed_total: float = 0.0
    in_hand: bool = True
    all_in: bool = False

    def to_dict(self) -> dict[str, Any]:
        return {
            "seat": self.seat,
            "player_id": self.player_id,
            "stack": self.stack,
            "committed_street": self.committed_street,
            "committed_total": self.committed_total,
            "in_hand": self.in_hand,
            "all_in": self.all_in,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> SeatState:
        return cls(
            seat=int(data["seat"]),
            player_id=str(data.get("player_id", f"seat_{data['seat']}")),
            stack=float(data["stack"]),
            committed_street=float(data.get("committed_street", 0.0)),
            committed_total=float(data.get("committed_total", data.get("committed_street", 0.0))),
            in_hand=bool(data.get("in_hand", True)),
            all_in=bool(data.get("all_in", False)),
        )


@dataclass(frozen=True)
class GameState:
    """Canonical structured game state sent by a consented private platform."""

    hand_id: str
    street: Street
    hero_seat: int
    button_seat: int
    hole_cards: tuple[str, str]
    board: tuple[str, ...]
    seats: tuple[SeatState, ...]
    actions: tuple[ActionEvent, ...] = ()
    legal_actions: tuple[LegalAction, ...] = ()
    small_blind: float = 0.5
    big_blind: float = 1.0
    ante: float = 0.0
    rake_pct: float = 0.0
    rake_cap: float = 0.0
    game_type: str = "nlhe_hu"
    time_budget_ms: int = 5000
    # Chips already in the pot that no current seat committed this hand (mid-hand spot setups,
    # dead money from players who left). Counted in ``pot`` but in no seat's commitment.
    dead_money: float = 0.0

    @property
    def pot(self) -> float:
        return round(self.dead_money + sum(s.committed_total for s in self.seats), 6)

    @property
    def hero(self) -> SeatState:
        for seat in self.seats:
            if seat.seat == self.hero_seat:
                return seat
        raise ValueError(f"hero_seat {self.hero_seat} not found in seats")

    @property
    def active_seats(self) -> tuple[SeatState, ...]:
        return tuple(s for s in self.seats if s.in_hand)

    @property
    def is_heads_up_postflop(self) -> bool:
        return len(self.active_seats) == 2

    @property
    def current_bet(self) -> float:
        return max((s.committed_street for s in self.seats), default=0.0)

    @property
    def to_call(self) -> float:
        return max(0.0, round(self.current_bet - self.hero.committed_street, 6))

    @property
    def effective_stack(self) -> float:
        hero_stack = self.hero.stack
        opp_stacks = [s.stack for s in self.active_seats if s.seat != self.hero_seat]
        if not opp_stacks:
            return hero_stack
        return min(hero_stack, max(opp_stacks))

    @property
    def effective_stack_bb(self) -> float:
        return self.effective_stack / self.big_blind if self.big_blind > 0 else 0.0

    @property
    def hero_is_in_position(self) -> bool:
        """True if hero acts last postflop among active players."""
        if len(self.seats) == 2:
            # In HU, button is SB and acts first preflop, last postflop.
            return self.hero_seat == self.button_seat
        ordered = self.postflop_order()
        return bool(ordered) and ordered[-1] == self.hero_seat

    def postflop_order(self) -> list[int]:
        """Return active seat IDs in postflop acting order (SB/left of BTN first, BTN last)."""
        seat_ids = sorted(s.seat for s in self.seats)
        if not seat_ids or self.button_seat not in seat_ids:
            return [s.seat for s in self.active_seats]
        idx = seat_ids.index(self.button_seat)
        rotated = seat_ids[idx + 1 :] + seat_ids[: idx + 1]
        active_set = {s.seat for s in self.active_seats}
        return [sid for sid in rotated if sid in active_set]

    def position_name(self, seat_id: int) -> str:
        """Standard table position label (HU: BTN/SB, BB; 6-max: UTG, HJ, CO, BTN, SB, BB)."""
        seat_ids = sorted(s.seat for s in self.seats)
        n = len(seat_ids)
        if seat_id not in seat_ids or self.button_seat not in seat_ids:
            return "UNK"
        btn_idx = seat_ids.index(self.button_seat)
        rel = (seat_ids.index(seat_id) - btn_idx) % n
        if n == 2:
            return "BTN" if rel == 0 else "BB"
        labels_by_n = {
            3: ["BTN", "SB", "BB"],
            4: ["BTN", "SB", "BB", "CO"],
            5: ["BTN", "SB", "BB", "HJ", "CO"],
            6: ["BTN", "SB", "BB", "UTG", "HJ", "CO"],
            7: ["BTN", "SB", "BB", "UTG", "LJ", "HJ", "CO"],
            8: ["BTN", "SB", "BB", "UTG", "UTG+1", "LJ", "HJ", "CO"],
            9: ["BTN", "SB", "BB", "UTG", "UTG+1", "MP", "LJ", "HJ", "CO"],
        }
        labels = labels_by_n.get(n)
        if labels:
            return labels[rel]
        if rel == 0:
            return "BTN"
        if rel == 1:
            return "SB"
        if rel == 2:
            return "BB"
        return f"EP{rel - 2}"

    def validate(self) -> None:
        if len(self.hole_cards) != 2:
            raise ValueError("hole_cards must have exactly 2 cards")
        if len(self.board) != self.street.expected_board_len:
            raise ValueError(
                f"Street {self.street.value} expects {self.street.expected_board_len} board cards, "
                f"got {len(self.board)}"
            )
        all_cards = list(self.hole_cards) + list(self.board)
        if len(set(all_cards)) != len(all_cards):
            raise ValueError(f"Duplicate cards detected: {all_cards}")
        if self.big_blind <= 0:
            raise ValueError("big_blind must be positive")
        _ = self.hero  # verifies hero_seat exists

    def to_dict(self) -> dict[str, Any]:
        return {
            "hand_id": self.hand_id,
            "game_type": self.game_type,
            "street": self.street.value,
            "hero_seat": self.hero_seat,
            "button_seat": self.button_seat,
            "hole_cards": list(self.hole_cards),
            "board": list(self.board),
            "seats": [s.to_dict() for s in self.seats],
            "actions": [a.to_dict() for a in self.actions],
            "legal_actions": [la.to_dict() for la in self.legal_actions],
            "small_blind": self.small_blind,
            "big_blind": self.big_blind,
            "ante": self.ante,
            "rake_pct": self.rake_pct,
            "rake_cap": self.rake_cap,
            "time_budget_ms": self.time_budget_ms,
            "dead_money": self.dead_money,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> GameState:
        hole = tuple(str(c) for c in data["hole_cards"])
        if len(hole) != 2:
            raise ValueError("hole_cards must contain exactly 2 cards")
        state = cls(
            hand_id=str(data.get("hand_id", "hand_0")),
            game_type=str(data.get("game_type", "nlhe_hu")),
            street=Street(data["street"]),
            hero_seat=int(data["hero_seat"]),
            button_seat=int(data["button_seat"]),
            hole_cards=(hole[0], hole[1]),
            board=tuple(str(c) for c in data.get("board", ())),
            seats=tuple(SeatState.from_dict(s) for s in data["seats"]),
            actions=tuple(ActionEvent.from_dict(a) for a in data.get("actions", ())),
            legal_actions=tuple(LegalAction.from_dict(la) for la in data.get("legal_actions", ())),
            small_blind=float(data.get("small_blind", 0.5)),
            big_blind=float(data.get("big_blind", 1.0)),
            ante=float(data.get("ante", 0.0)),
            rake_pct=float(data.get("rake_pct", 0.0)),
            rake_cap=float(data.get("rake_cap", 0.0)),
            time_budget_ms=int(data.get("time_budget_ms", 5000)),
            dead_money=max(0.0, float(data.get("dead_money", 0.0))),
        )
        state.validate()
        return state


@dataclass(frozen=True)
class DecisionResponse:
    """Structured real-time decision output returned over API."""

    hand_id: str
    recommended_action: ActionType
    amount: float
    strategy: dict[str, float]
    action_evs: dict[str, float]
    engine_tier: str
    exploitability_pct_pot: float | None = None
    iterations: int = 0
    latency_ms: float = 0.0
    metadata: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "hand_id": self.hand_id,
            "recommended_action": self.recommended_action.value,
            "amount": round(self.amount, 4),
            "strategy": {k: round(v, 6) for k, v in self.strategy.items()},
            "action_evs": {k: round(v, 6) for k, v in self.action_evs.items()},
            "engine_tier": self.engine_tier,
            "exploitability_pct_pot": (
                None
                if self.exploitability_pct_pot is None
                else round(self.exploitability_pct_pot, 6)
            ),
            "iterations": self.iterations,
            "latency_ms": round(self.latency_ms, 3),
            "metadata": self.metadata,
        }
