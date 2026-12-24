//! Row-level hand persistence shared by `PoketextDb::record_hand` (one hand, aggregates updated
//! with SQL statements) and `PoketextDb::record_hands_batch` (many hands, aggregates accumulated
//! in memory and written back once). [`insert_hand`] holds the behavioral rules of Python
//! `record_hand`; [`Aggregates`] only decides where the running counters live.

use std::borrow::Cow;
use std::collections::HashMap;

use poketext_core::{HandRecord, Result, TableRecord};
use rusqlite::types::ValueRef;
use rusqlite::{params, CachedStatement, Connection, OptionalExtension, Row};
use serde_json::Value;

use crate::db::{
    col_f64, col_i64, dump_str, get_f64, normalize_action_group, normalize_strength_bucket, py_str,
    required, sizing_bucket_for_frac, strength_score, truthy, unix_now, DbExt, SessionRow,
    TableMeta, DECISION_MS_EWMA_DECAY, SESSION_PNL_EWMA_DECAY, SIZING_BUCKETS,
};

/// One in-memory row delta applied to a cached `PlayerRows` after a single-hand commit.
pub(crate) enum RowDelta {
    Action { node_key: String, action_group: &'static str },
    Bet { bucket: &'static str, censored: i64 },
    Shown { bucket: &'static str, add_total: i64, score: f64 },
}

/// In-memory cache effects of one recorded player-hand, applied only after the commit.
pub(crate) struct CacheUpdate {
    pub player_id: String,
    pub table_id: String,
    pub hands_played: i64,
    pub lost_big_pot: i64,
    /// Populated on single-hand (`Aggregates::Sql`) commits so a live cached `PlayerRows`
    /// can be updated in memory without re-querying SQLite on the next `profile()` call.
    pub session: Option<SessionRow>,
    pub deltas: Vec<RowDelta>,
}

pub(crate) fn table_meta_of(t: &TableRecord) -> TableMeta {
    TableMeta {
        game_type: Some(t.game_type.clone()),
        rake_pct: t.rake_pct,
        rake_cap_bb: t.rake_cap_bb,
    }
}

pub(crate) fn upsert_table_row(conn: &Connection, t: &TableRecord) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO tables (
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
            updated_at = excluded.updated_at",
    )
    .db()?
    .execute(params![
        t.table_id,
        t.game_type,
        t.small_blind,
        t.big_blind,
        t.ante,
        t.rake_pct,
        t.rake_cap_bb,
        t.no_flop_no_drop as i64,
        unix_now()
    ])
    .db()?;
    Ok(())
}

pub(crate) fn hand_id_exists(conn: &Connection, hand_id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM hands WHERE hand_id = ?")
        .db()?
        .query_row([hand_id], |_| Ok(()))
        .optional()
        .db()?
        .is_some())
}

/// Prepared statements hoisted across all hands in a single call / batch transaction.
pub(crate) struct HandStmts<'conn> {
    hand_st: CachedStatement<'conn>,
    action_st: CachedStatement<'conn>,
    showdown_st: CachedStatement<'conn>,
}

