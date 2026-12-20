"""Depth-Limited Flop & Turn DCFR+ Postflop Solver with 1,755 Isomorphic Flop Cache.

Solves 2-player Flop and Turn subgames in real time using:
- Native C++17 exact 44-river Turn equity matrices and sampled/exact Flop equity matrices
  (with seamless NumPy fallback if the native library is not compiled).
- Exact 1,755 suit-isomorphic flop canonicalization + thread-safe LRU strategy cache.
- Rake-aware payoffs and optional Restricted Nash Response (RNR) opponent bias.
"""

from __future__ import annotations

import random
import threading
import time
from collections import OrderedDict
from dataclasses import dataclass
from typing import Sequence

import numpy as np

from poketext.engine.cards import canonical_combo, evaluate_hand
from poketext.engine.isomorphism import canonicalize_flop
from poketext.engine.ranges import HandRange
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolveResult, RiverSolverConfig


@dataclass(frozen=True)
class PostflopDepthLimitedConfig:
    flop_bet_sizes_pot: tuple[float, ...] = (0.33, 0.75)
    turn_bet_sizes_pot: tuple[float, ...] = (0.50, 1.0)
    raise_sizes_pot: tuple[float, ...] = (1.0,)
    max_raises: int = 2
    flop_iterations: int = 120
    turn_iterations: int = 160
    target_exploitability_pct: float = 0.35
    flop_runouts: int = 180
    max_combos_per_side: int = 100
    time_budget_ms: int = 1200
    cache_capacity: int = 256


def _python_turn_expected_matrices(
    board4: Sequence[int],
    oop_combos: Sequence[tuple[int, int]],
    ip_combos: Sequence[tuple[int, int]],
) -> tuple[np.ndarray, np.ndarray]:
    """Pure-Python/NumPy exact 44-river-card expected win matrix fallback."""
    b4 = tuple(board4)
    dead_board = set(b4)
    rem_rivers = [c for c in range(52) if c not in dead_board]
    n0, n1 = len(oop_combos), len(ip_combos)

    o_c0 = np.array([c[0] for c in oop_combos], dtype=np.int16)[:, None]
    o_c1 = np.array([c[1] for c in oop_combos], dtype=np.int16)[:, None]
    i_c0 = np.array([c[0] for c in ip_combos], dtype=np.int16)[None, :]
    i_c1 = np.array([c[1] for c in ip_combos], dtype=np.int16)[None, :]
    overlap = (o_c0 == i_c0) | (o_c0 == i_c1) | (o_c1 == i_c0) | (o_c1 == i_c1)
    compat = (~overlap).astype(np.float64)

    win_sum = np.zeros((n0, n1), dtype=np.float64)
    count_sum = np.zeros((n0, n1), dtype=np.float64)

    for r_card in rem_rivers:
        b5 = (*b4, r_card)
        valid0 = np.array([r_card != c[0] and r_card != c[1] for c in oop_combos], dtype=bool)
        valid1 = np.array([r_card != c[0] and r_card != c[1] for c in ip_combos], dtype=bool)
        s0 = np.array(
            [evaluate_hand((*c, *b5)) if v else -1 for c, v in zip(oop_combos, valid0)],
            dtype=np.int64,
        )
        s1 = np.array(
            [evaluate_hand((*c, *b5)) if v else -1 for c, v in zip(ip_combos, valid1)],
            dtype=np.int64,
        )
        pair_valid = (~overlap) & valid0[:, None] & valid1[None, :]
        diff = s0[:, None] - s1[None, :]
        sign = np.where(diff > 0, 1.0, np.where(diff < 0, -1.0, 0.0))
        win_sum += np.where(pair_valid, sign, 0.0)
        count_sum += pair_valid.astype(np.float64)

    ev_win = np.where(count_sum > 0, win_sum / np.where(count_sum > 0, count_sum, 1.0), 0.0)
    return compat, compat * ev_win


