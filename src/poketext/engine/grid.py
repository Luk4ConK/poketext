"""13x13 canonical hand strategy grid aggregator for UI and CLI inspection."""

from __future__ import annotations

from collections import defaultdict
from typing import Any

from poketext.engine.cards import RANKS, canonical_hand_name
from poketext.engine.subgame_cfr import RiverSolveResult

RANKS_DESC = list(reversed(RANKS))  # ['A', 'K', 'Q', ..., '2']


def build_strategy_grid_13x13(res: RiverSolveResult) -> list[list[dict[str, Any]]]:
    """Aggregate combo-level solver outputs into a 13x13 poker hand matrix (A down to 2)."""
    combos = res.oop_combos if res.acting_player == 0 else res.ip_combos
    action_labels = [lbl for lbl, _ in res.root_actions]

    strat_sums: dict[str, list[float]] = defaultdict(lambda: [0.0] * len(action_labels))
    ev_sums: dict[str, float] = defaultdict(float)
    counts: dict[str, int] = defaultdict(int)

    for idx, (c1, c2) in enumerate(combos):
        name = canonical_hand_name(c1, c2)
        row_strat = res.root_strategy[idx]
        row_evs = res.root_action_evs[idx]
        combo_ev = float((row_strat * row_evs).sum())
        for a in range(len(action_labels)):
            strat_sums[name][a] += float(row_strat[a])
        ev_sums[name] += combo_ev
        counts[name] += 1

    grid: list[list[dict[str, Any]]] = []
    for r_idx, r_hi in enumerate(RANKS_DESC):
        row_cells: list[dict[str, Any]] = []
        for c_idx, r_lo in enumerate(RANKS_DESC):
            if r_idx == c_idx:
                hand = f"{r_hi}{r_lo}"
            elif r_idx < c_idx:
                hand = f"{r_hi}{r_lo}s"
            else:
                hand = f"{r_lo}{r_hi}o"

            cnt = counts.get(hand, 0)
            if cnt == 0:
                row_cells.append(
                    {
                        "hand": hand,
                        "in_range": False,
                        "combos": 0,
                        "strategy": {},
                        "ev": None,
                        "best_action": None,
                    }
                )
            else:
                avg_strat = {
                    action_labels[a]: round(strat_sums[hand][a] / cnt, 4)
                    for a in range(len(action_labels))
                }
                best_act = max(avg_strat.items(), key=lambda kv: kv[1])[0]
                row_cells.append(
                    {
                        "hand": hand,
                        "in_range": True,
                        "combos": cnt,
                        "strategy": avg_strat,
                        "ev": round(ev_sums[hand] / cnt, 3),
                        "best_action": best_act,
                    }
                )
        grid.append(row_cells)
    return grid
