"""ACPC (Annual Computer Poker Competition) MATCHSTATE parser and formatter.

Supports standard 2-player No-Limit Hold'em MATCHSTATE strings:
    MATCHSTATE:<position>:<hand_number>:<betting>:<cards>

Conventions (ACPC HUNL standard):
- Position 0 = OOP (Big Blind; acts second preflop, first postflop).
- Position 1 = IP / Button (Small Blind; acts first preflop, last postflop).
- Default blinds: SB=50, BB=100, starting stack=20000 (200 bb), configurable.
- Betting amounts in `r<X>` are cumulative total chips committed by that player
  across the ENTIRE hand (standard ACPC rule).
"""

from __future__ import annotations

import re
from poketext.protocol.schema import (
    ActionEvent,
    ActionType,
    DecisionResponse,
    GameState,
    LegalAction,
    SeatState,
    Street,
)

_ACTION_TOKEN_RE = re.compile(r"([fc]|r\d+)")
_STREETS = (Street.PREFLOP, Street.FLOP, Street.TURN, Street.RIVER)


def _split_cards(chunk: str) -> list[str]:
    if not chunk:
        return []
    if len(chunk) % 2 != 0:
        raise ValueError(f"Invalid card string length: {chunk!r}")
    return [chunk[i : i + 2] for i in range(0, len(chunk), 2)]


