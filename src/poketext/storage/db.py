"""Persistent, thread-safe SQLite storage for cash-game history and opponent stats.

Implements Layer A (table economics), Layer C (persistent per-player action/showdown
histories with EWMA decay and showdown-censoring counters), and Layer D (pool priors
plus A/B benchmark run tracking). Uses Python 3.12 stdlib sqlite3 in WAL mode with
an RLock for safe concurrent access from the HTTP server and evaluation harness.
"""

from __future__ import annotations

import json
import sqlite3
import threading
import time
from pathlib import Path
from typing import Any, Sequence

EWMA_DECAY: float = 0.96

CANONICAL_NODES: tuple[str, ...] = (
    "preflop_rfi",
    "preflop_vs_open",
    "preflop_vs_3bet",
    "flop_cbet",
    "flop_vs_cbet",
    "turn_barrel",
    "turn_vs_bet",
    "river_bet",
    "river_vs_bet",
)

ACTION_GROUPS: tuple[str, ...] = ("fold", "check", "call", "bet", "raise")

SIZING_BUCKETS: tuple[str, ...] = ("small", "medium", "large", "overbet")

STRENGTH_SCORES: dict[str, float] = {
    "air": 0.1,
    "bluff_catcher": 0.4,
    "medium_value": 0.7,
    "strong_nuts": 0.95,
}

# Postflop nodes where the acting player is NOT facing a bet (all_in -> bet).
UNOPENED_BET_NODES: frozenset[str] = frozenset({"flop_cbet", "turn_barrel", "river_bet"})

_SESSION_PNL_EWMA_DECAY: float = 0.90
_DECISION_MS_EWMA_DECAY: float = 0.90


def sizing_bucket_for_frac(bet_frac_pot: float) -> str:
    """Map a bet fraction of pot to one of ('small', 'medium', 'large', 'overbet')."""
    if bet_frac_pot < 0.35:
        return "small"
    if bet_frac_pot <= 0.65:
        return "medium"
    if bet_frac_pot <= 1.10:
        return "large"
    return "overbet"


def normalize_action_group(action: str, node_key: str = "") -> str:
    """Normalize raw action strings into canonical action_group values.

    Canonical groups: 'fold', 'check', 'call', 'bet', 'raise'.
    Normalizes 'all_in' into 'bet' when not facing a bet (e.g. flop_cbet, turn_barrel,
    river_bet) or 'raise' when facing a bet / preflop blinds.
    """
    token = action.strip().lower()
    if token == "fold":
        return "fold"
    if token == "check":
        return "check"
    if token in ("call", "limp"):
        return "call"
    if token in ("all_in", "allin", "shove", "jam"):
        return "bet" if node_key in UNOPENED_BET_NODES else "raise"
    if token == "bet" or token.startswith("bet_"):
        return "bet"
    if token == "raise" or token.startswith("raise_"):
        return "raise"
    raise ValueError(f"Unsupported action string for normalization: {action!r}")


def normalize_strength_bucket(strength_bucket: str) -> str:
    """Normalize showdown strength bucket labels."""
    token = strength_bucket.strip().lower().replace("-", "_").replace("/", "_").replace(" ", "_")
    if token in STRENGTH_SCORES:
        return token
    aliases = {
        "nuts": "strong_nuts",
        "strong": "strong_nuts",
        "value": "medium_value",
        "medium": "medium_value",
        "catcher": "bluff_catcher",
        "bluff": "air",
    }
    if token in aliases:
        return aliases[token]
    return "bluff_catcher"


