"""Reference External Observer / Live Table Replication Bot for Poketext RTA.

Demonstrates how an external bot connected to a consented private poker environment
can replicate EVERY live table event in real time WITHOUT ever stopping or resetting
an active hand:
  - Attach to an existing table session (GET /v1/custom-table/sessions) or create one
  - Add new players mid-hand (waiting_for_next_hand=True)
  - Queue departures (leave_after_hand=True) or Sit-Out / Sit-In transitions
  - Live-adjust stacks (add_bb / set_stack_bb) in "next_hand" or "immediate" mode
  - Swap the player occupying a seat without stopping the table
  - Update stakes, ante, straddle, and rake live via POST /v1/custom-table/live-patch
  - Drive actions with optional seat sync guards & real timing telemetry

Usage:
    python scripts/live_table_bot_demo.py --url http://127.0.0.1:8080 --steps 25
    python scripts/live_table_bot_demo.py --session-id ctbl_xxxx --steps 40
"""

from __future__ import annotations

import argparse
import json
import random
import time
import urllib.error
import urllib.request
from typing import Any


def _req(base_url: str, path: str, body: dict[str, Any] | None = None) -> dict[str, Any]:
    url = f"{base_url.rstrip('/')}{path}"
    data = json.dumps(body).encode("utf-8") if body is not None else None
    headers = {"Content-Type": "application/json"} if body is not None else {}
    req = urllib.request.Request(url, data=data, headers=headers, method="POST" if body is not None else "GET")
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))


def run_demo(base_url: str, session_id: str | None, steps: int, delay_s: float, seed: int) -> None:
    rng = random.Random(seed)
    pool = [
        ("External_Shark", "ai_rta"),
        ("Mirror_LAG", "bot_lag"),
        ("Mirror_Whale", "bot_calling_station"),
        ("Mirror_TAG", "bot_tag"),
        ("Mirror_Nit", "bot_nit"),
        ("Mirror_Tilt", "bot_tilt"),
    ]

    if not session_id:
        sessions = _req(base_url, "/v1/custom-table/sessions").get("sessions", [])
        if sessions:
            session_id = sessions[0]["session_id"]
            print(f"[bot] Attached to existing session: {session_id} ({sessions[0]['name']})")
        else:
            created = _req(
                base_url,
                "/v1/custom-table/create",
                {
                    "preset": "live_6max_autopilot",
                    "name": "Mesa Replicada por Bot Externo",
                    "step_mode": True,
                    "dynamic_ecosystem": False,
                },
            )
            session_id = created["session_id"]
            print(f"[bot] Created new live session: {session_id}")

    # Enable Hero autopilot so the demo runs hands autonomously while we patch the table live
    state = _req(
        base_url,
        "/v1/custom-table/live-patch",
        {
            "session_id": session_id,
            "apply_mode": "next_hand",
            "rules": {"step_mode": True, "hero_autopilot": True},
        },
    )
    print(
        f"[bot] Connected to {session_id} · hand #{state['hand_number']} · "
        f"{state['num_seats']} seats · state_version=v{state['state_version']}"
    )
    print("[bot] Tip: open http://127.0.0.1:8080 -> Simulador Custom -> activate 'Auto-Sync API (600ms)' to watch live!")

    for step_idx in range(1, steps + 1):
        # Periodically apply realistic non-blocking live table mutations WITHOUT stopping the hand!
        if step_idx == 4 and state["num_seats"] < 9:
            pid, ctrl = rng.choice(pool)
            res = _req(
                base_url,
                "/v1/custom-table/live-patch",
                {
                    "session_id": session_id,
                    "apply_mode": "next_hand",
                    "add_players": [{"player_id": f"{pid}_{step_idx}", "controller": ctrl, "stack_bb": 135.0}],
                },
            )
            print(f"[step {step_idx}] LIVE-PATCH (non-blocking join): {res['applied_changes']} -> v{res['state_version']}")
            state = res

        elif step_idx == 9:
            # Adjust a rival stack immediately AND queue a small ante for next hand!
            non_hero = [s for s in state["seats"] if not s["is_hero"]]
            target = rng.choice(non_hero)
            res = _req(
                base_url,
                "/v1/custom-table/live-patch",
                {
                    "session_id": session_id,
                    "apply_mode": "next_hand",
                    "rules": {"ante": 0.1},
                    "update_seats": [{"seat": target["seat"], "add_bb": 35.0, "apply_mode": "immediate"}],
                },
            )
            print(f"[step {step_idx}] LIVE-PATCH (rebuy + queued ante): {res['applied_changes']} -> v{res['state_version']}")
            state = res

        elif step_idx == 15:
            # Swap an opponent in-place (queued for next hand if currently in hand!) + sit-out another
            non_hero = [s for s in state["seats"] if not s["is_hero"]]
            if len(non_hero) >= 2:
                pid, ctrl = rng.choice(pool)
                res = _req(
                    base_url,
                    "/v1/custom-table/live-patch",
                    {
                        "session_id": session_id,
                        "apply_mode": "next_hand",
                        "swap_seats": [
                            {
                                "seat": non_hero[0]["seat"],
                                "player_id": f"{pid}_Swap",
                                "controller": ctrl,
                                "stack_bb": 110.0,
                            }
                        ],
                        "update_seats": [{"seat": non_hero[1]["seat"], "sitting_out": True}],
                    },
                )
                print(f"[step {step_idx}] LIVE-PATCH (swap + sit-out): {res['applied_changes']} -> v{res['state_version']}")
                state = res

        elif step_idx == 21 and state["num_seats"] > 3:
            # Mark a non-hero seat to leave at end of hand (non-blocking!)
            non_hero = [s for s in state["seats"] if not s["is_hero"]]
            leaver = non_hero[-1]
            res = _req(
                base_url,
                "/v1/custom-table/live-patch",
                {
                    "session_id": session_id,
                    "remove_seats": [leaver["seat"]],
                },
            )
            print(f"[step {step_idx}] LIVE-PATCH (non-blocking leave): {res['applied_changes']} -> v{res['state_version']}")
            state = res

        # Advance 1 action (or next hand automatically)
        state = _req(
            base_url,
            "/v1/custom-table/step",
            {"session_id": session_id, "auto_next_hand": True},
        )
        last_ev = state["event_feed"][-1]["text"] if state.get("event_feed") else ""
        print(
            f"[step {step_idx:02d}] H#{state['hand_number']} {state['street'].upper():7s} "
            f"pot={state['pot_bb']:5.1f}bb seats={state['active_seats']}/{state['num_seats']} "
            f"v{state['state_version']} | {last_ev}"
        )
        if delay_s > 0:
            time.sleep(delay_s)


def main() -> None:
    parser = argparse.ArgumentParser(description="Live non-blocking external bot demo for Poketext RTA.")
    parser.add_argument("--url", default="http://127.0.0.1:8080", help="Poketext server base URL")
    parser.add_argument("--session-id", default=None, help="Existing custom table session_id (optional)")
    parser.add_argument("--steps", type=int, default=25, help="Number of simulation steps to run")
    parser.add_argument("--delay", type=float, default=0.5, help="Delay in seconds between steps")
    parser.add_argument("--seed", type=int, default=2026, help="Random seed")
    args = parser.parse_args()
    try:
        run_demo(args.url, args.session_id, args.steps, args.delay, args.seed)
    except urllib.error.URLError as exc:
        raise SystemExit(f"Could not connect to {args.url}: {exc}") from exc


if __name__ == "__main__":
    main()
