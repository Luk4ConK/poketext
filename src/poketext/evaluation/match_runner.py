"""Heads-Up No-Limit Hold'em Duplicate Match Arena with AIVAT, SQLite persistence, and A/B testing."""

from __future__ import annotations

import itertools
import json
import random
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Sequence

from poketext.engine.cards import card_to_str, evaluate_hand
from poketext.engine.router import classify_node_key
from poketext.evaluation.baselines import PokerAgent
from poketext.evaluation.stats import HandOutcome, MatchSummary, summarize_match
from poketext.protocol.schema import (
    ActionEvent,
    ActionType,
    GameState,
    LegalAction,
    SeatState,
    Street,
)

_STREETS = (Street.PREFLOP, Street.FLOP, Street.TURN, Street.RIVER)


@dataclass(frozen=True)
class MatchConfig:
    num_deals: int = 100  # Each deal produces 2 mirrored hands if duplicate=True
    duplicate: bool = True
    starting_stack_bb: float = 100.0
    small_blind: float = 0.5
    big_blind: float = 1.0
    rake_pct: float = 0.0
    rake_cap_bb: float = 0.0
    seed: int = 2026
    aivat_preflop_scale_bb: float = 2.5
    aivat_mc_samples: int = 200
    log_jsonl_path: str | Path | None = None
    table_id: str = "arena_hu_100bb"


def _strength_bucket(hole: tuple[int, int], board: tuple[int, ...]) -> str:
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


def _exact_or_mc_hu_equity(
    h0: tuple[int, int],
    h1: tuple[int, int],
    board: Sequence[int],
    mc_samples: int,
    rng: random.Random,
) -> float:
    """Equity of h0 vs h1 given current board (exact on Turn/River, MC on Preflop/Flop)."""
    n_board = len(board)
    dead = {h0[0], h0[1], h1[0], h1[1], *board}
    deck = [c for c in range(52) if c not in dead]

    if n_board == 5:
        s0 = evaluate_hand((*h0, *board))
        s1 = evaluate_hand((*h1, *board))
        return 1.0 if s0 > s1 else (0.5 if s0 == s1 else 0.0)

    if n_board == 4:
        wins = 0.0
        for r_card in deck:
            b5 = (*board, r_card)
            s0 = evaluate_hand((*h0, *b5))
            s1 = evaluate_hand((*h1, *b5))
            if s0 > s1:
                wins += 1.0
            elif s0 == s1:
                wins += 0.5
        return wins / len(deck)

    if n_board == 3 and mc_samples >= 990:
        wins = 0.0
        total = 0
        for c_t, c_r in itertools.combinations(deck, 2):
            b5 = (*board, c_t, c_r)
            s0 = evaluate_hand((*h0, *b5))
            s1 = evaluate_hand((*h1, *b5))
            if s0 > s1:
                wins += 1.0
            elif s0 == s1:
                wins += 0.5
            total += 1
        return wins / total

    needed = 5 - n_board
    wins = 0.0
    for _ in range(mc_samples):
        runout = rng.sample(deck, needed)
        b5 = (*board, *runout)
        s0 = evaluate_hand((*h0, *b5))
        s1 = evaluate_hand((*h1, *b5))
        if s0 > s1:
            wins += 1.0
        elif s0 == s1:
            wins += 0.5
    return wins / mc_samples