class PokerDatabase:
    """Thread-safe SQLite database for poker hands, player profiles, and benchmarks."""

    def __init__(
        self,
        db_path: str | Path = "data/poketext.db",
        ewma_decay: float = EWMA_DECAY,
    ) -> None:
        if not (0.0 < ewma_decay < 1.0):
            raise ValueError(f"ewma_decay must be in (0, 1), got {ewma_decay}")
        self.ewma_decay = float(ewma_decay)
        self._lock = threading.RLock()

        path_str = str(db_path)
        self.is_memory = path_str == ":memory:"
        self.db_path = path_str if self.is_memory else str(Path(db_path))

        if not self.is_memory:
            Path(self.db_path).parent.mkdir(parents=True, exist_ok=True)

        self._conn = sqlite3.connect(
            self.db_path,
            check_same_thread=False,
            timeout=30.0,
        )
        self._conn.row_factory = sqlite3.Row
        self._closed = False
        self._init_schema()

    def __enter__(self) -> PokerDatabase:
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def _init_schema(self) -> None:
        with self._lock:
            cur = self._conn.cursor()
            if not self.is_memory:
                cur.execute("PRAGMA journal_mode=WAL;")
                cur.execute("PRAGMA synchronous=NORMAL;")
            cur.execute("PRAGMA foreign_keys=ON;")

            cur.executescript(
                """
                CREATE TABLE IF NOT EXISTS tables (
                    table_id TEXT PRIMARY KEY,
                    game_type TEXT,
                    small_blind REAL,
                    big_blind REAL,
                    ante REAL,
                    rake_pct REAL,
                    rake_cap_bb REAL,
                    no_flop_no_drop INTEGER,
                    updated_at REAL
                );

                CREATE TABLE IF NOT EXISTS hands (
                    hand_id TEXT PRIMARY KEY,
                    table_id TEXT,
                    deal_id INTEGER,
                    board TEXT,
                    pot_bb REAL,
                    rake_bb REAL,
                    final_street TEXT,
                    went_to_showdown INTEGER,
                    hero_id TEXT,
                    villain_id TEXT,
                    hero_net_bb REAL,
                    all_in_ev_bb REAL,
                    aivat_net_bb REAL,
                    created_at REAL
                );

                CREATE TABLE IF NOT EXISTS actions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    hand_id TEXT,
                    player_id TEXT,
                    street TEXT,
                    node_key TEXT,
                    action TEXT,
                    bet_frac_pot REAL,
                    effective_spr REAL,
                    decision_time_ms REAL,
                    is_hero INTEGER
                );

                CREATE TABLE IF NOT EXISTS player_showdowns (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    hand_id TEXT,
                    player_id TEXT,
                    hole_cards TEXT,
                    strength_bucket TEXT,
                    final_bet_bucket TEXT,
                    final_bet_frac REAL,
                    created_at REAL
                );

                CREATE TABLE IF NOT EXISTS player_sizing_events (
                    player_id TEXT,
                    sizing_bucket TEXT,
                    total_bets INTEGER,
                    shown_count INTEGER,
                    censored_count INTEGER,
                    strength_sum REAL,
                    PRIMARY KEY (player_id, sizing_bucket)
                );

                CREATE TABLE IF NOT EXISTS player_node_stats (
                    player_id TEXT,
                    node_key TEXT,
                    action_group TEXT,
                    count_total REAL,
                    count_ewma REAL,
                    PRIMARY KEY (player_id, node_key, action_group)
                );

                CREATE TABLE IF NOT EXISTS player_sessions (
                    player_id TEXT PRIMARY KEY,
                    hands_played INTEGER,
                    showdowns INTEGER,
                    saw_flop INTEGER,
                    won_showdown INTEGER,
                    session_net_bb REAL,
                    recent_net_bb_ewma REAL,
                    big_pots_lost INTEGER,
                    avg_decision_ms REAL,
                    last_updated REAL
                );

                CREATE TABLE IF NOT EXISTS benchmark_runs (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT,
                    hero_name TEXT,
                    villain_name TEXT,
                    hands INTEGER,
                    summary_json TEXT,
                    created_at REAL
                );

                CREATE TABLE IF NOT EXISTS study_reviews (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    created_at REAL,
                    source TEXT,
                    source_ref TEXT,
                    street TEXT,
                    position TEXT,
                    hero_cards TEXT,
                    board TEXT,
                    pot_bb REAL,
                    to_call_bb REAL,
                    effective_stack_bb REAL,
                    players_in_hand INTEGER,
                    hero_action TEXT,
                    hero_amount_bb REAL,
                    hero_key TEXT,
                    hero_freq REAL,
                    best_key TEXT,
                    best_freq REAL,
                    verdict TEXT,
                    ev_loss_bb REAL,
                    strategy_json TEXT,
                    advisor_json TEXT,
                    spot_json TEXT,
                    notes TEXT
                );

                CREATE INDEX IF NOT EXISTS idx_study_reviews_created
                    ON study_reviews(created_at);
                CREATE INDEX IF NOT EXISTS idx_hands_created_at
                    ON hands(created_at);
                CREATE INDEX IF NOT EXISTS idx_hands_villain_id
                    ON hands(villain_id);
                CREATE INDEX IF NOT EXISTS idx_actions_hand_id
                    ON actions(hand_id);
                CREATE INDEX IF NOT EXISTS idx_actions_player_node
                    ON actions(player_id, node_key);
                CREATE INDEX IF NOT EXISTS idx_showdowns_player
                    ON player_showdowns(player_id);
                """
            )
            self._conn.commit()

    def upsert_table(
        self,
        table_id: str,
        game_type: str = "nlhe_hu",
        small_blind: float = 0.5,
        big_blind: float = 1.0,
        ante: float = 0.0,
        rake_pct: float = 0.0,
        rake_cap_bb: float = 0.0,
        no_flop_no_drop: bool = True,
    ) -> None:
        now = time.time()
        with self._lock:
            with self._conn:
                self._conn.execute(
                    """
                    INSERT INTO tables (
                        table_id, game_type, small_blind, big_blind, ante,
                        rake_pct, rake_cap_bb, no_flop_no_drop, updated_at
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                    ON CONFLICT(table_id) DO UPDATE SET
                        game_type = excluded.game_type,
                        small_blind = excluded.small_blind,
                        big_blind = excluded.big_blind,
                        ante = excluded.ante,
                        rake_pct = excluded.rake_pct,
                        rake_cap_bb = excluded.rake_cap_bb,
                        no_flop_no_drop = excluded.no_flop_no_drop,
                        updated_at = excluded.updated_at
                    """,
                    (
                        str(table_id),
                        str(game_type),
                        float(small_blind),
                        float(big_blind),
                        float(ante),
                        float(rake_pct),
                        float(rake_cap_bb),
                        1 if no_flop_no_drop else 0,
                        now,
                    ),
                )

    def record_hand(
        self,
        hand_id: str,
        table_id: str,
        deal_id: int,
        board: Sequence[str],
        pot_bb: float,
        rake_bb: float,
        final_street: str,
        went_to_showdown: bool,
        hero_id: str,
        villain_id: str,
        hero_net_bb: float,
        all_in_ev_bb: float,
        aivat_net_bb: float,
        actions: Sequence[dict[str, Any]],
        showdowns: Sequence[dict[str, Any]] | None = None,
        saw_flop_players: Sequence[str] | None = None,
        won_showdown_players: Sequence[str] | None = None,
    ) -> None:
        """Persist a completed hand and atomically update all behavioral aggregates."""
        now = time.time()
        board_list = [str(c) for c in board]
        final_street_norm = str(final_street).strip().lower()
        showdown_list = list(showdowns) if showdowns else []
        showdown_player_ids = {str(sd["player_id"]) for sd in showdown_list if sd.get("player_id")}

        with self._lock:
            existing = self._conn.execute(
                "SELECT 1 FROM hands WHERE hand_id = ?", (str(hand_id),)
            ).fetchone()
            if existing is not None:
                return

            with self._conn:
                self._conn.execute(
                    """
                    INSERT INTO hands (
                        hand_id, table_id, deal_id, board, pot_bb, rake_bb,
                        final_street, went_to_showdown, hero_id, villain_id,
                        hero_net_bb, all_in_ev_bb, aivat_net_bb, created_at
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    (
                        str(hand_id),
                        str(table_id),
                        int(deal_id),
                        json.dumps(board_list),
                        float(pot_bb),
                        float(rake_bb),
                        final_street_norm,
                        1 if went_to_showdown else 0,
                        str(hero_id),
                        str(villain_id),
                        float(hero_net_bb),
                        float(all_in_ev_bb),
                        float(aivat_net_bb),
                        now,
                    ),
                )

                participants: set[str] = set()
                if hero_id:
                    participants.add(str(hero_id))
                if villain_id:
                    participants.add(str(villain_id))

                preflop_folders: set[str] = set()
                all_folders: set[str] = set()
                postflop_actors: set[str] = set()
                decision_times: dict[str, list[float]] = {}
                hand_bet_buckets_seen: set[tuple[str, str]] = set()

                for act in actions:
                    pid = str(act["player_id"])
                    street = str(act.get("street", "preflop")).strip().lower()
                    node_key = str(act["node_key"])
                    raw_action = str(act["action"]).strip().lower()
                    action_group = normalize_action_group(raw_action, node_key)
                    bet_frac_pot = float(act.get("bet_frac_pot", 0.0))
                    effective_spr = float(act.get("effective_spr", 0.0))
                    decision_time_ms = float(act.get("decision_time_ms", 0.0))
                    is_hero = 1 if act.get("is_hero", False) else 0
                    caused_fold = bool(act.get("caused_fold", False))

                    participants.add(pid)
                    if street != "preflop":
                        postflop_actors.add(pid)
                    if action_group == "fold":
                        all_folders.add(pid)
                        if street == "preflop":
                            preflop_folders.add(pid)
                    if decision_time_ms > 0.0:
                        decision_times.setdefault(pid, []).append(decision_time_ms)

                    self._conn.execute(
                        """
                        INSERT INTO actions (
                            hand_id, player_id, street, node_key, action,
                            bet_frac_pot, effective_spr, decision_time_ms, is_hero
                        )
                        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                        """,
                        (
                            str(hand_id),
                            pid,
                            street,
                            node_key,
                            raw_action,
                            bet_frac_pot,
                            effective_spr,
                            decision_time_ms,
                            is_hero,
                        ),
                    )

                    # EWMA update: decay all existing action groups at (player_id, node_key),
                    # then add 1.0 to the observed action_group.
                    self._conn.execute(
                        """
                        UPDATE player_node_stats
                        SET count_ewma = count_ewma * ?
                        WHERE player_id = ? AND node_key = ?
                        """,
                        (self.ewma_decay, pid, node_key),
                    )
                    self._conn.execute(
                        """
                        INSERT INTO player_node_stats (
                            player_id, node_key, action_group, count_total, count_ewma
                        )
                        VALUES (?, ?, ?, 1.0, 1.0)
                        ON CONFLICT(player_id, node_key, action_group) DO UPDATE SET
                            count_total = count_total + 1.0,
                            count_ewma = count_ewma + 1.0
                        """,
                        (pid, node_key, action_group),
                    )

                    # Track bet sizing events and showdown censoring.
                    if action_group in ("bet", "raise") and bet_frac_pot > 0.0:
                        bucket = sizing_bucket_for_frac(bet_frac_pot)
                        hand_bet_buckets_seen.add((pid, bucket))
                        is_censored = (
                            1
                            if (caused_fold and (not went_to_showdown or pid not in showdown_player_ids))
                            else 0
                        )
                        self._conn.execute(
                            """
                            INSERT INTO player_sizing_events (
                                player_id, sizing_bucket, total_bets,
                                shown_count, censored_count, strength_sum
                            )
                            VALUES (?, ?, 1, 0, ?, 0.0)
                            ON CONFLICT(player_id, sizing_bucket) DO UPDATE SET
                                total_bets = total_bets + 1,
                                censored_count = censored_count + excluded.censored_count
                            """,
                            (pid, bucket, is_censored),
                        )

                for sd in showdown_list:
                    pid = str(sd["player_id"])
                    participants.add(pid)
                    hole_cards = str(sd.get("hole_cards", ""))
                    strength_bucket = normalize_strength_bucket(
                        str(sd.get("strength_bucket", "bluff_catcher"))
                    )
                    final_bet_frac = float(sd.get("final_bet_frac", 0.0))
                    explicit_bucket = sd.get("final_bet_bucket")
                    if explicit_bucket in SIZING_BUCKETS:
                        final_bet_bucket = str(explicit_bucket)
                    elif final_bet_frac > 0.0:
                        final_bet_bucket = sizing_bucket_for_frac(final_bet_frac)
                    else:
                        final_bet_bucket = ""

                    self._conn.execute(
                        """
                        INSERT INTO player_showdowns (
                            hand_id, player_id, hole_cards, strength_bucket,
                            final_bet_bucket, final_bet_frac, created_at
                        )
                        VALUES (?, ?, ?, ?, ?, ?, ?)
                        """,
                        (
                            str(hand_id),
                            pid,
                            hole_cards,
                            strength_bucket,
                            final_bet_bucket,
                            final_bet_frac,
                            now,
                        ),
                    )

                    if final_bet_bucket in SIZING_BUCKETS:
                        score = STRENGTH_SCORES[strength_bucket]
                        add_total = 0 if (pid, final_bet_bucket) in hand_bet_buckets_seen else 1
                        hand_bet_buckets_seen.add((pid, final_bet_bucket))
                        self._conn.execute(
                            """
                            INSERT INTO player_sizing_events (
                                player_id, sizing_bucket, total_bets,
                                shown_count, censored_count, strength_sum
                            )
                            VALUES (?, ?, ?, 1, 0, ?)
                            ON CONFLICT(player_id, sizing_bucket) DO UPDATE SET
                                total_bets = total_bets + excluded.total_bets,
                                shown_count = shown_count + 1,
                                strength_sum = strength_sum + excluded.strength_sum
                            """,
                            (pid, final_bet_bucket, add_total, score),
                        )

                # Determine saw_flop, showdown, and won_showdown sets for player_sessions.
                if saw_flop_players is not None:
                    saw_flop_set = {str(p) for p in saw_flop_players}
                    participants.update(saw_flop_set)
                else:
                    saw_flop_set = set()
                    if final_street_norm in ("flop", "turn", "river") or len(board_list) >= 3:
                        saw_flop_set = (participants - preflop_folders) | postflop_actors

                showdown_set: set[str] = set(showdown_player_ids)
                if went_to_showdown:
                    for pid in participants:
                        if pid not in all_folders:
                            showdown_set.add(pid)

                if won_showdown_players is not None:
                    won_sd_set = {str(p) for p in won_showdown_players}
                    participants.update(won_sd_set)
                else:
                    won_sd_set = set()
                    if went_to_showdown:
                        if hero_net_bb > 0.0 and hero_id:
                            won_sd_set.add(str(hero_id))
                        elif hero_net_bb < 0.0 and villain_id:
                            won_sd_set.add(str(villain_id))

                # Update player_sessions for each participating player.
                for pid in participants:
                    if pid == hero_id:
                        net_bb = float(hero_net_bb)
                    elif pid == villain_id:
                        net_bb = float(-hero_net_bb - rake_bb)
                    else:
                        net_bb = 0.0

                    lost_big_pot = 1 if (net_bb <= -25.0 or (pot_bb >= 50.0 and net_bb <= -15.0)) else 0
                    p_times = decision_times.get(pid)
                    hand_avg_ms = (sum(p_times) / len(p_times)) if p_times else 0.0

                    row = self._conn.execute(
                        """
                        SELECT hands_played, showdowns, saw_flop, won_showdown,
                               session_net_bb, recent_net_bb_ewma, big_pots_lost,
                               avg_decision_ms
                        FROM player_sessions
                        WHERE player_id = ?
                        """,
                        (pid,),
                    ).fetchone()

                    if row is None:
                        hands_played = 1
                        sd_cnt = 1 if pid in showdown_set else 0
                        sf_cnt = 1 if pid in saw_flop_set else 0
                        wsd_cnt = 1 if pid in won_sd_set else 0
                        sess_net = net_bb
                        rec_ewma = net_bb
                        big_lost = lost_big_pot
                        avg_ms = hand_avg_ms
                    else:
                        hands_played = int(row["hands_played"]) + 1
                        sd_cnt = int(row["showdowns"]) + (1 if pid in showdown_set else 0)
                        sf_cnt = int(row["saw_flop"]) + (1 if pid in saw_flop_set else 0)
                        wsd_cnt = int(row["won_showdown"]) + (1 if pid in won_sd_set else 0)
                        sess_net = float(row["session_net_bb"]) + net_bb
                        rec_ewma = _SESSION_PNL_EWMA_DECAY * float(row["recent_net_bb_ewma"]) + net_bb
                        big_lost = int(row["big_pots_lost"]) + lost_big_pot
                        old_ms = float(row["avg_decision_ms"])
                        if hand_avg_ms > 0.0:
                            avg_ms = (
                                hand_avg_ms
                                if old_ms <= 0.0
                                else (_DECISION_MS_EWMA_DECAY * old_ms + (1.0 - _DECISION_MS_EWMA_DECAY) * hand_avg_ms)
                            )
                        else:
                            avg_ms = old_ms

                    self._conn.execute(
                        """
                        INSERT INTO player_sessions (
                            player_id, hands_played, showdowns, saw_flop, won_showdown,
                            session_net_bb, recent_net_bb_ewma, big_pots_lost,
                            avg_decision_ms, last_updated
                        )
                        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                        ON CONFLICT(player_id) DO UPDATE SET
                            hands_played = excluded.hands_played,
                            showdowns = excluded.showdowns,
                            saw_flop = excluded.saw_flop,
                            won_showdown = excluded.won_showdown,
                            session_net_bb = excluded.session_net_bb,
                            recent_net_bb_ewma = excluded.recent_net_bb_ewma,
                            big_pots_lost = excluded.big_pots_lost,
                            avg_decision_ms = excluded.avg_decision_ms,
                            last_updated = excluded.last_updated
                        """,
                        (
                            pid,
                            hands_played,
                            sd_cnt,
                            sf_cnt,
                            wsd_cnt,
                            sess_net,
                            rec_ewma,
                            big_lost,
                            avg_ms,
                            now,
                        ),
                    )

    def get_player_snapshot(self, player_id: str) -> dict[str, Any]:
        """Return full behavioral, session, sizing-event, and showdown snapshot for a player."""
        pid = str(player_id)
        with self._lock:
            sess_row = self._conn.execute(
                "SELECT * FROM player_sessions WHERE player_id = ?",
                (pid,),
            ).fetchone()

            node_rows = self._conn.execute(
                """
                SELECT node_key, action_group, count_total, count_ewma
                FROM player_node_stats
                WHERE player_id = ?
                """,
                (pid,),
            ).fetchall()

            sizing_rows = self._conn.execute(
                """
                SELECT sizing_bucket, total_bets, shown_count, censored_count, strength_sum
                FROM player_sizing_events
                WHERE player_id = ?
                """,
                (pid,),
            ).fetchall()

            sd_rows = self._conn.execute(
                """
                SELECT hand_id, hole_cards, strength_bucket,
                       final_bet_bucket, final_bet_frac, created_at
                FROM player_showdowns
                WHERE player_id = ?
                ORDER BY created_at DESC, id DESC
                LIMIT 50
                """,
                (pid,),
            ).fetchall()

        if sess_row is None:
            session = {
                "hands_played": 0,
                "showdowns": 0,
                "saw_flop": 0,
                "won_showdown": 0,
                "session_net_bb": 0.0,
                "recent_net_bb_ewma": 0.0,
                "big_pots_lost": 0,
                "avg_decision_ms": 0.0,
                "last_updated": 0.0,
            }
        else:
            session = {
                "hands_played": int(sess_row["hands_played"]),
                "showdowns": int(sess_row["showdowns"]),
                "saw_flop": int(sess_row["saw_flop"]),
                "won_showdown": int(sess_row["won_showdown"]),
                "session_net_bb": float(sess_row["session_net_bb"]),
                "recent_net_bb_ewma": float(sess_row["recent_net_bb_ewma"]),
                "big_pots_lost": int(sess_row["big_pots_lost"]),
                "avg_decision_ms": float(sess_row["avg_decision_ms"]),
                "last_updated": float(sess_row["last_updated"]),
            }

        node_stats: dict[str, dict[str, dict[str, float]]] = {}
        for r in node_rows:
            nk = str(r["node_key"])
            ag = str(r["action_group"])
            node_stats.setdefault(nk, {})[ag] = {
                "count_total": float(r["count_total"]),
                "count_ewma": float(r["count_ewma"]),
            }

        sizing_events: dict[str, dict[str, Any]] = {
            bucket: {
                "total_bets": 0,
                "shown_count": 0,
                "censored_count": 0,
                "strength_sum": 0.0,
            }
            for bucket in SIZING_BUCKETS
        }
        for r in sizing_rows:
            b = str(r["sizing_bucket"])
            sizing_events[b] = {
                "total_bets": int(r["total_bets"]),
                "shown_count": int(r["shown_count"]),
                "censored_count": int(r["censored_count"]),
                "strength_sum": float(r["strength_sum"]),
            }

        recent_showdowns = [
            {
                "hand_id": str(r["hand_id"]),
                "hole_cards": str(r["hole_cards"]),
                "strength_bucket": str(r["strength_bucket"]),
                "final_bet_bucket": str(r["final_bet_bucket"]),
                "final_bet_frac": float(r["final_bet_frac"]),
                "created_at": float(r["created_at"]),
            }
            for r in sd_rows
        ]

        exists = (sess_row is not None) or bool(node_rows) or bool(sizing_rows)
        return {
            "player_id": pid,
            "exists": exists,
            "hands_played": session["hands_played"],
            "session": session,
            "node_stats": node_stats,
            "sizing_events": sizing_events,
            "recent_showdowns": recent_showdowns,
        }

    def list_players(self) -> list[dict[str, Any]]:
        """List all tracked players ordered by sample size descending."""
        with self._lock:
            rows = self._conn.execute(
                """
                SELECT player_id, hands_played, showdowns, saw_flop, won_showdown,
                       session_net_bb, recent_net_bb_ewma, big_pots_lost,
                       avg_decision_ms, last_updated
                FROM player_sessions
                ORDER BY hands_played DESC, player_id ASC
                """
            ).fetchall()

        return [
            {
                "player_id": str(r["player_id"]),
                "hands_played": int(r["hands_played"]),
                "showdowns": int(r["showdowns"]),
                "saw_flop": int(r["saw_flop"]),
                "won_showdown": int(r["won_showdown"]),
                "session_net_bb": float(r["session_net_bb"]),
                "recent_net_bb_ewma": float(r["recent_net_bb_ewma"]),
                "big_pots_lost": int(r["big_pots_lost"]),
                "avg_decision_ms": float(r["avg_decision_ms"]),
                "last_updated": float(r["last_updated"]),
            }
            for r in rows
        ]

    def get_pool_priors(self) -> dict[str, dict[str, float]]:
        """Compute empirical population-level action distributions across all players."""
        with self._lock:
            rows = self._conn.execute(
                """
                SELECT node_key, action_group, SUM(count_total) AS total_cnt
                FROM player_node_stats
                GROUP BY node_key, action_group
                """
            ).fetchall()

        grouped: dict[str, dict[str, float]] = {}
        for r in rows:
            nk = str(r["node_key"])
            ag = str(r["action_group"])
            cnt = float(r["total_cnt"] or 0.0)
            if cnt > 0.0:
                grouped.setdefault(nk, {})[ag] = cnt

        priors: dict[str, dict[str, float]] = {}
        for nk, counts in grouped.items():
            total = sum(counts.values())
            if total > 0.0:
                priors[nk] = {ag: cnt / total for ag, cnt in counts.items()}
        return priors

    def record_benchmark_run(self, name: str, summary: dict[str, Any]) -> int:
        """Persist a benchmark/A-B experiment summary and return its integer run ID."""
        now = time.time()
        hero_name = str(summary.get("hero_name", "Hero"))
        villain_name = str(summary.get("villain_name", "Villain"))
        hands = int(summary.get("hands", 0))
        summary_json = json.dumps(summary, ensure_ascii=False)

        with self._lock:
            with self._conn:
                cur = self._conn.execute(
                    """
                    INSERT INTO benchmark_runs (
                        name, hero_name, villain_name, hands, summary_json, created_at
                    )
                    VALUES (?, ?, ?, ?, ?, ?)
                    """,
                    (str(name), hero_name, villain_name, hands, summary_json, now),
                )
                return int(cur.lastrowid)

    def list_benchmark_runs(self, limit: int = 20) -> list[dict[str, Any]]:
        """Return recent benchmark runs ordered newest first."""
        with self._lock:
            rows = self._conn.execute(
                """
                SELECT id, name, hero_name, villain_name, hands, summary_json, created_at
                FROM benchmark_runs
                ORDER BY created_at DESC, id DESC
                LIMIT ?
                """,
                (max(0, int(limit)),),
            ).fetchall()

        out: list[dict[str, Any]] = []
        for r in rows:
            try:
                parsed = json.loads(str(r["summary_json"]))
            except json.JSONDecodeError:
                parsed = {}
            out.append(
                {
                    "id": int(r["id"]),
                    "name": str(r["name"]),
                    "hero_name": str(r["hero_name"]),
                    "villain_name": str(r["villain_name"]),
                    "hands": int(r["hands"]),
                    "summary": parsed,
                    "created_at": float(r["created_at"]),
                }
            )
        return out

    def get_recent_hands(self, limit: int = 50) -> list[dict[str, Any]]:
        """Return recently recorded hands ordered newest first."""
        with self._lock:
            rows = self._conn.execute(
                """
                SELECT hand_id, table_id, deal_id, board, pot_bb, rake_bb,
                       final_street, went_to_showdown, hero_id, villain_id,
                       hero_net_bb, all_in_ev_bb, aivat_net_bb, created_at
                FROM hands
                ORDER BY created_at DESC, rowid DESC
                LIMIT ?
                """,
                (max(0, int(limit)),),
            ).fetchall()

        out: list[dict[str, Any]] = []
        for r in rows:
            raw_board = str(r["board"] or "[]")
            try:
                parsed_board = json.loads(raw_board)
                board_list = [str(c) for c in parsed_board] if isinstance(parsed_board, list) else []
            except json.JSONDecodeError:
                board_list = [tok for tok in raw_board.split() if tok]
            out.append(
                {
                    "hand_id": str(r["hand_id"]),
                    "table_id": str(r["table_id"]),
                    "deal_id": int(r["deal_id"]),
                    "board": board_list,
                    "pot_bb": float(r["pot_bb"]),
                    "rake_bb": float(r["rake_bb"]),
                    "final_street": str(r["final_street"]),
                    "went_to_showdown": bool(r["went_to_showdown"]),
                    "hero_id": str(r["hero_id"]),
                    "villain_id": str(r["villain_id"]),
                    "hero_net_bb": float(r["hero_net_bb"]),
                    "all_in_ev_bb": float(r["all_in_ev_bb"]),
                    "aivat_net_bb": float(r["aivat_net_bb"]),
                    "created_at": float(r["created_at"]),
                }
            )
        return out

    # ------------------------------------------------------------------
    # Study journal: hero decisions compared with the RTA (post-session)
    # ------------------------------------------------------------------
    _STUDY_COLUMNS: tuple[str, ...] = (
        "source",
        "source_ref",
        "street",
        "position",
        "hero_cards",
        "board",
        "pot_bb",
        "to_call_bb",
        "effective_stack_bb",
        "players_in_hand",
        "hero_action",
        "hero_amount_bb",
        "hero_key",
        "hero_freq",
        "best_key",
        "best_freq",
        "verdict",
        "ev_loss_bb",
        "strategy_json",
        "advisor_json",
        "spot_json",
        "notes",
    )

    def hand_exists(self, hand_id: str) -> bool:
        with self._lock:
            row = self._conn.execute("SELECT 1 FROM hands WHERE hand_id = ?", (str(hand_id),)).fetchone()
        return row is not None

    def study_review_exists(self, source: str, source_ref: str) -> bool:
        with self._lock:
            row = self._conn.execute(
                "SELECT 1 FROM study_reviews WHERE source = ? AND source_ref = ?",
                (str(source), str(source_ref)),
            ).fetchone()
        return row is not None

    def record_study_review(self, review: dict[str, Any]) -> int:
        cols = self._STUDY_COLUMNS
        values = []
        for c in cols:
            v = review.get(c)
            if c.endswith("_json") and v is not None and not isinstance(v, str):
                v = json.dumps(v, ensure_ascii=False)
            values.append(v)
        with self._lock:
            with self._conn:
                cur = self._conn.execute(
                    f"INSERT INTO study_reviews (created_at, {', '.join(cols)}) "
                    f"VALUES (?, {', '.join('?' for _ in cols)})",
                    (time.time(), *values),
                )
                return int(cur.lastrowid)

    def delete_study_review(self, review_id: int) -> bool:
        with self._lock:
            with self._conn:
                cur = self._conn.execute("DELETE FROM study_reviews WHERE id = ?", (int(review_id),))
        return cur.rowcount > 0

    def list_study_reviews(self, limit: int = 100, source: str | None = None) -> list[dict[str, Any]]:
        sql = "SELECT * FROM study_reviews"
        params: list[Any] = []
        if source:
            sql += " WHERE source = ?"
            params.append(str(source))
        sql += " ORDER BY created_at DESC, id DESC LIMIT ?"
        params.append(max(0, int(limit)))
        with self._lock:
            rows = self._conn.execute(sql, params).fetchall()
        out = []
        for r in rows:
            item = dict(r)
            for c in ("strategy_json", "advisor_json", "spot_json"):
                raw = item.pop(c, None)
                key = c[: -len("_json")]
                try:
                    item[key] = json.loads(raw) if raw else None
                except json.JSONDecodeError:
                    item[key] = None
            out.append(item)
        return out

    def study_summary(self) -> dict[str, Any]:
        with self._lock:
            total = self._conn.execute("SELECT COUNT(*) FROM study_reviews").fetchone()[0]
            by_verdict = self._conn.execute(
                "SELECT verdict, COUNT(*) AS n FROM study_reviews GROUP BY verdict"
            ).fetchall()
            by_street = self._conn.execute(
                """
                SELECT street, COUNT(*) AS n, AVG(hero_freq) AS avg_freq,
                       SUM(CASE WHEN verdict IN ('principal', 'mixta') THEN 1 ELSE 0 END) AS ok,
                       AVG(ev_loss_bb) AS avg_ev_loss
                FROM study_reviews GROUP BY street
                """
            ).fetchall()
            by_action = self._conn.execute(
                """
                SELECT hero_action, COUNT(*) AS n, AVG(hero_freq) AS avg_freq,
                       SUM(CASE WHEN verdict IN ('principal', 'mixta') THEN 1 ELSE 0 END) AS ok
                FROM study_reviews GROUP BY hero_action
                """
            ).fetchall()
        return {
            "total": int(total),
            "by_verdict": {str(r["verdict"]): int(r["n"]) for r in by_verdict},
            "by_street": [
                {
                    "street": str(r["street"]),
                    "n": int(r["n"]),
                    "agree_pct": round(100.0 * int(r["ok"] or 0) / max(1, int(r["n"])), 1),
                    "avg_hero_freq": round(float(r["avg_freq"] or 0.0), 3),
                    "avg_ev_loss_bb": None if r["avg_ev_loss"] is None else round(float(r["avg_ev_loss"]), 3),
                }
                for r in by_street
            ],
            "by_action": [
                {
                    "hero_action": str(r["hero_action"]),
                    "n": int(r["n"]),
                    "agree_pct": round(100.0 * int(r["ok"] or 0) / max(1, int(r["n"])), 1),
                    "avg_hero_freq": round(float(r["avg_freq"] or 0.0), 3),
                }
                for r in by_action
            ],
        }

    def close(self) -> None:
        """Close the underlying SQLite connection safely."""
        with self._lock:
            if not self._closed:
                self._conn.close()
                self._closed = True