def _python_flop_expected_matrices(
    board3: Sequence[int],
    oop_combos: Sequence[tuple[int, int]],
    ip_combos: Sequence[tuple[int, int]],
    max_runouts: int = 160,
    seed: int = 2026,
) -> tuple[np.ndarray, np.ndarray]:
    """Pure-Python/NumPy sampled (turn, river) expected win matrix fallback."""
    b3 = tuple(board3)
    dead_board = set(b3)
    rem = [c for c in range(52) if c not in dead_board]
    n0, n1 = len(oop_combos), len(ip_combos)

    o_c0 = np.array([c[0] for c in oop_combos], dtype=np.int16)[:, None]
    o_c1 = np.array([c[1] for c in oop_combos], dtype=np.int16)[:, None]
    i_c0 = np.array([c[0] for c in ip_combos], dtype=np.int16)[None, :]
    i_c1 = np.array([c[1] for c in ip_combos], dtype=np.int16)[None, :]
    overlap = (o_c0 == i_c0) | (o_c0 == i_c1) | (o_c1 == i_c0) | (o_c1 == i_c1)
    compat = (~overlap).astype(np.float64)

    rng = random.Random(seed)
    win_sum = np.zeros((n0, n1), dtype=np.float64)
    count_sum = np.zeros((n0, n1), dtype=np.float64)

    for _ in range(max_runouts):
        t_card, r_card = rng.sample(rem, 2)
        b5 = (*b3, t_card, r_card)
        valid0 = np.array(
            [t_card not in c and r_card not in c for c in oop_combos], dtype=bool
        )
        valid1 = np.array(
            [t_card not in c and r_card not in c for c in ip_combos], dtype=bool
        )
        s0 = np.array(
            [evaluate_hand((*c, *b5)) if v else -1 for c, v in zip(oop_combos, valid0)],
            dtype=np.int64,
        )
        s1 = np.array(
            [evaluate_hand((*c, *b5)) if v else -1 for c, v in zip(ip_combos, valid1)],
            dtype=np.int64,
        )
        pair_valid = (~overlap) & valid0[:, None] & valid1[None, :]
        diff = s0[:, None] - s1[None, :]
        sign = np.where(diff > 0, 1.0, np.where(diff < 0, -1.0, 0.0))
        win_sum += np.where(pair_valid, sign, 0.0)
        count_sum += pair_valid.astype(np.float64)

    ev_win = np.where(count_sum > 0, win_sum / np.where(count_sum > 0, count_sum, 1.0), 0.0)
    return compat, compat * ev_win


