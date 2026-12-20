"""Vectorized Discounted CFR+ (DCFR+) Subgame Solver with Rake and Safe RNR.

Computes Nash-equilibrium (GTO) OR Restricted Nash Response (RNR) mixed
strategies, exact per-action EVs, and exact exploitability (% of pot) for any
2-player No-Limit Hold'em subgame:
- Exact River solving (binary showdown matrix W in {-1, 0, +1})
- Depth-limited Turn / Flop solving (continuous expected win matrix E[W] in [-1, +1])

Features:
- Rake-aware showdown payoffs: rake = min(total_pot * rake_pct, rake_cap)
- Restricted Nash Response (Johanson, Zinkevich & Bowling, NIPS 2007):
  With rnr_p in (0, 1], opponent plays (1 - rnr_p) * sigma_cfr + rnr_p * sigma_model,
  yielding an optimal safe counter-strategy plus an exact GTO worst-case Safety Certificate!
- Alternating DCFR+ (alpha=1.5, negative-regret clamping, gamma=2.0).
"""

from __future__ import annotations

import time
from dataclasses import dataclass, field
from typing import Sequence

import numpy as np

from poketext.engine.cards import canonical_combo, evaluate_hand
from poketext.engine.ranges import HandRange


@dataclass(frozen=True)
class RiverSolverConfig:
    """Action abstraction and convergence settings for DCFR+ subgame solving."""

    bet_sizes_pot: tuple[float, ...] = (0.5, 1.0)
    raise_sizes_pot: tuple[float, ...] = (1.0,)
    include_all_in: bool = True
    all_in_spr_threshold: float = 2.0
    max_raises: int = 2
    iterations: int = 250
    target_exploitability_pct: float = 0.25
    check_every: int = 50
    time_budget_ms: int = 2000
    dcfr_alpha: float = 1.5
    dcfr_beta: float = -100.0  # <= -50 activates DCFR+ negative regret clamping (fastest convergence)
    dcfr_gamma: float = 2.0
    max_combos_per_side: int = 220


@dataclass
class _Node:
    kind: str  # "decision", "fold", "showdown"
    player: int  # Acting player for "decision"; folding player for "fold"; -1 for "showdown"
    c0: float  # Street chips committed by OOP (player 0)
    c1: float  # Street chips committed by IP (player 1)
    actions: list[tuple[str, float]] = field(default_factory=list)  # (label, street_commit_target)
    children: list[_Node] = field(default_factory=list)
    regret_sum: np.ndarray | None = None  # shape (N_p, num_actions)
    strategy_sum: np.ndarray | None = None  # shape (N_p, num_actions)
    model_strategy: np.ndarray | None = None  # Optional RNR biased opponent strategy (N_p, num_actions)


@dataclass(frozen=True)
class RiverSolveResult:
    """Output of solving a 2-player NLHE subgame (GTO or RNR)."""

    acting_player: int  # 0 = OOP, 1 = IP
    root_actions: tuple[tuple[str, float], ...]
    root_strategy: np.ndarray  # shape (N_acting, num_actions)
    root_action_evs: np.ndarray  # shape (N_acting, num_actions) conditional EV per combo
    oop_combos: tuple[tuple[int, int], ...]
    ip_combos: tuple[tuple[int, int], ...]
    oop_ev: float
    ip_ev: float
    exploitability_chips: float
    exploitability_pct_pot: float
    iterations_run: int
    latency_ms: float
    rnr_p: float = 0.0
    rnr_nodes_modeled: int = 0
    gto_safety_exploitability_pct: float | None = None
    rake_pct: float = 0.0
    rake_cap: float = 0.0
    acting_weights: np.ndarray | None = None

    def combo_decision(self, combo: tuple[int, int]) -> tuple[dict[str, float], dict[str, float]]:
        """Look up exact mixed strategy and per-action EVs for a specific 2-card holding."""
        c = canonical_combo(combo[0], combo[1])
        combos = self.oop_combos if self.acting_player == 0 else self.ip_combos
        try:
            idx = combos.index(c)
        except ValueError as exc:
            raise KeyError(f"Combo {c} not present in solved range") from exc
        strat = {
            label: float(self.root_strategy[idx, a])
            for a, (label, _amt) in enumerate(self.root_actions)
        }
        evs = {
            label: float(self.root_action_evs[idx, a])
            for a, (label, _amt) in enumerate(self.root_actions)
        }
        return strat, evs

    def aggregate_strategy(self) -> dict[str, float]:
        """Prior-weighted range-average root action frequencies across acting player's combos."""
        if self.acting_weights is not None and float(self.acting_weights.sum()) > 1e-12:
            w = self.acting_weights / float(self.acting_weights.sum())
            avg = w @ self.root_strategy
        else:
            avg = self.root_strategy.mean(axis=0)
        return {label: float(avg[a]) for a, (label, _) in enumerate(self.root_actions)}