impl<'conn> HandStmts<'conn> {
    pub(crate) fn prepare(conn: &'conn Connection) -> Result<Self> {
        Ok(Self {
            hand_st: conn
                .prepare_cached(
                    "INSERT OR IGNORE INTO hands (
                        hand_id, table_id, deal_id, board, pot_bb, rake_bb,
                        final_street, went_to_showdown, hero_id, villain_id,
                        hero_net_bb, all_in_ev_bb, aivat_net_bb, created_at
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .db()?,
            action_st: conn
                .prepare_cached(
                    "INSERT INTO actions (
                        hand_id, player_id, street, node_key, action,
                        bet_frac_pot, effective_spr, decision_time_ms, is_hero
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .db()?,
            showdown_st: conn
                .prepare_cached(
                    "INSERT INTO player_showdowns (
                        hand_id, player_id, hole_cards, strength_bucket,
                        final_bet_bucket, final_bet_frac, created_at
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .db()?,
        })
    }
}

/// `player_sessions` counters of one player.
#[derive(Clone, Copy, Default)]
struct Session {
    hands_played: i64,
    showdowns: i64,
    saw_flop: i64,
    won_showdown: i64,
    net_bb: f64,
    recent_net_bb_ewma: f64,
    big_pots_lost: i64,
    avg_decision_ms: f64,
}

/// One player's contribution of one hand to `player_sessions`.
struct SessionDelta {
    showdown: i64,
    saw_flop: i64,
    won_showdown: i64,
    net_bb: f64,
    lost_big_pot: i64,
    avg_ms: f64,
}

const UPSERT_SESSION_SQL: &str = "INSERT INTO player_sessions (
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
    last_updated = excluded.last_updated";

impl Session {
    fn next(prev: Option<Session>, d: &SessionDelta) -> Session {
        let Some(p) = prev else {
            return Session {
                hands_played: 1,
                showdowns: d.showdown,
                saw_flop: d.saw_flop,
                won_showdown: d.won_showdown,
                net_bb: d.net_bb,
                recent_net_bb_ewma: d.net_bb,
                big_pots_lost: d.lost_big_pot,
                avg_decision_ms: d.avg_ms,
            };
        };
        let avg_decision_ms = if d.avg_ms <= 0.0 {
            p.avg_decision_ms
        } else if p.avg_decision_ms <= 0.0 {
            d.avg_ms
        } else {
            DECISION_MS_EWMA_DECAY * p.avg_decision_ms + (1.0 - DECISION_MS_EWMA_DECAY) * d.avg_ms
        };
        Session {
            hands_played: p.hands_played + 1,
            showdowns: p.showdowns + d.showdown,
            saw_flop: p.saw_flop + d.saw_flop,
            won_showdown: p.won_showdown + d.won_showdown,
            net_bb: p.net_bb + d.net_bb,
            recent_net_bb_ewma: SESSION_PNL_EWMA_DECAY * p.recent_net_bb_ewma + d.net_bb,
            big_pots_lost: p.big_pots_lost + d.lost_big_pot,
            avg_decision_ms,
        }
    }

    /// The counters as SQLite would give them back: a NaN is stored as NULL and read as 0.0.
    fn reloaded(mut self) -> Session {
        for v in [&mut self.net_bb, &mut self.recent_net_bb_ewma, &mut self.avg_decision_ms] {
            if v.is_nan() {
                *v = 0.0;
            }
        }
        self
    }

    fn to_session_row(self, last_updated: f64) -> SessionRow {
        let s = self.reloaded();
        SessionRow {
            hands_played: s.hands_played,
            showdowns: s.showdowns,
            saw_flop: s.saw_flop,
            won_showdown: s.won_showdown,
            session_net_bb: s.net_bb,
            recent_net_bb_ewma: s.recent_net_bb_ewma,
            big_pots_lost: s.big_pots_lost,
            avg_decision_ms: s.avg_decision_ms,
            last_updated,
        }
    }

    fn load(conn: &Connection, pid: &str) -> Result<Option<Session>> {
        conn.prepare_cached(
            "SELECT hands_played, showdowns, saw_flop, won_showdown,
                    session_net_bb, recent_net_bb_ewma, big_pots_lost, avg_decision_ms
             FROM player_sessions
             WHERE player_id = ?",
        )
        .db()?
        .query_row([pid], |r| {
            Ok(Session {
                hands_played: col_i64(r, 0),
                showdowns: col_i64(r, 1),
                saw_flop: col_i64(r, 2),
                won_showdown: col_i64(r, 3),
                net_bb: col_f64(r, 4),
                recent_net_bb_ewma: col_f64(r, 5),
                big_pots_lost: col_i64(r, 6),
                avg_decision_ms: col_f64(r, 7),
            })
        })
        .optional()
        .db()
    }

    fn store_with(&self, st: &mut CachedStatement<'_>, pid: &str, now: f64) -> Result<()> {
        st.execute(params![
            pid,
            self.hands_played,
            self.showdowns,
            self.saw_flop,
            self.won_showdown,
            self.net_bb,
            self.recent_net_bb_ewma,
            self.big_pots_lost,
            self.avg_decision_ms,
            now
        ])
        .db()?;
        Ok(())
    }

    fn store(&self, conn: &Connection, pid: &str, now: f64) -> Result<()> {
        let mut st = conn.prepare_cached(UPSERT_SESSION_SQL).db()?;
        self.store_with(&mut st, pid, now)
    }
}

struct NodeCounter {
    node_key: String,
    action_group: Cow<'static, str>,
    total: f64,
    ewma: f64,
    dirty: bool,
}

struct SizingCounter {
    bucket: Cow<'static, str>,
    total_bets: i64,
    shown: i64,
    censored: i64,
    strength_sum: f64,
    dirty: bool,
}

/// Running aggregates of one player during a batch.
pub(crate) struct PlayerAggregates {
    session: Option<Session>,
    last_updated: f64,
    session_dirty: bool,
    nodes: Vec<NodeCounter>,
    sizing: Vec<SizingCounter>,
    /// A counter row holds something other than numbers (hand-edited database): SQL semantics for
    /// NULL/TEXT differ from ours, so keep updating this player with SQL statements.
    sql_only: bool,
}

/// `Some(number)` only for cells SQLite arithmetic treats exactly like an `f64`/`i64`.
fn numeric(r: &Row<'_>, i: usize) -> Option<f64> {
    match r.get_ref(i) {
        Ok(ValueRef::Integer(_) | ValueRef::Real(_)) => Some(col_f64(r, i)),
        _ => None,
    }
}

fn integer(r: &Row<'_>, i: usize) -> Option<i64> {
    match r.get_ref(i) {
        Ok(ValueRef::Integer(v)) => Some(v),
        _ => None,
    }
}

impl PlayerAggregates {
    fn load(conn: &Connection, pid: &str) -> Result<Self> {
        let mut p = PlayerAggregates {
            session: Session::load(conn, pid)?,
            last_updated: 0.0,
            session_dirty: false,
            nodes: Vec::with_capacity(24),
            sizing: Vec::with_capacity(4),
            sql_only: false,
        };
        let mut st = conn
            .prepare_cached(
                "SELECT node_key, action_group, count_total, count_ewma
                 FROM player_node_stats WHERE player_id = ?",
            )
            .db()?;
        let mut rows = st.query([pid]).db()?;
        while let Some(r) = rows.next().db()? {
            match (r.get::<_, String>(0), r.get::<_, String>(1), numeric(r, 2), numeric(r, 3)) {
                (Ok(node_key), Ok(group), Some(total), Some(ewma)) => p.nodes.push(NodeCounter {
                    node_key,
                    action_group: Cow::Owned(group),
                    total,
                    ewma,
                    dirty: false,
                }),
                _ => p.sql_only = true,
            }
        }
        drop(rows);
        let mut st = conn
            .prepare_cached(
                "SELECT sizing_bucket, total_bets, shown_count, censored_count, strength_sum
                 FROM player_sizing_events WHERE player_id = ?",
            )
            .db()?;
        let mut rows = st.query([pid]).db()?;
        while let Some(r) = rows.next().db()? {
            match (r.get::<_, String>(0), integer(r, 1), integer(r, 2), integer(r, 3), numeric(r, 4)) {
                (Ok(bucket), Some(total_bets), Some(shown), Some(censored), Some(strength_sum)) => {
                    p.sizing.push(SizingCounter {
                        bucket: Cow::Owned(bucket),
                        total_bets,
                        shown,
                        censored,
                        strength_sum,
                        dirty: false,
                    });
                }
                _ => p.sql_only = true,
            }
        }
        Ok(p)
    }

    fn sizing_mut(&mut self, bucket: &'static str) -> &mut SizingCounter {
        let i = self.sizing.iter().position(|s| s.bucket == bucket).unwrap_or_else(|| {
            self.sizing.push(SizingCounter {
                bucket: Cow::Borrowed(bucket),
                total_bets: 0,
                shown: 0,
                censored: 0,
                strength_sum: 0.0,
                dirty: true,
            });
            self.sizing.len() - 1
        });
        let s = &mut self.sizing[i];
        s.dirty = true;
        s
    }
}

/// Where the per-player counters are updated while hands are being inserted.
pub(crate) enum Aggregates {
    /// Every update is a SQL statement (cheapest for a single hand).
    Sql,
    /// Counters are read once per player and written back by [`Aggregates::flush`].
    Memory(HashMap<String, PlayerAggregates>),
}

impl Aggregates {
    /// The in-memory counters of `pid`, or `None` when they must be updated with SQL.
    fn player(&mut self, conn: &Connection, pid: &str) -> Result<Option<&mut PlayerAggregates>> {
        let Aggregates::Memory(players) = self else { return Ok(None) };
        if !players.contains_key(pid) {
            players.insert(pid.to_string(), PlayerAggregates::load(conn, pid)?);
        }
        Ok(players.get_mut(pid).filter(|p| !p.sql_only))
    }

    /// EWMA update: decay all existing action groups at `(player_id, node_key)`, then add 1.0 to
    /// the observed `action_group`.
    fn count_action(
        &mut self,
        conn: &Connection,
        pid: &str,
        node_key: &str,
        action_group: &'static str,
        decay: f64,
    ) -> Result<()> {
        if let Some(p) = self.player(conn, pid)? {
            let mut found = false;
            for n in p.nodes.iter_mut().filter(|n| n.node_key == node_key) {
                n.ewma *= decay;
                n.dirty = true;
                if n.action_group == action_group {
                    n.total += 1.0;
                    n.ewma += 1.0;
                    found = true;
                }
            }
            if !found {
                p.nodes.push(NodeCounter {
                    node_key: node_key.to_string(),
                    action_group: Cow::Borrowed(action_group),
                    total: 1.0,
                    ewma: 1.0,
                    dirty: true,
                });
            }
            return Ok(());
        }
        conn.prepare_cached(
            "UPDATE player_node_stats
             SET count_ewma = count_ewma * ?
             WHERE player_id = ? AND node_key = ?",
        )
        .db()?
        .execute(params![decay, pid, node_key])
        .db()?;
        conn.prepare_cached(
            "INSERT INTO player_node_stats (
                player_id, node_key, action_group, count_total, count_ewma
            )
            VALUES (?, ?, ?, 1.0, 1.0)
            ON CONFLICT(player_id, node_key, action_group) DO UPDATE SET
                count_total = count_total + 1.0,
                count_ewma = count_ewma + 1.0",
        )
        .db()?
        .execute(params![pid, node_key, action_group])
        .db()?;
        Ok(())
    }

    fn count_bet(&mut self, conn: &Connection, pid: &str, bucket: &'static str, censored: i64) -> Result<()> {
        if let Some(p) = self.player(conn, pid)? {
            let s = p.sizing_mut(bucket);
            s.total_bets += 1;
            s.censored += censored;
            return Ok(());
        }
        conn.prepare_cached(
            "INSERT INTO player_sizing_events (
                player_id, sizing_bucket, total_bets,
                shown_count, censored_count, strength_sum
            )
            VALUES (?, ?, 1, 0, ?, 0.0)
            ON CONFLICT(player_id, sizing_bucket) DO UPDATE SET
                total_bets = total_bets + 1,
                censored_count = censored_count + excluded.censored_count",
        )
        .db()?
        .execute(params![pid, bucket, censored])
        .db()?;
        Ok(())
    }

    fn count_shown(
        &mut self,
        conn: &Connection,
        pid: &str,
        bucket: &'static str,
        add_total: i64,
        score: f64,
    ) -> Result<()> {
        if let Some(p) = self.player(conn, pid)? {
            let s = p.sizing_mut(bucket);
            s.total_bets += add_total;
            s.shown += 1;
            s.strength_sum += score;
            return Ok(());
        }
        conn.prepare_cached(
            "INSERT INTO player_sizing_events (
                player_id, sizing_bucket, total_bets,
                shown_count, censored_count, strength_sum
            )
            VALUES (?, ?, ?, 1, 0, ?)
            ON CONFLICT(player_id, sizing_bucket) DO UPDATE SET
                total_bets = total_bets + excluded.total_bets,
                shown_count = shown_count + 1,
                strength_sum = strength_sum + excluded.strength_sum",
        )
        .db()?
        .execute(params![pid, bucket, add_total, score])
        .db()?;
        Ok(())
    }

