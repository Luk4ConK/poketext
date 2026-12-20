"""Fast card encoding, exact 5/7-card hand evaluation, and equity computation.

Card encoding:
    card_id in 0..51
    rank = card_id // 4  (0='2', 1='3', ..., 8='T', 9='J', 10='Q', 11='K', 12='A')
    suit = card_id % 4   (0='c', 1='d', 2='h', 3='s')

Hand rank integer encoding (higher is strictly better):
    (category << 20) | (r0 << 16) | (r1 << 12) | (r2 << 8) | (r3 << 4) | r4
    categories:
        0 = High Card
        1 = One Pair
        2 = Two Pair
        3 = Three of a Kind
        4 = Straight
        5 = Flush
        6 = Full House
        7 = Four of a Kind
        8 = Straight Flush
"""

from __future__ import annotations

import itertools
import random
from typing import Iterable, Sequence

RANKS = "23456789TJQKA"
SUITS = "cdhs"
RANK_TO_INT = {ch: i for i, ch in enumerate(RANKS)}
SUIT_TO_INT = {ch: i for i, ch in enumerate(SUITS)}

# Precomputed highest straight top-rank (0..12, or -1 if none) for any 13-bit rank bitmask.
_STRAIGHT_HIGH_TABLE: list[int] = [-1] * 8192
for _mask in range(8192):
    _best = -1
    for _top in range(12, 3, -1):
        _pattern = 0b11111 << (_top - 4)
        if (_mask & _pattern) == _pattern:
            _best = _top
            break
    if _best == -1 and (_mask & 0b1000000001111) == 0b1000000001111:
        _best = 3  # Wheel A-2-3-4-5 -> high card is '5' (rank 3)
    _STRAIGHT_HIGH_TABLE[_mask] = _best

# Precomputed top-5 rank tiebreaker packing for any 13-bit mask with >=5 bits set.
_TOP5_TABLE: list[int] = [0] * 8192
_POPCOUNT_TABLE: list[int] = [bin(m).count("1") for m in range(8192)]
for _mask in range(8192):
    _found = []
    for _r in range(12, -1, -1):
        if _mask & (1 << _r):
            _found.append(_r)
            if len(_found) == 5:
                break
    while len(_found) < 5:
        _found.append(0)
    _TOP5_TABLE[_mask] = (
        (_found[0] << 16)
        | (_found[1] << 12)
        | (_found[2] << 8)
        | (_found[3] << 4)
        | _found[4]
    )

# Precomputed all 1,326 2-card starting combos (c1 < c2) and their canonical names.
ALL_COMBOS: tuple[tuple[int, int], ...] = tuple(itertools.combinations(range(52), 2))
COMBO_TO_INDEX: dict[tuple[int, int], int] = {c: i for i, c in enumerate(ALL_COMBOS)}


def card_from_str(card_str: str) -> int:
    s = card_str.strip()
    if len(s) != 2:
        raise ValueError(f"Invalid card string: {card_str!r}")
    r = RANK_TO_INT.get(s[0].upper())
    su = SUIT_TO_INT.get(s[1].lower())
    if r is None or su is None:
        raise ValueError(f"Invalid card string: {card_str!r}")
    return r * 4 + su


def card_to_str(card: int) -> str:
    if not (0 <= card < 52):
        raise ValueError(f"Card id out of range: {card}")
    return f"{RANKS[card >> 2]}{SUITS[card & 3]}"


def canonical_combo(c1: int, c2: int) -> tuple[int, int]:
    return (c1, c2) if c1 < c2 else (c2, c1)


def canonical_hand_name(c1: int, c2: int) -> str:
    """Map two card ints to one of the 169 canonical preflop labels (e.g. 'AKs', 'QQ', 'T9o')."""
    r1, s1 = c1 >> 2, c1 & 3
    r2, s2 = c2 >> 2, c2 & 3
    if r1 == r2:
        return f"{RANKS[r1]}{RANKS[r2]}"
    hi, lo = (r1, r2) if r1 > r2 else (r2, r1)
    suffix = "s" if s1 == s2 else "o"
    return f"{RANKS[hi]}{RANKS[lo]}{suffix}"


