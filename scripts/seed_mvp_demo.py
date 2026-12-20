"""Seed the Poketext MVP SQLite database with real A/B Duplicate+AIVAT benchmarks.

Runs controlled A/B experiments (Arm A: Pure GTO DCFR+ vs Arm B: Adaptive Safe RNR)
across multiple opponent archetypes (CallingStation, Nit, LAG, NonStationary Tilt)
using identical mirrored deals, saving full hand histories, player behavioral
profiles, and benchmark summaries into `data/poketext.db` and `benchmarks/`.
"""

from __future__ import annotations

import json
import sys
import time
from pathlib import Path

# Ensure `src` is importable when run directly
_ROOT = Path(__file__).resolve().parents[1]
if str(_ROOT / "src") not in sys.path:
    sys.path.insert(0, str(_ROOT / "src"))

from poketext.engine.postflop_solver import DepthLimitedPostflopSolver, PostflopDepthLimitedConfig
from poketext.engine.router import HybridDecisionRouter
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.evaluation.baselines import (
    CallingStationBaseline,
    LooseAggressiveBaseline,
    NitBaseline,
    NonStationaryTiltBaseline,
    RouterAgent,
    TightAggressiveBaseline,
)
from poketext.evaluation.match_runner import MatchConfig, run_duplicate_match
from poketext.modeling.opponent import OpponentModeler
from poketext.storage.db import PokerDatabase


def _make_router(modeler: OpponentModeler | None, enable_rnr: bool, seed: int) -> HybridDecisionRouter:
    return HybridDecisionRouter(
        river_solver=RiverDCFRSolver(
            RiverSolverConfig(iterations=100, time_budget_ms=250, max_combos_per_side=70)
        ),
        postflop_solver=DepthLimitedPostflopSolver(
            PostflopDepthLimitedConfig(
                flop_iterations=60,
                turn_iterations=80,
                flop_runouts=100,
                max_combos_per_side=50,
                time_budget_ms=250,
            )
        ),
        opponent_modeler=modeler,
        enable_rnr=enable_rnr,
        enable_depth_limited_postflop=True,
        sampling_mode="mixed",
        seed=seed,
        equity_samples=100,
    )


def run_seed(db_path: Path, deals_per_match: int = 50) -> dict:
    if db_path.exists():
        db_path.unlink()
    db = PokerDatabase(db_path)
    modeler = OpponentModeler(db)

    opponents = [
        ("calling_station", lambda s: CallingStationBaseline(seed=s, equity_samples=80)),
        ("nit", lambda s: NitBaseline(seed=s, equity_samples=80)),
        ("lag", lambda s: LooseAggressiveBaseline(seed=s, equity_samples=80)),
        ("tag", lambda s: TightAggressiveBaseline(seed=s, equity_samples=80)),
        (
            "tilt_drift",
            lambda s: NonStationaryTiltBaseline(
                switch_after_hands=max(30, deals_per_match), seed=s, equity_samples=80
            ),
        ),
    ]

    report: dict = {"db_path": str(db_path), "deals_per_match": deals_per_match, "experiments": []}
    t_all = time.perf_counter()

    for idx, (label, opp_factory) in enumerate(opponents):
        seed = 2026 + idx * 13
        # Arm A: Pure GTO DCFR+ (does NOT write to DB to keep villain profile clean for Arm B comparison)
        r_gto = _make_router(None, enable_rnr=False, seed=seed)
        hero_gto = RouterAgent(r_gto, agent_name="Poketext_GTO_Pure")
        vil_a = opp_factory(seed + 100)
        sum_a, _ = run_duplicate_match(
            hero_gto,
            vil_a,
            MatchConfig(
                num_deals=deals_per_match,
                duplicate=True,
                rake_pct=0.05,
                rake_cap_bb=3.0,
                seed=seed,
                aivat_mc_samples=120,
                table_id=f"ab_gto_{label}",
            ),
            db=None,
        )
        dict_a = sum_a.to_dict()
        dict_a["flop_cache_hits"] = r_gto.postflop_solver.cache_hits
        dict_a["flop_cache_misses"] = r_gto.postflop_solver.cache_misses
        db.record_benchmark_run(f"Arm A (GTO Puro) vs {label} ({sum_a.hands}h)", dict_a)

        # Arm B: Adaptive Bayesian RNR (persists every hand live to SQLite so modeler updates online!)
        r_rnr = _make_router(modeler, enable_rnr=True, seed=seed)
        hero_rnr = RouterAgent(r_rnr, agent_name="Poketext_Adaptive_RNR")
        vil_b = opp_factory(seed + 100)
        sum_b, _ = run_duplicate_match(
            hero_rnr,
            vil_b,
            MatchConfig(
                num_deals=deals_per_match,
                duplicate=True,
                rake_pct=0.05,
                rake_cap_bb=3.0,
                seed=seed,
                aivat_mc_samples=120,
                table_id=f"ab_rnr_{label}",
            ),
            db=db,
        )
        dict_b = sum_b.to_dict()
        dict_b["rnr_activations"] = r_rnr.metrics.rnr_activations
        dict_b["flop_cache_hits"] = r_rnr.postflop_solver.cache_hits
        dict_b["flop_cache_misses"] = r_rnr.postflop_solver.cache_misses
        db.record_benchmark_run(f"Arm B (RNR Adaptativo) vs {label} ({sum_b.hands}h)", dict_b)

        prof = modeler.get_profile(vil_b.name).to_dict()
        exp = {
            "opponent": label,
            "villain_id": vil_b.name,
            "arm_a_gto": dict_a,
            "arm_b_rnr": dict_b,
            "detected_archetype": prof["dominant_archetype"],
            "archetype_probs": prof["archetype_probs"],
            "drift_alert": prof["drift_alert"],
            "rnr_activations": r_rnr.metrics.rnr_activations,
        }
        report["experiments"].append(exp)
        print(
            f"[{label}] GTO AIVAT+Dup: {dict_a['aivat_duplicate_paired']['bb_per_100']:+.1f} bb/100 | "
            f"RNR AIVAT+Dup: {dict_b['aivat_duplicate_paired']['bb_per_100']:+.1f} bb/100 | "
            f"Arch: {prof['dominant_archetype']} | RNR acts: {r_rnr.metrics.rnr_activations} | "
            f"Drift: {prof['drift_alert']}"
        )

    report["elapsed_sec"] = round(time.perf_counter() - t_all, 2)
    out_json = _ROOT / "benchmarks" / "mvp_ab_suite_summary.json"
    out_json.parent.mkdir(parents=True, exist_ok=True)
    out_json.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    db.close()
    return report


if __name__ == "__main__":
    deals = int(sys.argv[1]) if len(sys.argv) > 1 else 50
    run_seed(_ROOT / "data" / "poketext.db", deals_per_match=deals)
