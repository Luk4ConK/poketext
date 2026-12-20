"""Agent interface and calibrated baseline opponents (TAG, LAG, Nit, CallingStation, TiltDrift, Random)."""

from __future__ import annotations

import random
import time
from abc import ABC, abstractmethod

from poketext.engine.cards import card_from_str, estimate_equity
from poketext.engine.router import HybridDecisionRouter
from poketext.protocol.schema import ActionType, DecisionResponse, GameState, LegalAction, Street


class PokerAgent(ABC):
    """Protocol-level agent interface (receives structured GameState, returns DecisionResponse)."""

    @property
    @abstractmethod
    def name(self) -> str:
        """Identifier used in benchmark logs and summaries."""

    @abstractmethod
    def act(self, state: GameState) -> DecisionResponse:
        """Choose an action given a validated GameState."""


class RouterAgent(PokerAgent):
    """Wraps a HybridDecisionRouter as a benchmarkable PokerAgent."""

    def __init__(self, router: HybridDecisionRouter, agent_name: str = "PoketextHybridDCFR") -> None:
        self.router = router
        self._name = agent_name

    @property
    def name(self) -> str:
        return self._name

    def act(self, state: GameState) -> DecisionResponse:
        return self.router.decide(state)


def _preflop_strength_score(c1: int, c2: int) -> float:
    """Quick Chen-inspired preflop strength score in [0, 1] for baseline opponents."""
    r1, s1 = c1 >> 2, c1 & 3
    r2, s2 = c2 >> 2, c2 & 3
    hi, lo = (r1, r2) if r1 >= r2 else (r2, r1)
    score = (hi + 2) / 14.0 * 0.55 + (lo + 2) / 14.0 * 0.25
    if r1 == r2:
        score += 0.28 + (hi / 12.0) * 0.12
    if s1 == s2:
        score += 0.08
    gap = hi - lo
    if gap == 1:
        score += 0.05
    elif gap == 2:
        score += 0.02
    elif gap >= 4:
        score -= 0.06
    return max(0.0, min(1.0, score))


class _HeuristicBaseline(PokerAgent):
    def __init__(
        self,
        agent_name: str,
        vpip_threshold: float,
        aggression: float,
        bluff_freq: float,
        call_looseness: float,
        seed: int = 101,
        equity_samples: int = 120,
    ) -> None:
        self._name = agent_name
        self.vpip_threshold = vpip_threshold
        self.aggression = aggression
        self.bluff_freq = bluff_freq
        self.call_looseness = call_looseness
        self.rng = random.Random(seed)
        self.equity_samples = equity_samples

    @property
    def name(self) -> str:
        return self._name

    def act(self, state: GameState) -> DecisionResponse:
        t0 = time.perf_counter()
        c1, c2 = card_from_str(state.hole_cards[0]), card_from_str(state.hole_cards[1])
        legal = {la.action: la for la in state.legal_actions}
        to_call = state.to_call
        pot = max(state.big_blind, state.pot)

        if state.street == Street.PREFLOP:
            strength = _preflop_strength_score(c1, c2)
        else:
            board = [card_from_str(c) for c in state.board]
            strength = estimate_equity(
                (c1, c2),
                board,
                num_opponents=max(1, len(state.active_seats) - 1),
                samples=self.equity_samples,
                rng=self.rng,
            )

        act_type, amount = self._pick_action(state, legal, strength, to_call, pot)
        return DecisionResponse(
            hand_id=state.hand_id,
            recommended_action=act_type,
            amount=amount,
            strategy={act_type.value: 1.0},
            action_evs={act_type.value: 0.0},
            engine_tier=f"baseline_{self._name}",
            latency_ms=(time.perf_counter() - t0) * 1000.0,
        )

    def _pick_action(
        self,
        state: GameState,
        legal: dict[ActionType, LegalAction],
        strength: float,
        to_call: float,
        pot: float,
    ) -> tuple[ActionType, float]:
        raise_la = legal.get(ActionType.RAISE) or legal.get(ActionType.BET) or legal.get(ActionType.ALL_IN)

        if to_call > 0:
            pot_odds = to_call / (pot + to_call)
            if raise_la is not None and (
                strength >= 0.78 - 0.12 * self.aggression
                or (self.rng.random() < self.bluff_freq * 0.45 and strength >= 0.30)
            ):
                target = state.current_bet + max(to_call, 0.75 * (pot + to_call))
                amt = max(raise_la.min_amount, min(raise_la.max_amount, target))
                return raise_la.action, round(amt, 4)
            call_cutoff = (
                self.vpip_threshold
                if state.street == Street.PREFLOP
                else max(0.05, pot_odds - self.call_looseness)
            )
            if ActionType.CALL in legal and strength >= call_cutoff:
                return ActionType.CALL, legal[ActionType.CALL].min_amount
            if ActionType.FOLD in legal:
                return ActionType.FOLD, 0.0
            first = next(iter(legal.values()))
            return first.action, first.min_amount

        bet_cutoff = 0.64 - 0.14 * self.aggression
        if raise_la is not None and (strength >= bet_cutoff or self.rng.random() < self.bluff_freq):
            size_mult = 2.5 * state.big_blind if state.street == Street.PREFLOP else 0.66 * pot
            target = state.hero.committed_street + size_mult
            amt = max(raise_la.min_amount, min(raise_la.max_amount, target))
            return raise_la.action, round(amt, 4)
        if ActionType.CHECK in legal:
            return ActionType.CHECK, 0.0
        first = next(iter(legal.values()))
        return first.action, first.min_amount


