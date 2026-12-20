"""Hybrid real-time poker decision router (Preflop + Isomorphic Flop/Turn DCFR+ + Exact River DCFR+ + Safe RNR)."""

from __future__ import annotations

import json
import random
import time
from collections import Counter
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from poketext.engine.backends import ExternalSolverBackend, NullExternalSolverBackend
from poketext.engine.cards import canonical_combo, card_from_str, estimate_equity
from poketext.engine.postflop_solver import DepthLimitedPostflopSolver, PostflopDepthLimitedConfig
from poketext.engine.preflop import PreflopEngine
from poketext.engine.ranges import translate_off_tree_bet
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
from poketext.protocol.schema import (
    ActionType,
    DecisionResponse,
    GameState,
    LegalAction,
    Street,
)


def classify_node_key(state: GameState) -> str:
    """Map any GameState to one of the 9 canonical behavioral node keys."""
    if state.street == Street.PREFLOP:
        raises = sum(
            1
            for a in state.actions
            if a.street == Street.PREFLOP
            and a.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN)
        )
        if raises == 0:
            return "preflop_rfi"
        if raises == 1:
            return "preflop_vs_open"
        return "preflop_vs_3bet"

    facing = state.to_call > 1e-9
    if state.street == Street.FLOP:
        return "flop_vs_cbet" if facing else "flop_cbet"
    if state.street == Street.TURN:
        return "turn_vs_bet" if facing else "turn_barrel"
    return "river_vs_bet" if facing else "river_bet"


def _villain_response_node_key(state: GameState) -> str:
    """When hero initiates a bet, villain faces a bet; when hero faces a bet, villain initiated."""
    if state.street == Street.PREFLOP:
        raises = sum(
            1
            for a in state.actions
            if a.street == Street.PREFLOP
            and a.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN)
        )
        if raises == 0:
            return "preflop_vs_open"
        if raises == 1:
            return "preflop_vs_3bet"
        return "preflop_vs_3bet"

    facing = state.to_call > 1e-9
    if state.street == Street.FLOP:
        return "flop_cbet" if facing else "flop_vs_cbet"
    if state.street == Street.TURN:
        return "turn_barrel" if facing else "turn_vs_bet"
    return "river_bet" if facing else "river_vs_bet"


