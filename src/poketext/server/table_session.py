"""Interactive Private HU Cash Table session manager for the Web MVP demo.

Allows a human tester to play live NLHE hands against the Poketext AI engine
(with optional live RTA Advisor mode showing exact mixed strategy, EVs,
exploitability, and RNR status for the human's own hand!), while persisting
every completed hand into SQLite so the Bayesian OpponentModeler learns live.
"""

from __future__ import annotations

import random
import time
import uuid
from dataclasses import dataclass, field
from typing import Any

from poketext.engine.cards import card_to_str, evaluate_hand, hand_category_name
from poketext.engine.router import HybridDecisionRouter, classify_node_key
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


def _strength_bucket(hole: tuple[int, int], board: tuple[int, ...]) -> str:
    if len(board) < 3:
        return "medium_value"
    score = evaluate_hand((*hole, *board))
    cat = score >> 20
    if cat >= 3:
        return "strong_nuts"
    if cat == 2:
        return "strong_nuts"
    if cat == 1:
        pair_rank = (score >> 16) & 0xF
        top_board_rank = max(c >> 2 for c in board)
        return "medium_value" if pair_rank >= top_board_rank else "bluff_catcher"
    return "air"


@dataclass
class InteractiveHandSession:
    """State machine for a single interactive HU cash-game hand."""

    session_id: str
    human_id: str
    ai_id: str
    hand_number: int
    human_is_btn: bool
    starting_stack_bb: float
    small_blind: float
    big_blind: float
    rake_pct: float
    rake_cap_bb: float
    advisor_enabled: bool
    btn_cards: tuple[int, int]
    bb_cards: tuple[int, int]
    full_board: tuple[int, int, int, int, int]
    street_idx: int = 0
    stacks: list[float] = field(default_factory=list)
    committed_total: list[float] = field(default_factory=list)
    committed_street: list[float] = field(default_factory=list)
    in_hand: list[bool] = field(default_factory=lambda: [True, True])
    all_in: list[bool] = field(default_factory=lambda: [False, False])
    acted_since_agg: list[bool] = field(default_factory=lambda: [False, False])
    actor: int = 1  # Seat 0 = BB, Seat 1 = BTN/SB
    last_raise_delta: float = 1.0
    actions: list[ActionEvent] = field(default_factory=list)
    action_logs: list[dict[str, Any]] = field(default_factory=list)
    finished: bool = False
    winner_summary: str = ""
    human_net_bb: float = 0.0
    rake_bb: float = 0.0
    last_ai_decision: dict[str, Any] | None = None
    last_advisor_decision: dict[str, Any] | None = None
    turn_started_ts: float = field(default_factory=time.perf_counter)

    @property
    def human_seat(self) -> int:
        return 1 if self.human_is_btn else 0

    @property
    def ai_seat(self) -> int:
        return 1 - self.human_seat

    @property
    def street(self) -> Street:
        return _STREETS[self.street_idx]

    @property
    def visible_board(self) -> tuple[int, ...]:
        return self.full_board[: self.street.expected_board_len]