class TightAggressiveBaseline(_HeuristicBaseline):
    """Disciplined TAG opponent."""

    def __init__(self, seed: int = 101, equity_samples: int = 120) -> None:
        super().__init__(
            agent_name="TAG_Baseline",
            vpip_threshold=0.48,
            aggression=0.55,
            bluff_freq=0.14,
            call_looseness=0.02,
            seed=seed,
            equity_samples=equity_samples,
        )


class LooseAggressiveBaseline(_HeuristicBaseline):
    """Wide, high-aggression LAG opponent."""

    def __init__(self, seed: int = 202, equity_samples: int = 120) -> None:
        super().__init__(
            agent_name="LAG_Baseline",
            vpip_threshold=0.32,
            aggression=0.85,
            bluff_freq=0.32,
            call_looseness=0.06,
            seed=seed,
            equity_samples=equity_samples,
        )


class CallingStationBaseline(_HeuristicBaseline):
    """Passive loose caller (sanity check for value-betting edge & RNR bluff reduction)."""

    def __init__(self, seed: int = 303, equity_samples: int = 100) -> None:
        super().__init__(
            agent_name="CallingStation_Baseline",
            vpip_threshold=0.22,
            aggression=0.10,
            bluff_freq=0.03,
            call_looseness=0.22,
            seed=seed,
            equity_samples=equity_samples,
        )


class NitBaseline(_HeuristicBaseline):
    """Tight, risk-averse over-folder (tests RNR steal/bluff expansion)."""

    def __init__(self, seed: int = 355, equity_samples: int = 100) -> None:
        super().__init__(
            agent_name="Nit_Baseline",
            vpip_threshold=0.66,
            aggression=0.22,
            bluff_freq=0.03,
            call_looseness=-0.12,
            seed=seed,
            equity_samples=equity_samples,
        )


class NonStationaryTiltBaseline(PokerAgent):
    """Plays tight for the first `switch_after_hands` hands, then shifts into maniacal tilt."""

    def __init__(self, switch_after_hands: int = 60, seed: int = 505, equity_samples: int = 100) -> None:
        self._switch = switch_after_hands
        self._seen_hands: set[str] = set()
        self._nit = NitBaseline(seed=seed, equity_samples=equity_samples)
        self._maniac = _HeuristicBaseline(
            agent_name="Tilted_Maniac",
            vpip_threshold=0.18,
            aggression=0.95,
            bluff_freq=0.48,
            call_looseness=0.18,
            seed=seed + 1,
            equity_samples=equity_samples,
        )

    @property
    def name(self) -> str:
        return "NonStationary_Tilt_Baseline"

    def act(self, state: GameState) -> DecisionResponse:
        self._seen_hands.add(state.hand_id)
        if len(self._seen_hands) <= self._switch:
            return self._nit.act(state)
        return self._maniac.act(state)


class RandomLegalBaseline(PokerAgent):
    """Uniform random legal-action opponent (smoke-test control)."""

    def __init__(self, seed: int = 404) -> None:
        self.rng = random.Random(seed)

    @property
    def name(self) -> str:
        return "RandomLegal_Baseline"

    def act(self, state: GameState) -> DecisionResponse:
        la = self.rng.choice(state.legal_actions)
        if la.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN):
            amt = round(la.min_amount + self.rng.random() * max(0.0, la.max_amount - la.min_amount), 4)
        else:
            amt = la.min_amount
        return DecisionResponse(
            hand_id=state.hand_id,
            recommended_action=la.action,
            amount=amt,
            strategy={la.action.value: 1.0},
            action_evs={},
            engine_tier="baseline_random",
        )