def parse_acpc_matchstate(
    line: str,
    small_blind: float = 50.0,
    big_blind: float = 100.0,
    starting_stack: float = 20000.0,
    time_budget_ms: int = 5000,
) -> GameState:
    """Parse an ACPC HUNL MATCHSTATE line into a canonical GameState."""
    text = line.strip()
    parts = text.split(":")
    if len(parts) != 5 or parts[0] != "MATCHSTATE":
        raise ValueError(f"Malformed MATCHSTATE line: {line!r}")

    hero_seat = int(parts[1])
    if hero_seat not in (0, 1):
        raise ValueError(f"HUNL ACPC position must be 0 or 1, got {hero_seat}")
    hand_num = parts[2]
    betting_str = parts[3]
    cards_str = parts[4]

    # Parse cards: "<p0_cards>|<p1_cards>[/<flop>[/<turn>[/<river>]]]"
    card_streets = cards_str.split("/")
    private_parts = card_streets[0].split("|")
    if len(private_parts) != 2:
        raise ValueError(f"Expected two players separated by '|': {card_streets[0]!r}")
    hero_cards = _split_cards(private_parts[hero_seat])
    if len(hero_cards) != 2:
        raise ValueError(f"Hero seat {hero_seat} hole cards missing or invalid: {cards_str!r}")

    board: list[str] = []
    for seg in card_streets[1:]:
        board.extend(_split_cards(seg))

    # Replay betting to reconstruct commitments and legal actions.
    # Seat 0 = BB, Seat 1 = SB/BTN.
    committed_total = [big_blind, small_blind]
    committed_street = [big_blind, small_blind]
    in_hand = [True, True]
    actions: list[ActionEvent] = []

    bet_streets = betting_str.split("/") if betting_str else [""]
    street_idx = min(len(bet_streets) - 1, 3)
    if len(board) == 0:
        street = Street.PREFLOP
    elif len(board) == 3:
        street = Street.FLOP
    elif len(board) == 4:
        street = Street.TURN
    elif len(board) == 5:
        street = Street.RIVER
    else:
        raise ValueError(f"Unexpected board length {len(board)} in {cards_str!r}")

    last_raise_delta = big_blind

    for s_idx, s_tokens_str in enumerate(bet_streets):
        if s_idx > 3:
            raise ValueError(f"Too many streets in betting string: {betting_str!r}")
        cur_street = _STREETS[s_idx]
        if s_idx > 0:
            committed_street = [0.0, 0.0]
            last_raise_delta = big_blind
        actor = 1 if s_idx == 0 else 0  # Preflop: BTN/SB(1) first; Postflop: BB(0) first
        tokens = _ACTION_TOKEN_RE.findall(s_tokens_str)
        if "".join(tokens) != s_tokens_str:
            raise ValueError(f"Invalid betting token in {s_tokens_str!r}")

        for tok in tokens:
            opp = 1 - actor
            if tok == "f":
                in_hand[actor] = False
                actions.append(ActionEvent(cur_street, actor, ActionType.FOLD, 0.0))
            elif tok == "c":
                to_call = max(0.0, committed_total[opp] - committed_total[actor])
                if to_call == 0.0:
                    actions.append(ActionEvent(cur_street, actor, ActionType.CHECK, 0.0))
                else:
                    call_amt = min(to_call, starting_stack - committed_total[actor])
                    committed_total[actor] += call_amt
                    committed_street[actor] += call_amt
                    actions.append(
                        ActionEvent(cur_street, actor, ActionType.CALL, committed_street[actor])
                    )
            elif tok.startswith("r"):
                target_total = float(int(tok[1:]))
                if target_total < committed_total[actor]:
                    raise ValueError(
                        f"Raise target {target_total} < committed {committed_total[actor]}"
                    )
                prev_max_total = max(committed_total)
                delta = target_total - committed_total[actor]
                raise_inc = max(0.0, target_total - prev_max_total)
                if raise_inc > 0:
                    last_raise_delta = max(last_raise_delta, raise_inc)
                committed_total[actor] = target_total
                committed_street[actor] += delta
                is_all_in = committed_total[actor] >= starting_stack
                if prev_max_total == (committed_total[actor] - delta) and committed_street[opp] == 0.0:
                    act_type = ActionType.ALL_IN if is_all_in else ActionType.BET
                else:
                    act_type = ActionType.ALL_IN if is_all_in else ActionType.RAISE
                actions.append(ActionEvent(cur_street, actor, act_type, committed_street[actor]))
            actor = 1 - actor

    # Build seat states
    seats = tuple(
        SeatState(
            seat=s,
            player_id=f"acpc_p{s}",
            stack=round(starting_stack - committed_total[s], 6),
            committed_street=round(committed_street[s], 6),
            committed_total=round(committed_total[s], 6),
            in_hand=in_hand[s],
            all_in=(committed_total[s] >= starting_stack),
        )
        for s in (0, 1)
    )

    # Compute legal actions for hero if hand is still open
    legal: list[LegalAction] = []
    if all(in_hand) and not all(s.all_in for s in seats):
        opp_seat = 1 - hero_seat
        to_call = max(0.0, seats[opp_seat].committed_street - seats[hero_seat].committed_street)
        hero_stack = seats[hero_seat].stack
        max_street_commit = seats[hero_seat].committed_street + hero_stack

        if to_call > 0:
            legal.append(LegalAction(ActionType.FOLD, 0.0, 0.0))
            call_total = seats[hero_seat].committed_street + min(to_call, hero_stack)
            legal.append(LegalAction(ActionType.CALL, call_total, call_total))
            if hero_stack > to_call:
                min_raise = min(
                    max_street_commit,
                    seats[opp_seat].committed_street + max(big_blind, last_raise_delta),
                )
                legal.append(LegalAction(ActionType.RAISE, min_raise, max_street_commit))
        else:
            legal.append(LegalAction(ActionType.CHECK, 0.0, 0.0))
            if hero_stack > 0:
                min_bet = min(max_street_commit, big_blind)
                legal.append(LegalAction(ActionType.BET, min_bet, max_street_commit))

    state = GameState(
        hand_id=f"acpc_{hand_num}",
        game_type="nlhe_hu",
        street=street,
        hero_seat=hero_seat,
        button_seat=1,
        hole_cards=(hero_cards[0], hero_cards[1]),
        board=tuple(board),
        seats=seats,
        actions=tuple(actions),
        legal_actions=tuple(legal),
        small_blind=small_blind,
        big_blind=big_blind,
        time_budget_ms=time_budget_ms,
    )
    state.validate()
    return state


def format_acpc_response(matchstate_line: str, state: GameState, decision: DecisionResponse) -> str:
    """Format a DecisionResponse back into an ACPC protocol response line."""
    act = decision.recommended_action
    if act == ActionType.FOLD:
        token = "f"
    elif act in (ActionType.CHECK, ActionType.CALL):
        token = "c"
    else:
        # Convert street commitment target to cumulative hand commitment for ACPC `r<total>`.
        hero = state.hero
        prev_streets_committed = hero.committed_total - hero.committed_street
        target_total = int(round(prev_streets_committed + decision.amount))
        max_total = int(round(hero.committed_total + hero.stack))
        target_total = max(int(round(hero.committed_total)), min(max_total, target_total))
        token = f"r{target_total}"
    return f"{matchstate_line.strip()}:{token}"