class InteractiveTableManager:
    """Manages active interactive tables, drives AI turns, and persists completed hands."""

    def __init__(
        self,
        ai_router: HybridDecisionRouter,
        advisor_router: HybridDecisionRouter | None = None,
        db: Any | None = None,
        seed: int = 2026,
    ) -> None:
        self.ai_router = ai_router
        self.advisor_router = advisor_router or ai_router
        self.db = db
        self.rng = random.Random(seed)
        self.sessions: dict[str, InteractiveHandSession] = {}
        self._hand_counters: dict[str, int] = {}

    def start_hand(
        self,
        human_id: str = "Human_Pro",
        starting_stack_bb: float = 100.0,
        rake_pct: float = 0.05,
        rake_cap_bb: float = 3.0,
        advisor_enabled: bool = True,
        session_id: str | None = None,
    ) -> dict[str, Any]:
        sid = session_id or f"tbl_{uuid.uuid4().hex[:8]}"
        hand_num = self._hand_counters.get(sid, 0) + 1
        self._hand_counters[sid] = hand_num
        human_is_btn = (hand_num % 2) == 1

        cards = self.rng.sample(range(52), 9)
        bb = 1.0
        sb = 0.5
        stack_chips = starting_stack_bb * bb

        sess = InteractiveHandSession(
            session_id=sid,
            human_id=human_id,
            ai_id="Poketext_RTA",
            hand_number=hand_num,
            human_is_btn=human_is_btn,
            starting_stack_bb=starting_stack_bb,
            small_blind=sb,
            big_blind=bb,
            rake_pct=rake_pct,
            rake_cap_bb=rake_cap_bb,
            advisor_enabled=advisor_enabled,
            btn_cards=(cards[0], cards[1]),
            bb_cards=(cards[2], cards[3]),
            full_board=(cards[4], cards[5], cards[6], cards[7], cards[8]),
            stacks=[stack_chips - bb, stack_chips - sb],
            committed_total=[bb, sb],
            committed_street=[bb, sb],
            actor=1,
            last_raise_delta=bb,
        )
        self.sessions[sid] = sess
        if self.db is not None:
            self.db.upsert_table(
                table_id=sid,
                game_type="nlhe_hu",
                small_blind=sb,
                big_blind=bb,
                rake_pct=rake_pct,
                rake_cap_bb=rake_cap_bb,
            )

        self._advance_until_human_or_done(sess)
        return self.serialize_session(sess)

    def apply_human_action(
        self,
        session_id: str,
        action: str,
        amount: float = 0.0,
        advisor_enabled: bool | None = None,
    ) -> dict[str, Any]:
        if session_id not in self.sessions:
            raise KeyError(f"Unknown session_id: {session_id}")
        sess = self.sessions[session_id]
        if advisor_enabled is not None:
            sess.advisor_enabled = advisor_enabled
        if sess.finished:
            return self.serialize_session(sess)
        if sess.actor != sess.human_seat:
            self._advance_until_human_or_done(sess)
            return self.serialize_session(sess)

        decision_ms = (time.perf_counter() - sess.turn_started_ts) * 1000.0
        act_type = ActionType(action.lower())
        self._execute_action(sess, sess.human_seat, act_type, float(amount), decision_ms)
        self._advance_until_human_or_done(sess)
        return self.serialize_session(sess)

    def _build_state_for_seat(self, sess: InteractiveHandSession, seat: int) -> GameState:
        opp = 1 - seat
        to_call = max(0.0, sess.committed_street[opp] - sess.committed_street[seat])
        max_commit_street = sess.committed_street[seat] + sess.stacks[seat]
        legal: list[LegalAction] = []

        if to_call > 1e-9:
            legal.append(LegalAction(ActionType.FOLD, 0.0, 0.0))
            call_target = sess.committed_street[seat] + min(to_call, sess.stacks[seat])
            legal.append(LegalAction(ActionType.CALL, call_target, call_target))
            if sess.stacks[seat] > to_call + 1e-9 and not sess.all_in[opp]:
                min_raise = min(
                    max_commit_street,
                    sess.committed_street[opp] + max(sess.big_blind, sess.last_raise_delta),
                )
                legal.append(LegalAction(ActionType.RAISE, min_raise, max_commit_street))
        else:
            legal.append(LegalAction(ActionType.CHECK, 0.0, 0.0))
            if sess.stacks[seat] > 1e-9 and not sess.all_in[opp]:
                min_bet = min(max_commit_street, sess.big_blind)
                legal.append(LegalAction(ActionType.BET, min_bet, max_commit_street))

        hole_by_seat = [sess.bb_cards, sess.btn_cards]
        ids_by_seat = [
            sess.human_id if sess.human_seat == 0 else sess.ai_id,
            sess.human_id if sess.human_seat == 1 else sess.ai_id,
        ]
        seats = tuple(
            SeatState(
                seat=s,
                player_id=ids_by_seat[s],
                stack=round(sess.stacks[s], 4),
                committed_street=round(sess.committed_street[s], 4),
                committed_total=round(sess.committed_total[s], 4),
                in_hand=sess.in_hand[s],
                all_in=sess.all_in[s],
            )
            for s in (0, 1)
        )
        return GameState(
            hand_id=f"{sess.session_id}_h{sess.hand_number}",
            game_type="nlhe_hu",
            street=sess.street,
            hero_seat=seat,
            button_seat=1,
            hole_cards=(card_to_str(hole_by_seat[seat][0]), card_to_str(hole_by_seat[seat][1])),
            board=tuple(card_to_str(c) for c in sess.visible_board),
            seats=seats,
            actions=tuple(sess.actions),
            legal_actions=tuple(legal),
            small_blind=sess.small_blind,
            big_blind=sess.big_blind,
            rake_pct=sess.rake_pct,
            rake_cap=sess.rake_cap_bb * sess.big_blind,
        )

    def _execute_action(
        self,
        sess: InteractiveHandSession,
        seat: int,
        act: ActionType,
        amount: float,
        decision_ms: float,
    ) -> None:
        state_before = self._build_state_for_seat(sess, seat)
        node_key = classify_node_key(state_before)
        pot_before = max(sess.big_blind, state_before.pot)
        eff_spr = state_before.effective_stack / pot_before
        player_id = sess.human_id if seat == sess.human_seat else sess.ai_id

        opp = 1 - seat
        to_call = max(0.0, sess.committed_street[opp] - sess.committed_street[seat])
        max_commit_street = sess.committed_street[seat] + sess.stacks[seat]
        bet_frac = 0.0

        if act == ActionType.FOLD:
            if to_call <= 1e-9:
                act = ActionType.CHECK
            else:
                sess.in_hand[seat] = False
                sess.actions.append(ActionEvent(sess.street, seat, ActionType.FOLD, 0.0))
                sess.action_logs.append(
                    {
                        "player_id": player_id,
                        "street": sess.street.value,
                        "node_key": node_key,
                        "action": "fold",
                        "bet_frac_pot": 0.0,
                        "effective_spr": round(eff_spr, 3),
                        "decision_time_ms": round(decision_ms, 2),
                        "is_hero": seat == sess.ai_seat,
                        "caused_fold": False,
                    }
                )
                # Mark opponent's last aggressive bet as having caused a fold (censored showdown!)
                if sess.action_logs and len(sess.action_logs) >= 2:
                    prev = sess.action_logs[-2]
                    if prev["action"] in ("bet", "raise", "all_in"):
                        prev["caused_fold"] = True
                self._finish_hand(sess)
                return

        if act == ActionType.CHECK:
            sess.actions.append(ActionEvent(sess.street, seat, ActionType.CHECK, 0.0))
            sess.acted_since_agg[seat] = True
            logged_action = "check"
        elif act == ActionType.CALL:
            add = min(to_call, sess.stacks[seat])
            sess.stacks[seat] -= add
            sess.committed_street[seat] += add
            sess.committed_total[seat] += add
            if sess.stacks[seat] <= 1e-9:
                sess.stacks[seat] = 0.0
                sess.all_in[seat] = True
            sess.actions.append(ActionEvent(sess.street, seat, ActionType.CALL, sess.committed_street[seat]))
            sess.acted_since_agg[seat] = True
            logged_action = "call"
        else:
            # BET / RAISE / ALL_IN — enforce legal minimum bet/raise (unless all-in)
            if act == ActionType.ALL_IN:
                target = max_commit_street
            elif to_call <= 1e-9:
                min_bet_target = min(max_commit_street, sess.committed_street[seat] + sess.big_blind)
                target = max(min_bet_target, min(max_commit_street, amount))
            else:
                min_raise_target = min(
                    max_commit_street,
                    sess.committed_street[opp] + max(sess.big_blind, sess.last_raise_delta),
                )
                target = max(min_raise_target, min(max_commit_street, amount))

            if to_call > 1e-9 and target <= sess.committed_street[opp] + 1e-9:
                # Coerce to call (only when stack cannot exceed to_call)
                add = min(to_call, sess.stacks[seat])
                sess.stacks[seat] -= add
                sess.committed_street[seat] += add
                sess.committed_total[seat] += add
                if sess.stacks[seat] <= 1e-9:
                    sess.stacks[seat] = 0.0
                    sess.all_in[seat] = True
                sess.actions.append(ActionEvent(sess.street, seat, ActionType.CALL, sess.committed_street[seat]))
                sess.acted_since_agg[seat] = True
                logged_action = "call"
            else:
                add = target - sess.committed_street[seat]
                bet_frac = add / pot_before
                raise_inc = max(0.0, target - sess.committed_street[opp])
                full_raise = to_call <= 1e-9 or raise_inc >= sess.last_raise_delta - 1e-9
                if full_raise and raise_inc > 0:
                    sess.last_raise_delta = max(sess.last_raise_delta, raise_inc)
                sess.stacks[seat] -= add
                sess.committed_street[seat] = target
                sess.committed_total[seat] += add
                if sess.stacks[seat] <= 1e-9:
                    sess.stacks[seat] = 0.0
                    sess.all_in[seat] = True
                    ev_act = ActionType.ALL_IN
                else:
                    ev_act = ActionType.BET if to_call <= 1e-9 else ActionType.RAISE
                sess.actions.append(ActionEvent(sess.street, seat, ev_act, sess.committed_street[seat]))
                sess.acted_since_agg[seat] = True
                if full_raise or not sess.acted_since_agg[opp]:
                    sess.acted_since_agg[opp] = False
                logged_action = ev_act.value

        sess.action_logs.append(
            {
                "player_id": player_id,
                "street": sess.street.value,
                "node_key": node_key,
                "action": logged_action,
                "bet_frac_pot": round(bet_frac, 4),
                "effective_spr": round(eff_spr, 3),
                "decision_time_ms": round(decision_ms, 2),
                "is_hero": seat == sess.ai_seat,
                "caused_fold": False,
            }
        )

        # Check if street ends
        if sess.all_in[0] and sess.all_in[1]:
            sess.street_idx = 3
            self._finish_hand(sess)
            return
        if (
            sess.acted_since_agg[0]
            and sess.acted_since_agg[1]
            and abs(sess.committed_street[0] - sess.committed_street[1]) < 1e-9
        ):
            if sess.street_idx >= 3 or any(sess.all_in):
                sess.street_idx = 3
                self._finish_hand(sess)
                return
            sess.street_idx += 1
            sess.committed_street = [0.0, 0.0]
            sess.acted_since_agg = [False, False]
            sess.last_raise_delta = sess.big_blind
            sess.actor = 0  # OOP (BB) acts first postflop
        else:
            sess.actor = opp

    def _advance_until_human_or_done(self, sess: InteractiveHandSession) -> None:
        guard = 0
        while not sess.finished and sess.actor == sess.ai_seat and guard < 12:
            guard += 1
            ai_state = self._build_state_for_seat(sess, sess.ai_seat)
            dec: DecisionResponse = self.ai_router.decide(ai_state)
            sess.last_ai_decision = dec.to_dict()
            self._execute_action(
                sess, sess.ai_seat, dec.recommended_action, dec.amount, dec.latency_ms
            )

        if not sess.finished and sess.actor == sess.human_seat:
            sess.turn_started_ts = time.perf_counter()
            if sess.advisor_enabled:
                human_state = self._build_state_for_seat(sess, sess.human_seat)
                adv = self.advisor_router.decide(human_state)
                sess.last_advisor_decision = adv.to_dict()
            else:
                sess.last_advisor_decision = None

    def _finish_hand(self, sess: InteractiveHandSession) -> None:
        sess.finished = True
        sess.last_advisor_decision = None
        pot_total = sess.committed_total[0] + sess.committed_total[1]
        called_pot = 2.0 * min(sess.committed_total[0], sess.committed_total[1])
        rake = 0.0
        if sess.rake_pct > 0.0 and sess.street_idx > 0:
            cap = sess.rake_cap_bb * sess.big_blind if sess.rake_cap_bb > 0 else called_pot
            rake = min(called_pot * sess.rake_pct, cap)
        net_pot = pot_total - rake
        sess.rake_bb = rake / sess.big_blind

        went_sd = sess.in_hand[0] and sess.in_hand[1]
        hole_by_seat = [sess.bb_cards, sess.btn_cards]
        won_players: list[str] = []

        if not sess.in_hand[0]:
            payouts = [0.0, net_pot]
            winner_seat = 1
            sess.winner_summary = f"{'Humano' if sess.human_seat == 1 else 'Poketext RTA'} gana por fold (+{net_pot:.2f} bb)"
        elif not sess.in_hand[1]:
            payouts = [net_pot, 0.0]
            winner_seat = 0
            sess.winner_summary = f"{'Humano' if sess.human_seat == 0 else 'Poketext RTA'} gana por fold (+{net_pot:.2f} bb)"
        else:
            s0 = evaluate_hand((*hole_by_seat[0], *sess.full_board))
            s1 = evaluate_hand((*hole_by_seat[1], *sess.full_board))
            if s0 > s1:
                payouts = [net_pot, 0.0]
                winner_seat = 0
                won_players.append(sess.human_id if sess.human_seat == 0 else sess.ai_id)
                sess.winner_summary = (
                    f"{'Humano' if sess.human_seat == 0 else 'Poketext RTA'} gana al showdown "
                    f"con {hand_category_name(s0)} (bote {net_pot:.2f} bb)"
                )
            elif s1 > s0:
                payouts = [0.0, net_pot]
                winner_seat = 1
                won_players.append(sess.human_id if sess.human_seat == 1 else sess.ai_id)
                sess.winner_summary = (
                    f"{'Humano' if sess.human_seat == 1 else 'Poketext RTA'} gana al showdown "
                    f"con {hand_category_name(s1)} (bote {net_pot:.2f} bb)"
                )
            else:
                payouts = [0.5 * net_pot, 0.5 * net_pot]
                won_players.extend([sess.human_id, sess.ai_id])
                sess.winner_summary = f"Empate ({hand_category_name(s0)}), bote repartido"

        sess.human_net_bb = (payouts[sess.human_seat] - sess.committed_total[sess.human_seat]) / sess.big_blind
        ai_net_bb = (payouts[sess.ai_seat] - sess.committed_total[sess.ai_seat]) / sess.big_blind

        if self.db is not None:
            showdowns: list[dict[str, Any]] = []
            if went_sd:
                for seat in (0, 1):
                    pid = sess.human_id if seat == sess.human_seat else sess.ai_id
                    last_bet = 0.0
                    for a in reversed(sess.action_logs):
                        if a["player_id"] == pid and a["action"] in ("bet", "raise", "all_in"):
                            last_bet = a["bet_frac_pot"]
                            break
                    h = hole_by_seat[seat]
                    showdowns.append(
                        {
                            "player_id": pid,
                            "hole_cards": card_to_str(h[0]) + card_to_str(h[1]),
                            "strength_bucket": _strength_bucket(h, sess.full_board),
                            "final_bet_frac": last_bet,
                        }
                    )

            saw_flop = [sess.human_id, sess.ai_id] if sess.street_idx > 0 else []
            self.db.record_hand(
                hand_id=f"{sess.session_id}_h{sess.hand_number}_{uuid.uuid4().hex[:6]}",
                table_id=sess.session_id,
                deal_id=sess.hand_number,
                board=[card_to_str(c) for c in sess.visible_board],
                pot_bb=pot_total / sess.big_blind,
                rake_bb=sess.rake_bb,
                final_street=sess.street.value,
                went_to_showdown=went_sd,
                hero_id=sess.ai_id,
                villain_id=sess.human_id,
                hero_net_bb=ai_net_bb,
                all_in_ev_bb=ai_net_bb,
                aivat_net_bb=ai_net_bb,
                actions=sess.action_logs,
                showdowns=showdowns,
                saw_flop_players=saw_flop,
                won_showdown_players=won_players,
            )

    def serialize_session(self, sess: InteractiveHandSession) -> dict[str, Any]:
        hole_by_seat = [sess.bb_cards, sess.btn_cards]
        human_hole = [card_to_str(c) for c in hole_by_seat[sess.human_seat]]
        ai_hole = (
            [card_to_str(c) for c in hole_by_seat[sess.ai_seat]]
            if (sess.finished and sess.in_hand[0] and sess.in_hand[1])
            else ["??", "??"]
        )
        legal_actions = (
            []
            if sess.finished or sess.actor != sess.human_seat
            else [la.to_dict() for la in self._build_state_for_seat(sess, sess.human_seat).legal_actions]
        )
        return {
            "session_id": sess.session_id,
            "hand_number": sess.hand_number,
            "street": sess.street.value,
            "finished": sess.finished,
            "human_id": sess.human_id,
            "ai_id": sess.ai_id,
            "human_position": "BTN/SB" if sess.human_is_btn else "BB",
            "ai_position": "BB" if sess.human_is_btn else "BTN/SB",
            "human_cards": human_hole,
            "ai_cards": ai_hole,
            "board": [card_to_str(c) for c in sess.visible_board],
            "pot_bb": round((sess.committed_total[0] + sess.committed_total[1]) / sess.big_blind, 2),
            "rake_pct": sess.rake_pct,
            "rake_bb": round(sess.rake_bb, 3),
            "human_stack_bb": round(sess.stacks[sess.human_seat] / sess.big_blind, 2),
            "ai_stack_bb": round(sess.stacks[sess.ai_seat] / sess.big_blind, 2),
            "human_committed_street_bb": round(
                sess.committed_street[sess.human_seat] / sess.big_blind, 2
            ),
            "ai_committed_street_bb": round(
                sess.committed_street[sess.ai_seat] / sess.big_blind, 2
            ),
            "to_call_bb": round(
                max(
                    0.0,
                    sess.committed_street[sess.ai_seat] - sess.committed_street[sess.human_seat],
                )
                / sess.big_blind,
                2,
            ),
            "legal_actions": legal_actions,
            "actions": [a.to_dict() for a in sess.actions],
            "winner_summary": sess.winner_summary,
            "human_net_bb": round(sess.human_net_bb, 2),
            "advisor_enabled": sess.advisor_enabled,
            "advisor": sess.last_advisor_decision,
            "ai_last_telemetry": sess.last_ai_decision,
        }