@dataclass
class RouterMetrics:
    total_requests: int = 0
    tier_counts: Counter[str] = field(default_factory=Counter)
    latencies_ms: list[float] = field(default_factory=list)
    river_exploitabilities: list[float] = field(default_factory=list)
    rnr_activations: int = 0

    def summary(self) -> dict[str, Any]:
        lats = sorted(self.latencies_ms)
        n = len(lats)
        p50 = lats[n // 2] if n else 0.0
        p95 = lats[min(n - 1, int(0.95 * n))] if n else 0.0
        avg_exp = (
            sum(self.river_exploitabilities) / len(self.river_exploitabilities)
            if self.river_exploitabilities
            else None
        )
        return {
            "total_requests": self.total_requests,
            "tier_counts": dict(self.tier_counts),
            "rnr_activations": self.rnr_activations,
            "latency_p50_ms": round(p50, 3),
            "latency_p95_ms": round(p95, 3),
            "avg_river_exploitability_pct_pot": None if avg_exp is None else round(avg_exp, 4),
        }


class HybridDecisionRouter:
    """Routes each GameState to the strongest real-time solver layer with optional Safe RNR."""

    def __init__(
        self,
        preflop_engine: PreflopEngine | None = None,
        river_solver: RiverDCFRSolver | None = None,
        postflop_solver: DepthLimitedPostflopSolver | None = None,
        external_backend: ExternalSolverBackend | None = None,
        opponent_modeler: Any | None = None,
        enable_rnr: bool = False,
        enable_depth_limited_postflop: bool = True,
        sampling_mode: str = "mixed",
        seed: int = 2026,
        telemetry_log_path: str | Path | None = None,
        equity_samples: int = 250,
    ) -> None:
        if sampling_mode not in ("mixed", "argmax"):
            raise ValueError("sampling_mode must be 'mixed' or 'argmax'")
        self.preflop = preflop_engine or PreflopEngine()
        self.river_solver = river_solver or RiverDCFRSolver()
        self.postflop_solver = postflop_solver or DepthLimitedPostflopSolver(
            PostflopDepthLimitedConfig()
        )
        self.external_backend = external_backend or NullExternalSolverBackend()
        self.opponent_modeler = opponent_modeler
        self.enable_rnr = enable_rnr
        self.enable_depth_limited_postflop = enable_depth_limited_postflop
        self.sampling_mode = sampling_mode
        self.rng = random.Random(seed)
        self.equity_samples = equity_samples
        self.telemetry_log_path = Path(telemetry_log_path) if telemetry_log_path else None
        self.metrics = RouterMetrics()

    def _query_rnr(
        self, state: GameState
    ) -> tuple[float, dict[str, float] | None, dict[str, float] | None, dict[str, Any]]:
        if not self.enable_rnr or self.opponent_modeler is None or not state.is_heads_up_postflop:
            return 0.0, None, None, {"rnr_active": False}
        opps = [s for s in state.active_seats if s.seat != state.hero_seat]
        if len(opps) != 1:
            return 0.0, None, None, {"rnr_active": False}
        villain_id = opps[0].player_id

        if state.street == Street.PREFLOP:
            v_facing_key = _villain_response_node_key(state)
            v_unopened_key = None
        elif state.street == Street.FLOP:
            v_facing_key, v_unopened_key = "flop_vs_cbet", "flop_cbet"
        elif state.street == Street.TURN:
            v_facing_key, v_unopened_key = "turn_vs_bet", "turn_barrel"
        else:
            v_facing_key, v_unopened_key = "river_vs_bet", "river_bet"

        try:
            g_facing = self.opponent_modeler.get_rnr_guidance(villain_id, v_facing_key)
            g_unopened = (
                self.opponent_modeler.get_rnr_guidance(villain_id, v_unopened_key)
                if v_unopened_key
                else None
            )
        except Exception:
            return 0.0, None, None, {"rnr_active": False}

        p_f = float(g_facing.rnr_p)
        p_u = float(g_unopened.rnr_p) if g_unopened is not None else 0.0
        eff_p = max(p_f, p_u)
        if eff_p <= 1e-6:
            return (
                0.0,
                None,
                None,
                {
                    "rnr_active": False,
                    "villain_id": villain_id,
                    "villain_archetype": g_facing.dominant_archetype,
                    "rnr_reason": g_facing.reason,
                },
            )
        facing_bias = dict(g_facing.villain_posterior) if p_f > 1e-6 else None
        unopened_bias = dict(g_unopened.villain_posterior) if (g_unopened and p_u > 1e-6) else None
        primary = g_facing if p_f >= p_u else g_unopened
        assert primary is not None
        return (
            eff_p,
            facing_bias,
            unopened_bias,
            {
                "rnr_active": True,
                "rnr_p": round(eff_p, 4),
                "villain_id": villain_id,
                "villain_node": primary.node_key,
                "villain_archetype": primary.dominant_archetype,
                "confidence_gap": round(float(primary.confidence_gap), 4),
                "drift_alert": primary.drift_alert,
                "rnr_reason": primary.reason,
            },
        )

    def decide(self, state: GameState) -> DecisionResponse:
        state.validate()
        t0 = time.perf_counter()

        if not state.legal_actions:
            raise ValueError(f"No legal actions provided for hand {state.hand_id}")

        rnr_p, facing_bias, unopened_bias, rnr_meta = self._query_rnr(state)

        if state.street == Street.PREFLOP:
            resp = self._decide_preflop(state, t0, rnr_p, facing_bias, rnr_meta)
        elif state.street == Street.RIVER and state.is_heads_up_postflop:
            resp = self._decide_river_dcfr(state, t0, rnr_p, facing_bias, unopened_bias, rnr_meta)
        elif state.is_heads_up_postflop and self.external_backend.is_available():
            resp = self._decide_external_postflop(state, t0, rnr_meta)
        elif state.is_heads_up_postflop and self.enable_depth_limited_postflop:
            resp = self._decide_depth_limited_postflop(
                state, t0, rnr_p, facing_bias, unopened_bias, rnr_meta
            )
        else:
            resp = self._decide_postflop_fallback(state, t0, rnr_meta)

        if resp.metadata.get("rnr_active"):
            self.metrics.rnr_activations += 1

        self.metrics.total_requests += 1
        self.metrics.tier_counts[resp.engine_tier] += 1
        self.metrics.latencies_ms.append(resp.latency_ms)
        if resp.exploitability_pct_pot is not None:
            self.metrics.river_exploitabilities.append(resp.exploitability_pct_pot)

        if self.telemetry_log_path is not None:
            self.telemetry_log_path.parent.mkdir(parents=True, exist_ok=True)
            with self.telemetry_log_path.open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(resp.to_dict(), ensure_ascii=False) + "\n")

        return resp

    def _decide_preflop(
        self,
        state: GameState,
        t0: float,
        rnr_p: float,
        villain_bias: dict[str, float] | None,
        rnr_meta: dict[str, Any],
    ) -> DecisionResponse:
        pf = self.preflop.evaluate(state, rnr_p=rnr_p, villain_bias=villain_bias)
        chosen_key = self._sample_key(pf.strategy)
        act_type, amount = self._map_abstract_to_legal(
            chosen_key, pf.bet_target_bb * state.big_blind, state
        )
        latency_ms = (time.perf_counter() - t0) * 1000.0
        return DecisionResponse(
            hand_id=state.hand_id,
            recommended_action=act_type,
            amount=amount,
            strategy=pf.strategy,
            action_evs=pf.action_evs,
            engine_tier="preflop_lookup",
            exploitability_pct_pot=None,
            iterations=0,
            latency_ms=latency_ms,
            metadata={
                "spot_label": pf.spot_label,
                "position": state.position_name(state.hero_seat),
                **pf.adjustments,
                **rnr_meta,
            },
        )

    def _extract_hu_street_context(self, state: GameState) -> dict[str, Any]:
        order = state.postflop_order()
        oop_seat, ip_seat = order[0], order[1]
        seat_map = {s.seat: s for s in state.seats}
        oop_s, ip_s = seat_map[oop_seat], seat_map[ip_seat]

        acting_player = 0 if state.hero_seat == oop_seat else 1
        c0_init = oop_s.committed_street
        c1_init = ip_s.committed_street
        pot_before_street = max(state.big_blind, state.pot - c0_init - c1_init)
        eff_stack_start = min(oop_s.stack + c0_init, ip_s.stack + c1_init)

        street_actions = [a for a in state.actions if a.street == state.street]
        checks_in_row = 0
        for a in reversed(street_actions):
            if a.action == ActionType.CHECK:
                checks_in_row += 1
            else:
                break
        raises_so_far = sum(
            1
            for a in street_actions
            if a.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN)
        )
        return {
            "acting_player": acting_player,
            "c0_init": c0_init,
            "c1_init": c1_init,
            "pot_before_street": pot_before_street,
            "eff_stack_start": eff_stack_start,
            "checks_in_row": checks_in_row,
            "raises_so_far": raises_so_far,
        }

    def _decide_river_dcfr(
        self,
        state: GameState,
        t0: float,
        rnr_p: float,
        villain_bias: dict[str, float] | None,
        villain_unopened_bias: dict[str, float] | None,
        rnr_meta: dict[str, Any],
    ) -> DecisionResponse:
        board_ints = [card_from_str(c) for c in state.board]
        hero_combo = canonical_combo(
            card_from_str(state.hole_cards[0]), card_from_str(state.hole_cards[1])
        )
        oop_range, ip_range, _tag = self.preflop.estimate_postflop_hu_ranges(state, set(board_ints))
        ctx = self._extract_hu_street_context(state)

        budget = max(150, int(state.time_budget_ms * 0.85))
        solver = RiverDCFRSolver(
            RiverSolverConfig(
                bet_sizes_pot=self.river_solver.config.bet_sizes_pot,
                raise_sizes_pot=self.river_solver.config.raise_sizes_pot,
                include_all_in=self.river_solver.config.include_all_in,
                max_raises=self.river_solver.config.max_raises,
                iterations=self.river_solver.config.iterations,
                target_exploitability_pct=self.river_solver.config.target_exploitability_pct,
                check_every=self.river_solver.config.check_every,
                time_budget_ms=min(self.river_solver.config.time_budget_ms, budget),
                max_combos_per_side=self.river_solver.config.max_combos_per_side,
            )
        )

        off_tree_meta: dict[str, Any] = {}
        if state.to_call > 0 and ctx["pot_before_street"] > 0:
            facing_frac = state.to_call / max(1e-6, ctx["pot_before_street"])
            off_tree_meta["pseudo_harmonic_facing"] = translate_off_tree_bet(
                facing_frac, solver.config.bet_sizes_pot
            )

        res = solver.solve(
            board=board_ints,
            oop_range=oop_range,
            ip_range=ip_range,
            pot_before_river=ctx["pot_before_street"],
            effective_stack=ctx["eff_stack_start"],
            acting_player=ctx["acting_player"],
            c0_init=ctx["c0_init"],
            c1_init=ctx["c1_init"],
            checks_in_row=ctx["checks_in_row"],
            raises_so_far=ctx["raises_so_far"],
            must_include_combo=hero_combo,
            rake_pct=state.rake_pct,
            rake_cap=state.rake_cap,
            rnr_p=rnr_p,
            villain_action_bias=villain_bias,
            villain_unopened_bias=villain_unopened_bias,
        )

        strat, evs = res.combo_decision(hero_combo)
        label_to_amt = {label: amt for label, amt in res.root_actions}
        chosen_label = self._sample_key(strat)
        target_amt = label_to_amt[chosen_label]
        act_type, legal_amt = self._map_abstract_to_legal(chosen_label, target_amt, state)
        latency_ms = (time.perf_counter() - t0) * 1000.0
        eff_rnr_meta = dict(rnr_meta)
        eff_rnr_meta["rnr_active"] = res.rnr_p > 1e-6
        eff_rnr_meta["rnr_p"] = round(res.rnr_p, 4)
        eff_rnr_meta["rnr_nodes_modeled"] = res.rnr_nodes_modeled

        return DecisionResponse(
            hand_id=state.hand_id,
            recommended_action=act_type,
            amount=legal_amt,
            strategy=strat,
            action_evs=evs,
            engine_tier="dcfr_river_solver",
            exploitability_pct_pot=res.exploitability_pct_pot,
            iterations=res.iterations_run,
            latency_ms=latency_ms,
            metadata={
                "oop_combos": len(res.oop_combos),
                "ip_combos": len(res.ip_combos),
                "pot_before_street": round(ctx["pot_before_street"], 4),
                "gto_safety_exploitability_pct": (
                    None
                    if res.gto_safety_exploitability_pct is None
                    else round(res.gto_safety_exploitability_pct, 4)
                ),
                **off_tree_meta,
                **eff_rnr_meta,
            },
        )

    def _decide_depth_limited_postflop(
        self,
        state: GameState,
        t0: float,
        rnr_p: float,
        villain_bias: dict[str, float] | None,
        villain_unopened_bias: dict[str, float] | None,
        rnr_meta: dict[str, Any],
    ) -> DecisionResponse:
        board_ints = [card_from_str(c) for c in state.board]
        hero_combo = canonical_combo(
            card_from_str(state.hole_cards[0]), card_from_str(state.hole_cards[1])
        )
        oop_range, ip_range, pot_tag = self.preflop.estimate_postflop_hu_ranges(
            state, set(board_ints)
        )
        ctx = self._extract_hu_street_context(state)
        budget = max(200, int(state.time_budget_ms * 0.80))

        extra_meta: dict[str, Any] = {}
        if state.street == Street.TURN:
            res = self.postflop_solver.solve_turn(
                board4=board_ints,
                oop_range=oop_range,
                ip_range=ip_range,
                pot_before_turn=ctx["pot_before_street"],
                effective_stack=ctx["eff_stack_start"],
                acting_player=ctx["acting_player"],
                c0_init=ctx["c0_init"],
                c1_init=ctx["c1_init"],
                checks_in_row=ctx["checks_in_row"],
                raises_so_far=ctx["raises_so_far"],
                must_include_combo=hero_combo,
                rake_pct=state.rake_pct,
                rake_cap=state.rake_cap,
                rnr_p=rnr_p,
                villain_action_bias=villain_bias,
                villain_unopened_bias=villain_unopened_bias,
                time_budget_ms=min(self.postflop_solver.config.time_budget_ms, budget),
            )
            tier = "turn_depth_limited_dcfr"
        else:
            res, iso_key, cache_hit = self.postflop_solver.solve_flop(
                board3=board_ints,
                oop_range=oop_range,
                ip_range=ip_range,
                pot_before_flop=ctx["pot_before_street"],
                effective_stack=ctx["eff_stack_start"],
                acting_player=ctx["acting_player"],
                c0_init=ctx["c0_init"],
                c1_init=ctx["c1_init"],
                checks_in_row=ctx["checks_in_row"],
                raises_so_far=ctx["raises_so_far"],
                must_include_combo=hero_combo,
                rake_pct=state.rake_pct,
                rake_cap=state.rake_cap,
                rnr_p=rnr_p,
                villain_action_bias=villain_bias,
                villain_unopened_bias=villain_unopened_bias,
                time_budget_ms=min(self.postflop_solver.config.time_budget_ms, budget),
                range_tag=pot_tag,
            )
            tier = "flop_depth_limited_dcfr"
            extra_meta["isomorphic_flop"] = iso_key
            extra_meta["cache_hit"] = cache_hit

        strat, evs = res.combo_decision(hero_combo)
        label_to_amt = {label: amt for label, amt in res.root_actions}
        chosen_label = self._sample_key(strat)
        target_amt = label_to_amt[chosen_label]
        act_type, legal_amt = self._map_abstract_to_legal(chosen_label, target_amt, state)
        latency_ms = (time.perf_counter() - t0) * 1000.0
        eff_rnr_meta = dict(rnr_meta)
        eff_rnr_meta["rnr_active"] = res.rnr_p > 1e-6
        eff_rnr_meta["rnr_p"] = round(res.rnr_p, 4)
        eff_rnr_meta["rnr_nodes_modeled"] = res.rnr_nodes_modeled

        return DecisionResponse(
            hand_id=state.hand_id,
            recommended_action=act_type,
            amount=legal_amt,
            strategy=strat,
            action_evs=evs,
            engine_tier=tier,
            exploitability_pct_pot=res.exploitability_pct_pot,
            iterations=res.iterations_run,
            latency_ms=latency_ms,
            metadata={
                "oop_combos": len(res.oop_combos),
                "ip_combos": len(res.ip_combos),
                "pot_before_street": round(ctx["pot_before_street"], 4),
                "gto_safety_exploitability_pct": (
                    None
                    if res.gto_safety_exploitability_pct is None
                    else round(res.gto_safety_exploitability_pct, 4)
                ),
                **extra_meta,
                **eff_rnr_meta,
            },
        )

    def _decide_external_postflop(
        self, state: GameState, t0: float, rnr_meta: dict[str, Any]
    ) -> DecisionResponse:
        dead = {card_from_str(c) for c in state.board}
        oop_range, ip_range, _tag = self.preflop.estimate_postflop_hu_ranges(state, dead)
        out = self.external_backend.solve_postflop(
            state=state,
            oop_range=oop_range,
            ip_range=ip_range,
            time_budget_ms=state.time_budget_ms,
        )
        if out is None:
            return self._decide_postflop_fallback(state, t0, rnr_meta)
        chosen = self._sample_key(out.strategy)
        act_type, amt = self._map_abstract_to_legal(
            chosen, out.action_amounts.get(chosen, 0.0), state
        )
        return DecisionResponse(
            hand_id=state.hand_id,
            recommended_action=act_type,
            amount=amt,
            strategy=out.strategy,
            action_evs=out.action_evs,
            engine_tier="external_postflop_solver",
            exploitability_pct_pot=out.exploitability_pct_pot,
            iterations=out.iterations,
            latency_ms=(time.perf_counter() - t0) * 1000.0,
            metadata={"backend": out.backend_name, **rnr_meta},
        )

    def _decide_postflop_fallback(
        self, state: GameState, t0: float, rnr_meta: dict[str, Any]
    ) -> DecisionResponse:
        """Equity + pot-odds fallback for Multiway (3+ players) or disabled depth-limited solving."""
        hero_ints = (card_from_str(state.hole_cards[0]), card_from_str(state.hole_cards[1]))
        board_ints = [card_from_str(c) for c in state.board]
        num_opps = max(1, len(state.active_seats) - 1)
        opp_combos = None

        if num_opps == 1:
            oop_r, ip_r, _tag = self.preflop.estimate_postflop_hu_ranges(state, set(board_ints))
            opp_range = oop_r if state.hero_is_in_position else ip_r
            opp_combos = opp_range.normalized_items()

        equity = estimate_equity(
            hero_cards=hero_ints,
            board=board_ints,
            opponent_combos=opp_combos,
            num_opponents=num_opps,
            samples=self.equity_samples,
            rng=self.rng,
        )

        pot = max(state.big_blind, state.pot)
        to_call = state.to_call
        pos_bonus = 0.03 if state.hero_is_in_position else 0.0
        eff_eq = min(0.99, equity + pos_bonus)

        can_raise = any(
            la.action in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN)
            for la in state.legal_actions
        )

        if to_call > 0:
            pot_odds = to_call / (pot + to_call)
            ev_call = eff_eq * (pot + to_call) - to_call
            ev_raise = (eff_eq - 0.55) * (pot + 2.0 * to_call)
            if eff_eq >= 0.72 and can_raise:
                strat = {"raise": 0.65, "call": 0.35}
            elif eff_eq >= pot_odds + 0.04:
                p_r = 0.12 if (can_raise and eff_eq >= 0.52) else 0.0
                strat = {"call": 1.0 - p_r, **({"raise": p_r} if p_r > 0 else {})}
            elif eff_eq >= pot_odds - 0.04:
                p_c = max(0.0, min(1.0, (eff_eq - (pot_odds - 0.04)) / 0.08))
                strat = {"call": p_c, "fold": 1.0 - p_c}
            else:
                p_bluff = (
                    0.08 if (can_raise and state.street != Street.RIVER and eff_eq >= 0.22) else 0.0
                )
                strat = {"fold": 1.0 - p_bluff, **({"raise": p_bluff} if p_bluff > 0 else {})}
            evs = {"fold": 0.0, "call": round(ev_call, 4), "raise": round(ev_raise, 4)}
            target_amt = state.current_bet + max(to_call, 0.75 * (pot + to_call))
        else:
            ev_check = eff_eq * pot
            ev_bet_small = (eff_eq - 0.45) * pot * 1.15
            ev_bet_big = (eff_eq - 0.58) * pot * 1.45
            if not can_raise:
                strat = {"check": 1.0}
                target_amt = 0.0
            elif eff_eq >= 0.68:
                strat = {"bet_75p": 0.55, "bet_33p": 0.25, "check": 0.20}
                target_amt = state.hero.committed_street + 0.75 * pot
            elif eff_eq >= 0.52:
                strat = {"bet_33p": 0.50, "check": 0.50}
                target_amt = state.hero.committed_street + 0.33 * pot
            elif eff_eq <= 0.30 and state.street != Street.RIVER:
                strat = {"bet_75p": 0.25, "check": 0.75}
                target_amt = state.hero.committed_street + 0.75 * pot
            else:
                strat = {"check": 0.85, "bet_33p": 0.15}
                target_amt = state.hero.committed_street + 0.33 * pot
            evs = {
                "check": round(ev_check, 4),
                "bet_33p": round(ev_bet_small, 4),
                "bet_75p": round(ev_bet_big, 4),
            }

        chosen = self._sample_key(strat)
        if chosen == "bet_33p":
            target_amt = state.hero.committed_street + 0.33 * pot
        elif chosen == "bet_75p":
            target_amt = state.hero.committed_street + 0.75 * pot

        act_type, legal_amt = self._map_abstract_to_legal(chosen, target_amt, state)
        tier = "multiway_fallback" if num_opps > 1 else "baseline_fallback"
        return DecisionResponse(
            hand_id=state.hand_id,
            recommended_action=act_type,
            amount=legal_amt,
            strategy=strat,
            action_evs=evs,
            engine_tier=tier,
            exploitability_pct_pot=None,
            iterations=self.equity_samples,
            latency_ms=(time.perf_counter() - t0) * 1000.0,
            metadata={"estimated_equity": round(equity, 4), "num_opponents": num_opps, **rnr_meta},
        )

    def _sample_key(self, strategy: dict[str, float]) -> str:
        if not strategy:
            return "check"
        if self.sampling_mode == "argmax":
            return max(strategy.items(), key=lambda kv: kv[1])[0]
        r = self.rng.random()
        acc = 0.0
        last_k = next(iter(strategy))
        for k, p in strategy.items():
            last_k = k
            acc += p
            if r <= acc:
                return k
        return last_k

    @staticmethod
    def _map_abstract_to_legal(
        label: str,
        target_amount: float,
        state: GameState,
    ) -> tuple[ActionType, float]:
        legal_by_type: dict[ActionType, LegalAction] = {la.action: la for la in state.legal_actions}

        if label == "fold":
            if ActionType.FOLD in legal_by_type:
                return ActionType.FOLD, 0.0
            if ActionType.CHECK in legal_by_type:
                return ActionType.CHECK, 0.0
            if ActionType.CALL in legal_by_type:
                return ActionType.CALL, legal_by_type[ActionType.CALL].min_amount

        if label == "check":
            if ActionType.CHECK in legal_by_type:
                return ActionType.CHECK, 0.0
            if ActionType.CALL in legal_by_type:
                return ActionType.CALL, legal_by_type[ActionType.CALL].min_amount

        if label == "call":
            if ActionType.CALL in legal_by_type:
                return ActionType.CALL, legal_by_type[ActionType.CALL].min_amount
            if ActionType.CHECK in legal_by_type:
                return ActionType.CHECK, 0.0

        if label == "all_in":
            for kind in (ActionType.ALL_IN, ActionType.RAISE, ActionType.BET):
                if kind in legal_by_type:
                    la = legal_by_type[kind]
                    return kind, la.max_amount

        for kind in (ActionType.BET, ActionType.RAISE, ActionType.ALL_IN):
            if kind in legal_by_type:
                la = legal_by_type[kind]
                clamped = max(la.min_amount, min(la.max_amount, target_amount))
                return kind, round(clamped, 4)

        for kind in (ActionType.CHECK, ActionType.CALL, ActionType.FOLD):
            if kind in legal_by_type:
                la = legal_by_type[kind]
                return kind, la.min_amount
        first = state.legal_actions[0]
        return first.action, first.min_amount
