"""Command-line interface for Poketext MVP Web Console, DCFR+/RNR Solver, and A/B Benchmarks."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Sequence

from poketext.engine.cards import canonical_combo, card_from_str, card_to_str
from poketext.engine.postflop_solver import DepthLimitedPostflopSolver, PostflopDepthLimitedConfig
from poketext.engine.ranges import HandRange
from poketext.engine.router import HybridDecisionRouter
from poketext.engine.subgame_cfr import RiverDCFRSolver, RiverSolverConfig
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
from poketext.server.api import run_server


def _parse_cards_compact(s: str) -> list[int]:
    cleaned = s.replace(" ", "").replace(",", "")
    if len(cleaned) % 2 != 0:
        raise ValueError(f"Invalid card string: {s!r}")
    return [card_from_str(cleaned[i : i + 2]) for i in range(0, len(cleaned), 2)]


def _open_storage_and_modeler(db_path: str | None):
    if not db_path:
        return None, None
    from poketext.modeling.opponent import OpponentModeler
    from poketext.storage.db import PokerDatabase

    db = PokerDatabase(db_path)
    modeler = OpponentModeler(db)
    return db, modeler


def _cmd_serve(args: argparse.Namespace) -> int:
    db, modeler = _open_storage_and_modeler(args.db)
    router = HybridDecisionRouter(
        opponent_modeler=modeler,
        enable_rnr=not args.disable_rnr,
        enable_depth_limited_postflop=True,
        sampling_mode=args.sampling,
        seed=args.seed,
        telemetry_log_path=args.telemetry_log,
    )
    run_server(host=args.host, port=args.port, router=router, db=db, opponent_modeler=modeler)
    return 0


def _cmd_solve_river(args: argparse.Namespace) -> int:
    board = _parse_cards_compact(args.board)
    dead = set(board)
    oop = HandRange.from_notation(args.oop, dead_cards=dead)
    ip = HandRange.from_notation(args.ip, dead_cards=dead)
    bet_sizes = tuple(float(x) for x in args.bet_sizes.split(",") if x.strip())

    villain_bias = None
    if args.villain_bias:
        villain_bias = json.loads(args.villain_bias)

    if len(board) == 5:
        solver = RiverDCFRSolver(
            RiverSolverConfig(
                bet_sizes_pot=bet_sizes,
                iterations=args.iterations,
                target_exploitability_pct=args.target_exploit,
                time_budget_ms=args.time_budget_ms,
            )
        )
        res = solver.solve(
            board=board,
            oop_range=oop,
            ip_range=ip,
            pot_before_river=args.pot,
            effective_stack=args.stack,
            acting_player=args.acting_player,
            rake_pct=args.rake_pct,
            rake_cap=args.rake_cap,
            rnr_p=args.rnr_p,
            villain_action_bias=villain_bias,
        )
        iso_key = None
    elif len(board) == 4:
        dl = DepthLimitedPostflopSolver(
            PostflopDepthLimitedConfig(
                turn_bet_sizes_pot=bet_sizes,
                turn_iterations=args.iterations,
                time_budget_ms=args.time_budget_ms,
            )
        )
        res = dl.solve_turn(
            board4=board,
            oop_range=oop,
            ip_range=ip,
            pot_before_turn=args.pot,
            effective_stack=args.stack,
            acting_player=args.acting_player,
            rake_pct=args.rake_pct,
            rake_cap=args.rake_cap,
            rnr_p=args.rnr_p,
            villain_action_bias=villain_bias,
        )
        iso_key = None
    elif len(board) == 3:
        dl = DepthLimitedPostflopSolver(
            PostflopDepthLimitedConfig(
                flop_bet_sizes_pot=bet_sizes,
                flop_iterations=args.iterations,
                time_budget_ms=args.time_budget_ms,
            )
        )
        res, iso_key, _hit = dl.solve_flop(
            board3=board,
            oop_range=oop,
            ip_range=ip,
            pot_before_flop=args.pot,
            effective_stack=args.stack,
            acting_player=args.acting_player,
            rake_pct=args.rake_pct,
            rake_cap=args.rake_cap,
            rnr_p=args.rnr_p,
            villain_action_bias=villain_bias,
        )
    else:
        raise ValueError("Board must contain 3 (Flop), 4 (Turn), or 5 (River) cards")

    output = {
        "board": [card_to_str(c) for c in board],
        "isomorphic_flop": iso_key,
        "pot": args.pot,
        "effective_stack": args.stack,
        "rake_pct": args.rake_pct,
        "rnr_p": res.rnr_p,
        "oop_combos": len(res.oop_combos),
        "ip_combos": len(res.ip_combos),
        "iterations_run": res.iterations_run,
        "latency_ms": round(res.latency_ms, 2),
        "oop_ev": round(res.oop_ev, 4),
        "ip_ev": round(res.ip_ev, 4),
        "exploitability_chips": round(res.exploitability_chips, 5),
        "exploitability_pct_pot": round(res.exploitability_pct_pot, 4),
        "gto_safety_exploitability_pct": (
            None
            if res.gto_safety_exploitability_pct is None
            else round(res.gto_safety_exploitability_pct, 4)
        ),
        "root_actions": [label for label, _ in res.root_actions],
        "aggregate_strategy": {k: round(v, 4) for k, v in res.aggregate_strategy().items()},
    }

    if args.hero_hand:
        hc = _parse_cards_compact(args.hero_hand)
        if len(hc) != 2:
            raise ValueError("--hero-hand must have 2 cards")
        if hc[0] in dead or hc[1] in dead:
            raise ValueError(f"--hero-hand {args.hero_hand!r} overlaps with board {args.board!r}")
        strat, evs = res.combo_decision(canonical_combo(hc[0], hc[1]))
        output["hero_hand"] = [card_to_str(hc[0]), card_to_str(hc[1])]
        output["hero_strategy"] = {k: round(v, 4) for k, v in strat.items()}
        output["hero_action_evs"] = {k: round(v, 4) for k, v in evs.items()}

    print(json.dumps(output, indent=2, ensure_ascii=False))
    return 0


def _build_opponent(kind: str, seed: int) -> PokerAgent:
    if kind == "tag":
        return TightAggressiveBaseline(seed=seed)
    if kind == "lag":
        return LooseAggressiveBaseline(seed=seed)
    if kind == "calling_station":
        return CallingStationBaseline(seed=seed)
    if kind == "nit":
        return NitBaseline(seed=seed)
    if kind == "tilt_drift":
        return NonStationaryTiltBaseline(switch_after_hands=50, seed=seed)
    if kind == "random":
        return RandomLegalBaseline(seed=seed)
    if kind == "self":
        return RouterAgent(
            HybridDecisionRouter(
                river_solver=RiverDCFRSolver(RiverSolverConfig(iterations=120, time_budget_ms=400)),
                seed=seed + 17,
                equity_samples=120,
            ),
            agent_name="PoketextHybridDCFR_Mirror",
        )
    raise ValueError(f"Unknown opponent: {kind}")


def _cmd_benchmark(args: argparse.Namespace) -> int:
    db, modeler = _open_storage_and_modeler(args.db)
    hero_router = HybridDecisionRouter(
        river_solver=RiverDCFRSolver(
            RiverSolverConfig(
                iterations=args.river_iterations,
                time_budget_ms=args.river_budget_ms,
                max_combos_per_side=args.max_combos,
            )
        ),
        postflop_solver=DepthLimitedPostflopSolver(
            PostflopDepthLimitedConfig(
                flop_iterations=max(50, args.river_iterations // 2),
                turn_iterations=max(70, int(args.river_iterations * 0.7)),
                flop_runouts=120,
                max_combos_per_side=min(70, args.max_combos),
                time_budget_ms=args.river_budget_ms,
            )
        ),
        opponent_modeler=modeler,
        enable_rnr=args.enable_rnr,
        enable_depth_limited_postflop=not args.disable_postflop_dcfr,
        sampling_mode=args.sampling,
        seed=args.seed,
        equity_samples=args.equity_samples,
    )
    hero_name = "Poketext_Adaptive_RNR" if args.enable_rnr else "Poketext_GTO_DCFR"
    hero = RouterAgent(hero_router, agent_name=hero_name)
    villain = _build_opponent(args.opponent, seed=args.seed + 100)

    cfg = MatchConfig(
        num_deals=args.deals,
        duplicate=not args.no_duplicate,
        starting_stack_bb=args.stack_bb,
        rake_pct=args.rake_pct,
        rake_cap_bb=args.rake_cap_bb,
        seed=args.seed,
        aivat_mc_samples=args.aivat_samples,
        log_jsonl_path=args.log_jsonl,
        table_id=f"cli_{args.opponent}_{'rnr' if args.enable_rnr else 'gto'}_{args.seed}",
    )
    summary, _outcomes = run_duplicate_match(hero, villain, cfg, db=db)
    payload = summary.to_dict()
    payload["rnr_activations"] = hero_router.metrics.rnr_activations
    payload["flop_cache_hits"] = hero_router.postflop_solver.cache_hits
    payload["flop_cache_misses"] = hero_router.postflop_solver.cache_misses
    if db is not None:
        db.record_benchmark_run(
            name=f"{hero_name} vs {args.opponent} ({summary.hands}h)",
            summary=payload,
        )
        if modeler is not None:
            payload["villain_profile"] = modeler.get_profile(villain.name).to_dict()
        db.close()

    if args.save_json:
        p = Path(args.save_json)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(payload, indent=2, ensure_ascii=False), encoding="utf-8")
    print(json.dumps(payload, indent=2, ensure_ascii=False))
    return 0


def _cmd_read_screenshot(args: argparse.Namespace) -> int:
    import base64
    import mimetypes

    from poketext.vision.screenshot_reader import ScreenshotReader, ScreenshotReaderError

    path = Path(args.image)
    media_type = mimetypes.guess_type(path.name)[0] or ""
    hints: dict[str, object] = {}
    if args.bb is not None:
        hints["big_blind"] = args.bb
    if args.units:
        hints["stack_units"] = args.units
    if args.hero:
        hints["hero_name"] = args.hero
    reader = ScreenshotReader(model=args.model, effort=args.effort, backend=args.backend)
    try:
        out = reader.digitize(base64.b64encode(path.read_bytes()).decode("ascii"), media_type, hints)
    except ScreenshotReaderError as exc:
        print(f"Error: {exc}")
        return 1
    print(json.dumps(out if args.raw else {k: out[k] for k in ("draft", "warnings", "uncertain_fields", "notes")}, indent=2, ensure_ascii=False))
    return 0


def _cmd_import_history(args: argparse.Namespace) -> int:
    from poketext.history.importer import import_hand_histories
    from poketext.server.api import create_decision_server
    from poketext.study.service import StudyError

    db, modeler = _open_storage_and_modeler(args.db)
    router = HybridDecisionRouter(opponent_modeler=modeler, enable_depth_limited_postflop=True, seed=args.seed)
    srv = create_decision_server(host="127.0.0.1", port=0, router=router, db=db, opponent_modeler=modeler)
    try:
        text = "\n\n\n".join(Path(f).read_text(encoding="utf-8-sig", errors="replace") for f in args.files)
        totals = {"imported": 0, "duplicates": 0, "failed": 0, "reviews_created": 0}
        offset: int | None = 0
        total = 0
        while offset is not None:
            out = import_hand_histories(
                srv.study_service,
                {
                    "text": text,
                    "offset": offset,
                    "limit": 25,
                    "review_hero_decisions": args.review,
                    "rake_pct": args.rake_pct,
                    "rake_cap_bb": args.rake_cap_bb,
                },
            )
            total = out["total_hands"]
            if offset == 0:
                for err in out["parse_errors"]:
                    print(f"  no leída {err.get('hand_id') or '#' + str(err['index'])}: {err['error']}")
            for r in out["results"]:
                if r["status"] == "failed":
                    print(f"  no reproducible {r['hand_id']}: {r.get('error')}")
            for k in totals:
                totals[k] += out[k]
            offset = out["next_offset"]
            done = total if offset is None else offset
            print(f"{done}/{total} manos procesadas")
    except StudyError as exc:
        print(f"Error: {exc}")
        return 1
    finally:
        srv.server_close()
    print(
        f"Importadas {totals['imported']} · ya estaban {totals['duplicates']} · no reproducibles {totals['failed']}"
        + (f" · decisiones comparadas {totals['reviews_created']}" if args.review else "")
    )
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="poketext",
        description="API-native Cash-Game NLHE RTA engine, Bayesian Opponent Modeler & AIVAT MVP",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_srv = sub.add_parser("serve", help="Start Web MVP Console + HTTP JSON & ACPC API server")
    p_srv.add_argument("--host", default="127.0.0.1")
    p_srv.add_argument("--port", type=int, default=8080)
    p_srv.add_argument("--db", default="data/poketext.db", help="SQLite database path")
    p_srv.add_argument("--disable-rnr", action="store_true", help="Run pure GTO without RNR")
    p_srv.add_argument("--sampling", choices=("mixed", "argmax"), default="mixed")
    p_srv.add_argument("--seed", type=int, default=2026)
    p_srv.add_argument("--telemetry-log", default=None)
    p_srv.set_defaults(func=_cmd_serve)

    p_riv = sub.add_parser("solve-river", help="Solve Flop/Turn/River spot via DCFR+ / RNR / Rake")
    p_riv.add_argument("--board", required=True, help="3, 4, or 5 board cards e.g. AsKd7c2s9h")
    p_riv.add_argument("--oop", required=True, help="OOP range notation e.g. 'AA,KK,76s'")
    p_riv.add_argument("--ip", required=True, help="IP range notation e.g. 'QQ,JJ,AQs'")
    p_riv.add_argument("--pot", type=float, default=20.0)
    p_riv.add_argument("--stack", type=float, default=60.0)
    p_riv.add_argument("--bet-sizes", default="0.5,1.0")
    p_riv.add_argument("--rake-pct", type=float, default=0.0)
    p_riv.add_argument("--rake-cap", type=float, default=0.0)
    p_riv.add_argument("--rnr-p", type=float, default=0.0)
    p_riv.add_argument("--villain-bias", default=None, help='JSON e.g. \'{"fold":0.8,"call":0.2}\'')
    p_riv.add_argument("--iterations", type=int, default=300)
    p_riv.add_argument("--target-exploit", type=float, default=0.15)
    p_riv.add_argument("--time-budget-ms", type=int, default=5000)
    p_riv.add_argument("--acting-player", type=int, choices=(0, 1), default=0)
    p_riv.add_argument("--hero-hand", default=None, help="Optional 2-card hand e.g. AcAh")
    p_riv.set_defaults(func=_cmd_solve_river)

    p_bench = sub.add_parser("benchmark", help="Run a HU Duplicate Match with AIVAT & optional RNR")
    p_bench.add_argument(
        "--opponent",
        choices=("tag", "lag", "calling_station", "nit", "tilt_drift", "random", "self"),
        default="lag",
    )
    p_bench.add_argument("--deals", type=int, default=100)
    p_bench.add_argument("--no-duplicate", action="store_true")
    p_bench.add_argument("--stack-bb", type=float, default=100.0)
    p_bench.add_argument("--rake-pct", type=float, default=0.05)
    p_bench.add_argument("--rake-cap-bb", type=float, default=3.0)
    p_bench.add_argument("--db", default="data/poketext.db")
    p_bench.add_argument("--enable-rnr", action="store_true")
    p_bench.add_argument("--disable-postflop-dcfr", action="store_true")
    p_bench.add_argument("--sampling", choices=("mixed", "argmax"), default="mixed")
    p_bench.add_argument("--river-iterations", type=int, default=140)
    p_bench.add_argument("--river-budget-ms", type=int, default=350)
    p_bench.add_argument("--max-combos", type=int, default=80)
    p_bench.add_argument("--equity-samples", type=int, default=120)
    p_bench.add_argument("--aivat-samples", type=int, default=140)
    p_bench.add_argument("--seed", type=int, default=2026)
    p_bench.add_argument("--log-jsonl", default=None)
    p_bench.add_argument("--save-json", default=None)
    p_bench.set_defaults(func=_cmd_benchmark)

    p_shot = sub.add_parser(
        "read-screenshot",
        help="Post-session: digitize a table screenshot into a Custom Simulator builder draft (Claude vision)",
    )
    p_shot.add_argument("image", help="PNG/JPEG/WEBP/GIF file")
    p_shot.add_argument("--bb", type=float, default=None, help="Big blind in screen units, if not visible")
    p_shot.add_argument("--units", choices=("currency", "chips", "big_blinds"), default=None)
    p_shot.add_argument("--hero", default=None, help="Your screen name, to help find the hero seat")
    p_shot.add_argument("--model", default=None, help="Claude model (default claude-opus-5-5)")
    p_shot.add_argument("--effort", default=None, choices=("low", "medium", "high", "xhigh", "max"))
    p_shot.add_argument("--backend", choices=["auto", "claude_code", "api"], default=None, help="claude_code: tu sesión de Claude Code (suscripción); api: API key / ant auth login")
    p_shot.add_argument("--raw", action="store_true", help="Also print the raw extraction and usage")
    p_shot.set_defaults(func=_cmd_read_screenshot)

    p_hist = sub.add_parser(
        "import-history",
        help="Post-session: import exported PokerStars/GGPoker cash NLHE hand histories into SQLite",
    )
    p_hist.add_argument("files", nargs="+", help="Hand history .txt files")
    p_hist.add_argument("--db", default="data/poketext.db")
    p_hist.add_argument("--review", action="store_true", help="Compare every hero decision with the RTA")
    p_hist.add_argument("--rake-pct", type=float, default=0.05)
    p_hist.add_argument("--rake-cap-bb", type=float, default=3.0)
    p_hist.add_argument("--seed", type=int, default=2026)
    p_hist.set_defaults(func=_cmd_import_history)

    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return int(args.func(args))


if __name__ == "__main__":
    raise SystemExit(main())