def _action_label_group(label: str) -> str:
    if label == "fold":
        return "fold"
    if label == "check":
        return "check"
    if label == "call":
        return "call"
    if label.startswith("bet"):
        return "bet"
    if label.startswith("raise") or label == "all_in":
        return "raise"
    return label


def _build_node_model_strategy(
    actions: list[tuple[str, float]],
    n_hands: int,
    villain_action_bias: dict[str, float] | None,
    villain_unopened_bias: dict[str, float] | None = None,
) -> np.ndarray | None:
    """Map villain action-group frequency bias onto a node's concrete actions.

    Handles both facing-bet nodes (fold/call/raise) and unopened nodes (check/bet).
    Does NOT blow up partial bias dicts to 100%: leftover probability mass (1 - sum)
    is spread evenly across unmatched legal actions.
    """
    groups = [_action_label_group(lbl) for lbl, _ in actions]
    facing_bet = "fold" in groups
    bias = villain_action_bias if facing_bet else (villain_unopened_bias or villain_action_bias)
    if not bias:
        return None

    group_counts: dict[str, int] = {}
    for g in groups:
        key = "bet" if (not facing_bet and g == "raise") else g
        group_counts[key] = group_counts.get(key, 0) + 1

    probs = np.zeros(len(actions), dtype=np.float64)
    matched_indices: list[int] = []
    unmatched_indices: list[int] = []
    matched_mass = 0.0

    for idx, g in enumerate(groups):
        lookup_key = "bet" if (not facing_bet and g == "raise") else g
        if lookup_key in bias:
            val = max(0.0, float(bias[lookup_key])) / group_counts[lookup_key]
            probs[idx] = val
            matched_mass += val
            matched_indices.append(idx)
        else:
            unmatched_indices.append(idx)

    if not matched_indices:
        return None

    # Preserve partial-dict calibration: assign remaining probability mass (if < 1) to unmatched actions
    if unmatched_indices and matched_mass < 1.0 - 1e-9:
        rem = 1.0 - matched_mass
        share = rem / len(unmatched_indices)
        for idx in unmatched_indices:
            probs[idx] = share

    total = float(probs.sum())
    if total <= 1e-12:
        return None
    probs /= total
    return np.tile(probs[None, :], (n_hands, 1))


