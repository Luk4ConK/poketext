"""Rake-aware, stack-depth-aware, bunching-aware Preflop engine and range estimator.

Features:
- Separate 100bb cash-game baseline ranges for HU and 6-max (replaceable via JSON).
- Explicit Rake adjustment: high rake penalizes cold-calling and marginal opens,
  shifting borderline calls toward 3-bet-or-fold.
- Stack-depth adjustment: 40bb short-stack (tighter speculative hands, higher jam/value bias)
  vs 200bb+ deep-stack (wider suited connectors/pairs for implied odds).
- 6-max Bunching adjustment: accounts for card removal when early positions fold.
- Optional Safe Preflop RNR nudge guided by OpponentModeler (rnr_p > 0).
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from poketext.engine.cards import canonical_hand_name, card_from_str, evaluate_hand
from poketext.engine.ranges import HandRange
from poketext.protocol.schema import ActionType, GameState, Street

DEFAULT_PREFLOP_RANGES: dict[str, dict[str, str]] = {
    "nlhe_hu": {
        "BTN_open": (
            "22+,A2s+,K2s+,Q2s+,J2s+,T4s+,95s+,85s+,74s+,64s+,53s+,43s,"
            "A2o+,K5o+,Q7o+,J7o+,T7o+,97o+,87o,76o"
        ),
        "BTN_call_3bet": (
            "55-JJ,A8s-AQs,KTs-KQs,QTs-QJs,JTs,T9s,98s,87s,76s,AJo-AQo,KQo"
        ),
        "BTN_4bet": "QQ+,AKs,AKo,A5s:0.5,A4s:0.5,K9s:0.3",
        "BB_3bet": (
            "99+,ATs+,KJs+,QJs,A5s-A2s:0.6,K8s-K9s:0.4,76s-87s:0.5,"
            "AJo+,KQo"
        ),
        "BB_call_open": (
            "22-88,A2s-A9s,K2s-KTs,Q4s-QTs,J6s-JTs,T6s-T9s,96s-98s,85s-87s,75s-76s,64s-65s,54s,"
            "A2o-ATo,K7o-KJo,Q8o-QJo,J8o-JTo,T8o-T9o,98o"
        ),
        "BB_call_4bet": "TT-QQ,AQs,AKs:0.5,KQs:0.5",
        "BB_5bet": "KK+,AKs:0.5,AKo:0.5",
    },
    "nlhe_6max": {
        "UTG_open": "66+,ATs+,KJs+,QJs,JTs,T9s:0.5,AJo+,KQo",
        "UTG+1_open": "66+,A9s+,KTs+,QJs,JTs,T9s:0.6,AJo+,KQo",
        "MP_open": "55+,A8s+,A5s:0.5,KTs+,QTs+,JTs,T9s,98s:0.5,ATo+,KQo",
        "LJ_open": "55+,A8s+,A5s,KTs+,QTs+,JTs,T9s,98s,ATo+,KQo",
        "HJ_open": "55+,A8s+,A5s,KTs+,QTs+,JTs,T9s,98s,ATo+,KQo",
        "CO_open": "22+,A2s+,K8s+,Q9s+,J9s+,T8s+,98s,87s,76s,ATo+,KJo+,QJo",
        "BTN_open": (
            "22+,A2s+,K4s+,Q6s+,J7s+,T7s+,97s+,86s+,75s+,65s,54s,"
            "A7o+,A5o,K9o+,Q9o+,J9o+,T9o"
        ),
        "SB_open": (
            "22+,A2s+,K5s+,Q7s+,J7s+,T7s+,97s+,86s+,76s,65s,54s,"
            "A7o+,K9o+,QTo+,JTo"
        ),
        "BB_3bet": "JJ+,AQs+,AKo,A5s-A4s:0.6,KQs:0.5",
        "BB_call_open": (
            "22-TT,A2s-AJs,K6s-KJs,Q8s-QJs,J8s-JTs,T8s-T9s,97s-98s,86s-87s,75s-76s,65s,54s,"
            "A9o-AQo,KTo-KQo,QTo-QJo,JTo"
        ),
        "default_call_3bet": "77-JJ,AJs-AQs,KQs,QJs,JTs,T9s,AQo",
        "default_4bet": "QQ+,AKs,AKo,A5s:0.5",
    },
}

_SPECULATIVE_DEEP = {"22", "33", "44", "55", "54s", "65s", "76s", "87s", "98s", "T9s", "A2s", "A3s", "A4s", "A5s"}


@dataclass(frozen=True)
class PreflopDecision:
    strategy: dict[str, float]
    action_evs: dict[str, float]
    spot_label: str
    bet_target_bb: float
    adjustments: dict[str, Any]


class PreflopEngine:
    """Fast (<1 ms) rake/stack/bunching-aware preflop strategy lookup and range estimator."""

    def __init__(self, range_tables: dict[str, dict[str, str]] | None = None) -> None:
        self._tables = range_tables or DEFAULT_PREFLOP_RANGES
        self._parsed_cache: dict[tuple[str, str], dict[str, float]] = {}

    @classmethod
    def from_json(cls, path: str | Path) -> PreflopEngine:
        data = json.loads(Path(path).read_text(encoding="utf-8"))
        return cls(range_tables=data)

    def _canonical_weights(self, game_type: str, key: str) -> dict[str, float]:
        cache_key = (game_type, key)
        if cache_key not in self._parsed_cache:
            gt = game_type if game_type in self._tables else "nlhe_hu"
            expr = self._tables[gt].get(key, "")
            if not expr:
                self._parsed_cache[cache_key] = {}
            else:
                hr = HandRange.from_notation(expr)
                self._parsed_cache[cache_key] = hr.summary_canonical()
        return self._parsed_cache[cache_key]

    def _count_preflop_raises(self, state: GameState) -> int:
        return sum(
            1
            for a in state.actions
            if a.street == Street.PREFLOP
            and a.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN)
        )

    def _count_early_folds(self, state: GameState) -> int:
        return sum(
            1
            for a in state.actions
            if a.street == Street.PREFLOP and a.action == ActionType.FOLD
        )

    def evaluate(
        self,
        state: GameState,
        rnr_p: float = 0.0,
        villain_bias: dict[str, float] | None = None,
    ) -> PreflopDecision:
        """Compute preflop mixed strategy with rake, stack depth, bunching, and optional RNR."""
        c1, c2 = card_from_str(state.hole_cards[0]), card_from_str(state.hole_cards[1])
        hand_name = canonical_hand_name(c1, c2)
        gt = "nlhe_hu" if len(state.seats) == 2 else "nlhe_6max"
        pos = state.position_name(state.hero_seat)
        raises = self._count_preflop_raises(state)
        early_folds = self._count_early_folds(state)
        to_call = state.to_call
        bb = state.big_blind
        eff_bb = state.effective_stack_bb

        # Economic & structural modifiers
        # 1. Rake penalty: high rake (>3%) compresses cold-calling and tightens marginal opens
        rake_call_penalty = min(0.25, state.rake_pct * 3.0) if state.rake_pct > 0 else 0.0
        # 2. Bunching effect in 6-max: each early fold enriches remaining hands in high cards
        bunching_tighten = 0.025 * early_folds if (gt == "nlhe_6max" and early_folds > 0) else 0.0
        # 3. Stack depth modifier
        if eff_bb < 55.0:
            stack_bucket = "short_40bb"
            spec_delta = -0.15 if hand_name in _SPECULATIVE_DEEP else 0.03
        elif eff_bb > 150.0:
            stack_bucket = "deep_200bb"
            spec_delta = 0.12 if hand_name in _SPECULATIVE_DEEP else 0.0
        else:
            stack_bucket = "std_100bb"
            spec_delta = 0.0

        # 4. Safe RNR preflop nudge (only when rnr_p > 0)
        rnr_open_delta = 0.0
        rnr_3bet_delta = 0.0
        if rnr_p > 0.0 and villain_bias:
            v_fold = villain_bias.get("fold", 0.45)
            # If opponent over-folds vs raises, nudge steals/3-bets up proportionally to rnr_p
            rnr_open_delta = rnr_p * max(-0.15, min(0.20, (v_fold - 0.45) * 0.6))
            rnr_3bet_delta = rnr_p * max(-0.12, min(0.18, (v_fold - 0.50) * 0.5))

        adjustments = {
            "stack_bucket": stack_bucket,
            "rake_call_penalty": round(rake_call_penalty, 4),
            "bunching_tighten": round(bunching_tighten, 4),
            "rnr_p": round(rnr_p, 4),
        }

        can_check = any(la.action == ActionType.CHECK for la in state.legal_actions)
        can_call = any(la.action == ActionType.CALL for la in state.legal_actions)
        can_raise = any(
            la.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN)
            for la in state.legal_actions
        )

        # Case 1: Unopened pot (raises == 0)
        if raises == 0:
            if to_call == 0.0 and can_check:
                p_raise = self._canonical_weights(gt, "BB_3bet").get(hand_name, 0.0)
                if p_raise > 0:
                    p_raise = max(0.0, min(1.0, p_raise + spec_delta + rnr_open_delta))
                if not can_raise:
                    p_raise = 0.0
                target_bb = 3.5 if eff_bb >= 80 else 3.0
                strat = self._normalize({"raise": p_raise, "check": 1.0 - p_raise})
                evs = {
                    "raise": round((p_raise - 0.35) * 1.2 * bb, 4),
                    "check": round(0.1 * bb, 4),
                }
                return PreflopDecision(strat, evs, f"{pos}_vs_limp", target_bb, adjustments)

            open_key = f"{pos}_open" if f"{pos}_open" in self._tables[gt] else "BTN_open"
            base_open = self._canonical_weights(gt, open_key).get(hand_name, 0.0)
            p_open = base_open
            if base_open > 0.0 or (rnr_open_delta > 0.05 and hand_name.endswith("s")):
                p_open = max(
                    0.0,
                    min(1.0, base_open + spec_delta - bunching_tighten - 0.4 * rake_call_penalty + rnr_open_delta),
                )
            target_bb = 2.5 if gt == "nlhe_hu" else (3.0 if pos == "SB" else 2.5)
            if not can_raise:
                p_open = 0.0
            if gt == "nlhe_hu" and pos == "BTN" and p_open == 0.0 and can_call and state.rake_pct < 0.03:
                p_limp = 0.15 if hand_name.endswith("s") else 0.0
                strat = self._normalize(
                    {"raise": p_open, "call": p_limp, "fold": max(0.0, 1.0 - p_open - p_limp)}
                )
            else:
                strat = self._normalize({"raise": p_open, "fold": 1.0 - p_open})
            evs = {
                "raise": round((p_open - 0.4) * 1.5 * bb, 4),
                "fold": 0.0,
            }
            return PreflopDecision(strat, evs, f"{pos}_rfi", target_bb, adjustments)

        # Case 2: Facing an open raise (raises == 1)
        if raises == 1:
            base_3bet = self._canonical_weights(gt, "BB_3bet").get(hand_name, 0.0) if can_raise else 0.0
            base_call = self._canonical_weights(gt, "BB_call_open").get(hand_name, 0.0) if can_call else 0.0
            # Under rake, compress marginal calls and shift part of playable suited hands into 3-bets
            p_call = max(0.0, min(1.0, base_call * (1.0 - rake_call_penalty) + spec_delta))
            p_3bet = (
                max(0.0, min(1.0, base_3bet + (0.3 * rake_call_penalty if base_3bet > 0 else 0.0) + rnr_3bet_delta))
                if can_raise
                else 0.0
            )
            if p_3bet + p_call > 1.0:
                p_call = max(0.0, 1.0 - p_3bet)
            p_fold = max(0.0, 1.0 - p_3bet - p_call)
            target_bb = max(3.2 * (state.current_bet / bb), 8.5 if eff_bb >= 80 else 7.0)
            strat = self._normalize({"raise": p_3bet, "call": p_call, "fold": p_fold})
            evs = {
                "raise": round((p_3bet - 0.3) * 2.5 * bb, 4),
                "call": round((p_call - 0.35) * 1.2 * bb, 4),
                "fold": 0.0,
            }
            return PreflopDecision(strat, evs, f"{pos}_vs_open", target_bb, adjustments)

        # Case 3: Facing 3-bet (raises == 2)
        if raises == 2:
            r4_key = "BTN_4bet" if gt == "nlhe_hu" else "default_4bet"
            c3_key = "BTN_call_3bet" if gt == "nlhe_hu" else "default_call_3bet"
            p_4bet = self._canonical_weights(gt, r4_key).get(hand_name, 0.0) if can_raise else 0.0
            p_call = (
                max(0.0, self._canonical_weights(gt, c3_key).get(hand_name, 0.0) * (1.0 - 0.6 * rake_call_penalty))
                if can_call
                else 0.0
            )
            if p_4bet + p_call > 1.0:
                p_call = max(0.0, 1.0 - p_4bet)
            p_fold = max(0.0, 1.0 - p_4bet - p_call)
            target_bb = max(2.4 * (state.current_bet / bb), 22.0)
            strat = self._normalize({"raise": p_4bet, "call": p_call, "fold": p_fold})
            evs = {
                "raise": round((p_4bet - 0.25) * 4.0 * bb, 4),
                "call": round((p_call - 0.3) * 2.0 * bb, 4),
                "fold": 0.0,
            }
            return PreflopDecision(strat, evs, f"{pos}_vs_3bet", target_bb, adjustments)

        # Case 4: Facing 4-bet+ (raises >= 3)
        p_5bet = (
            self._canonical_weights("nlhe_hu", "BB_5bet").get(hand_name, 0.0) if can_raise else 0.0
        )
        p_call = (
            self._canonical_weights("nlhe_hu", "BB_call_4bet").get(hand_name, 0.0) if can_call else 0.0
        )
        if p_5bet + p_call > 1.0:
            p_call = max(0.0, 1.0 - p_5bet)
        p_fold = max(0.0, 1.0 - p_5bet - p_call)
        target_bb = state.effective_stack_bb + (state.hero.committed_street / bb)
        strat = self._normalize({"raise": p_5bet, "call": p_call, "fold": p_fold})
        evs = {
            "raise": round((p_5bet - 0.2) * 8.0 * bb, 4),
            "call": round((p_call - 0.25) * 4.0 * bb, 4),
            "fold": 0.0,
        }
        return PreflopDecision(strat, evs, f"{pos}_vs_4bet_plus", target_bb, adjustments)

    def estimate_postflop_hu_ranges(
        self,
        state: GameState,
        dead_cards: set[int],
    ) -> tuple[HandRange, HandRange, str]:
        """Reconstruct approximate (oop_range, ip_range, pot_tag) for postflop HU solving."""
        gt = "nlhe_hu" if len(state.seats) == 2 else "nlhe_6max"
        pf_raises = self._count_preflop_raises(state)

        if pf_raises >= 3:
            oop_expr = (
                self._tables["nlhe_hu"]["BB_call_4bet"] + "," + self._tables["nlhe_hu"]["BB_5bet"]
            )
            ip_expr = self._tables["nlhe_hu"]["BTN_4bet"]
            tag = f"{gt}_4bp"
        elif pf_raises == 2:
            oop_expr = self._tables[gt]["BB_3bet"]
            ip_expr = self._tables["nlhe_hu"]["BTN_call_3bet"]
            tag = f"{gt}_3bp"
        elif pf_raises == 1:
            oop_expr = self._tables[gt]["BB_call_open"]
            ip_expr = self._tables[gt]["BTN_open"]
            tag = f"{gt}_srp"
        else:
            oop_expr = "22+,A2s+,K2s+,Q2s+,J4s+,T5s+,95s+,85s+,75s+,64s+,54s,A2o+,K5o+,Q7o+,J8o+,T8o+"
            ip_expr = oop_expr
            tag = f"{gt}_limp"

        oop_range = HandRange.from_notation(oop_expr, dead_cards=dead_cards)
        ip_range = HandRange.from_notation(ip_expr, dead_cards=dead_cards)

        # Bayesian postflop range narrowing based on prior postflop bets/raises/calls
        board_ints = [card_from_str(c) for c in state.board]
        if len(board_ints) >= 3:
            order = state.postflop_order()
            if len(order) == 2:
                oop_seat, ip_seat = order[0], order[1]
                oop_range = self._narrow_range_by_postflop_actions(
                    oop_range, board_ints, state, oop_seat
                )
                ip_range = self._narrow_range_by_postflop_actions(
                    ip_range, board_ints, state, ip_seat
                )

        hero_c1, hero_c2 = card_from_str(state.hole_cards[0]), card_from_str(state.hole_cards[1])
        hero_combo = (hero_c1, hero_c2) if hero_c1 < hero_c2 else (hero_c2, hero_c1)
        if state.hero_is_in_position:
            ip_range.weights[hero_combo] = max(ip_range.weights.get(hero_combo, 0.0), 0.25)
        else:
            oop_range.weights[hero_combo] = max(oop_range.weights.get(hero_combo, 0.0), 0.25)

        return oop_range, ip_range, tag

    @staticmethod
    def _narrow_range_by_postflop_actions(
        hr: HandRange,
        board_ints: list[int],
        state: GameState,
        seat: int,
    ) -> HandRange:
        """Apply smooth Bayesian strength-likelihood updates for prior postflop calls/bets/raises."""
        # Count actions taken on COMPLETED streets OR earlier on current street before current turn
        n_calls = 0
        n_aggs = 0
        for a in state.actions:
            if a.street == Street.PREFLOP or a.seat != seat:
                continue
            if a.action == ActionType.CALL:
                n_calls += 1
            elif a.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN):
                n_aggs += 1

        if n_calls == 0 and n_aggs == 0:
            return hr

        combos = list(hr.weights.keys())
        if len(combos) < 6:
            return hr

        # Rank every combo in the range by current-board showdown strength percentile
        b_tup = tuple(board_ints)
        scored = [(evaluate_hand((*c, *b_tup)), c) for c in combos]
        scored.sort(key=lambda t: t[0])
        denom = max(1, len(scored) - 1)
        pct_by_combo = {c: idx / denom for idx, (_, c) in enumerate(scored)}

        updated: dict[tuple[int, int], float] = {}
        for c, w in hr.weights.items():
            pct = pct_by_combo[c]
            lik = 1.0
            if n_calls > 0:
                lik *= (0.14 + 0.86 * (pct**1.35)) ** n_calls
            if n_aggs > 0:
                # Polarized continuation: strong made hands dominate, small balanced bluff tail kept
                lik *= (0.16 + 0.84 * (pct**2.1)) ** n_aggs
            nw = w * lik
            if nw > 1e-9:
                updated[c] = nw
        return HandRange(updated) if updated else hr

    @staticmethod
    def _normalize(raw: dict[str, float]) -> dict[str, float]:
        cleaned = {k: max(0.0, v) for k, v in raw.items() if v > 1e-9}
        total = sum(cleaned.values())
        if total <= 0.0:
            return {"fold": 1.0} if "fold" in raw else {"check": 1.0}
        return {k: v / total for k, v in cleaned.items()}