    /// Apply one hand to the player's session row; returns `(hands_played, Option<SessionRow>)`
    /// where `Some` is populated on `Aggregates::Sql`.
    fn count_hand(
        &mut self,
        conn: &Connection,
        pid: &str,
        delta: &SessionDelta,
        now: f64,
    ) -> Result<(i64, Option<SessionRow>)> {
        if let Some(p) = self.player(conn, pid)? {
            let next = Session::next(p.session.map(Session::reloaded), delta);
            p.session = Some(next);
            p.session_dirty = true;
            p.last_updated = now;
            return Ok((next.hands_played, None));
        }
        let next = Session::next(Session::load(conn, pid)?, delta);
        next.store(conn, pid, now)?;
        Ok((next.hands_played, Some(next.to_session_row(now))))
    }

    /// Write every changed counter back (inside the caller's transaction), returning all
    /// touched `player_id`s so the DB cache can invalidate them.
    pub(crate) fn flush(self, conn: &Connection) -> Result<Vec<String>> {
        let Aggregates::Memory(players) = self else { return Ok(Vec::new()) };
        // Sorted so the b-tree is filled in key order and the file layout is reproducible.
        let mut players: Vec<_> = players.into_iter().collect();
        players.sort_unstable_by(|a, b| a.0.cmp(&b.0));

        let mut node_st = conn
            .prepare_cached(
                "INSERT INTO player_node_stats (
                    player_id, node_key, action_group, count_total, count_ewma
                )
                VALUES (?, ?, ?, ?, ?)
                ON CONFLICT(player_id, node_key, action_group) DO UPDATE SET
                    count_total = excluded.count_total,
                    count_ewma = excluded.count_ewma",
            )
            .db()?;
        let mut sizing_st = conn
            .prepare_cached(
                "INSERT INTO player_sizing_events (
                    player_id, sizing_bucket, total_bets,
                    shown_count, censored_count, strength_sum
                )
                VALUES (?, ?, ?, ?, ?, ?)
                ON CONFLICT(player_id, sizing_bucket) DO UPDATE SET
                    total_bets = excluded.total_bets,
                    shown_count = excluded.shown_count,
                    censored_count = excluded.censored_count,
                    strength_sum = excluded.strength_sum",
            )
            .db()?;
        let mut session_st = conn.prepare_cached(UPSERT_SESSION_SQL).db()?;

        let mut touched = Vec::with_capacity(players.len());
        for (pid, p) in players {
            if !p.sql_only {
                for n in p.nodes.iter().filter(|n| n.dirty) {
                    node_st
                        .execute(params![
                            &pid,
                            &n.node_key,
                            n.action_group.as_ref(),
                            n.total,
                            n.ewma
                        ])
                        .db()?;
                }
                for s in p.sizing.iter().filter(|s| s.dirty) {
                    sizing_st
                        .execute(params![
                            &pid,
                            s.bucket.as_ref(),
                            s.total_bets,
                            s.shown,
                            s.censored,
                            s.strength_sum
                        ])
                        .db()?;
                }
                if let (Some(session), true) = (&p.session, p.session_dirty) {
                    session.store_with(&mut session_st, &pid, p.last_updated)?;
                }
            }
            touched.push(pid);
        }
        Ok(touched)
    }
}