def _play_single_hu_hand(
    hand_id: str,
    deal_id: int,
    seat_assignment: int,
    agent_btn: PokerAgent,
    agent_bb: PokerAgent,
    hero_is_btn: bool,
    btn_cards: tuple[int, int],
    bb_cards: tuple[int, int],
    full_board: tuple[int, int, int, int, int],
    cfg: MatchConfig,
    eval_rng: random.Random,
    db: Any | None = None,
) -> HandOutcome:
    """Play one complete HUNL hand. Seat 0 = BB (OOP), Seat 1 = BTN/SB (IP)."""
    bb = cfg.big_blind
    sb = cfg.small_blind
    stack_chips = cfg.starting_stack_bb * bb

    agents = [agent_bb, agent_btn]
    hole_by_seat = [bb_cards, btn_cards]
    hero_seat = 1 if hero_is_btn else 0

    stacks = [stack_chips - bb, stack_chips - sb]
    committed_total = [bb, sb]
    committed_street = [bb, sb]
    in_hand = [True, True]
    all_in = [stacks[0] <= 1e-9, stacks[1] <= 1e-9]
    actions: list[ActionEvent] = []
    action_logs: list[dict[str, Any]] = []

    hero_tiers: list[str] = []
    hero_latencies: list[float] = []

    pot_at_street_deal: dict[Street, float] = {}
    all_in_street: Street | None = None
    final_street = Street.PREFLOP

    for s_idx, street in enumerate(_STREETS):
        final_street = street
        board_len = street.expected_board_len
        cur_board = full_board[:board_len]

        if s_idx > 0:
            pot_at_street_deal[street] = committed_total[0] + committed_total[1]
            committed_street = [0.0, 0.0]

        if all(all_in) or (any(all_in) and abs(committed_total[0] - committed_total[1]) < 1e-9):
            if all_in_street is None:
                all_in_street = _STREETS[max(0, s_idx - 1)]
            continue

        actor = 1 if s_idx == 0 else 0
        acted_since_agg = [False, False]
        last_raise_delta = bb
        max_actions_guard = 20

        for _ in range(max_actions_guard):
            opp = 1 - actor
            if not in_hand[0] or not in_hand[1]:
                break
            if all_in[actor]:
                break
            if (
                acted_since_agg[actor]
                and acted_since_agg[opp]
                and abs(committed_street[0] - committed_street[1]) < 1e-9
            ):
                break

            to_call = max(0.0, committed_street[opp] - committed_street[actor])
            max_commit_street = committed_street[actor] + stacks[actor]
            legal: list[LegalAction] = []
            if to_call > 1e-9:
                legal.append(LegalAction(ActionType.FOLD, 0.0, 0.0))
                call_target = committed_street[actor] + min(to_call, stacks[actor])
                legal.append(LegalAction(ActionType.CALL, call_target, call_target))
                if stacks[actor] > to_call + 1e-9 and not all_in[opp]:
                    min_raise = min(
                        max_commit_street, committed_street[opp] + max(bb, last_raise_delta)
                    )
                    legal.append(LegalAction(ActionType.RAISE, min_raise, max_commit_street))
            else:
                legal.append(LegalAction(ActionType.CHECK, 0.0, 0.0))
                if stacks[actor] > 1e-9 and not all_in[opp]:
                    min_bet = min(max_commit_street, bb)
                    legal.append(LegalAction(ActionType.BET, min_bet, max_commit_street))

            seats = tuple(
                SeatState(
                    seat=s,
                    player_id=agents[s].name,
                    stack=round(stacks[s], 6),
                    committed_street=round(committed_street[s], 6),
                    committed_total=round(committed_total[s], 6),
                    in_hand=in_hand[s],
                    all_in=all_in[s],
                )
                for s in (0, 1)
            )
            state = GameState(
                hand_id=hand_id,
                game_type="nlhe_hu",
                street=street,
                hero_seat=actor,
                button_seat=1,
                hole_cards=(
                    card_to_str(hole_by_seat[actor][0]),
                    card_to_str(hole_by_seat[actor][1]),
                ),
                board=tuple(card_to_str(c) for c in cur_board),
                seats=seats,
                actions=tuple(actions),
                legal_actions=tuple(legal),
                small_blind=sb,
                big_blind=bb,
                rake_pct=cfg.rake_pct,
                rake_cap=cfg.rake_cap_bb * bb,
            )

            node_key = classify_node_key(state)
            pot_before = max(bb, state.pot)
            eff_spr = state.effective_stack / pot_before

            decision = agents[actor].act(state)
            if actor == hero_seat:
                hero_tiers.append(decision.engine_tier)
                hero_latencies.append(decision.latency_ms)

            act = decision.recommended_action
            amt = decision.amount
            bet_frac = 0.0

            if act == ActionType.FOLD:
                if to_call <= 1e-9:
                    act = ActionType.CHECK
                    amt = 0.0
                else:
                    in_hand[actor] = False
                    actions.append(ActionEvent(street, actor, ActionType.FOLD, 0.0))
                    action_logs.append(
                        {
                            "player_id": agents[actor].name,
                            "street": street.value,
                            "node_key": node_key,
                            "action": "fold",
                            "bet_frac_pot": 0.0,
                            "effective_spr": round(eff_spr, 3),
                            "decision_time_ms": round(decision.latency_ms, 2),
                            "is_hero": actor == hero_seat,
                            "caused_fold": False,
                        }
                    )
                    if len(action_logs) >= 2 and action_logs[-2]["action"] in ("bet", "raise", "all_in"):
                        action_logs[-2]["caused_fold"] = True
                    break

            if act == ActionType.CHECK:
                actions.append(ActionEvent(street, actor, ActionType.CHECK, 0.0))
                acted_since_agg[actor] = True
                logged_act = "check"
            elif act == ActionType.CALL:
                call_add = min(to_call, stacks[actor])
                stacks[actor] -= call_add
                committed_street[actor] += call_add
                committed_total[actor] += call_add
                if stacks[actor] <= 1e-9:
                    stacks[actor] = 0.0
                    all_in[actor] = True
                actions.append(ActionEvent(street, actor, ActionType.CALL, committed_street[actor]))
                acted_since_agg[actor] = True
                logged_act = "call"
            else:
                target = max(committed_street[actor], min(max_commit_street, amt))
                if target <= committed_street[opp] + 1e-9 and to_call > 1e-9:
                    call_add = min(to_call, stacks[actor])
                    stacks[actor] -= call_add
                    committed_street[actor] += call_add
                    committed_total[actor] += call_add
                    if stacks[actor] <= 1e-9:
                        stacks[actor] = 0.0
                        all_in[actor] = True
                    actions.append(
                        ActionEvent(street, actor, ActionType.CALL, committed_street[actor])
                    )
                    acted_since_agg[actor] = True
                    logged_act = "call"
                else:
                    # Clamp legal raise minimum (unless all-in) and guard zero-size bet
                    if to_call <= 1e-9:
                        min_bet_target = min(max_commit_street, committed_street[actor] + bb)
                        if target <= committed_street[actor] + 1e-9:
                            actions.append(ActionEvent(street, actor, ActionType.CHECK, 0.0))
                            acted_since_agg[actor] = True
                            logged_act = "check"
                            add = 0.0
                        else:
                            target = max(min_bet_target, min(max_commit_street, target))
                            add = target - committed_street[actor]
                            bet_frac = add / pot_before
                            last_raise_delta = max(last_raise_delta, add)
                            stacks[actor] -= add
                            committed_street[actor] = target
                            committed_total[actor] += add
                            if stacks[actor] <= 1e-9:
                                stacks[actor] = 0.0
                                all_in[actor] = True
                                ev_act = ActionType.ALL_IN
                            else:
                                ev_act = ActionType.BET
                            actions.append(ActionEvent(street, actor, ev_act, committed_street[actor]))
                            acted_since_agg[actor] = True
                            acted_since_agg[opp] = False
                            logged_act = ev_act.value
                    else:
                        min_raise_target = min(
                            max_commit_street, committed_street[opp] + max(bb, last_raise_delta)
                        )
                        if target < min_raise_target and target < max_commit_street - 1e-9:
                            target = min_raise_target
                        add = target - committed_street[actor]
                        bet_frac = add / pot_before
                        raise_inc = max(0.0, target - committed_street[opp])
                        full_raise = raise_inc >= last_raise_delta - 1e-9
                        if full_raise:
                            last_raise_delta = max(last_raise_delta, raise_inc)
                        stacks[actor] -= add
                        committed_street[actor] = target
                        committed_total[actor] += add
                        if stacks[actor] <= 1e-9:
                            stacks[actor] = 0.0
                            all_in[actor] = True
                            ev_act = ActionType.ALL_IN
                        else:
                            ev_act = ActionType.RAISE
                        actions.append(ActionEvent(street, actor, ev_act, committed_street[actor]))
                        acted_since_agg[actor] = True
                        if full_raise or not acted_since_agg[opp]:
                            acted_since_agg[opp] = False
                        logged_act = ev_act.value

            action_logs.append(
                {
                    "player_id": agents[actor].name,
                    "street": street.value,
                    "node_key": node_key,
                    "action": logged_act,
                    "bet_frac_pot": round(bet_frac, 4),
                    "effective_spr": round(eff_spr, 3),
                    "decision_time_ms": round(decision.latency_ms, 2),
                    "is_hero": actor == hero_seat,
                    "caused_fold": False,
                }
            )

            if all_in[0] and all_in[1]:
                if all_in_street is None:
                    all_in_street = street
                break
            if (
                acted_since_agg[0]
                and acted_since_agg[1]
                and abs(committed_street[0] - committed_street[1]) < 1e-9
            ):
                break
            actor = opp

        if not in_hand[0] or not in_hand[1]:
            break
        if any(all_in) and abs(committed_total[0] - committed_total[1]) < 1e-9 and all_in_street is None:
            all_in_street = street

    pot_total = committed_total[0] + committed_total[1]
    # Rake is ONLY charged on the called pot (never on an uncalled bet when opponent folds!)
    called_pot = 2.0 * min(committed_total[0], committed_total[1])
    rake = 0.0
    if cfg.rake_pct > 0.0 and final_street != Street.PREFLOP:
        rake = min(
            called_pot * cfg.rake_pct,
            cfg.rake_cap_bb * bb if cfg.rake_cap_bb > 0 else called_pot,
        )
    net_pot = pot_total - rake

    went_to_showdown = in_hand[0] and in_hand[1]
    won_sd_players: list[str] = []
    if not in_hand[0]:
        payouts = [0.0, net_pot]
    elif not in_hand[1]:
        payouts = [net_pot, 0.0]
    else:
        s0 = evaluate_hand((*hole_by_seat[0], *full_board))
        s1 = evaluate_hand((*hole_by_seat[1], *full_board))
        if s0 > s1:
            payouts = [net_pot, 0.0]
            won_sd_players.append(agents[0].name)
        elif s1 > s0:
            payouts = [0.0, net_pot]
            won_sd_players.append(agents[1].name)
        else:
            payouts = [0.5 * net_pot, 0.5 * net_pot]
            won_sd_players.extend([agents[0].name, agents[1].name])

    hero_net_bb = (payouts[hero_seat] - committed_total[hero_seat]) / bb

    hero_hole = hole_by_seat[hero_seat]
    opp_hole = hole_by_seat[1 - hero_seat]

    eq_pre = _exact_or_mc_hu_equity(hero_hole, opp_hole, (), cfg.aivat_mc_samples, eval_rng)
    eq_by_street: dict[Street, float] = {Street.PREFLOP: eq_pre}

    if Street.FLOP in pot_at_street_deal:
        eq_by_street[Street.FLOP] = _exact_or_mc_hu_equity(
            hero_hole, opp_hole, full_board[:3], cfg.aivat_mc_samples, eval_rng
        )
    if Street.TURN in pot_at_street_deal:
        eq_by_street[Street.TURN] = _exact_or_mc_hu_equity(
            hero_hole, opp_hole, full_board[:4], cfg.aivat_mc_samples, eval_rng
        )
    if Street.RIVER in pot_at_street_deal:
        eq_by_street[Street.RIVER] = _exact_or_mc_hu_equity(
            hero_hole, opp_hole, full_board[:5], cfg.aivat_mc_samples, eval_rng
        )

    if went_to_showdown and all_in_street is not None and all_in_street != Street.RIVER:
        eq_at_allin = eq_by_street.get(all_in_street, eq_pre)
        all_in_ev_bb = (eq_at_allin * net_pot - committed_total[hero_seat]) / bb
    else:
        all_in_ev_bb = hero_net_bb

    aivat_control = cfg.aivat_preflop_scale_bb * (eq_pre - 0.5)
    prev_eq = eq_pre
    for st in (Street.FLOP, Street.TURN, Street.RIVER):
        if st in pot_at_street_deal:
            cur_eq = eq_by_street[st]
            weight_bb = pot_at_street_deal[st] / bb
            aivat_control += weight_bb * (cur_eq - prev_eq)
            prev_eq = cur_eq

    if db is not None:
        showdowns: list[dict[str, Any]] = []
        if went_to_showdown:
            for seat in (0, 1):
                pid = agents[seat].name
                last_bet = 0.0
                for a in reversed(action_logs):
                    if a["player_id"] == pid and a["action"] in ("bet", "raise", "all_in"):
                        last_bet = a["bet_frac_pot"]
                        break
                h = hole_by_seat[seat]
                showdowns.append(
                    {
                        "player_id": pid,
                        "hole_cards": card_to_str(h[0]) + card_to_str(h[1]),
                        "strength_bucket": _strength_bucket(h, full_board),
                        "final_bet_frac": last_bet,
                    }
                )
        saw_flop = [agents[0].name, agents[1].name] if Street.FLOP in pot_at_street_deal else []
        vis_board = [card_to_str(c) for c in full_board[: final_street.expected_board_len]]
        db.record_hand(
            hand_id=f"{cfg.table_id}_{hand_id}",
            table_id=cfg.table_id,
            deal_id=deal_id,
            board=vis_board,
            pot_bb=pot_total / bb,
            rake_bb=rake / bb,
            final_street=final_street.value,
            went_to_showdown=went_to_showdown,
            hero_id=agents[hero_seat].name,
            villain_id=agents[1 - hero_seat].name,
            hero_net_bb=hero_net_bb,
            all_in_ev_bb=all_in_ev_bb,
            aivat_net_bb=hero_net_bb - aivat_control,
            actions=action_logs,
            showdowns=showdowns,
            saw_flop_players=saw_flop,
            won_showdown_players=won_sd_players,
        )

    return HandOutcome(
        hand_id=hand_id,
        deal_id=deal_id,
        seat_assignment=seat_assignment,
        hero_net_bb=hero_net_bb,
        all_in_ev_bb=all_in_ev_bb,
        aivat_control_bb=aivat_control,
        final_street=final_street.value,
        went_to_showdown=went_to_showdown,
        tiers_used=tuple(hero_tiers),
        hero_latencies_ms=tuple(hero_latencies),
    )


