"""Statistical evaluation for human-vs-AI and agent-vs-agent poker benchmarks.

Implements:
- Raw bb/100 and 95% confidence intervals
- All-in EV adjusted bb/100
- Duplicate-match paired-difference estimator (cancels card-distribution variance)
- Unbiased AIVAT chance-correction estimator (martingale equity control variates)
- Sample-size / statistical power projections
"""

from __future__ import annotations

import math
from collections import defaultdict
from dataclasses import dataclass, field
from typing import Any, Sequence

import numpy as np


@dataclass(frozen=True)
class HandOutcome:
    hand_id: str
    deal_id: int
    seat_assignment: int  # 0: hero is BTN/IP, 1: hero is BB/OOP
    hero_net_bb: float
    all_in_ev_bb: float
    aivat_control_bb: float  # Zero-mean chance-luck control variate (subtracted from raw)
    final_street: str
    went_to_showdown: bool
    tiers_used: tuple[str, ...] = ()
    hero_latencies_ms: tuple[float, ...] = ()

    @property
    def aivat_net_bb(self) -> float:
        return self.hero_net_bb - self.aivat_control_bb

    def to_dict(self) -> dict[str, Any]:
        return {
            "hand_id": self.hand_id,
            "deal_id": self.deal_id,
            "seat_assignment": self.seat_assignment,
            "hero_net_bb": round(self.hero_net_bb, 4),
            "all_in_ev_bb": round(self.all_in_ev_bb, 4),
            "aivat_control_bb": round(self.aivat_control_bb, 4),
            "aivat_net_bb": round(self.aivat_net_bb, 4),
            "final_street": self.final_street,
            "went_to_showdown": self.went_to_showdown,
            "tiers_used": list(self.tiers_used),
            "hero_latencies_ms": [round(x, 3) for x in self.hero_latencies_ms],
        }


@dataclass(frozen=True)
class MetricEstimate:
    bb_per_100: float
    std_bb_per_100: float  # Standard deviation normalized per 100 hands (std_per_hand * 10)
    se_bb_per_100: float
    ci95_low: float
    ci95_high: float

    def to_dict(self) -> dict[str, float]:
        return {
            "bb_per_100": round(self.bb_per_100, 3),
            "std_bb_per_100": round(self.std_bb_per_100, 3),
            "se_bb_per_100": round(self.se_bb_per_100, 3),
            "ci95_low": round(self.ci95_low, 3),
            "ci95_high": round(self.ci95_high, 3),
        }


@dataclass(frozen=True)
class MatchSummary:
    hero_name: str
    villain_name: str
    hands: int
    duplicate_pairs: int
    raw: MetricEstimate
    all_in_ev: MetricEstimate
    duplicate_paired: MetricEstimate | None
    aivat: MetricEstimate
    aivat_duplicate_paired: MetricEstimate | None
    variance_reduction_aivat_vs_raw: float
    variance_reduction_dup_vs_raw: float | None
    latency_p50_ms: float
    latency_p95_ms: float
    tier_usage: dict[str, int] = field(default_factory=dict)
    ev_by_final_street: dict[str, float] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "hero_name": self.hero_name,
            "villain_name": self.villain_name,
            "hands": self.hands,
            "duplicate_pairs": self.duplicate_pairs,
            "raw": self.raw.to_dict(),
            "all_in_ev": self.all_in_ev.to_dict(),
            "duplicate_paired": None if self.duplicate_paired is None else self.duplicate_paired.to_dict(),
            "aivat": self.aivat.to_dict(),
            "aivat_duplicate_paired": (
                None if self.aivat_duplicate_paired is None else self.aivat_duplicate_paired.to_dict()
            ),
            "variance_reduction_aivat_vs_raw": round(self.variance_reduction_aivat_vs_raw, 3),
            "variance_reduction_dup_vs_raw": (
                None
                if self.variance_reduction_dup_vs_raw is None
                else round(self.variance_reduction_dup_vs_raw, 3)
            ),
            "latency_p50_ms": round(self.latency_p50_ms, 3),
            "latency_p95_ms": round(self.latency_p95_ms, 3),
            "tier_usage": self.tier_usage,
            "ev_by_final_street": {k: round(v, 3) for k, v in self.ev_by_final_street.items()},
        }


def _estimate_from_per_hand(values_bb: np.ndarray) -> MetricEstimate:
    n = int(values_bb.shape[0])
    if n == 0:
        return MetricEstimate(0.0, 0.0, 0.0, 0.0, 0.0)
    mean_h = float(np.mean(values_bb))
    std_h = float(np.std(values_bb, ddof=1)) if n > 1 else 0.0
    bb100 = 100.0 * mean_h
    std_bb100 = 10.0 * std_h  # std over 100 iid hands = sqrt(100) * std_h
    se_bb100 = 100.0 * (std_h / math.sqrt(n))
    z = 1.959963984540054
    return MetricEstimate(
        bb_per_100=bb100,
        std_bb_per_100=std_bb100,
        se_bb_per_100=se_bb100,
        ci95_low=bb100 - z * se_bb100,
        ci95_high=bb100 + z * se_bb100,
    )


