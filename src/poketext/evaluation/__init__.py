"""Duplicate Match arena, baseline opponents, and AIVAT statistical evaluation."""

from poketext.evaluation.baselines import (
    CallingStationBaseline,
    LooseAggressiveBaseline,
    NitBaseline,
    NonStationaryTiltBaseline,
    PokerAgent,
    RandomLegalBaseline,
    RouterAgent,
    TightAggressiveBaseline,
)
from poketext.evaluation.match_runner import MatchConfig, run_duplicate_match
from poketext.evaluation.stats import HandOutcome, MatchSummary, summarize_match

__all__ = [
    "CallingStationBaseline",
    "HandOutcome",
    "LooseAggressiveBaseline",
    "MatchConfig",
    "MatchSummary",
    "NitBaseline",
    "NonStationaryTiltBaseline",
    "PokerAgent",
    "RandomLegalBaseline",
    "RouterAgent",
    "TightAggressiveBaseline",
    "run_duplicate_match",
    "summarize_match",
]