def combos_for_canonical(name: str) -> list[tuple[int, int]]:
    """Expand a canonical hand label ('AA', 'AKs', 'AKo', 'AK') into exact card pairs."""
    token = name.strip()
    if len(token) == 2:
        r1 = RANK_TO_INT[token[0].upper()]
        r2 = RANK_TO_INT[token[1].upper()]
        if r1 == r2:
            cards = [r1 * 4 + s for s in range(4)]
            return [canonical_combo(a, b) for a, b in itertools.combinations(cards, 2)]
        # Both suited and offsuit
        return [
            canonical_combo(r1 * 4 + s1, r2 * 4 + s2)
            for s1 in range(4)
            for s2 in range(4)
        ]
    if len(token) == 3:
        r1 = RANK_TO_INT[token[0].upper()]
        r2 = RANK_TO_INT[token[1].upper()]
        kind = token[2].lower()
        if r1 == r2:
            raise ValueError(f"Pocket pair cannot have suited/offsuit suffix: {name!r}")
        if kind == "s":
            return [canonical_combo(r1 * 4 + s, r2 * 4 + s) for s in range(4)]
        if kind == "o":
            return [
                canonical_combo(r1 * 4 + s1, r2 * 4 + s2)
                for s1 in range(4)
                for s2 in range(4)
                if s1 != s2
            ]
    raise ValueError(f"Invalid canonical hand label: {name!r}")


def evaluate_hand(cards: Sequence[int]) -> int:
    """Evaluate the exact best 5-card poker hand from 5, 6, or 7 cards.

    Returns an integer score where strictly higher values win.
    """
    n = len(cards)
    if n < 5 or n > 7:
        raise ValueError(f"evaluate_hand expects 5..7 cards, got {n}")

    suit_masks = [0, 0, 0, 0]
    rank_counts = [0] * 13
    rank_mask = 0

    for c in cards:
        r = c >> 2
        s = c & 3
        bit = 1 << r
        suit_masks[s] |= bit
        rank_mask |= bit
        rank_counts[r] += 1

    # 1. Check Flush / Straight Flush
    flush_mask = 0
    for sm in suit_masks:
        if _POPCOUNT_TABLE[sm] >= 5:
            flush_mask = sm
            break

    if flush_mask:
        sf_high = _STRAIGHT_HIGH_TABLE[flush_mask]
        if sf_high >= 0:
            return (8 << 20) | (sf_high << 16)

    # 2. Classify rank multiplicities from highest rank down
    quads = -1
    trips: list[int] = []
    pairs: list[int] = []
    singles: list[int] = []

    for r in range(12, -1, -1):
        cnt = rank_counts[r]
        if cnt == 4:
            quads = r
        elif cnt == 3:
            trips.append(r)
        elif cnt == 2:
            pairs.append(r)
        elif cnt == 1:
            singles.append(r)

    # 3. Four of a kind
    if quads >= 0:
        # Kicker is highest rank != quads present in hand
        kicker = 0
        for r in range(12, -1, -1):
            if r != quads and rank_counts[r] > 0:
                kicker = r
                break
        return (7 << 20) | (quads << 16) | (kicker << 12)

    # 4. Full house (3+2 or 3+3)
    if trips:
        top_trip = trips[0]
        second_rank = -1
        if len(trips) >= 2:
            second_rank = trips[1]
        if pairs and pairs[0] > second_rank:
            second_rank = pairs[0]
        if second_rank >= 0:
            return (6 << 20) | (top_trip << 16) | (second_rank << 12)

    # 5. Flush
    if flush_mask:
        return (5 << 20) | _TOP5_TABLE[flush_mask]

    # 6. Straight
    straight_high = _STRAIGHT_HIGH_TABLE[rank_mask]
    if straight_high >= 0:
        return (4 << 20) | (straight_high << 16)

    # 7. Three of a kind
    if trips:
        t = trips[0]
        k1 = singles[0]
        k2 = singles[1]
        return (3 << 20) | (t << 16) | (k1 << 12) | (k2 << 8)

    # 8. Two pair
    if len(pairs) >= 2:
        p1, p2 = pairs[0], pairs[1]
        kicker = singles[0] if singles else -1
        if len(pairs) >= 3 and pairs[2] > kicker:
            kicker = pairs[2]
        return (2 << 20) | (p1 << 16) | (p2 << 12) | (kicker << 8)

    # 9. One pair
    if pairs:
        p = pairs[0]
        return (1 << 20) | (p << 16) | (singles[0] << 12) | (singles[1] << 8) | (singles[2] << 4)

    # 10. High card
    return _TOP5_TABLE[rank_mask]