def run_duplicate_match(
    hero: PokerAgent,
    villain: PokerAgent,
    config: MatchConfig | None = None,
    db: Any | None = None,
) -> tuple[MatchSummary, list[HandOutcome]]:
    """Run a HU Duplicate Match between `hero` and `villain`, optionally persisting to SQLite."""
    cfg = config or MatchConfig()
    deck_rng = random.Random(cfg.seed)
    eval_rng = random.Random(cfg.seed + 99991)
    outcomes: list[HandOutcome] = []

    if db is not None:
        db.upsert_table(
            table_id=cfg.table_id,
            game_type="nlhe_hu",
            small_blind=cfg.small_blind,
            big_blind=cfg.big_blind,
            rake_pct=cfg.rake_pct,
            rake_cap_bb=cfg.rake_cap_bb,
        )

    log_fh = None
    if cfg.log_jsonl_path is not None:
        p = Path(cfg.log_jsonl_path)
        p.parent.mkdir(parents=True, exist_ok=True)
        log_fh = p.open("w", encoding="utf-8")

    try:
        for deal_id in range(cfg.num_deals):
            cards = deck_rng.sample(range(52), 9)
            h_btn = (cards[0], cards[1])
            h_bb = (cards[2], cards[3])
            board = (cards[4], cards[5], cards[6], cards[7], cards[8])

            o0 = _play_single_hu_hand(
                hand_id=f"d{deal_id}_a",
                deal_id=deal_id,
                seat_assignment=0,
                agent_btn=hero,
                agent_bb=villain,
                hero_is_btn=True,
                btn_cards=h_btn,
                bb_cards=h_bb,
                full_board=board,
                cfg=cfg,
                eval_rng=eval_rng,
                db=db,
            )
            outcomes.append(o0)
            if log_fh is not None:
                log_fh.write(json.dumps(o0.to_dict(), ensure_ascii=False) + "\n")

            if cfg.duplicate:
                o1 = _play_single_hu_hand(
                    hand_id=f"d{deal_id}_b",
                    deal_id=deal_id,
                    seat_assignment=1,
                    agent_btn=villain,
                    agent_bb=hero,
                    hero_is_btn=False,
                    btn_cards=h_btn,
                    bb_cards=h_bb,
                    full_board=board,
                    cfg=cfg,
                    eval_rng=eval_rng,
                    db=db,
                )
                outcomes.append(o1)
                if log_fh is not None:
                    log_fh.write(json.dumps(o1.to_dict(), ensure_ascii=False) + "\n")
    finally:
        if log_fh is not None:
            log_fh.close()

    summary = summarize_match(outcomes, hero_name=hero.name, villain_name=villain.name)
    return summary, outcomes
