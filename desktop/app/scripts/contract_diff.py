"""Replay one request scenario against the Python reference API and the Rust desktop route
table (via the api_bridge example), then diff the JSON *shapes* step by step.

usage (from desktop/):
  CARGO_TARGET_DIR=target-app cargo build -p poketext-desktop --release --example api_bridge
  python -I app/scripts/contract_diff.py .. target-app/release/examples/api_bridge.exe <out_dir>
Writes python.json / rust.json (every request + response) and diff.txt (per-step status and
JSON-shape differences: MISSING in rust, extra in rust, TYPE).
"""
from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import threading
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(sys.argv[1]).resolve()
BRIDGE = Path(sys.argv[2]).resolve()
OUT = Path(sys.argv[3]).resolve()
OUT.mkdir(parents=True, exist_ok=True)
sys.path.insert(0, str(REPO / "src"))


class PyBackend:
    name = "python"

    def __init__(self, workdir: Path) -> None:
        from poketext.engine.router import HybridDecisionRouter
        from poketext.modeling.opponent import OpponentModeler
        from poketext.server.api import create_decision_server
        from poketext.storage.db import PokerDatabase

        db = PokerDatabase(str(workdir / "py.db"))
        modeler = OpponentModeler(db)
        router = HybridDecisionRouter(
            opponent_modeler=modeler,
            enable_rnr=True,
            enable_depth_limited_postflop=True,
            sampling_mode="mixed",
            seed=2026,
        )
        self.srv = create_decision_server(port=0, router=router, db=db, opponent_modeler=modeler)
        self.port = self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def call(self, method, path, query="", body=None):
        url = f"http://127.0.0.1:{self.port}{path}" + (f"?{query}" if query else "")
        data = None
        if body is not None:
            data = body.encode() if isinstance(body, str) else json.dumps(body).encode()
        req = urllib.request.Request(url, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(req, timeout=600) as r:
                raw = r.read()
                return r.status, (json.loads(raw) if raw else None)
        except urllib.error.HTTPError as e:
            raw = e.read()
            try:
                return e.code, json.loads(raw)
            except Exception:
                return e.code, raw.decode(errors="replace")

    def close(self):
        self.srv.shutdown()


class RustBackend:
    name = "rust"

    def __init__(self, workdir: Path) -> None:
        self.p = subprocess.Popen(
            [str(BRIDGE), str(workdir)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )

    def call(self, method, path, query="", body=None):
        raw = "" if body is None else (body if isinstance(body, str) else json.dumps(body))
        self.p.stdin.write(json.dumps({"method": method, "path": path, "query": query, "raw": raw}) + "\n")
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        r = json.loads(line)
        return r["status"], r["body"]

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=60)


def _ps_fixture() -> str:
    """The PokerStars fixture of app/src/e2e_tests.rs (single source of truth)."""
    import re

    src = (Path(__file__).resolve().parents[1] / "src" / "e2e_tests.rs").read_text(encoding="utf-8")
    return re.search(r'const PS_SHOWDOWN_FIXTURE: &str = "\\\n(.*?)";', src, re.S).group(1)


PS_HAND = _ps_fixture()


def scenario(be, log):
    def call(label, method, path, query="", body=None):
        st, out = be.call(method, path, query, body)
        log.append({"label": label, "method": method, "path": path, "status": st, "body": out})
        return st, out

    call("health", "GET", "/v1/health")
    call("metrics0", "GET", "/v1/metrics")
    call("vision_status", "GET", "/v1/vision/status")
    call("players_empty", "GET", "/v1/players")
    call("pool_empty", "GET", "/v1/pool")
    call("benchmarks_empty", "GET", "/v1/benchmarks")
    call("presets", "GET", "/v1/custom-table/presets")
    call("sessions_empty", "GET", "/v1/custom-table/sessions")
    call("reviews_empty", "GET", "/v1/study/reviews", "limit=5")
    call("unknown_get", "GET", "/v1/nope")
    call("unknown_post", "POST", "/v1/nope", body={})

    # --- HU table ---
    sid = None
    for hand in range(3):
        body = {"human_id": "Drv", "starting_stack_bb": 100, "rake_pct": 0.05, "rake_cap_bb": 3.0, "advisor_enabled": True}
        if sid:
            body["session_id"] = sid
        st, t = call(f"table_new_{hand}", "POST", "/v1/table/new", body=body)
        sid = t.get("session_id")
        guard = 0
        while st == 200 and not t.get("finished") and guard < 30:
            guard += 1
            legal = t.get("legal_actions") or []
            pick = next((la for la in legal if la["action"] in ("check", "call")), legal[0] if legal else None)
            if pick is None:
                break
            st, t = call(f"table_action_{hand}", "POST", "/v1/table/action",
                         body={"session_id": sid, "action": pick["action"], "amount": pick.get("min_amount", 0), "advisor_enabled": True})
    call("table_action_bad_session", "POST", "/v1/table/action", body={"session_id": "nope", "action": "fold"})
    call("table_action_missing", "POST", "/v1/table/action", body={})
    call("players_after_hu", "GET", "/v1/players")
    call("player_drv", "GET", "/v1/players/Drv")
    call("player_rta", "GET", "/v1/players/Poketext_RTA")
    call("player_unknown", "GET", "/v1/players/Nobody")
    call("pool_after_hu", "GET", "/v1/pool")
    call("metrics_after_hu", "GET", "/v1/metrics")

    # --- Custom table ---
    st, s = call("ct_create", "POST", "/v1/custom-table/create", body={"preset": "sixmax_mixed", "step_mode": True})
    csid = s.get("session_id")
    call("ct_get", "GET", f"/v1/custom-table/{csid}")
    call("ct_sessions", "GET", "/v1/custom-table/sessions")
    did_undo = False
    guard = 0
    while st == 200 and not s.get("finished") and guard < 120:
        guard += 1
        if s.get("pending_bot_step"):
            st, s = call("ct_step", "POST", "/v1/custom-table/step", body={"session_id": csid, "auto_next_hand": False})
            continue
        legal = s.get("legal_actions") or []
        if not legal:
            st, s = call("ct_step_nolegal", "POST", "/v1/custom-table/step", body={"session_id": csid, "simulate_manual": True})
            continue
        pick = next((la for la in legal if la["action"] in ("check", "call")), legal[0])
        st, s = call("ct_action", "POST", "/v1/custom-table/action",
                     body={"session_id": csid, "action": pick["action"], "amount": pick.get("min_amount", 0), "advisor_enabled": True})
        if not did_undo and st == 200 and s.get("can_undo"):
            did_undo = True
            st, s = call("ct_undo", "POST", "/v1/custom-table/undo", body={"session_id": csid})
    call("ct_options", "POST", "/v1/custom-table/options", body={"session_id": csid, "advisor_enabled": True, "auto_top_up": True})
    call("ct_rebuy", "POST", "/v1/custom-table/players/rebuy", body={"session_id": csid, "seat": 0, "add_bb": 10, "apply_mode": "immediate"})
    call("ct_update", "POST", "/v1/custom-table/players/update", body={"session_id": csid, "seat": 2, "player_id": "LAG_Renamed"})
    call("ct_add", "POST", "/v1/custom-table/players/add", body={"session_id": csid, "player_id": "Newbie", "controller": "bot_tag", "stack_bb": 80})
    call("ct_sitout", "POST", "/v1/custom-table/players/sit-out", body={"session_id": csid, "seat": 6, "sitting_out": True})
    call("ct_swap", "POST", "/v1/custom-table/players/swap", body={"session_id": csid, "seat": 5, "player_id": "Swapped", "controller": "bot_nit", "stack_bb": 90})
    call("ct_live_patch", "POST", "/v1/custom-table/live-patch", body={"session_id": csid, "rules": {"rake_pct": 0.04}, "update_seats": [{"seat": 1, "add_bb": 5}]})
    call("ct_remove", "POST", "/v1/custom-table/players/remove", body={"session_id": csid, "seat": 6})
    call("ct_next", "POST", "/v1/custom-table/next-hand", body={"session_id": csid, "rotate_button": True, "advisor_enabled": True})
    call("ct_404", "POST", "/v1/custom-table/undo", body={"session_id": "nope"})
    call("ct_get_404", "GET", "/v1/custom-table/nope")
    call("ct_bad_route", "POST", "/v1/custom-table/frobnicate", body={"session_id": csid})
    # Manual deck session for cards/showdown routes
    st, m = call("ct_manual_create", "POST", "/v1/custom-table/create", body={"preset": "sixmax_manual"})
    msid = m.get("session_id")
    if m.get("awaiting_cards"):
        call("ct_cards_auto", "POST", "/v1/custom-table/cards", body={"session_id": msid, "target": m["awaiting_cards"], "auto_deal": True})
    call("ct_sessions_2", "GET", "/v1/custom-table/sessions")

    # --- Solver lab ---
    call("solve_river", "POST", "/v1/solve/spot", body={"board": "AsKd7c2s9h", "oop_range": "AA,KK,99,76s", "ip_range": "QQ,JJ,AQs", "pot": 20, "effective_stack": 40, "iterations": 60,
                                                       "rnr_p": 0.5, "villain_bias": {"fold": 0.8, "call": 0.15, "raise": 0.05}, "compare_gto_vs_rnr": True})
    call("solve_turn", "POST", "/v1/solve/spot", body={"board": "KsQh7d3c", "oop_range": "KK,QQ,KQs", "ip_range": "AA,JJ,AQo", "pot": 18, "effective_stack": 54, "iterations": 40})
    call("solve_bad", "POST", "/v1/solve/spot", body={"board": "AsAs7c", "oop_range": "AA", "ip_range": "KK"})

    # --- Decide ---
    base = {"hand_id": "d1", "game_type": "nlhe_hu", "button_seat": 1, "small_blind": 0.5, "big_blind": 1.0, "time_budget_ms": 2000}
    call("decide_preflop", "POST", "/v1/decide", body={**base, "street": "preflop", "hero_seat": 1, "hole_cards": ["As", "Kd"], "board": [],
        "seats": [{"seat": 0, "player_id": "Drv", "stack": 99, "committed_street": 1, "committed_total": 1, "in_hand": True, "all_in": False},
                  {"seat": 1, "player_id": "Poketext_RTA", "stack": 99.5, "committed_street": 0.5, "committed_total": 0.5, "in_hand": True, "all_in": False}],
        "actions": [], "legal_actions": [{"action": "fold", "min_amount": 0, "max_amount": 0}, {"action": "call", "min_amount": 1, "max_amount": 1}, {"action": "raise", "min_amount": 2, "max_amount": 100}]})
    post_seats = [{"seat": 0, "player_id": "Poketext_RTA", "stack": 80, "committed_street": 0, "committed_total": 20, "in_hand": True, "all_in": False},
                  {"seat": 1, "player_id": "Drv", "stack": 80, "committed_street": 0, "committed_total": 20, "in_hand": True, "all_in": False}]
    acts = [{"street": "preflop", "seat": 1, "action": "raise", "amount": 2.5}, {"street": "preflop", "seat": 0, "action": "call", "amount": 2.5}]
    legal = [{"action": "check", "min_amount": 0, "max_amount": 0}, {"action": "bet", "min_amount": 1, "max_amount": 80}]
    for street, board in (("flop", ["Ac", "Kd", "7c"]), ("turn", ["Ac", "Kd", "7c", "2s"]), ("river", ["Ac", "Kd", "7c", "2s", "9h"])):
        call(f"decide_{street}", "POST", "/v1/decide", body={**base, "street": street, "hero_seat": 0, "hole_cards": ["As", "Ah"], "board": board,
             "seats": post_seats, "actions": acts, "legal_actions": legal})
    call("decide_bad", "POST", "/v1/decide", body={"street": "river"})
    call("acpc_json", "POST", "/v1/decide/acpc", body={"matchstate": "MATCHSTATE:0:12:r300c/cc/cc/:QhQd|/AsKd7c/2s/9h"})
    call("acpc_raw", "POST", "/v1/decide/acpc", body="MATCHSTATE:1:7::|AsKd")
    call("acpc_bad", "POST", "/v1/decide/acpc", body={"matchstate": "GARBAGE"})
    call("acpc_missing", "POST", "/v1/decide/acpc", body={})
    call("metrics_after_decide", "GET", "/v1/metrics")

    # --- Study / history ---
    call("import", "POST", "/v1/history/import", body={"text": PS_HAND, "review_hero_decisions": True})
    call("import_dup", "POST", "/v1/history/import", body={"text": PS_HAND, "review_hero_decisions": True})
    call("import_empty", "POST", "/v1/history/import", body={"text": ""})
    call("import_not_obj", "POST", "/v1/history/import", body=[1, 2])
    st, rv = call("review", "POST", "/v1/study/review", body={
        "draft": {"name": "Spot", "small_blind": 0.5, "big_blind": 1.0, "button_seat": 0, "hero_seat": 0, "street": "flop", "initial_board": "Ks7d2c", "initial_pot_bb": 6.5,
                  "seats": [{"player_id": "StudyHero", "stack_bb": 97, "hole_cards": "AhKd", "status": "active", "street_bet_bb": 0},
                            {"player_id": "StudyVillain", "stack_bb": 97, "hole_cards": "", "status": "active", "street_bet_bb": 2}]},
        "hero_action": {"action": "call", "amount_bb": 2}, "source": "manual", "source_ref": "x", "notes": "n"})
    call("review_missing", "POST", "/v1/study/review", body={})
    call("reviews", "GET", "/v1/study/reviews", "limit=50")
    call("reviews_src", "GET", "/v1/study/reviews", "limit=50&source=hand_history")
    call("reviews_badlimit", "GET", "/v1/study/reviews", "limit=abc")
    if isinstance(rv, dict) and rv.get("id") is not None:
        call("review_delete", "POST", "/v1/study/reviews/delete", body={"id": rv["id"]})
        call("review_delete_again", "POST", "/v1/study/reviews/delete", body={"id": rv["id"]})
    call("review_delete_bad", "POST", "/v1/study/reviews/delete", body={})
    call("sessions_after_study", "GET", "/v1/custom-table/sessions")

    # --- Benchmarks ---
    call("bench_run", "POST", "/v1/benchmarks/run", body={"opponent": "calling_station", "deals": 10, "seed": 2026})
    call("bench_list", "GET", "/v1/benchmarks")
    call("bench_bad", "POST", "/v1/benchmarks/run", body={"opponent": "nobody", "deals": 10})
    call("players_final", "GET", "/v1/players")
    call("health_final", "GET", "/v1/health")


def shape(v, prefix="$", acc=None):
    if acc is None:
        acc = {}
    t = type(v).__name__
    t = {"NoneType": "null", "int": "num", "float": "num", "dict": "obj", "list": "arr"}.get(t, t)
    acc.setdefault(prefix, set()).add(t)
    if isinstance(v, dict):
        for k, x in v.items():
            shape(x, f"{prefix}.{k}", acc)
    elif isinstance(v, list):
        for x in v:
            shape(x, f"{prefix}[]", acc)
    return acc


def main():
    results = {}
    for cls in (RustBackend, PyBackend):
        wd = Path(tempfile.mkdtemp(prefix=f"pkt_{cls.name}_"))
        be = cls(wd)
        log = []
        try:
            scenario(be, log)
        finally:
            be.close()
        results[cls.name] = log
        (OUT / f"{cls.name}.json").write_text(json.dumps(log, indent=1, ensure_ascii=False, default=str), encoding="utf-8")
        print(f"{cls.name}: {len(log)} calls", flush=True)

    # Group by label (merging repeats), then diff shapes + statuses.
    def group(log):
        g = {}
        for e in log:
            d = g.setdefault(e["label"], {"status": set(), "shape": {}})
            d["status"].add(e["status"])
            for k, ts in shape(e["body"]).items():
                d["shape"].setdefault(k, set()).update(ts)
        return g

    gp, gr = group(results["python"]), group(results["rust"])
    lines = []
    for label in gp.keys() | gr.keys():
        p, r = gp.get(label), gr.get(label)
        if p is None or r is None:
            lines.append(f"## {label}: only in {'rust' if p is None else 'python'}")
            continue
        out = []
        if p["status"] != r["status"]:
            out.append(f"  STATUS python={sorted(p['status'])} rust={sorted(r['status'])}")
        for k in sorted(p["shape"].keys() - r["shape"].keys()):
            out.append(f"  MISSING in rust: {k} {sorted(p['shape'][k])}")
        for k in sorted(r["shape"].keys() - p["shape"].keys()):
            out.append(f"  extra in rust:   {k} {sorted(r['shape'][k])}")
        for k in sorted(p["shape"].keys() & r["shape"].keys()):
            pt, rt = p["shape"][k], r["shape"][k]
            if pt != rt:
                out.append(f"  TYPE {k}: python={sorted(pt)} rust={sorted(rt)}")
        if out:
            lines.append(f"## {label}")
            lines.extend(out)
    (OUT / "diff.txt").write_text("\n".join(lines), encoding="utf-8")
    print(f"diff lines: {len(lines)}")


if __name__ == "__main__":
    main()