def hand_category_name(score: int) -> str:
    names = (
        "High Card",
        "One Pair",
        "Two Pair",
        "Three of a Kind",
        "Straight",
        "Flush",
        "Full House",
        "Four of a Kind",
        "Straight Flush",
    )
    return names[score >> 20]


def estimate_equity(
    hero_cards: tuple[int, int],
    board: Sequence[int],
    opponent_combos: Sequence[tuple[tuple[int, int], float]] | None = None,
    num_opponents: int = 1,
    samples: int = 400,
    rng: random.Random | None = None,
) -> float:
    """Estimate hero equity (0.0..1.0) against a weighted opponent range or random hands.

    On the river against a provided single-opponent range, evaluates EXACT equity.
    """
    gen = rng or random.Random(42)
    dead = set(hero_cards) | set(board)
    board_list = list(board)
    needed_board = 5 - len(board_list)

    # Exact river equity against weighted single-opponent range
    if needed_board == 0 and num_opponents == 1 and opponent_combos:
        hero_score = evaluate_hand((*hero_cards, *board_list))
        total_w = 0.0
        wins = 0.0
        for (o1, o2), w in opponent_combos:
            if w <= 0.0 or o1 in dead or o2 in dead:
                continue
            opp_score = evaluate_hand((o1, o2, *board_list))
            total_w += w
            if hero_score > opp_score:
                wins += w
            elif hero_score == opp_score:
                wins += 0.5 * w
        return wins / total_w if total_w > 0.0 else 0.5

    deck = [c for c in range(52) if c not in dead]

    # Filter opponent combos if provided
    valid_opp: list[tuple[int, int]] = []
    valid_weights: list[float] = []
    if opponent_combos and num_opponents == 1:
        for combo, w in opponent_combos:
            if w > 0.0 and combo[0] not in dead and combo[1] not in dead:
                valid_opp.append(combo)
                valid_weights.append(w)

    cum_weights: list[float] = []
    total_w = 0.0
    if valid_weights:
        for w in valid_weights:
            total_w += w
            cum_weights.append(total_w)

    equity_sum = 0.0
    valid_trials = 0

    for _ in range(samples):
        if valid_opp and num_opponents == 1:
            # Sample one opponent combo according to range weights
            pick = gen.random() * total_w
            lo, hi = 0, len(cum_weights) - 1
            while lo < hi:
                mid = (lo + hi) // 2
                if cum_weights[mid] < pick:
                    lo = mid + 1
                else:
                    hi = mid
            o1, o2 = valid_opp[lo]
            rem_deck = [c for c in deck if c != o1 and c != o2]
            runout = gen.sample(rem_deck, needed_board) if needed_board > 0 else []
            full_board = board_list + runout
            h_score = evaluate_hand((*hero_cards, *full_board))
            o_score = evaluate_hand((o1, o2, *full_board))
            if h_score > o_score:
                equity_sum += 1.0
            elif h_score == o_score:
                equity_sum += 0.5
            valid_trials += 1
        else:
            draw_n = needed_board + 2 * num_opponents
            if draw_n > len(deck):
                break
            drawn = gen.sample(deck, draw_n)
            full_board = board_list + drawn[:needed_board]
            h_score = evaluate_hand((*hero_cards, *full_board))
            best_opp = -1
            ties = 0
            lost = False
            idx = needed_board
            for _opp in range(num_opponents):
                o_score = evaluate_hand((drawn[idx], drawn[idx + 1], *full_board))
                idx += 2
                if o_score > h_score:
                    lost = True
                    break
                if o_score == h_score:
                    ties += 1
                if o_score > best_opp:
                    best_opp = o_score
            if not lost:
                equity_sum += 1.0 / (ties + 1)
            valid_trials += 1

    return equity_sum / valid_trials if valid_trials > 0 else 0.5


def dead_card_set(cards: Iterable[str]) -> set[int]:
    return {card_from_str(c) for c in cards}
