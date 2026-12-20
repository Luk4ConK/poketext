"""Exact 1,755 Isomorphic Flop Canonicalizer.

Maps any of the C(52, 3) = 22,100 physical 3-card flops onto its unique
suit-isomorphic representative (exactly 1,755 distinct classes) and provides
lossless forward/inverse suit permutations for transforming hole cards and ranges.
"""

from __future__ import annotations

import itertools
from dataclasses import dataclass
from typing import Sequence

from poketext.engine.cards import canonical_combo, card_to_str

_ALL_SUIT_PERMS: tuple[tuple[int, int, int, int], ...] = tuple(
    itertools.permutations((0, 1, 2, 3))
)


@dataclass(frozen=True)
class CanonicalFlop:
    """Canonical representation of a 3-card flop under suit isomorphism."""

    canonical_cards: tuple[int, int, int]
    suit_perm: tuple[int, int, int, int]  # maps original suit s -> canonical suit suit_perm[s]
    inv_suit_perm: tuple[int, int, int, int]  # maps canonical suit c -> original suit
    texture: str  # "monotone", "two_tone", "rainbow"
    paired: str  # "trips", "paired", "unpaired"

    @property
    def key(self) -> str:
        return "".join(card_to_str(c) for c in self.canonical_cards)

    def map_card(self, card: int) -> int:
        return ((card >> 2) << 2) | self.suit_perm[card & 3]

    def unmap_card(self, card: int) -> int:
        return ((card >> 2) << 2) | self.inv_suit_perm[card & 3]

    def map_combo(self, combo: tuple[int, int]) -> tuple[int, int]:
        return canonical_combo(self.map_card(combo[0]), self.map_card(combo[1]))

    def unmap_combo(self, combo: tuple[int, int]) -> tuple[int, int]:
        return canonical_combo(self.unmap_card(combo[0]), self.unmap_card(combo[1]))


def canonicalize_flop(board3: Sequence[int]) -> CanonicalFlop:
    """Compute the exact unique suit-isomorphic representative for a 3-card flop."""
    if len(board3) != 3:
        raise ValueError(f"canonicalize_flop expects 3 cards, got {len(board3)}")
    c0, c1, c2 = int(board3[0]), int(board3[1]), int(board3[2])
    if len({c0, c1, c2}) != 3:
        raise ValueError(f"Duplicate cards in flop: {board3}")

    ranks = (c0 >> 2, c1 >> 2, c2 >> 2)
    suits = (c0 & 3, c1 & 3, c2 & 3)

    best_tuple: tuple[int, int, int] | None = None
    best_perm: tuple[int, int, int, int] = (0, 1, 2, 3)

    for perm in _ALL_SUIT_PERMS:
        mapped = sorted(
            (
                (ranks[0] << 2) | perm[suits[0]],
                (ranks[1] << 2) | perm[suits[1]],
                (ranks[2] << 2) | perm[suits[2]],
            ),
            reverse=True,
        )
        tup = (mapped[0], mapped[1], mapped[2])
        if best_tuple is None or tup < best_tuple:
            best_tuple = tup
            best_perm = perm

    assert best_tuple is not None
    inv = [0, 0, 0, 0]
    for orig_s, canon_s in enumerate(best_perm):
        inv[canon_s] = orig_s

    n_suits = len(set(suits))
    texture = "monotone" if n_suits == 1 else ("two_tone" if n_suits == 2 else "rainbow")
    n_ranks = len(set(ranks))
    paired = "trips" if n_ranks == 1 else ("paired" if n_ranks == 2 else "unpaired")

    return CanonicalFlop(
        canonical_cards=best_tuple,
        suit_perm=best_perm,
        inv_suit_perm=(inv[0], inv[1], inv[2], inv[3]),
        texture=texture,
        paired=paired,
    )