/// Everything one player did in the hand being recorded.
struct Participant<'a> {
    id: Cow<'a, str>,
    folded_preflop: bool,
    folded: bool,
    acted_postflop: bool,
    ms_sum: f64,
    ms_count: usize,
    /// Bit `i` = already counted a bet of `SIZING_BUCKETS[i]` in this hand.
    bet_buckets: u8,
    showdown: bool,
    saw_flop: bool,
    won_showdown: bool,
    deltas: Vec<RowDelta>,
}

/// Index of `id` in `players`, adding it if needed (at most a table's worth: linear scan).
fn participant<'a>(players: &mut Vec<Participant<'a>>, id: Cow<'a, str>) -> usize {
    players.iter().position(|p| p.id == id).unwrap_or_else(|| {
        players.push(Participant {
            id,
            folded_preflop: false,
            folded: false,
            acted_postflop: false,
            ms_sum: 0.0,
            ms_count: 0,
            bet_buckets: 0,
            showdown: false,
            saw_flop: false,
            won_showdown: false,
            deltas: Vec::new(),
        });
        players.len() - 1
    })
}

fn bucket_index(bucket: &str) -> Option<usize> {
    SIZING_BUCKETS.iter().position(|b| *b == bucket)
}

/// Python `str(value)` without copying strings.
fn text(v: &Value) -> Cow<'_, str> {
    match v {
        Value::String(s) => Cow::Borrowed(s),
        other => Cow::Owned(py_str(other)),
    }
}

