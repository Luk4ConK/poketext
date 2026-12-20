"""Unit tests for exact hand evaluation, canonical hands, ranges, and pseudo-harmonic mapping."""

from __future__ import annotations

import itertools
import random
import unittest

from poketext.engine.cards import (
    ALL_COMBOS,
    canonical_hand_name,
    card_from_str,
    evaluate_hand,
    hand_category_name,
)
from poketext.engine.ranges import (
    HandRange,
    pseudo_harmonic_prob_lower,
    translate_off_tree_bet,
)


def _reference_5card_score(cards5: tuple[int, ...]) -> int:
    """Simple independent reference evaluator for exact 5-card hands."""
    ranks = sorted([c >> 2 for c in cards5], reverse=True)
    suits = [c & 3 for c in cards5]
    is_flush = len(set(suits)) == 1
    counts: dict[int, int] = {}
    for r in ranks:
        counts[r] = counts.get(r, 0) + 1
    ordered = sorted(counts.items(), key=lambda kv: (kv[1], kv[0]), reverse=True)
    unique_ranks = sorted(counts.keys(), reverse=True)

    is_straight = False
    straight_hi = -1
    if len(unique_ranks) == 5:
        if unique_ranks[0] - unique_ranks[4] == 4:
            is_straight = True
            straight_hi = unique_ranks[0]
        elif unique_ranks == [12, 3, 2, 1, 0]:
            is_straight = True
            straight_hi = 3

    def pack(cat: int, vals: list[int]) -> int:
        v = (vals + [0, 0, 0, 0, 0])[:5]
        return (cat << 20) | (v[0] << 16) | (v[1] << 12) | (v[2] << 8) | (v[3] << 4) | v[4]

    if is_straight and is_flush:
        return pack(8, [straight_hi])
    if ordered[0][1] == 4:
        return pack(7, [ordered[0][0], ordered[1][0]])
    if ordered[0][1] == 3 and ordered[1][1] == 2:
        return pack(6, [ordered[0][0], ordered[1][0]])
    if is_flush:
        return pack(5, ranks)
    if is_straight:
        return pack(4, [straight_hi])
    if ordered[0][1] == 3:
        return pack(3, [ordered[0][0], ordered[1][0], ordered[2][0]])
    if ordered[0][1] == 2 and ordered[1][1] == 2:
        return pack(2, [ordered[0][0], ordered[1][0], ordered[2][0]])
    if ordered[0][1] == 2:
        return pack(1, [ordered[0][0], ordered[1][0], ordered[2][0], ordered[3][0]])
    return pack(0, ranks)


class TestCardsAndRanges(unittest.TestCase):
    def test_canonical_169_partition_all_1326_combos(self) -> None:
        self.assertEqual(len(ALL_COMBOS), 1326)
        buckets: dict[str, int] = {}
        for c1, c2 in ALL_COMBOS:
            name = canonical_hand_name(c1, c2)
            buckets[name] = buckets.get(name, 0) + 1
        self.assertEqual(len(buckets), 169)
        self.assertEqual(buckets["AA"], 6)
        self.assertEqual(buckets["AKs"], 4)
        self.assertEqual(buckets["AKo"], 12)

    def test_7card_evaluator_matches_bruteforce_1000_random_hands(self) -> None:
        rng = random.Random(12345)
        for _ in range(1000):
            seven = rng.sample(range(52), 7)
            fast = evaluate_hand(seven)
            brute = max(_reference_5card_score(c5) for c5 in itertools.combinations(seven, 5))
            self.assertEqual(fast, brute, f"Mismatch on cards {seven}")

    def test_hand_category_edge_cases(self) -> None:
        wheel_sf = [card_from_str(c) for c in ("As", "2s", "3s", "4s", "5s", "Kd", "Qc")]
        royal_sf = [card_from_str(c) for c in ("As", "Ks", "Qs", "Js", "Ts", "2d", "3c")]
        two_trips = [card_from_str(c) for c in ("As", "Ad", "Ah", "Ks", "Kd", "Kh", "2c")]
        three_pairs = [card_from_str(c) for c in ("As", "Ad", "Ks", "Kd", "Qs", "Qd", "Jc")]

        self.assertEqual(hand_category_name(evaluate_hand(wheel_sf)), "Straight Flush")
        self.assertEqual(hand_category_name(evaluate_hand(royal_sf)), "Straight Flush")
        self.assertGreater(evaluate_hand(royal_sf), evaluate_hand(wheel_sf))
        self.assertEqual(hand_category_name(evaluate_hand(two_trips)), "Full House")
        self.assertEqual(hand_category_name(evaluate_hand(three_pairs)), "Two Pair")

        # Verify 3-pair uses Queen as kicker over Jack
        pair_j_kicker = [card_from_str(c) for c in ("As", "Ad", "Ks", "Kd", "Jc", "9d", "2h")]
        self.assertGreater(evaluate_hand(three_pairs), evaluate_hand(pair_j_kicker))

    def test_range_notation_parsing_and_card_removal(self) -> None:
        hr = HandRange.from_notation("QQ+,AKs,A5s:0.5,87s-T9s")
        # QQ+(18) + AKs(4) + A5s(4*0.5=2) + 87s,98s,T9s(12) = 36 weighted combos
        self.assertAlmostEqual(hr.total_combos(), 36.0, places=6)
        dead = {card_from_str("As")}
        hr_dead = hr.remove_dead(dead)
        # Removing As removes 3 AA combos, 1 AKs combo, 1 A5s combo (weight 0.5) => -4.5
        self.assertAlmostEqual(hr_dead.total_combos(), 31.5, places=6)

    def test_pseudo_harmonic_action_translation(self) -> None:
        # Exact formula check for x=0.75 between A=0.5 and B=1.0:
        # ((1.0 - 0.75) * 1.5) / (0.5 * 1.75) = 0.375 / 0.875 = 3/7
        p_low = pseudo_harmonic_prob_lower(0.75, 0.5, 1.0)
        self.assertAlmostEqual(p_low, 3.0 / 7.0, places=9)

        dist = translate_off_tree_bet(0.75, (0.33, 0.5, 1.0))
        self.assertAlmostEqual(dist[0.5], 3.0 / 7.0, places=9)
        self.assertAlmostEqual(dist[1.0], 4.0 / 7.0, places=9)
        self.assertAlmostEqual(sum(dist.values()), 1.0, places=9)

        # Boundary checks
        self.assertEqual(translate_off_tree_bet(0.2, (0.5, 1.0)), {0.5: 1.0})
        self.assertEqual(translate_off_tree_bet(2.5, (0.5, 1.0)), {1.0: 1.0})


if __name__ == "__main__":
    unittest.main()