def _estimate_from_paired_deals(pair_avg_bb: np.ndarray) -> MetricEstimate:
    """Estimate bb/100 from duplicate pairs where each entry is average of 2 mirrored hands."""
    m = int(pair_avg_bb.shape[0])
    if m == 0:
        return MetricEstimate(0.0, 0.0, 0.0, 0.0, 0.0)
    mean_h = float(np.mean(pair_avg_bb))
    std_pair_avg = float(np.std(pair_avg_bb, ddof=1)) if m > 1 else 0.0
    # 50 pairs = 100 hands -> std per 100 hands = sqrt(50) * std(2-hand average * 2)?
    # Specifically, sum of 100 hands = sum of 50 pairs of (2 * pair_avg),
    # so Var(100 hands) = 50 * Var(2 * pair_avg) = 200 * Var(pair_avg).
    std_bb100 = math.sqrt(200.0) * std_pair_avg
    se_bb100 = 100.0 * (std_pair_avg / math.sqrt(m))
    bb100 = 100.0 * mean_h
    z = 1.959963984540054
    return MetricEstimate(
        bb_per_100=bb100,
        std_bb_per_100=std_bb100,
        se_bb_per_100=se_bb100,
        ci95_low=bb100 - z * se_bb100,
        ci95_high=bb100 + z * se_bb100,
    )


def hands_required_for_significance(
    edge_bb_per_100: float,
    std_bb_per_100: float,
    z_alpha: float = 1.959963984540054,
) -> int:
    """Hands needed so the 95% confidence interval excludes zero: n = 100 * (z * sigma_100 / mu_100)^2."""
    if edge_bb_per_100 <= 0.0 or std_bb_per_100 <= 0.0:
        return 0
    return int(math.ceil(100.0 * ((z_alpha * std_bb_per_100 / edge_bb_per_100) ** 2)))


def summarize_match(
    outcomes: Sequence[HandOutcome],
    hero_name: str = "Hero",
    villain_name: str = "Villain",
) -> MatchSummary:
    raw_arr = np.array([o.hero_net_bb for o in outcomes], dtype=np.float64)
    aiev_arr = np.array([o.all_in_ev_bb for o in outcomes], dtype=np.float64)
    aivat_arr = np.array([o.aivat_net_bb for o in outcomes], dtype=np.float64)

    raw_est = _estimate_from_per_hand(raw_arr)
    aiev_est = _estimate_from_per_hand(aiev_arr)
    aivat_est = _estimate_from_per_hand(aivat_arr)

    # Group duplicate pairs by deal_id
    by_deal: dict[int, list[HandOutcome]] = defaultdict(list)
    for o in outcomes:
        by_deal[o.deal_id].append(o)

    paired_raw: list[float] = []
    paired_aivat: list[float] = []
    for pair in by_deal.values():
        if len(pair) == 2 and {pair[0].seat_assignment, pair[1].seat_assignment} == {0, 1}:
            paired_raw.append(0.5 * (pair[0].hero_net_bb + pair[1].hero_net_bb))
            paired_aivat.append(0.5 * (pair[0].aivat_net_bb + pair[1].aivat_net_bb))

    dup_est = _estimate_from_paired_deals(np.array(paired_raw, dtype=np.float64)) if paired_raw else None
    aivat_dup_est = (
        _estimate_from_paired_deals(np.array(paired_aivat, dtype=np.float64)) if paired_aivat else None
    )

    vr_aivat = (
        (raw_est.std_bb_per_100**2) / (aivat_est.std_bb_per_100**2)
        if aivat_est.std_bb_per_100 > 1e-9
        else 1.0
    )
    vr_dup = (
        (raw_est.std_bb_per_100**2) / (dup_est.std_bb_per_100**2)
        if (dup_est is not None and dup_est.std_bb_per_100 > 1e-9)
        else None
    )

    all_lat: list[float] = []
    tier_counts: dict[str, int] = defaultdict(int)
    by_street: dict[str, list[float]] = defaultdict(list)
    for o in outcomes:
        all_lat.extend(o.hero_latencies_ms)
        for t in o.tiers_used:
            tier_counts[t] += 1
        by_street[o.final_street].append(o.aivat_net_bb)

    all_lat.sort()
    n_lat = len(all_lat)
    p50 = all_lat[n_lat // 2] if n_lat else 0.0
    p95 = all_lat[min(n_lat - 1, int(0.95 * n_lat))] if n_lat else 0.0

    ev_by_street = {
        st: 100.0 * float(np.mean(vals)) for st, vals in by_street.items() if vals
    }

    return MatchSummary(
        hero_name=hero_name,
        villain_name=villain_name,
        hands=len(outcomes),
        duplicate_pairs=len(paired_raw),
        raw=raw_est,
        all_in_ev=aiev_est,
        duplicate_paired=dup_est,
        aivat=aivat_est,
        aivat_duplicate_paired=aivat_dup_est,
        variance_reduction_aivat_vs_raw=vr_aivat,
        variance_reduction_dup_vs_raw=vr_dup,
        latency_p50_ms=p50,
        latency_p95_ms=p95,
        tier_usage=dict(tier_counts),
        ev_by_final_street=ev_by_street,
    )
