"""Range representation (1,326 combos), Bayesian updates, and pseudo-harmonic translation."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Iterable, Sequence

from poketext.engine.cards import (
    ALL_COMBOS,
    RANKS,
    RANK_TO_INT,
    canonical_combo,
    canonical_hand_name,
    combos_for_canonical,
)


def pseudo_harmonic_prob_lower(x: float, a: float, b: float) -> float:
    """Ganzfried & Sandholm (2013) pseudo-harmonic mapping probability to lower size A.

    Given an off-tree bet fraction x in [a, b] (relative to pot, where 0 <= a < b):
        f_{a,b}(x) = ((b - x) * (1 + a)) / ((b - a) * (1 + x))

    Returns probability in [0.0, 1.0] assigned to abstract size `a` (remainder goes to `b`).
    """
    if b <= a:
        raise ValueError(f"Upper bound b ({b}) must be > lower bound a ({a})")
    if x <= a:
        return 1.0
    if x >= b:
        return 0.0
    return ((b - x) * (1.0 + a)) / ((b - a) * (1.0 + x))


def translate_off_tree_bet(
    bet_fraction: float,
    abstract_fractions: Sequence[float],
) -> dict[float, float]:
    """Map an arbitrary pot-fraction bet size onto abstract solver sizes using pseudo-harmonic mapping."""
    if not abstract_fractions:
        raise ValueError("abstract_fractions must be non-empty")
    sizes = sorted(set(float(s) for s in abstract_fractions))
    if bet_fraction <= sizes[0]:
        return {sizes[0]: 1.0}
    if bet_fraction >= sizes[-1]:
        return {sizes[-1]: 1.0}
    for i in range(len(sizes) - 1):
        a, b = sizes[i], sizes[i + 1]
        if a <= bet_fraction <= b:
            if bet_fraction == a:
                return {a: 1.0}
            if bet_fraction == b:
                return {b: 1.0}
            p_low = pseudo_harmonic_prob_lower(bet_fraction, a, b)
            return {a: p_low, b: 1.0 - p_low}
    return {sizes[-1]: 1.0}


def _expand_token(token: str) -> list[tuple[tuple[int, int], float]]:
    """Expand a single poker range token like 'AKs', 'TT+', '88-JJ', 'AJo:0.5', 'KTs-KQs'."""
    t = token.strip()
    if not t:
        return []
    weight = 1.0
    if ":" in t:
        t, w_str = t.split(":", 1)
        weight = max(0.0, min(1.0, float(w_str)))
    if weight == 0.0:
        return []

    # Plus notation: '88+', 'ATs+', 'KJo+'
    if t.endswith("+"):
        base = t[:-1]
        if len(base) == 2 and base[0] == base[1]:
            r_lo = RANK_TO_INT[base[0].upper()]
            out: list[tuple[tuple[int, int], float]] = []
            for r in range(r_lo, 13):
                for c in combos_for_canonical(f"{RANKS[r]}{RANKS[r]}"):
                    out.append((c, weight))
            return out
        if len(base) in (2, 3):
            r_hi = RANK_TO_INT[base[0].upper()]
            r_lo = RANK_TO_INT[base[1].upper()]
            suffix = base[2].lower() if len(base) == 3 else ""
            out = []
            for r in range(r_lo, r_hi):
                for c in combos_for_canonical(f"{RANKS[r_hi]}{RANKS[r]}{suffix}"):
                    out.append((c, weight))
            return out
        raise ValueError(f"Unsupported plus-range token: {token!r}")

    # Dash notation: '77-TT', 'A2s-A5s', 'T9s-QJs'
    if "-" in t:
        left, right = t.split("-", 1)
        if len(left) == 2 and len(right) == 2 and left[0] == left[1] and right[0] == right[1]:
            r1 = RANK_TO_INT[left[0].upper()]
            r2 = RANK_TO_INT[right[0].upper()]
            lo, hi = min(r1, r2), max(r1, r2)
            out = []
            for r in range(lo, hi + 1):
                for c in combos_for_canonical(f"{RANKS[r]}{RANKS[r]}"):
                    out.append((c, weight))
            return out
        if len(left) == len(right) and len(left) in (2, 3):
            s_left = left[2].lower() if len(left) == 3 else ""
            s_right = right[2].lower() if len(right) == 3 else ""
            if s_left != s_right:
                raise ValueError(f"Mismatched suitedness in dash range: {token!r}")
            l0, l1 = RANK_TO_INT[left[0].upper()], RANK_TO_INT[left[1].upper()]
            r0, r1 = RANK_TO_INT[right[0].upper()], RANK_TO_INT[right[1].upper()]
            out = []
            if l0 == r0:
                lo, hi = min(l1, r1), max(l1, r1)
                for r in range(lo, hi + 1):
                    for c in combos_for_canonical(f"{RANKS[l0]}{RANKS[r]}{s_left}"):
                        out.append((c, weight))
                return out
            if (l0 - l1) == (r0 - r1):
                # Connectors / gappers e.g. 65s-JTs
                gap = l0 - l1
                lo, hi = min(l0, r0), max(l0, r0)
                for hi_r in range(lo, hi + 1):
                    lo_r = hi_r - gap
                    for c in combos_for_canonical(f"{RANKS[hi_r]}{RANKS[lo_r]}{s_left}"):
                        out.append((c, weight))
                return out
        raise ValueError(f"Unsupported dash-range token: {token!r}")

    return [(c, weight) for c in combos_for_canonical(t)]


@dataclass
class HandRange:
    """Weighted distribution over 2-card holding combos (subset of 1,326 combos)."""

    weights: dict[tuple[int, int], float] = field(default_factory=dict)

    @classmethod
    def uniform(cls, dead_cards: Iterable[int] = ()) -> HandRange:
        dead = set(dead_cards)
        return cls({c: 1.0 for c in ALL_COMBOS if c[0] not in dead and c[1] not in dead})

    @classmethod
    def from_notation(cls, expr: str, dead_cards: Iterable[int] = ()) -> HandRange:
        """Parse standard range syntax: e.g. 'AA-TT,AKs,AQs:0.5,KQs,76s-JTs'."""
        dead = set(dead_cards)
        weights: dict[tuple[int, int], float] = {}
        for tok in expr.split(","):
            for combo, w in _expand_token(tok):
                if combo[0] in dead or combo[1] in dead:
                    continue
                weights[combo] = max(weights.get(combo, 0.0), w)
        return cls(weights)

    @classmethod
    def from_canonical_probs(
        cls,
        probs: dict[str, float],
        dead_cards: Iterable[int] = (),
    ) -> HandRange:
        dead = set(dead_cards)
        weights: dict[tuple[int, int], float] = {}
        for name, w in probs.items():
            if w <= 0.0:
                continue
            for combo in combos_for_canonical(name):
                if combo[0] in dead or combo[1] in dead:
                    continue
                weights[combo] = float(w)
        return cls(weights)

    def remove_dead(self, dead_cards: Iterable[int]) -> HandRange:
        dead = set(dead_cards)
        return HandRange(
            {c: w for c, w in self.weights.items() if w > 0.0 and c[0] not in dead and c[1] not in dead}
        )

    def total_combos(self) -> float:
        return sum(self.weights.values())

    def normalized_items(self) -> list[tuple[tuple[int, int], float]]:
        total = self.total_combos()
        if total <= 0.0:
            return []
        return [(c, w / total) for c, w in self.weights.items() if w > 0.0]

    def bayesian_update(self, likelihoods: dict[tuple[int, int], float]) -> HandRange:
        """Multiply each combo weight by P(action | combo), preserving non-zero support."""
        updated: dict[tuple[int, int], float] = {}
        for c, w in self.weights.items():
            lk = likelihoods.get(c, 0.0)
            nw = w * lk
            if nw > 1e-12:
                updated[c] = nw
        if not updated:
            # Never collapse belief state to empty set (safety fallback to prior)
            return HandRange(dict(self.weights))
        return HandRange(updated)

    def weight_of(self, c1: int, c2: int) -> float:
        return self.weights.get(canonical_combo(c1, c2), 0.0)

    def summary_canonical(self) -> dict[str, float]:
        """Aggregate average weight per 169 canonical hand class."""
        sums: dict[str, float] = {}
        counts: dict[str, int] = {}
        for (c1, c2), w in self.weights.items():
            name = canonical_hand_name(c1, c2)
            sums[name] = sums.get(name, 0.0) + w
            counts[name] = counts.get(name, 0) + 1
        return {k: sums[k] / counts[k] for k in sums}
