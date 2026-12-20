"""3-Level Hierarchical Bayesian Opponent Modeler and Safe CS-RNR Gate.

Implements the statistical opponent modeling pipeline designed in:
    reports/Investigacion Estrategias y Datos para RTA Optimo en Cash Games NLHE.md

Architecture:
- Level 1 (Archetype Mixture): Exact Dirichlet-Multinomial log-likelihood over 6
  NLHE cash-game archetypes (GTO_Reg, TAG, LAG, Nit, Loose_Passive, Maniac).
- Level 2 (Per-Node Posteriors & Drift): Dirichlet-Multinomial Bayesian posterior
  blending the Level 1 archetype-mixture prior (pseudocount alpha_0) with EWMA
  node counts, paired with an anytime-valid Wilson confidence radius, KL divergence
  vs. GTO baseline, and L1 EWMA-vs-cumulative drift score.
- Level 3 (Confidence-Scheduled Safe RNR Gate): Maps certified statistical
  separation (TV distance > ci95_radius) to a bounded Restricted Nash Response
  weight rnr_p in [0, p_max], damped under gear-shifting drift and capped by a
  KL-divergence risk budget.
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Any

import numpy as np

from poketext.storage.db import (
    CANONICAL_NODES,
    SIZING_BUCKETS,
    PokerDatabase,
)

# Canonical legal action groups per behavioral node.
NODE_ACTIONS: dict[str, tuple[str, ...]] = {
    "preflop_rfi": ("fold", "call", "raise"),
    "preflop_vs_open": ("fold", "call", "raise"),
    "preflop_vs_3bet": ("fold", "call", "raise"),
    "flop_cbet": ("check", "bet"),
    "flop_vs_cbet": ("fold", "call", "raise"),
    "turn_barrel": ("check", "bet"),
    "turn_vs_bet": ("fold", "call", "raise"),
    "river_bet": ("check", "bet"),
    "river_vs_bet": ("fold", "call", "raise"),
}

_POSTFLOP_NODES: tuple[str, ...] = (
    "flop_cbet",
    "flop_vs_cbet",
    "turn_barrel",
    "turn_vs_bet",
    "river_bet",
    "river_vs_bet",
)

_FACING_BET_NODES: tuple[str, ...] = (
    "preflop_rfi",
    "preflop_vs_open",
    "preflop_vs_3bet",
    "flop_vs_cbet",
    "turn_vs_bet",
    "river_vs_bet",
)

ARCHETYPE_NAMES: tuple[str, ...] = (
    "GTO_Reg",
    "TAG",
    "LAG",
    "Nit",
    "Loose_Passive",
    "Maniac",
)

# Lightly informative cash-game pool prior centered safely on GTO_Reg.
ARCHETYPE_PRIORS: dict[str, float] = {
    "GTO_Reg": 0.22,
    "TAG": 0.20,
    "LAG": 0.16,
    "Nit": 0.14,
    "Loose_Passive": 0.18,
    "Maniac": 0.10,
}

# Calibrated NLHE cash-game action probability distributions across all 9 canonical nodes.
ARCHETYPES: dict[str, dict[str, dict[str, float]]] = {
    "GTO_Reg": {
        "preflop_rfi": {"fold": 0.68, "call": 0.04, "raise": 0.28},
        "preflop_vs_open": {"fold": 0.56, "call": 0.32, "raise": 0.12},
        "preflop_vs_3bet": {"fold": 0.52, "call": 0.34, "raise": 0.14},
        "flop_cbet": {"check": 0.45, "bet": 0.55},
        "flop_vs_cbet": {"fold": 0.38, "call": 0.48, "raise": 0.14},
        "turn_barrel": {"check": 0.48, "bet": 0.52},
        "turn_vs_bet": {"fold": 0.40, "call": 0.48, "raise": 0.12},
        "river_bet": {"check": 0.56, "bet": 0.44},
        "river_vs_bet": {"fold": 0.44, "call": 0.46, "raise": 0.10},
    },
    "TAG": {
        "preflop_rfi": {"fold": 0.76, "call": 0.02, "raise": 0.22},
        "preflop_vs_open": {"fold": 0.68, "call": 0.24, "raise": 0.08},
        "preflop_vs_3bet": {"fold": 0.62, "call": 0.27, "raise": 0.11},
        "flop_cbet": {"check": 0.34, "bet": 0.66},
        "flop_vs_cbet": {"fold": 0.48, "call": 0.44, "raise": 0.08},
        "turn_barrel": {"check": 0.44, "bet": 0.56},
        "turn_vs_bet": {"fold": 0.50, "call": 0.42, "raise": 0.08},
        "river_bet": {"check": 0.58, "bet": 0.42},
        "river_vs_bet": {"fold": 0.54, "call": 0.40, "raise": 0.06},
    },
    "LAG": {
        "preflop_rfi": {"fold": 0.56, "call": 0.06, "raise": 0.38},
        "preflop_vs_open": {"fold": 0.42, "call": 0.39, "raise": 0.19},
        "preflop_vs_3bet": {"fold": 0.40, "call": 0.39, "raise": 0.21},
        "flop_cbet": {"check": 0.26, "bet": 0.74},
        "flop_vs_cbet": {"fold": 0.29, "call": 0.49, "raise": 0.22},
        "turn_barrel": {"check": 0.32, "bet": 0.68},
        "turn_vs_bet": {"fold": 0.32, "call": 0.49, "raise": 0.19},
        "river_bet": {"check": 0.40, "bet": 0.60},
        "river_vs_bet": {"fold": 0.36, "call": 0.48, "raise": 0.16},
    },
    "Nit": {
        "preflop_rfi": {"fold": 0.84, "call": 0.02, "raise": 0.14},
        "preflop_vs_open": {"fold": 0.79, "call": 0.16, "raise": 0.05},
        "preflop_vs_3bet": {"fold": 0.75, "call": 0.18, "raise": 0.07},
        "flop_cbet": {"check": 0.55, "bet": 0.45},
        "flop_vs_cbet": {"fold": 0.64, "call": 0.30, "raise": 0.06},
        "turn_barrel": {"check": 0.64, "bet": 0.36},
        "turn_vs_bet": {"fold": 0.66, "call": 0.29, "raise": 0.05},
        "river_bet": {"check": 0.72, "bet": 0.28},
        "river_vs_bet": {"fold": 0.70, "call": 0.26, "raise": 0.04},
    },
    "Loose_Passive": {
        "preflop_rfi": {"fold": 0.42, "call": 0.44, "raise": 0.14},
        "preflop_vs_open": {"fold": 0.32, "call": 0.64, "raise": 0.04},
        "preflop_vs_3bet": {"fold": 0.35, "call": 0.61, "raise": 0.04},
        "flop_cbet": {"check": 0.68, "bet": 0.32},
        "flop_vs_cbet": {"fold": 0.24, "call": 0.71, "raise": 0.05},
        "turn_barrel": {"check": 0.72, "bet": 0.28},
        "turn_vs_bet": {"fold": 0.26, "call": 0.70, "raise": 0.04},
        "river_bet": {"check": 0.76, "bet": 0.24},
        "river_vs_bet": {"fold": 0.28, "call": 0.69, "raise": 0.03},
    },
    "Maniac": {
        "preflop_rfi": {"fold": 0.28, "call": 0.10, "raise": 0.62},
        "preflop_vs_open": {"fold": 0.24, "call": 0.44, "raise": 0.32},
        "preflop_vs_3bet": {"fold": 0.22, "call": 0.42, "raise": 0.36},
        "flop_cbet": {"check": 0.15, "bet": 0.85},
        "flop_vs_cbet": {"fold": 0.17, "call": 0.46, "raise": 0.37},
        "turn_barrel": {"check": 0.20, "bet": 0.80},
        "turn_vs_bet": {"fold": 0.18, "call": 0.48, "raise": 0.34},
        "river_bet": {"check": 0.26, "bet": 0.74},
        "river_vs_bet": {"fold": 0.22, "call": 0.48, "raise": 0.30},
    },
}

GTO_BASELINE: dict[str, dict[str, float]] = {
    node: dict(probs) for node, probs in ARCHETYPES["GTO_Reg"].items()
}


@dataclass(frozen=True)
class NodePosterior:
    """Level-2 Dirichlet-Multinomial posterior and uncertainty diagnostics for one node."""

    node_key: str
    prior: dict[str, float]
    posterior: dict[str, float]
    cumulative: dict[str, float]
    ewma: dict[str, float]
    gto_reference: dict[str, float]
    n_total: float
    n_ewma: float
    ci95_radius: float
    kl_divergence: float
    tv_distance: float
    drift_score: float

    def to_dict(self) -> dict[str, Any]:
        return {
            "node_key": self.node_key,
            "prior": {k: round(v, 6) for k, v in self.prior.items()},
            "posterior": {k: round(v, 6) for k, v in self.posterior.items()},
            "cumulative": {k: round(v, 6) for k, v in self.cumulative.items()},
            "ewma": {k: round(v, 6) for k, v in self.ewma.items()},
            "gto_reference": {k: round(v, 6) for k, v in self.gto_reference.items()},
            "n_total": round(self.n_total, 4),
            "n_ewma": round(self.n_ewma, 4),
            "ci95_radius": round(self.ci95_radius, 6),
            "kl_divergence": round(self.kl_divergence, 6),
            "tv_distance": round(self.tv_distance, 6),
            "drift_score": round(self.drift_score, 6),
        }


@dataclass(frozen=True)
class SizingTellSummary:
    """Showdown-censoring-aware summary of bet-sizing strength correlation."""

    sizing_bucket: str
    total_bets: int
    shown_count: int
    censored_count: int
    censoring_rate: float
    avg_shown_strength: float | None
    censoring_adjusted_strength: float | None
    tell_flag: str | None

    def to_dict(self) -> dict[str, Any]:
        return {
            "sizing_bucket": self.sizing_bucket,
            "total_bets": self.total_bets,
            "shown_count": self.shown_count,
            "censored_count": self.censored_count,
            "censoring_rate": round(self.censoring_rate, 6),
            "avg_shown_strength": (
                None if self.avg_shown_strength is None else round(self.avg_shown_strength, 6)
            ),
            "censoring_adjusted_strength": (
                None
                if self.censoring_adjusted_strength is None
                else round(self.censoring_adjusted_strength, 6)
            ),
            "tell_flag": self.tell_flag,
        }


@dataclass(frozen=True)
class RNRGuidance:
    """Level-3 Confidence-Scheduled Restricted Nash Response control output."""

    player_id: str
    node_key: str
    rnr_p: float
    villain_posterior: dict[str, float]
    gto_reference: dict[str, float]
    dominant_archetype: str
    confidence_gap: float
    drift_alert: str | None
    reason: str

    def to_dict(self) -> dict[str, Any]:
        return {
            "player_id": self.player_id,
            "node_key": self.node_key,
            "rnr_p": round(self.rnr_p, 6),
            "villain_posterior": {k: round(v, 6) for k, v in self.villain_posterior.items()},
            "gto_reference": {k: round(v, 6) for k, v in self.gto_reference.items()},
            "dominant_archetype": self.dominant_archetype,
            "confidence_gap": round(self.confidence_gap, 6),
            "drift_alert": self.drift_alert,
            "reason": self.reason,
        }


@dataclass(frozen=True)
class OpponentProfile:
    """Complete 3-level Bayesian behavioral profile for a tracked opponent."""

    player_id: str
    hands_played: int
    archetype_probs: dict[str, float]
    dominant_archetype: str
    archetype_confidence: float
    node_posteriors: dict[str, NodePosterior]
    hud_stats: dict[str, float]
    sizing_tells: dict[str, SizingTellSummary]
    drift_alert: str | None
    max_drift_score: float
    session_net_bb: float
    recent_net_bb_ewma: float
    big_pots_lost: int
    avg_decision_ms: float

    def to_dict(self) -> dict[str, Any]:
        return {
            "player_id": self.player_id,
            "hands_played": self.hands_played,
            "archetype_probs": {k: round(v, 6) for k, v in self.archetype_probs.items()},
            "dominant_archetype": self.dominant_archetype,
            "archetype_confidence": round(self.archetype_confidence, 6),
            "node_posteriors": {k: v.to_dict() for k, v in self.node_posteriors.items()},
            "hud_stats": {k: round(v, 6) for k, v in self.hud_stats.items()},
            "sizing_tells": {k: v.to_dict() for k, v in self.sizing_tells.items()},
            "drift_alert": self.drift_alert,
            "max_drift_score": round(self.max_drift_score, 6),
            "session_net_bb": round(self.session_net_bb, 4),
            "recent_net_bb_ewma": round(self.recent_net_bb_ewma, 4),
            "big_pots_lost": self.big_pots_lost,
            "avg_decision_ms": round(self.avg_decision_ms, 3),
        }


def _kl_divergence(p: dict[str, float], q: dict[str, float], actions: tuple[str, ...]) -> float:
    eps = 1e-12
    p_arr = np.array([max(eps, float(p.get(a, 0.0))) for a in actions], dtype=np.float64)
    q_arr = np.array([max(eps, float(q.get(a, 0.0))) for a in actions], dtype=np.float64)
    p_arr /= p_arr.sum()
    q_arr /= q_arr.sum()
    kl = float(np.sum(p_arr * np.log(p_arr / q_arr)))
    return max(0.0, kl)


def _tv_distance(p: dict[str, float], q: dict[str, float], actions: tuple[str, ...]) -> float:
    return 0.5 * sum(abs(float(p.get(a, 0.0)) - float(q.get(a, 0.0))) for a in actions)


def _l1_distance(p: dict[str, float], q: dict[str, float], actions: tuple[str, ...]) -> float:
    return sum(abs(float(p.get(a, 0.0)) - float(q.get(a, 0.0))) for a in actions)


def _anytime_wilson_radius(
    posterior: dict[str, float],
    actions: tuple[str, ...],
    n_eff: float,
) -> float:
    """Anytime-valid Wilson score confidence radius covering the full Wilson interval around p_hat.

    Uses an iterated-logarithm inflated 95% z-score so repeated peeking across
    hands controls false-positive RNR activation, and includes the exact Wilson
    center-shift term |p_hat - center| + half_width so [p_hat - r, p_hat + r]
    strictly covers the asymmetric Wilson interval even on tiny samples (e.g. n=5).
    """
    if n_eff <= 0.0:
        return 1.0

    # z^2 = z_{0.975}^2 + 1.5 * ln(1 + ln(1 + n_eff))
    z2 = 3.841458820694124 + 1.5 * math.log(1.0 + math.log(1.0 + n_eff))
    z = math.sqrt(z2)
    denom = 1.0 + z2 / n_eff

    worst_radius = 0.0
    for a in actions:
        p = max(0.0, min(1.0, float(posterior.get(a, 0.0))))
        center = (p + z2 / (2.0 * n_eff)) / denom
        half_width = (z * math.sqrt((p * (1.0 - p)) / n_eff + z2 / (4.0 * n_eff * n_eff))) / denom
        radius_a = abs(p - center) + half_width
        if radius_a > worst_radius:
            worst_radius = radius_a

    # Also compare with anytime-valid Hoeffding upper bound so radius stays strictly in [0, 1].
    hoeffding_av = math.sqrt((math.log(40.0) + math.log(1.0 + math.log(1.0 + n_eff))) / (2.0 * n_eff))
    return min(1.0, min(worst_radius, hoeffding_av))


class OpponentModeler:
    """3-Level Hierarchical Bayesian Opponent Modeler with Confidence-Scheduled RNR."""

    def __init__(
        self,
        db: PokerDatabase,
        prior_strength: float = 18.0,
        p_max: float = 0.65,
        kl_budget: float = 0.25,
        archetype_concentration: float = 60.0,
    ) -> None:
        if prior_strength <= 0.0:
            raise ValueError("prior_strength must be positive")
        if not (0.0 <= p_max <= 1.0):
            raise ValueError("p_max must be in [0, 1]")
        if kl_budget < 0.0:
            raise ValueError("kl_budget must be non-negative")
        if archetype_concentration <= 0.0:
            raise ValueError("archetype_concentration must be positive")

        self.db = db
        self.prior_strength = float(prior_strength)
        self.p_max = float(p_max)
        self.kl_budget = float(kl_budget)
        self.archetype_concentration = float(archetype_concentration)

    @staticmethod
    def _extract_node_counts(
        raw_node_stats: dict[str, dict[str, dict[str, float]]],
        node_key: str,
    ) -> tuple[dict[str, float], dict[str, float]]:
        actions = NODE_ACTIONS[node_key]
        raw = raw_node_stats.get(node_key, {})
        totals: dict[str, float] = {a: 0.0 for a in actions}
        ewmas: dict[str, float] = {a: 0.0 for a in actions}

        for ag, vals in raw.items():
            target = ag
            if target not in totals:
                # Gracefully map bet <-> raise if caller logged aggressive synonym.
                if target == "bet" and "raise" in totals:
                    target = "raise"
                elif target == "raise" and "bet" in totals:
                    target = "bet"
                elif target == "check" and "call" in totals:
                    target = "call"
                else:
                    continue
            totals[target] += max(0.0, float(vals.get("count_total", 0.0)))
            ewmas[target] += max(0.0, float(vals.get("count_ewma", 0.0)))
        return totals, ewmas

    def _compute_archetype_posteriors(
        self,
        node_counts: dict[str, tuple[dict[str, float], dict[str, float]]],
    ) -> tuple[dict[str, float], str]:
        """Level 1: Exact Dirichlet-Multinomial log-likelihood over all observed canonical nodes."""
        kappa = self.archetype_concentration
        log_posts: dict[str, float] = {}

        for arch in ARCHETYPE_NAMES:
            ll = math.log(max(1e-12, ARCHETYPE_PRIORS[arch]))
            arch_nodes = ARCHETYPES[arch]
            for node_key in CANONICAL_NODES:
                totals, _ = node_counts[node_key]
                n_node = sum(totals.values())
                if n_node <= 0.0:
                    continue
                theta = arch_nodes[node_key]
                actions = NODE_ACTIONS[node_key]
                # Exact Dirichlet-Multinomial marginal log-likelihood (Polya distribution),
                # omitting the data-only multinomial coefficient that cancels across archetypes.
                ll += math.lgamma(kappa) - math.lgamma(kappa + n_node)
                for a in actions:
                    c_a = totals[a]
                    if c_a > 0.0:
                        alpha_a = max(1e-6, kappa * theta[a])
                        ll += math.lgamma(alpha_a + c_a) - math.lgamma(alpha_a)
            log_posts[arch] = ll

        max_ll = max(log_posts.values())
        unnorm = {arch: math.exp(ll - max_ll) for arch, ll in log_posts.items()}
        z = sum(unnorm.values())
        probs = {arch: val / z for arch, val in unnorm.items()}
        dominant = max(ARCHETYPE_NAMES, key=lambda a: (probs[a], a == "GTO_Reg"))
        return probs, dominant

    def _compute_node_posterior(
        self,
        node_key: str,
        archetype_probs: dict[str, float],
        totals: dict[str, float],
        ewmas: dict[str, float],
    ) -> NodePosterior:
        """Level 2: Archetype-mixture prior + EWMA Dirichlet-Multinomial posterior."""
        actions = NODE_ACTIONS[node_key]
        gto = dict(GTO_BASELINE[node_key])

        # Weighted archetype mixture prior: sum_k P(arch=k | data) * theta_k[node]
        prior: dict[str, float] = {}
        for a in actions:
            prior[a] = sum(archetype_probs[k] * ARCHETYPES[k][node_key][a] for k in ARCHETYPE_NAMES)
        p_sum = sum(prior.values())
        if p_sum > 0.0:
            prior = {a: prior[a] / p_sum for a in actions}

        n_total = sum(totals.values())
        n_ewma = sum(ewmas.values())

        cumulative = {a: (totals[a] / n_total) for a in actions} if n_total > 0.0 else dict(prior)
        ewma_dist = {a: (ewmas[a] / n_ewma) for a in actions} if n_ewma > 0.0 else dict(prior)

        # Bayesian Dirichlet-Multinomial posterior blending prior pseudocounts alpha_0 with EWMA counts.
        alpha_0 = self.prior_strength
        denom = alpha_0 + n_ewma
        posterior = {a: (alpha_0 * prior[a] + ewmas[a]) / denom for a in actions}
        post_sum = sum(posterior.values())
        if post_sum > 0.0:
            posterior = {a: posterior[a] / post_sum for a in actions}

        drift_score = _l1_distance(ewma_dist, cumulative, actions) if (n_total > 0.0 and n_ewma > 0.0) else 0.0
        kl_div = _kl_divergence(posterior, gto, actions)
        tv_dist = _tv_distance(posterior, gto, actions)

        # Non-stationarity-aware effective sample size: equals n_total when stationary,
        # smoothly shrinks toward n_ewma when recent EWMA diverges from long-term cumulative.
        if n_total <= 0.0:
            ci95_radius = 1.0
        else:
            n_eff = n_ewma + max(0.0, n_total - n_ewma) * math.exp(-5.0 * drift_score)
            ci95_radius = _anytime_wilson_radius(posterior, actions, n_eff)

        return NodePosterior(
            node_key=node_key,
            prior=prior,
            posterior=posterior,
            cumulative=cumulative,
            ewma=ewma_dist,
            gto_reference=gto,
            n_total=n_total,
            n_ewma=n_ewma,
            ci95_radius=ci95_radius,
            kl_divergence=kl_div,
            tv_distance=tv_dist,
            drift_score=drift_score,
        )

    @staticmethod
    def _compute_hud_stats(
        session: dict[str, Any],
        node_counts: dict[str, tuple[dict[str, float], dict[str, float]]],
        node_posteriors: dict[str, NodePosterior],
    ) -> dict[str, float]:
        rfi_tot, _ = node_counts["preflop_rfi"]
        vso_tot, _ = node_counts["preflop_vs_open"]
        vs3_tot, _ = node_counts["preflop_vs_3bet"]
        fc_tot, _ = node_counts["flop_cbet"]
        fvsc_tot, _ = node_counts["flop_vs_cbet"]

        n_rfi = sum(rfi_tot.values())
        n_vso = sum(vso_tot.values())
        n_entry = n_rfi + n_vso

        if n_entry > 0.0:
            vpip = (rfi_tot["call"] + rfi_tot["raise"] + vso_tot["call"] + vso_tot["raise"]) / n_entry
            pfr = (rfi_tot["raise"] + vso_tot["raise"]) / n_entry
        else:
            p_rfi = node_posteriors["preflop_rfi"].posterior
            p_vso = node_posteriors["preflop_vs_open"].posterior
            vpip = 0.5 * ((p_rfi["call"] + p_rfi["raise"]) + (p_vso["call"] + p_vso["raise"]))
            pfr = 0.5 * (p_rfi["raise"] + p_vso["raise"])

        vpip_pfr_gap = max(0.0, vpip - pfr)

        three_bet = (
            (vso_tot["raise"] / n_vso)
            if n_vso > 0.0
            else node_posteriors["preflop_vs_open"].posterior["raise"]
        )

        n_vs3 = sum(vs3_tot.values())
        fold_to_3bet = (
            (vs3_tot["fold"] / n_vs3)
            if n_vs3 > 0.0
            else node_posteriors["preflop_vs_3bet"].posterior["fold"]
        )

        n_fc = sum(fc_tot.values())
        flop_cbet = (
            (fc_tot["bet"] / n_fc)
            if n_fc > 0.0
            else node_posteriors["flop_cbet"].posterior["bet"]
        )

        n_fvsc = sum(fvsc_tot.values())
        fold_to_flop_cbet = (
            (fvsc_tot["fold"] / n_fvsc)
            if n_fvsc > 0.0
            else node_posteriors["flop_vs_cbet"].posterior["fold"]
        )

        saw_flop = int(session.get("saw_flop", 0))
        showdowns = int(session.get("showdowns", 0))
        wtsd = min(1.0, showdowns / saw_flop) if saw_flop > 0 else 0.0

        postflop_agg = 0.0
        postflop_all = 0.0
        for nk in _POSTFLOP_NODES:
            tots, _ = node_counts[nk]
            postflop_agg += tots.get("bet", 0.0) + tots.get("raise", 0.0)
            postflop_all += sum(tots.values())
        if postflop_all > 0.0:
            agg_freq = postflop_agg / postflop_all
        else:
            agg_vals = [
                node_posteriors[nk].posterior.get("bet", 0.0)
                + node_posteriors[nk].posterior.get("raise", 0.0)
                for nk in _POSTFLOP_NODES
            ]
            agg_freq = sum(agg_vals) / len(agg_vals)

        return {
            "vpip": float(vpip),
            "pfr": float(pfr),
            "vpip_pfr_gap": float(vpip_pfr_gap),
            "three_bet": float(three_bet),
            "fold_to_3bet": float(fold_to_3bet),
            "flop_cbet": float(flop_cbet),
            "fold_to_flop_cbet": float(fold_to_flop_cbet),
            "wtsd": float(wtsd),
            "agg_freq": float(agg_freq),
        }

    @staticmethod
    def _compute_sizing_tells(
        raw_sizing_events: dict[str, dict[str, Any]],
    ) -> dict[str, SizingTellSummary]:
        summaries: dict[str, SizingTellSummary] = {}
        for bucket in SIZING_BUCKETS:
            ev = raw_sizing_events.get(bucket, {})
            total_bets = int(ev.get("total_bets", 0))
            shown_count = int(ev.get("shown_count", 0))
            censored_count = int(ev.get("censored_count", 0))
            strength_sum = float(ev.get("strength_sum", 0.0))

            censoring_rate = (censored_count / total_bets) if total_bets > 0 else 0.0
            if shown_count > 0:
                avg_strength: float | None = strength_sum / shown_count
                # Shrink observed showdown strength toward neutral 0.50 proportional to
                # censoring uncertainty and small sample size (prior weight = 5).
                reliability = (shown_count / (shown_count + 5.0)) * (1.0 - 0.5 * censoring_rate)
                adj_strength: float | None = 0.5 + reliability * (avg_strength - 0.5)
            else:
                avg_strength = None
                adj_strength = None

            # Strictly suppress tell_flag until shown_count >= 5 to prevent showdown-censoring overfitting.
            tell_flag: str | None = None
            if shown_count >= 5 and avg_strength is not None:
                if avg_strength >= 0.72:
                    tell_flag = "value_heavy"
                elif avg_strength <= 0.35:
                    tell_flag = "bluff_heavy"

            summaries[bucket] = SizingTellSummary(
                sizing_bucket=bucket,
                total_bets=total_bets,
                shown_count=shown_count,
                censored_count=censored_count,
                censoring_rate=censoring_rate,
                avg_shown_strength=avg_strength,
                censoring_adjusted_strength=adj_strength,
                tell_flag=tell_flag,
            )
        return summaries

    @staticmethod
    def _detect_drift(
        node_posteriors: dict[str, NodePosterior],
        session: dict[str, Any],
    ) -> tuple[str | None, float]:
        """Detect non-stationary opponent regime changes from EWMA vs cumulative divergence."""
        eligible = [
            np_node
            for np_node in node_posteriors.values()
            if np_node.n_total >= 15.0 and np_node.n_ewma >= 8.0
        ]
        if not eligible:
            max_any = max((n.drift_score for n in node_posteriors.values()), default=0.0)
            return None, max_any

        max_drift = max(n.drift_score for n in eligible)
        w_sum = sum(n.n_ewma for n in eligible)
        avg_drift = sum(n.n_ewma * n.drift_score for n in eligible) / w_sum

        agg_deltas = [
            (n.ewma.get("bet", 0.0) + n.ewma.get("raise", 0.0))
            - (n.cumulative.get("bet", 0.0) + n.cumulative.get("raise", 0.0))
            for n in eligible
        ]
        agg_delta = sum(n.n_ewma * d for n, d in zip(eligible, agg_deltas)) / w_sum
        max_agg_delta = max(agg_deltas, default=0.0)

        facing_eligible = [n for n in eligible if n.node_key in _FACING_BET_NODES]
        if facing_eligible:
            fw_sum = sum(n.n_ewma for n in facing_eligible)
            fold_deltas = [
                n.ewma.get("fold", 0.0) - n.cumulative.get("fold", 0.0)
                for n in facing_eligible
            ]
            fold_delta = sum(n.n_ewma * d for n, d in zip(facing_eligible, fold_deltas)) / fw_sum
            max_fold_delta = max(fold_deltas, default=0.0)
        else:
            fold_delta = 0.0
            max_fold_delta = 0.0

        big_pots_lost = int(session.get("big_pots_lost", 0))
        recent_pnl = float(session.get("recent_net_bb_ewma", 0.0))
        tilt_context = (big_pots_lost >= 1) or (recent_pnl <= -25.0)

        # Trigger drift when EWMA meaningfully departs from long-term cumulative behavior.
        drift_triggered = (
            (max_drift >= 0.28)
            or (avg_drift >= 0.20)
            or (tilt_context and (agg_delta >= 0.05 or max_agg_delta >= 0.10) and max_drift >= 0.20)
        )
        if not drift_triggered:
            return None, max_drift

        # Classify regime shift type.
        if (
            (tilt_context and (agg_delta >= 0.04 or max_agg_delta >= 0.09))
            or (max_agg_delta >= 0.14 and agg_delta >= 0.05)
            or (agg_delta >= 0.12)
        ):
            return "tilt_aggression_spike", max_drift
        if (
            fold_delta >= 0.08
            or (max_fold_delta >= 0.14 and fold_delta >= 0.05)
            or (agg_delta <= -0.12 and fold_delta >= 0.03)
        ):
            return "tightening_down", max_drift
        return "gear_shift", max_drift

    def get_profile(self, player_id: str) -> OpponentProfile:
        """Build the complete 3-level Bayesian OpponentProfile from persistent SQLite stats."""
        snap = self.db.get_player_snapshot(player_id)
        session = snap["session"]
        raw_node_stats = snap["node_stats"]

        node_counts: dict[str, tuple[dict[str, float], dict[str, float]]] = {
            nk: self._extract_node_counts(raw_node_stats, nk) for nk in CANONICAL_NODES
        }

        archetype_probs, dominant_archetype = self._compute_archetype_posteriors(node_counts)
        archetype_confidence = max(archetype_probs.values())

        node_posteriors: dict[str, NodePosterior] = {
            nk: self._compute_node_posterior(nk, archetype_probs, *node_counts[nk])
            for nk in CANONICAL_NODES
        }

        hud_stats = self._compute_hud_stats(session, node_counts, node_posteriors)
        sizing_tells = self._compute_sizing_tells(snap["sizing_events"])
        drift_alert, max_drift_score = self._detect_drift(node_posteriors, session)

        return OpponentProfile(
            player_id=str(player_id),
            hands_played=int(session["hands_played"]),
            archetype_probs=archetype_probs,
            dominant_archetype=dominant_archetype,
            archetype_confidence=archetype_confidence,
            node_posteriors=node_posteriors,
            hud_stats=hud_stats,
            sizing_tells=sizing_tells,
            drift_alert=drift_alert,
            max_drift_score=max_drift_score,
            session_net_bb=float(session["session_net_bb"]),
            recent_net_bb_ewma=float(session["recent_net_bb_ewma"]),
            big_pots_lost=int(session["big_pots_lost"]),
            avg_decision_ms=float(session["avg_decision_ms"]),
        )

    def get_rnr_guidance(
        self,
        player_id: str,
        node_key: str,
        kl_budget_remaining: float | None = None,
    ) -> RNRGuidance:
        """Level 3: Confidence-scheduled safe RNR gate for a target (player_id, node_key)."""
        profile = self.get_profile(player_id)
        if node_key not in profile.node_posteriors:
            return RNRGuidance(
                player_id=str(player_id),
                node_key=str(node_key),
                rnr_p=0.0,
                villain_posterior={},
                gto_reference={},
                dominant_archetype=profile.dominant_archetype,
                confidence_gap=-1.0,
                drift_alert=profile.drift_alert,
                reason=f"unknown_node_key:{node_key}",
            )

        node_post = profile.node_posteriors[node_key]
        deviation = node_post.tv_distance  # 0.5 * L1(posterior, gto)
        confidence_gap = deviation - node_post.ci95_radius
        budget = self.kl_budget if kl_budget_remaining is None else max(0.0, float(kl_budget_remaining))

        if node_post.n_total <= 0.0 or deviation <= node_post.ci95_radius:
            reason = (
                "no_observations_gto_anchor"
                if node_post.n_total <= 0.0
                else "within_ci95_gto_anchor"
            )
            return RNRGuidance(
                player_id=str(player_id),
                node_key=node_key,
                rnr_p=0.0,
                villain_posterior=dict(node_post.posterior),
                gto_reference=dict(node_post.gto_reference),
                dominant_archetype=profile.dominant_archetype,
                confidence_gap=confidence_gap,
                drift_alert=profile.drift_alert,
                reason=reason,
            )

        raw_p = min(self.p_max, max(0.0, (deviation - node_post.ci95_radius) / 0.25) * self.p_max)
        rnr_p = raw_p
        reasons: list[str] = ["certified_deviation"]

        if profile.drift_alert == "gear_shift":
            rnr_p *= 0.5
            reasons.append("gear_shift_damped")

        if budget <= 0.0:
            rnr_p = 0.0
            reasons.append("kl_budget_exhausted")
        elif node_post.kl_divergence > budget:
            rnr_p *= budget / node_post.kl_divergence
            reasons.append("kl_budget_scaled")

        rnr_p = max(0.0, min(self.p_max, rnr_p))

        return RNRGuidance(
            player_id=str(player_id),
            node_key=node_key,
            rnr_p=rnr_p,
            villain_posterior=dict(node_post.posterior),
            gto_reference=dict(node_post.gto_reference),
            dominant_archetype=profile.dominant_archetype,
            confidence_gap=confidence_gap,
            drift_alert=profile.drift_alert,
            reason="+".join(reasons),
        )