class RiverDCFRSolver:
    """Real-time vectorized DCFR+ solver supporting Rake, RNR, and continuous equity matrices."""

    def __init__(self, config: RiverSolverConfig | None = None) -> None:
        self.config = config or RiverSolverConfig()

    def solve(
        self,
        board: Sequence[int],
        oop_range: HandRange,
        ip_range: HandRange,
        pot_before_river: float,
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
    ) -> RiverSolveResult:
        """Solve an exact NLHE River subgame (GTO when rnr_p=0, local-RNR when rnr_p>0)."""
        t_start = time.perf_counter()
        if len(board) != 5:
            raise ValueError(f"River solver requires exactly 5 board cards, got {len(board)}")
        if pot_before_river <= 0.0:
            raise ValueError("pot_before_river must be positive")

        dead = set(board)
        oop_items = self._prepare_range_items(
            oop_range,
            dead,
            self.config.max_combos_per_side,
            must_include_combo if acting_player == 0 else None,
            board=board,
        )
        ip_items = self._prepare_range_items(
            ip_range,
            dead,
            self.config.max_combos_per_side,
            must_include_combo if acting_player == 1 else None,
            board=board,
        )
        if not oop_items or not ip_items:
            raise ValueError("Both OOP and IP ranges must have at least one valid combo")

        oop_combos = tuple(c for c, _ in oop_items)
        ip_combos = tuple(c for c, _ in ip_items)
        w0 = np.array([w for _, w in oop_items], dtype=np.float64)
        w1 = np.array([w for _, w in ip_items], dtype=np.float64)

        compat, win_matrix = self._build_showdown_matrices(board, oop_combos, ip_combos)

        return self.solve_from_matrices(
            oop_combos=oop_combos,
            ip_combos=ip_combos,
            w0=w0,
            w1=w1,
            compat=compat,
            win_matrix=win_matrix,
            pot_before_street=pot_before_river,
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

    def solve_from_matrices(
        self,
        oop_combos: tuple[tuple[int, int], ...],
        ip_combos: tuple[tuple[int, int], ...],
        w0: np.ndarray,
        w1: np.ndarray,
        compat: np.ndarray,
        win_matrix: np.ndarray,
        pot_before_street: float,
        effective_stack: float,
        acting_player: int = 0,
        c0_init: float = 0.0,
        c1_init: float = 0.0,
        checks_in_row: int = 0,
        raises_so_far: int = 0,
        rake_pct: float = 0.0,
        rake_cap: float = 0.0,
        rnr_p: float = 0.0,
        villain_action_bias: dict[str, float] | None = None,
        villain_unopened_bias: dict[str, float] | None = None,
        t_start: float | None = None,
    ) -> RiverSolveResult:
        """Generalized DCFR+ solver operating on any (compat, win_matrix) in [-1, +1].

        Note: RNR here implements per-node behavioral restriction (Local-RNR): at each
        villain node carrying a model distribution, villain plays `(1-p)*sigma_cfr + p*sigma_model`.
        """
        start_ts = t_start if t_start is not None else time.perf_counter()
        if pot_before_street <= 0.0:
            raise ValueError("pot_before_street must be positive")

        clamped_p = max(0.0, min(1.0, float(rnr_p)))
        if not villain_action_bias and not villain_unopened_bias:
            clamped_p = 0.0
        villain_player = 1 - acting_player

        n0, n1 = len(oop_combos), len(ip_combos)
        norm_z = float(w0 @ (compat @ w1))
        if norm_z <= 0.0:
            raise ValueError("No non-overlapping combo pairs exist between OOP and IP ranges")

        modeled_counter = [0]
        root = self._build_tree(
            player=acting_player,
            c0=c0_init,
            c1=c1_init,
            pot0=pot_before_street,
            eff_stack=effective_stack,
            checks_in_row=checks_in_row,
            raises_so_far=raises_so_far,
            n0=n0,
            n1=n1,
            villain_player=villain_player if clamped_p > 0.0 else -1,
            villain_action_bias=villain_action_bias if clamped_p > 0.0 else None,
            villain_unopened_bias=villain_unopened_bias if clamped_p > 0.0 else None,
            modeled_counter=modeled_counter,
        )
        # Never report RNR active if no villain node in the subtree actually received a model!
        if modeled_counter[0] == 0:
            clamped_p = 0.0

        alpha = self.config.dcfr_alpha
        beta = self.config.dcfr_beta
        gamma = self.config.dcfr_gamma

        iterations_run = 0
        exploit_chips = float("inf")
        exploit_pct = float("inf")
        oop_ev = 0.5 * pot_before_street
        ip_ev = 0.5 * pot_before_street

        for t in range(1, self.config.iterations + 1):
            iterations_run = t
            t_alpha = t**alpha
            pos_disc = t_alpha / (t_alpha + 1.0)
            neg_disc = (t**beta) / ((t**beta) + 1.0) if beta > -50 else 0.0
            strat_disc = (t / (t + 1.0)) ** gamma

            self._cfr_traverse(
                node=root,
                update_player=0,
                r0=w0,
                r1=w1,
                pot0=pot_before_street,
                compat=compat,
                win_matrix=win_matrix,
                pos_disc=pos_disc,
                neg_disc=neg_disc,
                strat_disc=strat_disc,
                rake_pct=rake_pct,
                rake_cap=rake_cap,
                villain_player=villain_player,
                rnr_p=clamped_p,
            )
            self._cfr_traverse(
                node=root,
                update_player=1,
                r0=w0,
                r1=w1,
                pot0=pot_before_street,
                compat=compat,
                win_matrix=win_matrix,
                pos_disc=pos_disc,
                neg_disc=neg_disc,
                strat_disc=strat_disc,
                rake_pct=rake_pct,
                rake_cap=rake_cap,
                villain_player=villain_player,
                rnr_p=clamped_p,
            )

            elapsed_ms = (time.perf_counter() - start_ts) * 1000.0
            should_check = (t % self.config.check_every == 0) or (t == self.config.iterations)
            if should_check or elapsed_ms >= self.config.time_budget_ms:
                br0, br1, oop_ev, ip_ev = self._compute_exploitability(
                    root,
                    w0,
                    w1,
                    pot_before_street,
                    compat,
                    win_matrix,
                    norm_z,
                    rake_pct=rake_pct,
                    rake_cap=rake_cap,
                    villain_player=villain_player,
                    rnr_p=clamped_p,
                )
                # Generalized Nash distance (works for both zero-sum and raked games)
                exploit_chips = max(0.0, 0.5 * ((br0 - oop_ev) + (br1 - ip_ev)))
                exploit_pct = 100.0 * exploit_chips / pot_before_street
                if (
                    exploit_pct <= self.config.target_exploitability_pct
                    or elapsed_ms >= self.config.time_budget_ms
                ):
                    break

        # Compute conservative worst-case unrestricted-opponent bound when RNR is active
        # (scaled consistently with half-sum exploitability, measured against RNR-game EV as conservative upper bound)
        gto_safety_pct: float | None = None
        if clamped_p > 0.0:
            br_unrestricted_opp = self._best_response_traverse(
                root,
                br_player=villain_player,
                opp_reach=w0 if villain_player == 1 else w1,
                pot0=pot_before_street,
                compat=compat,
                win_matrix=win_matrix,
                rake_pct=rake_pct,
                rake_cap=rake_cap,
                villain_player=-1,
                rnr_p=0.0,
            )
            opp_w = w1 if villain_player == 1 else w0
            opp_br_val = float(opp_w @ br_unrestricted_opp) / norm_z
            opp_cur_ev = ip_ev if villain_player == 1 else oop_ev
            gto_safety_pct = max(0.0, 100.0 * (opp_br_val - opp_cur_ev) / pot_before_street)

        root_avg = self._effective_avg_strategy(root, villain_player, clamped_p)
        action_evs = self._root_action_conditional_evs(
            root,
            w0,
            w1,
            pot_before_street,
            compat,
            win_matrix,
            rake_pct=rake_pct,
            rake_cap=rake_cap,
            villain_player=villain_player,
            rnr_p=clamped_p,
        )
        latency_ms = (time.perf_counter() - start_ts) * 1000.0

        return RiverSolveResult(
            acting_player=acting_player,
            root_actions=tuple(root.actions),
            root_strategy=root_avg,
            root_action_evs=action_evs,
            oop_combos=oop_combos,
            ip_combos=ip_combos,
            oop_ev=oop_ev,
            ip_ev=ip_ev,
            exploitability_chips=exploit_chips,
            exploitability_pct_pot=exploit_pct,
            iterations_run=iterations_run,
            latency_ms=latency_ms,
            rnr_p=clamped_p,
            rnr_nodes_modeled=modeled_counter[0],
            gto_safety_exploitability_pct=gto_safety_pct,
            rake_pct=rake_pct,
            rake_cap=rake_cap,
            acting_weights=w0 if acting_player == 0 else w1,
        )

    @staticmethod
    def _prepare_range_items(
        hr: HandRange,
        dead: set[int],
        max_combos: int,
        must_include: tuple[int, int] | None,
        board: Sequence[int] | None = None,
    ) -> list[tuple[tuple[int, int], float]]:
        items = [
            (c, w)
            for c, w in hr.weights.items()
            if w > 0.0 and c[0] not in dead and c[1] not in dead
        ]
        if len(items) <= max_combos:
            items.sort(key=lambda kv: (-kv[1], kv[0]))
            if must_include is not None:
                mc = canonical_combo(must_include[0], must_include[1])
                if mc[0] not in dead and mc[1] not in dead and all(c != mc for c, _ in items):
                    items.append((mc, hr.weights.get(mc, 0.25)))
            return items

        # Stratified quantile subsampling across the full hand-strength spectrum
        # (prevents truncating wide ranges to low-card indices).
        b_tup = tuple(board) if board is not None and len(board) in (3, 4, 5) else None
        if b_tup is not None:
            scored = [
                (evaluate_hand((*c, *b_tup)), c[1] >> 2, c[0] >> 2, c, w)
                for c, w in items
            ]
        else:
            scored = [
                (
                    (1 if (c[0] >> 2) == (c[1] >> 2) else 0),
                    c[1] >> 2,
                    c[0] >> 2,
                    c,
                    w,
                )
                for c, w in items
            ]
        scored.sort(key=lambda t: (t[0], t[1], t[2], t[3]))
        m = len(scored)
        selected_indices = [min(m - 1, int((i + 0.5) * m / max_combos)) for i in range(max_combos)]
        scale = m / float(max_combos)
        result = [(scored[idx][3], scored[idx][4] * scale) for idx in selected_indices]

        if must_include is not None:
            mc = canonical_combo(must_include[0], must_include[1])
            if mc[0] not in dead and mc[1] not in dead and all(c != mc for c, _ in result):
                # Replace the closest strength-quantile slot so overall range balance is preserved
                pos_in_scored = next((i for i, t in enumerate(scored) if t[3] == mc), None)
                replace_slot = (
                    min(max_combos - 1, int(pos_in_scored * max_combos / m))
                    if pos_in_scored is not None
                    else max_combos - 1
                )
                result[replace_slot] = (mc, hr.weights.get(mc, 0.5) * scale)
        return result

    @staticmethod
    def _build_showdown_matrices(
        board: Sequence[int],
        oop_combos: Sequence[tuple[int, int]],
        ip_combos: Sequence[tuple[int, int]],
    ) -> tuple[np.ndarray, np.ndarray]:
        try:
            from poketext.native import NATIVE_AVAILABLE, native_river_matrices

            if NATIVE_AVAILABLE:
                return native_river_matrices(board, oop_combos, ip_combos)
        except ImportError:
            pass

        b = tuple(board)
        s0 = np.array([evaluate_hand((*c, *b)) for c in oop_combos], dtype=np.int64)
        s1 = np.array([evaluate_hand((*c, *b)) for c in ip_combos], dtype=np.int64)

        o_c0 = np.array([c[0] for c in oop_combos], dtype=np.int16)[:, None]
        o_c1 = np.array([c[1] for c in oop_combos], dtype=np.int16)[:, None]
        i_c0 = np.array([c[0] for c in ip_combos], dtype=np.int16)[None, :]
        i_c1 = np.array([c[1] for c in ip_combos], dtype=np.int16)[None, :]

        overlap = (o_c0 == i_c0) | (o_c0 == i_c1) | (o_c1 == i_c0) | (o_c1 == i_c1)
        compat = (~overlap).astype(np.float64)

        diff = s0[:, None] - s1[None, :]
        win = np.where(diff > 0, 1.0, np.where(diff < 0, -1.0, 0.0))
        return compat, compat * win

    def _build_tree(
        self,
        player: int,
        c0: float,
        c1: float,
        pot0: float,
        eff_stack: float,
        checks_in_row: int,
        raises_so_far: int,
        n0: int,
        n1: int,
        villain_player: int = -1,
        villain_action_bias: dict[str, float] | None = None,
        villain_unopened_bias: dict[str, float] | None = None,
        modeled_counter: list[int] | None = None,
    ) -> _Node:
        opp = 1 - player
        my_c = c0 if player == 0 else c1
        opp_c = c1 if player == 0 else c0
        to_call = max(0.0, opp_c - my_c)
        rem_stack = max(0.0, eff_stack - my_c)
        current_pot = pot0 + c0 + c1

        node = _Node(kind="decision", player=player, c0=c0, c1=c1)
        actions: list[tuple[str, float]] = []
        children: list[_Node] = []

        if to_call > 1e-9:
            actions.append(("fold", my_c))
            children.append(_Node(kind="fold", player=player, c0=c0, c1=c1))

            call_target = min(eff_stack, opp_c)
            nc0, nc1 = (call_target, c1) if player == 0 else (c0, call_target)
            actions.append(("call", call_target))
            children.append(_Node(kind="showdown", player=-1, c0=nc0, c1=nc1))

            if rem_stack > to_call + 1e-6 and raises_so_far < self.config.max_raises:
                pot_after_call = current_pot + to_call
                seen_targets: set[int] = set()
                min_raise_target = min(eff_stack, opp_c + to_call)
                will_add_all_in = self.config.include_all_in and (eff_stack > opp_c + 1e-6)

                for frac in self.config.raise_sizes_pot:
                    target = min(eff_stack, opp_c + frac * pot_after_call)
                    if target < min_raise_target:
                        target = min_raise_target
                    if target <= opp_c + 1e-6:
                        continue
                    if will_add_all_in and target >= eff_stack * 0.92:
                        continue
                    key = int(round(target * 100))
                    if key in seen_targets:
                        continue
                    seen_targets.add(key)
                    rc0, rc1 = (target, c1) if player == 0 else (c0, target)
                    actions.append((f"raise_{int(round(frac * 100))}p", target))
                    children.append(
                        self._build_tree(
                            player=opp,
                            c0=rc0,
                            c1=rc1,
                            pot0=pot0,
                            eff_stack=eff_stack,
                            checks_in_row=0,
                            raises_so_far=raises_so_far + 1,
                            n0=n0,
                            n1=n1,
                            villain_player=villain_player,
                            villain_action_bias=villain_action_bias,
                            villain_unopened_bias=villain_unopened_bias,
                            modeled_counter=modeled_counter,
                        )
                    )

                if will_add_all_in:
                    all_in_target = eff_stack
                    rc0, rc1 = (all_in_target, c1) if player == 0 else (c0, all_in_target)
                    actions.append(("all_in", all_in_target))
                    children.append(
                        self._build_tree(
                            player=opp,
                            c0=rc0,
                            c1=rc1,
                            pot0=pot0,
                            eff_stack=eff_stack,
                            checks_in_row=0,
                            raises_so_far=self.config.max_raises,
                            n0=n0,
                            n1=n1,
                            villain_player=villain_player,
                            villain_action_bias=villain_action_bias,
                            villain_unopened_bias=villain_unopened_bias,
                            modeled_counter=modeled_counter,
                        )
                    )
        else:
            actions.append(("check", my_c))
            if checks_in_row >= 1:
                children.append(_Node(kind="showdown", player=-1, c0=c0, c1=c1))
            else:
                children.append(
                    self._build_tree(
                        player=opp,
                        c0=c0,
                        c1=c1,
                        pot0=pot0,
                        eff_stack=eff_stack,
                        checks_in_row=1,
                        raises_so_far=raises_so_far,
                        n0=n0,
                        n1=n1,
                        villain_player=villain_player,
                        villain_action_bias=villain_action_bias,
                        villain_unopened_bias=villain_unopened_bias,
                        modeled_counter=modeled_counter,
                    )
                )

            if rem_stack > 1e-6 and raises_so_far < self.config.max_raises:
                seen_targets = set()
                spr = rem_stack / current_pot if current_pot > 0 else 99.0
                will_add_all_in = (
                    self.config.include_all_in and spr <= self.config.all_in_spr_threshold
                )

                for frac in self.config.bet_sizes_pot:
                    target = min(eff_stack, my_c + frac * current_pot)
                    if target <= my_c + 1e-6:
                        continue
                    if will_add_all_in and target >= eff_stack * 0.92:
                        continue
                    key = int(round(target * 100))
                    if key in seen_targets:
                        continue
                    seen_targets.add(key)
                    bc0, bc1 = (target, c1) if player == 0 else (c0, target)
                    actions.append((f"bet_{int(round(frac * 100))}p", target))
                    children.append(
                        self._build_tree(
                            player=opp,
                            c0=bc0,
                            c1=bc1,
                            pot0=pot0,
                            eff_stack=eff_stack,
                            checks_in_row=0,
                            raises_so_far=raises_so_far + 1,
                            n0=n0,
                            n1=n1,
                            villain_player=villain_player,
                            villain_action_bias=villain_action_bias,
                            villain_unopened_bias=villain_unopened_bias,
                            modeled_counter=modeled_counter,
                        )
                    )

                if self.config.include_all_in and (will_add_all_in or not seen_targets):
                    all_in_target = eff_stack
                    bc0, bc1 = (all_in_target, c1) if player == 0 else (c0, all_in_target)
                    actions.append(("all_in", all_in_target))
                    children.append(
                        self._build_tree(
                            player=opp,
                            c0=bc0,
                            c1=bc1,
                            pot0=pot0,
                            eff_stack=eff_stack,
                            checks_in_row=0,
                            raises_so_far=self.config.max_raises,
                            n0=n0,
                            n1=n1,
                            villain_player=villain_player,
                            villain_action_bias=villain_action_bias,
                            villain_unopened_bias=villain_unopened_bias,
                            modeled_counter=modeled_counter,
                        )
                    )

        n_hands = n0 if player == 0 else n1
        node.actions = actions
        node.children = children
        node.regret_sum = np.zeros((n_hands, len(actions)), dtype=np.float64)
        node.strategy_sum = np.zeros((n_hands, len(actions)), dtype=np.float64)
        if player == villain_player and (villain_action_bias or villain_unopened_bias):
            ms = _build_node_model_strategy(
                actions, n_hands, villain_action_bias, villain_unopened_bias
            )
            if ms is not None:
                node.model_strategy = ms
                if modeled_counter is not None:
                    modeled_counter[0] += 1
        return node

    @staticmethod
    def _current_strategy(regret_sum: np.ndarray) -> np.ndarray:
        pos = np.maximum(regret_sum, 0.0)
        row_sum = pos.sum(axis=1, keepdims=True)
        n_actions = regret_sum.shape[1]
        return np.where(
            row_sum > 1e-15, pos / np.where(row_sum > 1e-15, row_sum, 1.0), 1.0 / n_actions
        )

    @staticmethod
    def _average_strategy(node: _Node) -> np.ndarray:
        assert node.strategy_sum is not None
        row_sum = node.strategy_sum.sum(axis=1, keepdims=True)
        n_actions = node.strategy_sum.shape[1]
        return np.where(
            row_sum > 1e-15,
            node.strategy_sum / np.where(row_sum > 1e-15, row_sum, 1.0),
            1.0 / n_actions,
        )

    def _effective_current_strategy(
        self,
        node: _Node,
        villain_player: int,
        rnr_p: float,
    ) -> tuple[np.ndarray, np.ndarray]:
        """Return (sigma_cfr, sigma_effective) applying RNR mixture on villain nodes."""
        assert node.regret_sum is not None
        sigma_cfr = self._current_strategy(node.regret_sum)
        if rnr_p > 0.0 and node.player == villain_player and node.model_strategy is not None:
            sigma_eff = (1.0 - rnr_p) * sigma_cfr + rnr_p * node.model_strategy
            return sigma_cfr, sigma_eff
        return sigma_cfr, sigma_cfr

    def _effective_avg_strategy(
        self,
        node: _Node,
        villain_player: int,
        rnr_p: float,
    ) -> np.ndarray:
        avg_cfr = self._average_strategy(node)
        if rnr_p > 0.0 and node.player == villain_player and node.model_strategy is not None:
            return (1.0 - rnr_p) * avg_cfr + rnr_p * node.model_strategy
        return avg_cfr

    @staticmethod
    def _terminal_value(
        node: _Node,
        target_player: int,
        opp_reach: np.ndarray,
        pot0: float,
        compat: np.ndarray,
        win_matrix: np.ndarray,
        rake_pct: float = 0.0,
        rake_cap: float = 0.0,
    ) -> np.ndarray:
        """Compute rake-aware counterfactual value vector for `target_player`."""
        c_mat = compat if target_player == 0 else compat.T
        if node.kind == "fold":
            # Rake is ONLY charged on the called portion of the pot (never on an uncalled bet!)
            called_pot = pot0 + 2.0 * min(node.c0, node.c1)
            rake = (
                min(called_pot * rake_pct, rake_cap if rake_cap > 0.0 else called_pot)
                if rake_pct > 0.0
                else 0.0
            )
            if node.player == target_player:
                lost = node.c0 if target_player == 0 else node.c1
                return (-lost) * (c_mat @ opp_reach)
            opp_lost = node.c1 if target_player == 0 else node.c0
            return (pot0 + opp_lost - rake) * (c_mat @ opp_reach)

        # Showdown (c0 == c1 up to all-in cap)
        c = min(node.c0, node.c1)
        total_pot = pot0 + 2.0 * c
        rake = (
            min(total_pot * rake_pct, rake_cap if rake_cap > 0.0 else total_pot)
            if rake_pct > 0.0
            else 0.0
        )
        half_net = 0.5 * (pot0 - rake)
        if target_player == 0:
            return half_net * (compat @ opp_reach) + (half_net + c) * (win_matrix @ opp_reach)
        return half_net * (compat.T @ opp_reach) - (half_net + c) * (win_matrix.T @ opp_reach)

    def _cfr_traverse(
        self,
        node: _Node,
        update_player: int,
        r0: np.ndarray,
        r1: np.ndarray,
        pot0: float,
        compat: np.ndarray,
        win_matrix: np.ndarray,
        pos_disc: float,
        neg_disc: float,
        strat_disc: float,
        rake_pct: float,
        rake_cap: float,
        villain_player: int,
        rnr_p: float,
    ) -> np.ndarray:
        if node.kind != "decision":
            opp_reach = r1 if update_player == 0 else r0
            return self._terminal_value(
                node, update_player, opp_reach, pot0, compat, win_matrix, rake_pct, rake_cap
            )

        assert node.regret_sum is not None and node.strategy_sum is not None
        sigma_cfr, sigma_eff = self._effective_current_strategy(node, villain_player, rnr_p)
        n_actions = len(node.children)

        if node.player == update_player:
            my_reach = r0 if update_player == 0 else r1
            action_vals = np.empty((my_reach.shape[0], n_actions), dtype=np.float64)
            for a, child in enumerate(node.children):
                if update_player == 0:
                    action_vals[:, a] = self._cfr_traverse(
                        child,
                        0,
                        r0 * sigma_eff[:, a],
                        r1,
                        pot0,
                        compat,
                        win_matrix,
                        pos_disc,
                        neg_disc,
                        strat_disc,
                        rake_pct,
                        rake_cap,
                        villain_player,
                        rnr_p,
                    )
                else:
                    action_vals[:, a] = self._cfr_traverse(
                        child,
                        1,
                        r0,
                        r1 * sigma_eff[:, a],
                        pot0,
                        compat,
                        win_matrix,
                        pos_disc,
                        neg_disc,
                        strat_disc,
                        rake_pct,
                        rake_cap,
                        villain_player,
                        rnr_p,
                    )

            # In RNR, the free component sigma_cfr minimizes regret over action_vals
            cfr_val = (sigma_cfr * action_vals).sum(axis=1)
            inst_regret = action_vals - cfr_val[:, None]

            if neg_disc == 0.0:
                node.regret_sum = np.maximum(0.0, node.regret_sum * pos_disc + inst_regret)
            else:
                node.regret_sum = np.where(
                    node.regret_sum > 0.0, node.regret_sum * pos_disc, node.regret_sum * neg_disc
                ) + inst_regret

            node.strategy_sum = node.strategy_sum * strat_disc + my_reach[:, None] * sigma_cfr
            # Return realized value under effective strategy
            return (sigma_eff * action_vals).sum(axis=1)

        total_val = np.zeros(r0.shape[0] if update_player == 0 else r1.shape[0], dtype=np.float64)
        for a, child in enumerate(node.children):
            if node.player == 0:
                total_val += self._cfr_traverse(
                    child,
                    update_player,
                    r0 * sigma_eff[:, a],
                    r1,
                    pot0,
                    compat,
                    win_matrix,
                    pos_disc,
                    neg_disc,
                    strat_disc,
                    rake_pct,
                    rake_cap,
                    villain_player,
                    rnr_p,
                )
            else:
                total_val += self._cfr_traverse(
                    child,
                    update_player,
                    r0,
                    r1 * sigma_eff[:, a],
                    pot0,
                    compat,
                    win_matrix,
                    pos_disc,
                    neg_disc,
                    strat_disc,
                    rake_pct,
                    rake_cap,
                    villain_player,
                    rnr_p,
                )
        return total_val

    def _eval_avg_strategy(
        self,
        node: _Node,
        target_player: int,
        r0: np.ndarray,
        r1: np.ndarray,
        pot0: float,
        compat: np.ndarray,
        win_matrix: np.ndarray,
        rake_pct: float,
        rake_cap: float,
        villain_player: int,
        rnr_p: float,
    ) -> np.ndarray:
        if node.kind != "decision":
            opp_reach = r1 if target_player == 0 else r0
            return self._terminal_value(
                node, target_player, opp_reach, pot0, compat, win_matrix, rake_pct, rake_cap
            )
        avg = self._effective_avg_strategy(node, villain_player, rnr_p)
        if node.player == target_player:
            val = np.zeros(avg.shape[0], dtype=np.float64)
            for a, child in enumerate(node.children):
                if target_player == 0:
                    cv = self._eval_avg_strategy(
                        child, 0, r0 * avg[:, a], r1, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
                    )
                else:
                    cv = self._eval_avg_strategy(
                        child, 1, r0, r1 * avg[:, a], pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
                    )
                val += avg[:, a] * cv
            return val
        val = np.zeros(r0.shape[0] if target_player == 0 else r1.shape[0], dtype=np.float64)
        for a, child in enumerate(node.children):
            if node.player == 0:
                val += self._eval_avg_strategy(
                    child, target_player, r0 * avg[:, a], r1, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
                )
            else:
                val += self._eval_avg_strategy(
                    child, target_player, r0, r1 * avg[:, a], pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
                )
        return val

    def _best_response_traverse(
        self,
        node: _Node,
        br_player: int,
        opp_reach: np.ndarray,
        pot0: float,
        compat: np.ndarray,
        win_matrix: np.ndarray,
        rake_pct: float,
        rake_cap: float,
        villain_player: int,
        rnr_p: float,
    ) -> np.ndarray:
        if node.kind != "decision":
            return self._terminal_value(
                node, br_player, opp_reach, pot0, compat, win_matrix, rake_pct, rake_cap
            )
        if node.player == br_player:
            child_vals = [
                self._best_response_traverse(
                    child, br_player, opp_reach, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
                )
                for child in node.children
            ]
            best = np.maximum.reduce(child_vals)
            # In the RNR game, a restricted villain can only optimize the (1 - rnr_p) free share
            if rnr_p > 0.0 and br_player == villain_player and node.model_strategy is not None:
                model_val = np.zeros_like(best)
                for a, cv in enumerate(child_vals):
                    model_val += node.model_strategy[:, a] * cv
                return (1.0 - rnr_p) * best + rnr_p * model_val
            return best
        avg = self._effective_avg_strategy(node, villain_player, rnr_p)
        n_br = compat.shape[0] if br_player == 0 else compat.shape[1]
        total = np.zeros(n_br, dtype=np.float64)
        for a, child in enumerate(node.children):
            total += self._best_response_traverse(
                child, br_player, opp_reach * avg[:, a], pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
            )
        return total

    def _compute_exploitability(
        self,
        root: _Node,
        w0: np.ndarray,
        w1: np.ndarray,
        pot0: float,
        compat: np.ndarray,
        win_matrix: np.ndarray,
        norm_z: float,
        rake_pct: float,
        rake_cap: float,
        villain_player: int,
        rnr_p: float,
    ) -> tuple[float, float, float, float]:
        br0_vec = self._best_response_traverse(
            root, 0, w1, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
        )
        br1_vec = self._best_response_traverse(
            root, 1, w0, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
        )
        br0 = float(w0 @ br0_vec) / norm_z
        br1 = float(w1 @ br1_vec) / norm_z

        ev0_vec = self._eval_avg_strategy(
            root, 0, w0, w1, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
        )
        ev1_vec = self._eval_avg_strategy(
            root, 1, w0, w1, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
        )
        oop_ev = float(w0 @ ev0_vec) / norm_z
        ip_ev = float(w1 @ ev1_vec) / norm_z
        return br0, br1, oop_ev, ip_ev

    def _root_action_conditional_evs(
        self,
        root: _Node,
        w0: np.ndarray,
        w1: np.ndarray,
        pot0: float,
        compat: np.ndarray,
        win_matrix: np.ndarray,
        rake_pct: float,
        rake_cap: float,
        villain_player: int,
        rnr_p: float,
    ) -> np.ndarray:
        acting = root.player
        n_hands = w0.shape[0] if acting == 0 else w1.shape[0]
        n_actions = len(root.children)
        opp_mass = (compat @ w1) if acting == 0 else (compat.T @ w0)
        safe_mass = np.where(opp_mass > 1e-15, opp_mass, 1.0)

        evs = np.zeros((n_hands, n_actions), dtype=np.float64)
        for a, child in enumerate(root.children):
            cv = self._eval_avg_strategy(
                child, acting, w0, w1, pot0, compat, win_matrix, rake_pct, rake_cap, villain_player, rnr_p
            )
            evs[:, a] = np.where(opp_mass > 1e-15, cv / safe_mass, 0.0)
        return evs