class DepthLimitedPostflopSolver:
    """Real-time depth-limited DCFR+ solver for Flop and Turn HU subgames."""

    def __init__(self, config: PostflopDepthLimitedConfig | None = None) -> None:
        self.config = config or PostflopDepthLimitedConfig()
        self._flop_cache: OrderedDict[tuple, RiverSolveResult] = OrderedDict()
        self._cache_lock = threading.Lock()
        self.cache_hits = 0
        self.cache_misses = 0

    def solve_turn(
        self,
        board4: Sequence[int],
        oop_range: HandRange,
        ip_range: HandRange,
        pot_before_turn: float,
        effective_stack: float,
        acting_player: int = 0,
        c0_init: float = 0.0,
        c1_init: float = 0.0,
        checks_in_row: int = 0,
        raises_so_far: int = 0,
        must_include_combo: tuple[int, int] | None = None,
        rake_pct: float = 0.0,
        rake_cap: float = 0.0,
        rnr_p: float = 0.0,
        villain_action_bias: dict[str, float] | None = None,
        villain_unopened_bias: dict[str, float] | None = None,
        time_budget_ms: int | None = None,
    ) -> RiverSolveResult:
        """Solve a Turn HU spot using exact 44-river-card expected win matrix + DCFR+."""
        t_start = time.perf_counter()
        if len(board4) != 4:
            raise ValueError(f"solve_turn expects 4 board cards, got {len(board4)}")

        dead = set(board4)
        oop_items = RiverDCFRSolver._prepare_range_items(
            oop_range,
            dead,
            self.config.max_combos_per_side,
            must_include_combo if acting_player == 0 else None,
            board=board4,
        )
        ip_items = RiverDCFRSolver._prepare_range_items(
            ip_range,
            dead,
            self.config.max_combos_per_side,
            must_include_combo if acting_player == 1 else None,
            board=board4,
        )
        oop_combos = tuple(c for c, _ in oop_items)
        ip_combos = tuple(c for c, _ in ip_items)
        w0 = np.array([w for _, w in oop_items], dtype=np.float64)
        w1 = np.array([w for _, w in ip_items], dtype=np.float64)

        compat, ev_win = self._turn_matrices(board4, oop_combos, ip_combos)

        solver = RiverDCFRSolver(
            RiverSolverConfig(
                bet_sizes_pot=self.config.turn_bet_sizes_pot,
                raise_sizes_pot=self.config.raise_sizes_pot,
                max_raises=self.config.max_raises,
                iterations=self.config.turn_iterations,
                target_exploitability_pct=self.config.target_exploitability_pct,
                check_every=40,
                time_budget_ms=time_budget_ms or self.config.time_budget_ms,
                max_combos_per_side=self.config.max_combos_per_side,
            )
        )
        return solver.solve_from_matrices(
            oop_combos=oop_combos,
            ip_combos=ip_combos,
            w0=w0,
            w1=w1,
            compat=compat,
            win_matrix=ev_win,
            pot_before_street=pot_before_turn,
            effective_stack=effective_stack,
            acting_player=acting_player,
            c0_init=c0_init,
            c1_init=c1_init,
            checks_in_row=checks_in_row,
            raises_so_far=raises_so_far,
            rake_pct=rake_pct,
            rake_cap=rake_cap,
            rnr_p=rnr_p,
            villain_action_bias=villain_action_bias,
            villain_unopened_bias=villain_unopened_bias,
            t_start=t_start,
        )

    def solve_flop(
        self,
        board3: Sequence[int],
        oop_range: HandRange,
        ip_range: HandRange,
        pot_before_flop: float,
        effective_stack: float,
        acting_player: int = 0,
        c0_init: float = 0.0,
        c1_init: float = 0.0,
        checks_in_row: int = 0,
        raises_so_far: int = 0,
        must_include_combo: tuple[int, int] | None = None,
        rake_pct: float = 0.0,
        rake_cap: float = 0.0,
        rnr_p: float = 0.0,
        villain_action_bias: dict[str, float] | None = None,
        villain_unopened_bias: dict[str, float] | None = None,
        time_budget_ms: int | None = None,
        range_tag: str = "default",
    ) -> tuple[RiverSolveResult, str, bool]:
        """Solve a Flop HU spot in pot-normalized canonical suit-isomorphic coordinates with LRU caching.

        Returns:
            (result_rescaled_to_original_pot_and_card_coords, canonical_flop_key, was_cache_hit)
        """
        t_start = time.perf_counter()
        if len(board3) != 3:
            raise ValueError(f"solve_flop expects 3 board cards, got {len(board3)}")
        if pot_before_flop <= 0.0:
            raise ValueError("pot_before_flop must be positive")

        iso = canonicalize_flop(board3)
        spr = effective_stack / pot_before_flop
        c0_norm = c0_init / pot_before_flop
        c1_norm = c1_init / pot_before_flop
        rake_cap_norm = rake_cap / pot_before_flop if rake_cap > 0.0 else 0.0

        cache_key = (
            iso.key,
            range_tag,
            round(spr, 1),
            acting_player,
            round(c0_norm, 2),
            round(c1_norm, 2),
            checks_in_row,
            raises_so_far,
            round(rake_pct, 3),
            round(rake_cap_norm, 2),
        )

        canon_oop = HandRange({iso.map_combo(c): w for c, w in oop_range.weights.items()})
        canon_ip = HandRange({iso.map_combo(c): w for c, w in ip_range.weights.items()})
        canon_must = iso.map_combo(must_include_combo) if must_include_combo is not None else None

        cached_res: RiverSolveResult | None = None
        if rnr_p <= 1e-9:
            with self._cache_lock:
                if cache_key in self._flop_cache:
                    cand = self._flop_cache[cache_key]
                    target_combos = cand.oop_combos if acting_player == 0 else cand.ip_combos
                    if canon_must is None or canon_must in target_combos:
                        self._flop_cache.move_to_end(cache_key)
                        self.cache_hits += 1
                        cached_res = cand

        if cached_res is not None:
            return self._unmap_and_rescale_result(cached_res, iso, pot_before_flop), iso.key, True

        self.cache_misses += 1
        dead = set(iso.canonical_cards)
        oop_items = RiverDCFRSolver._prepare_range_items(
            canon_oop,
            dead,
            self.config.max_combos_per_side,
            canon_must if acting_player == 0 else None,
            board=iso.canonical_cards,
        )
        ip_items = RiverDCFRSolver._prepare_range_items(
            canon_ip,
            dead,
            self.config.max_combos_per_side,
            canon_must if acting_player == 1 else None,
            board=iso.canonical_cards,
        )
        oop_combos = tuple(c for c, _ in oop_items)
        ip_combos = tuple(c for c, _ in ip_items)
        w0 = np.array([w for _, w in oop_items], dtype=np.float64)
        w1 = np.array([w for _, w in ip_items], dtype=np.float64)

        compat, ev_win = self._flop_matrices(iso.canonical_cards, oop_combos, ip_combos)

        solver = RiverDCFRSolver(
            RiverSolverConfig(
                bet_sizes_pot=self.config.flop_bet_sizes_pot,
                raise_sizes_pot=self.config.raise_sizes_pot,
                max_raises=self.config.max_raises,
                iterations=self.config.flop_iterations,
                target_exploitability_pct=self.config.target_exploitability_pct,
                check_every=40,
                time_budget_ms=time_budget_ms or self.config.time_budget_ms,
                max_combos_per_side=self.config.max_combos_per_side,
            )
        )
        # Solve in pot-normalized units (pot = 1.0) so cached trees rescale cleanly to any pot size!
        canon_res = solver.solve_from_matrices(
            oop_combos=oop_combos,
            ip_combos=ip_combos,
            w0=w0,
            w1=w1,
            compat=compat,
            win_matrix=ev_win,
            pot_before_street=1.0,
            effective_stack=spr,
            acting_player=acting_player,
            c0_init=c0_norm,
            c1_init=c1_norm,
            checks_in_row=checks_in_row,
            raises_so_far=raises_so_far,
            rake_pct=rake_pct,
            rake_cap=rake_cap_norm,
            rnr_p=rnr_p,
            villain_action_bias=villain_action_bias,
            villain_unopened_bias=villain_unopened_bias,
            t_start=t_start,
        )

        # Only cache pure-GTO solves whose range wasn't perturbed by forcing an off-range combo
        should_cache = rnr_p <= 1e-9 and (
            canon_must is None
            or (
                canon_must in canon_oop.weights
                if acting_player == 0
                else canon_must in canon_ip.weights
            )
        )
        if should_cache:
            with self._cache_lock:
                self._flop_cache[cache_key] = canon_res
                if len(self._flop_cache) > self.config.cache_capacity:
                    self._flop_cache.popitem(last=False)

        return self._unmap_and_rescale_result(canon_res, iso, pot_before_flop), iso.key, False

    @staticmethod
    def _unmap_and_rescale_result(
        res: RiverSolveResult, iso, pot_scale: float
    ) -> RiverSolveResult:
        return RiverSolveResult(
            acting_player=res.acting_player,
            root_actions=tuple((lbl, amt * pot_scale) for lbl, amt in res.root_actions),
            root_strategy=res.root_strategy,
            root_action_evs=res.root_action_evs * pot_scale,
            oop_combos=tuple(iso.unmap_combo(c) for c in res.oop_combos),
            ip_combos=tuple(iso.unmap_combo(c) for c in res.ip_combos),
            oop_ev=res.oop_ev * pot_scale,
            ip_ev=res.ip_ev * pot_scale,
            exploitability_chips=res.exploitability_chips * pot_scale,
            exploitability_pct_pot=res.exploitability_pct_pot,
            iterations_run=res.iterations_run,
            latency_ms=res.latency_ms,
            rnr_p=res.rnr_p,
            rnr_nodes_modeled=res.rnr_nodes_modeled,
            gto_safety_exploitability_pct=res.gto_safety_exploitability_pct,
            rake_pct=res.rake_pct,
            rake_cap=res.rake_cap * pot_scale,
            acting_weights=res.acting_weights,
        )

    def _turn_matrices(
        self,
        board4: Sequence[int],
        oop_combos: Sequence[tuple[int, int]],
        ip_combos: Sequence[tuple[int, int]],
    ) -> tuple[np.ndarray, np.ndarray]:
        try:
            from poketext.native import NATIVE_AVAILABLE, native_turn_expected_matrices

            if NATIVE_AVAILABLE:
                return native_turn_expected_matrices(board4, oop_combos, ip_combos)
        except ImportError:
            pass
        return _python_turn_expected_matrices(board4, oop_combos, ip_combos)

    def _flop_matrices(
        self,
        board3: Sequence[int],
        oop_combos: Sequence[tuple[int, int]],
        ip_combos: Sequence[tuple[int, int]],
    ) -> tuple[np.ndarray, np.ndarray]:
        try:
            from poketext.native import NATIVE_AVAILABLE, native_flop_expected_matrices

            if NATIVE_AVAILABLE:
                return native_flop_expected_matrices(
                    board3, oop_combos, ip_combos, max_runouts=self.config.flop_runouts, seed=2026
                )
        except ImportError:
            pass
        return _python_flop_expected_matrices(
            board3, oop_combos, ip_combos, max_runouts=min(120, self.config.flop_runouts), seed=2026
        )