/// `str(d.get(key, default))`, JSON null counting as missing.
fn text_or<'a>(obj: &'a Value, key: &str, default: &'static str) -> Cow<'a, str> {
    match obj.get(key) {
        None | Some(Value::Null) => Cow::Borrowed(default),
        Some(v) => text(v),
    }
}

/// `s.strip().lower()`.
fn strip_lower(s: Cow<'_, str>) -> Cow<'_, str> {
    if s.bytes().all(|b| b.is_ascii_graphic() && !b.is_ascii_uppercase()) {
        return s;
    }
    Cow::Owned(s.trim().to_lowercase())
}

/// Insert one hand inside the caller's transaction. Returns `Ok(true)` if inserted,
/// `Ok(false)` if `hand_id` already existed (via `INSERT OR IGNORE`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn insert_hand(
    conn: &Connection,
    stmts: &mut HandStmts<'_>,
    board_buf: &mut String,
    rec: &HandRecord,
    decay: f64,
    agg: &mut Aggregates,
    track_deltas: bool,
    updates: &mut Vec<CacheUpdate>,
) -> Result<bool> {
    let now = unix_now();
    let final_street = strip_lower(Cow::Borrowed(&rec.final_street));

    // `json.dumps(board)` reusing scratch buffer.
    board_buf.clear();
    board_buf.push('[');
    for (i, card) in rec.board.iter().enumerate() {
        if i > 0 {
            board_buf.push_str(", ");
        }
        dump_str(card, true, board_buf);
    }
    board_buf.push(']');

    let inserted = stmts
        .hand_st
        .execute(params![
            rec.hand_id,
            rec.table_id,
            rec.deal_id,
            board_buf.as_str(),
            rec.pot_bb,
            rec.rake_bb,
            final_street.as_ref(),
            rec.went_to_showdown as i64,
            rec.hero_id,
            rec.villain_id,
            rec.hero_net_bb,
            rec.all_in_ev_bb,
            rec.aivat_net_bb,
            now
        ])
        .db()?;
    if inserted == 0 {
        return Ok(false);
    }

    let showdowns: &[Value] = rec.showdowns.as_deref().unwrap_or(&[]);
    let showdown_ids: Vec<Cow<'_, str>> = if showdowns.is_empty() {
        Vec::new()
    } else {
        showdowns
            .iter()
            .filter_map(|sd| sd.get("player_id").filter(|p| truthy(p)).map(text))
            .collect()
    };

    let mut players: Vec<Participant<'_>> = Vec::with_capacity(10);
    for id in [&rec.hero_id, &rec.villain_id] {
        if !id.is_empty() {
            participant(&mut players, Cow::Borrowed(id));
        }
    }

    if !rec.actions.is_empty() {
        for act in &rec.actions {
            let pid = text(required(act, "player_id")?);
            let street = strip_lower(text_or(act, "street", "preflop"));
            let node_key = text(required(act, "node_key")?);
            let raw_action = strip_lower(text(required(act, "action")?));
            let action_group = normalize_action_group(&raw_action, &node_key)?;
            let bet_frac_pot = get_f64(act, "bet_frac_pot", 0.0)?;
            let effective_spr = get_f64(act, "effective_spr", 0.0)?;
            let decision_time_ms = get_f64(act, "decision_time_ms", 0.0)?;
            let is_hero = act.get("is_hero").is_some_and(truthy) as i64;
            let caused_fold = act.get("caused_fold").is_some_and(truthy);

            let i = participant(&mut players, pid);
            let p = &mut players[i];
            let preflop = street == "preflop";
            p.acted_postflop |= !preflop;
            if action_group == "fold" {
                p.folded = true;
                p.folded_preflop |= preflop;
            }
            if decision_time_ms > 0.0 {
                p.ms_sum += decision_time_ms;
                p.ms_count += 1;
            }

            stmts
                .action_st
                .execute(params![
                    rec.hand_id,
                    p.id.as_ref(),
                    street.as_ref(),
                    node_key.as_ref(),
                    raw_action.as_ref(),
                    bet_frac_pot,
                    effective_spr,
                    decision_time_ms,
                    is_hero
                ])
                .db()?;
            agg.count_action(conn, &p.id, &node_key, action_group, decay)?;
            if track_deltas {
                p.deltas.push(RowDelta::Action {
                    node_key: node_key.into_owned(),
                    action_group,
                });
            }

            // Track bet sizing events and showdown censoring.
            if matches!(action_group, "bet" | "raise") && bet_frac_pot > 0.0 {
                let bucket = sizing_bucket_for_frac(bet_frac_pot);
                p.bet_buckets |= bucket_index(bucket).map_or(0, |b| 1 << b);
                let censored =
                    (caused_fold && (!rec.went_to_showdown || !showdown_ids.contains(&p.id))) as i64;
                agg.count_bet(conn, &p.id, bucket, censored)?;
                if track_deltas {
                    p.deltas.push(RowDelta::Bet { bucket, censored });
                }
            }
        }
    }

    for sd in showdowns {
        let pid = text(required(sd, "player_id")?);
        let i = participant(&mut players, pid);
        let p = &mut players[i];
        let hole_cards = text_or(sd, "hole_cards", "");
        let strength_bucket =
            normalize_strength_bucket(&text_or(sd, "strength_bucket", "bluff_catcher"));
        let final_bet_frac = get_f64(sd, "final_bet_frac", 0.0)?;
        let final_bet_bucket: &'static str = sd
            .get("final_bet_bucket")
            .and_then(Value::as_str)
            .and_then(bucket_index)
            .map(|b| SIZING_BUCKETS[b])
            .unwrap_or(if final_bet_frac > 0.0 { sizing_bucket_for_frac(final_bet_frac) } else { "" });

        stmts
            .showdown_st
            .execute(params![
                rec.hand_id,
                p.id.as_ref(),
                hole_cards.as_ref(),
                strength_bucket,
                final_bet_bucket,
                final_bet_frac,
                now
            ])
            .db()?;

        if let Some(b) = bucket_index(final_bet_bucket) {
            let add_total = (p.bet_buckets & (1 << b) == 0) as i64;
            p.bet_buckets |= 1 << b;
            let score = strength_score(strength_bucket).unwrap_or(0.4);
            agg.count_shown(conn, &p.id, final_bet_bucket, add_total, score)?;
            if track_deltas {
                p.deltas.push(RowDelta::Shown {
                    bucket: final_bet_bucket,
                    add_total,
                    score,
                });
            }
        }
    }

    // saw_flop / showdown / won_showdown flags for player_sessions. The order matters: explicit
    // saw-flop players join the hand before the showdown rule, explicit winners after it.
    match &rec.saw_flop_players {
        Some(list) => {
            for id in list {
                let i = participant(&mut players, Cow::Borrowed(id));
                players[i].saw_flop = true;
            }
        }
        None => {
            if matches!(final_street.as_ref(), "flop" | "turn" | "river") || rec.board.len() >= 3 {
                for p in &mut players {
                    p.saw_flop = !p.folded_preflop || p.acted_postflop;
                }
            }
        }
    }
    for p in &mut players {
        p.showdown = (rec.went_to_showdown && !p.folded) || showdown_ids.contains(&p.id);
    }
    match &rec.won_showdown_players {
        Some(list) => {
            for id in list {
                let i = participant(&mut players, Cow::Borrowed(id));
                players[i].won_showdown = true;
            }
        }
        None if rec.went_to_showdown => {
            let winner = if rec.hero_net_bb > 0.0 {
                rec.hero_id.as_str()
            } else if rec.hero_net_bb < 0.0 {
                rec.villain_id.as_str()
            } else {
                ""
            };
            if !winner.is_empty() {
                let i = participant(&mut players, Cow::Borrowed(winner));
                players[i].won_showdown = true;
            }
        }
        None => {}
    }

    for p in players {
        let net_bb = if p.id == rec.hero_id.as_str() {
            rec.hero_net_bb
        } else if p.id == rec.villain_id.as_str() {
            -rec.hero_net_bb - rec.rake_bb
        } else {
            0.0
        };
        let lost_big_pot = (net_bb <= -25.0 || (rec.pot_bb >= 50.0 && net_bb <= -15.0)) as i64;
        let delta = SessionDelta {
            showdown: p.showdown as i64,
            saw_flop: p.saw_flop as i64,
            won_showdown: p.won_showdown as i64,
            net_bb,
            lost_big_pot,
            avg_ms: if p.ms_count > 0 { p.ms_sum / p.ms_count as f64 } else { 0.0 },
        };
        let (hands_played, session) = agg.count_hand(conn, &p.id, &delta, now)?;
        updates.push(CacheUpdate {
            player_id: p.id.into_owned(),
            table_id: rec.table_id.clone(),
            hands_played,
            lost_big_pot,
            session,
            deltas: p.deltas,
        });
    }
    Ok(true)
}
