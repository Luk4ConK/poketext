//! Port of `src/poketext/storage/db.py` (`PokerDatabase`): persistent, thread-safe SQLite
//! storage for cash-game history, opponent stats, benchmark runs and the study journal.
//!
//! The schema is byte-for-byte the one Python creates, so an existing `data/poketext.db`
//! opens without migration. Every public method returns the same JSON shapes (key names,
//! key order, number kinds) as the Python dicts, as `serde_json::Value` (`preserve_order`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use poketext_core::schema::json_f64;
use poketext_core::{HandRecord, HandStore, PoketextError, Result, TableRecord};
use rusqlite::{params, params_from_iter, types::ValueRef, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Map, Value};

use crate::ingest::{
    hand_id_exists, insert_hand, table_meta_of, upsert_table_row, Aggregates, CacheUpdate,
    HandStmts, RowDelta,
};

pub const EWMA_DECAY: f64 = 0.96;

pub const CANONICAL_NODES: [&str; 9] = [
    "preflop_rfi",
    "preflop_vs_open",
    "preflop_vs_3bet",
    "flop_cbet",
    "flop_vs_cbet",
    "turn_barrel",
    "turn_vs_bet",
    "river_bet",
    "river_vs_bet",
];

pub const ACTION_GROUPS: [&str; 5] = ["fold", "check", "call", "bet", "raise"];

pub const SIZING_BUCKETS: [&str; 4] = ["small", "medium", "large", "overbet"];

/// Showdown strength bucket -> numeric score (Python `STRENGTH_SCORES`).
pub const STRENGTH_SCORES: [(&str, f64); 4] = [
    ("air", 0.1),
    ("bluff_catcher", 0.4),
    ("medium_value", 0.7),
    ("strong_nuts", 0.95),
];

/// Postflop nodes where the acting player is NOT facing a bet (all_in -> bet).
pub const UNOPENED_BET_NODES: [&str; 3] = ["flop_cbet", "turn_barrel", "river_bet"];

pub(crate) const SESSION_PNL_EWMA_DECAY: f64 = 0.90;
pub(crate) const DECISION_MS_EWMA_DECAY: f64 = 0.90;
/// Exponential decay per hand for recent big-pot losses used as decaying tilt context
/// (half-life ≈ 8.3 hands; a single big-pot loss fades below 0.35 after ~13 hands).
pub const RECENT_BIG_POT_DECAY: f64 = 0.92;
const RECENT_BIG_POT_LOOKBACK: i64 = 30;

/// Score of a (normalized) strength bucket, `STRENGTH_SCORES[bucket]`.
pub fn strength_score(bucket: &str) -> Option<f64> {
    STRENGTH_SCORES.iter().find(|(k, _)| *k == bucket).map(|(_, v)| *v)
}

/// Map a bet fraction of pot to one of ('small', 'medium', 'large', 'overbet').
pub fn sizing_bucket_for_frac(bet_frac_pot: f64) -> &'static str {
    if bet_frac_pot < 0.35 {
        "small"
    } else if bet_frac_pot <= 0.65 {
        "medium"
    } else if bet_frac_pot <= 1.10 {
        "large"
    } else {
        "overbet"
    }
}

/// Normalize raw action strings into canonical action_group values
/// ('fold', 'check', 'call', 'bet', 'raise'). Errors (Python `ValueError`) on unknown strings.
pub fn normalize_action_group(action: &str, node_key: &str) -> Result<&'static str> {
    // Fast path: already trimmed lowercase ASCII (the 99.9% hot path from ingest/replay).
    match action {
        "fold" => return Ok("fold"),
        "check" => return Ok("check"),
        "call" | "limp" => return Ok("call"),
        "bet" => return Ok("bet"),
        "raise" => return Ok("raise"),
        "all_in" | "allin" | "shove" | "jam" => {
            return Ok(if UNOPENED_BET_NODES.contains(&node_key) { "bet" } else { "raise" });
        }
        t if t.starts_with("bet_") && !t.as_bytes().last().is_some_and(u8::is_ascii_whitespace) => {
            return Ok("bet");
        }
        t if t.starts_with("raise_") && !t.as_bytes().last().is_some_and(u8::is_ascii_whitespace) => {
            return Ok("raise");
        }
        _ => {}
    }
    let token = action.trim().to_lowercase();
    match token.as_str() {
        "fold" => Ok("fold"),
        "check" => Ok("check"),
        "call" | "limp" => Ok("call"),
        "all_in" | "allin" | "shove" | "jam" => {
            Ok(if UNOPENED_BET_NODES.contains(&node_key) { "bet" } else { "raise" })
        }
        t if t == "bet" || t.starts_with("bet_") => Ok("bet"),
        t if t == "raise" || t.starts_with("raise_") => Ok("raise"),
        _ => Err(PoketextError::invalid(format!(
            "Unsupported action string for normalization: {}",
            py_repr_str(action)
        ))),
    }
}

/// Normalize showdown strength bucket labels (unknown labels -> 'bluff_catcher').
pub fn normalize_strength_bucket(strength_bucket: &str) -> &'static str {
    match strength_bucket {
        "air" => return "air",
        "bluff_catcher" => return "bluff_catcher",
        "medium_value" => return "medium_value",
        "strong_nuts" => return "strong_nuts",
        _ => {}
    }
    let token = strength_bucket
        .trim()
        .to_lowercase()
        .replace(['-', '/', ' '], "_");
    if let Some((k, _)) = STRENGTH_SCORES.iter().find(|(k, _)| *k == token) {
        return k;
    }
    match token.as_str() {
        "nuts" | "strong" => "strong_nuts",
        "value" | "medium" => "medium_value",
        "catcher" => "bluff_catcher",
        "bluff" => "air",
        _ => "bluff_catcher",
    }
}

// ---------------------------------------------------------------------------
// Small Python-compat helpers (also reused by the opponent module)
// ---------------------------------------------------------------------------

/// Python `round(x, n)`: correctly rounded, ties to even.
/// Fast path via `f64::round_ties_even` avoids heap allocation on the hot JSON serialization path.
pub fn py_round(x: f64, digits: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    const POW10: [f64; 10] = [
        1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9,
    ];
    if digits < POW10.len() && x.abs() < 1e9 {
        let scale = POW10[digits];
        let r = (x * scale).round_ties_even() / scale;
        return if r == 0.0 { 0.0 } else { r };
    }
    format!("{:.*}", digits, x).parse().unwrap_or(x)
}

/// Seconds since the epoch as f64 (Python `time.time()`).
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn py_repr_str(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// Python `str(value)` for the JSON scalars callers pass in.
pub(crate) fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}

/// Python truthiness of a JSON value.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `float(value)`.
fn py_f64(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(0.0)),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => s.trim().parse::<f64>().map_err(|_| {
            PoketextError::invalid(format!(
                "could not convert string to float: {}",
                py_repr_str(s)
            ))
        }),
        other => Err(PoketextError::invalid(format!(
            "float() argument must be a string or a real number, not {}",
            py_str(other)
        ))),
    }
}

/// Python `int(value)`.
fn py_i64(v: &Value) -> Result<i64> {
    match v {
        Value::Number(n) => Ok(n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0)),
        Value::Bool(b) => Ok(*b as i64),
        Value::String(s) => s.trim().parse::<i64>().map_err(|_| {
            PoketextError::invalid(format!(
                "invalid literal for int() with base 10: {}",
                py_repr_str(s)
            ))
        }),
        other => Err(PoketextError::invalid(format!(
            "int() argument must be a string or a real number, not {}",
            py_str(other)
        ))),
    }
}

/// `dict.get(key, default)` then `float(...)`; a JSON null counts as missing.
pub(crate) fn get_f64(obj: &Value, key: &str, default: f64) -> Result<f64> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => py_f64(v),
    }
}

fn get_str(obj: &Value, key: &str, default: &str) -> String {
    match obj.get(key) {
        None | Some(Value::Null) => default.to_string(),
        Some(v) => py_str(v),
    }
}

pub(crate) fn required<'a>(obj: &'a Value, key: &str) -> Result<&'a Value> {
    obj.get(key)
        .ok_or_else(|| PoketextError::invalid(format!("KeyError: '{key}'")))
}

/// `json.dumps(value, ensure_ascii=...)` with Python's default separators (", " and ": ").
pub fn py_json_dumps(v: &Value, ensure_ascii: bool) -> String {
    let mut out = String::new();
    dump(v, ensure_ascii, &mut out);
    out
}

fn dump(v: &Value, ascii: bool, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => dump_str(s, ascii, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump(x, ascii, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                dump_str(k, ascii, out);
                out.push_str(": ");
                dump(x, ascii, out);
            }
            out.push('}');
        }
    }
}

pub(crate) fn dump_str(s: &str, ascii: bool, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if ascii && !(' '..='~').contains(&c) => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) trait DbExt<T> {
    fn db(self) -> Result<T>;
}

impl<T> DbExt<T> for std::result::Result<T, rusqlite::Error> {
    fn db(self) -> Result<T> {
        self.map_err(|e| PoketextError::Other(anyhow::Error::new(e)))
    }
}

fn closed_err() -> PoketextError {
    PoketextError::Other(anyhow::anyhow!(
        "ProgrammingError: Cannot operate on a closed database."
    ))
}

// Lenient column readers: existing databases hold whatever Python's sqlite3 wrote
// (INTEGER/REAL/TEXT/NULL), so convert by storage class instead of failing.
pub(crate) fn col_i64(row: &rusqlite::Row<'_>, i: usize) -> i64 {
    match row.get_ref(i) {
        Ok(ValueRef::Integer(v)) => v,
        Ok(ValueRef::Real(v)) => v as i64,
        Ok(ValueRef::Text(t)) => std::str::from_utf8(t)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|f| f as i64)
            .unwrap_or(0),
        _ => 0,
    }
}

pub(crate) fn col_f64(row: &rusqlite::Row<'_>, i: usize) -> f64 {
    match row.get_ref(i) {
        Ok(ValueRef::Integer(v)) => v as f64,
        Ok(ValueRef::Real(v)) => v,
        Ok(ValueRef::Text(t)) => std::str::from_utf8(t)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(0.0),
        _ => 0.0,
    }
}

fn col_opt_f64(row: &rusqlite::Row<'_>, i: usize) -> Option<f64> {
    match row.get_ref(i) {
        Ok(ValueRef::Null) | Err(_) => None,
        _ => Some(col_f64(row, i)),
    }
}

fn col_str(row: &rusqlite::Row<'_>, i: usize) -> String {
    match row.get_ref(i) {
        Ok(ValueRef::Text(t)) | Ok(ValueRef::Blob(t)) => String::from_utf8_lossy(t).into_owned(),
        Ok(ValueRef::Integer(v)) => v.to_string(),
        Ok(ValueRef::Real(v)) => v.to_string(),
        _ => String::new(),
    }
}

fn col_opt_str(row: &rusqlite::Row<'_>, i: usize) -> Option<String> {
    match row.get_ref(i) {
        Ok(ValueRef::Null) | Err(_) => None,
        _ => Some(col_str(row, i)),
    }
}

// ---------------------------------------------------------------------------
// Typed snapshot rows
// ---------------------------------------------------------------------------

/// One `player_sessions` row (also the `session` object of a snapshot / `list_players` entry).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionRow {
    pub hands_played: i64,
    pub showdowns: i64,
    pub saw_flop: i64,
    pub won_showdown: i64,
    pub session_net_bb: f64,
    pub recent_net_bb_ewma: f64,
    pub big_pots_lost: i64,
    pub avg_decision_ms: f64,
    pub last_updated: f64,
}

impl SessionRow {
    fn insert_into(&self, m: &mut Map<String, Value>) {
        m.insert("hands_played".into(), Value::from(self.hands_played));
        m.insert("showdowns".into(), Value::from(self.showdowns));
        m.insert("saw_flop".into(), Value::from(self.saw_flop));
        m.insert("won_showdown".into(), Value::from(self.won_showdown));
        m.insert("session_net_bb".into(), json_f64(self.session_net_bb));
        m.insert("recent_net_bb_ewma".into(), json_f64(self.recent_net_bb_ewma));
        m.insert("big_pots_lost".into(), Value::from(self.big_pots_lost));
        m.insert("avg_decision_ms".into(), json_f64(self.avg_decision_ms));
        m.insert("last_updated".into(), json_f64(self.last_updated));
    }

    pub fn to_value(&self) -> Value {
        let mut m = Map::with_capacity(9);
        self.insert_into(&mut m);
        Value::Object(m)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct NodeCount {
    pub count_total: f64,
    pub count_ewma: f64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SizingEvent {
    pub total_bets: i64,
    pub shown_count: i64,
    pub censored_count: i64,
    pub strength_sum: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShowdownRow {
    pub hand_id: String,
    pub hole_cards: String,
    pub strength_bucket: String,
    pub final_bet_bucket: String,
    pub final_bet_frac: f64,
    pub created_at: f64,
}

/// Python `get_player_snapshot` result, typed (maps keep insertion order).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnapshot {
    pub player_id: String,
    pub exists: bool,
    pub hands_played: i64,
    pub session: SessionRow,
    /// node_key -> action_group -> counts
    pub node_stats: Vec<(String, Vec<(String, NodeCount)>)>,
    /// bucket -> event (the four canonical buckets are always present)
    pub sizing_events: Vec<(String, SizingEvent)>,
    pub recent_showdowns: Vec<ShowdownRow>,
}

impl PlayerSnapshot {
    pub fn node(&self, node_key: &str) -> Option<&[(String, NodeCount)]> {
        self.node_stats
            .iter()
            .find(|(k, _)| k == node_key)
            .map(|(_, v)| v.as_slice())
    }

    pub fn sizing(&self, bucket: &str) -> Option<&SizingEvent> {
        self.sizing_events.iter().find(|(k, _)| k == bucket).map(|(_, v)| v)
    }

    pub fn to_value(&self) -> Value {
        let mut node_stats = Map::new();
        for (nk, groups) in &self.node_stats {
            let mut g = Map::new();
            for (ag, c) in groups {
                g.insert(
                    ag.clone(),
                    json!({
                        "count_total": json_f64(c.count_total),
                        "count_ewma": json_f64(c.count_ewma),
                    }),
                );
            }
            node_stats.insert(nk.clone(), Value::Object(g));
        }
        let mut sizing = Map::new();
        for (b, e) in &self.sizing_events {
            sizing.insert(
                b.clone(),
                json!({
                    "total_bets": e.total_bets,
                    "shown_count": e.shown_count,
                    "censored_count": e.censored_count,
                    "strength_sum": json_f64(e.strength_sum),
                }),
            );
        }
        let showdowns: Vec<Value> = self
            .recent_showdowns
            .iter()
            .map(|r| {
                json!({
                    "hand_id": r.hand_id,
                    "hole_cards": r.hole_cards,
                    "strength_bucket": r.strength_bucket,
                    "final_bet_bucket": r.final_bet_bucket,
                    "final_bet_frac": json_f64(r.final_bet_frac),
                    "created_at": json_f64(r.created_at),
                })
            })
            .collect();
        json!({
            "player_id": self.player_id,
            "exists": self.exists,
            "hands_played": self.hands_played,
            "session": self.session.to_value(),
            "node_stats": Value::Object(node_stats),
            "sizing_events": Value::Object(sizing),
            "recent_showdowns": showdowns,
        })
    }
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

const SCHEMA: &str = "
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
CREATE INDEX IF NOT EXISTS idx_study_reviews_summary
    ON study_reviews(verdict, street, hero_action, hero_freq, ev_loss_bb);
CREATE INDEX IF NOT EXISTS idx_study_reviews_source_created
    ON study_reviews(source, created_at, id);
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
";

const STUDY_COLUMNS: [&str; 22] = [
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
];

const INSERT_STUDY_REVIEW_SQL: &str = "INSERT INTO study_reviews (
    created_at, source, source_ref, street, position, hero_cards, board,
    pot_bb, to_call_bb, effective_stack_bb, players_in_hand, hero_action,
    hero_amount_bb, hero_key, hero_freq, best_key, best_freq, verdict,
    ev_loss_bb, strategy_json, advisor_json, spot_json, notes
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

const LIST_STUDY_REVIEWS_ALL_SQL: &str = "SELECT
    id, created_at, source, source_ref, street, position, hero_cards, board,
    pot_bb, to_call_bb, effective_stack_bb, players_in_hand, hero_action,
    hero_amount_bb, hero_key, hero_freq, best_key, best_freq, verdict,
    ev_loss_bb, notes, strategy_json, advisor_json, spot_json
FROM study_reviews
ORDER BY created_at DESC, id DESC
LIMIT ?";

const LIST_STUDY_REVIEWS_BY_SOURCE_SQL: &str = "SELECT
    id, created_at, source, source_ref, street, position, hero_cards, board,
    pot_bb, to_call_bb, effective_stack_bb, players_in_hand, hero_action,
    hero_amount_bb, hero_key, hero_freq, best_key, best_freq, verdict,
    ev_loss_bb, notes, strategy_json, advisor_json, spot_json
FROM study_reviews
WHERE source = ?
ORDER BY created_at DESC, id DESC
LIMIT ?";

const LIST_STUDY_REVIEWS_BY_ID_SQL: &str = "SELECT
    id, created_at, source, source_ref, street, position, hero_cards, board,
    pot_bb, to_call_bb, effective_stack_bb, players_in_hand, hero_action,
    hero_amount_bb, hero_key, hero_freq, best_key, best_freq, verdict,
    ev_loss_bb, notes, strategy_json, advisor_json, spot_json
FROM study_reviews
WHERE id = ?";

const STUDY_SCALAR_KEYS: [&str; 21] = [
    "id",
    "created_at",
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
    "notes",
];

/// Modeler-relevant metadata of one `tables` row (`game_type`, `rake_pct`, `rake_cap_bb`).
///
/// `rake_pct` is a fraction of the pot (`0.05` = 5%) and `rake_cap_bb` is in big blinds
/// (`<= 0.0` = uncapped), exactly as written by `upsert_table`. SQL `NULL` rake columns load
/// as `0.0` (no rake).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableMeta {
    pub game_type: Option<String>,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
}

/// Rows of one player the modeler reads, shared between calls until the player changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct PlayerRows {
    /// Monotonically increasing version assigned by `DbCache`, used by `OpponentModeler` to
    /// detect changes without holding extra `Arc` clones or risking ABA pointer reuse.
    pub version: u64,
    /// True when every loaded counter cell was numeric (no hand-edited NULL/TEXT counters).
    pub numeric_clean: bool,
    pub session: SessionRow,
    pub node_stats: Vec<(String, Vec<(String, NodeCount)>)>,
    pub sizing_events: Vec<(String, SizingEvent)>,
}

/// Lightweight modeler input snapshot (omits unused `player_showdowns` query).
#[derive(Debug, Clone)]
pub(crate) struct PlayerModelData {
    pub rows: Arc<PlayerRows>,
    /// Metadata of the player's most recent table (`None` when no `tables` row is known).
    pub table: Option<Arc<TableMeta>>,
    pub recent_big_pots_lost: f64,
}

/// Players kept in `DbCache::rows`; the cache is simply emptied when it fills up.
const MAX_CACHED_PLAYERS: usize = 1024;
/// Parsed study review rows kept in `DbCache::study_reviews`.
const MAX_CACHED_REVIEWS: usize = 1024;

#[derive(Default)]
struct DbCache {
    /// `table_id -> tables row metadata` (`None` = no row) cached from `upsert_table` and lazy
    /// lookups (same single indexed query as before: zero extra hot-path queries).
    table_meta: HashMap<String, Option<Arc<TableMeta>>>,
    /// `player_id -> most recent table_id` cached from `record_hand` and lazy lookups.
    player_last_table: HashMap<String, Option<String>>,
    /// `player_id -> exponentially decayed recent big pots lost`.
    recent_big_pots_lost: HashMap<String, f64>,
    /// Modeler rows per player. Our own writes update or drop the affected players;
    /// writes by any other connection are noticed through `PRAGMA data_version`.
    rows: HashMap<String, Arc<PlayerRows>>,
    /// Cached `player_id` order of `player_sessions` (`hands_played DESC, player_id ASC`),
    /// invalidated on any hand write or `PRAGMA data_version` change.
    roster_order: Option<Vec<String>>,
    /// Parsed immutable `study_reviews` rows by `id`, invalidated on delete or external write.
    study_reviews: HashMap<i64, Value>,
    /// Cached `study_summary()` JSON, invalidated on review insert/delete or external write.
    study_summary: Option<Value>,
    /// Monotonic counter for `PlayerRows::version` (never reset across cache clears).
    next_rows_version: u64,
    /// `PRAGMA data_version` when caches were filled.
    data_version: i64,
}

impl DbCache {
    fn alloc_version(&mut self) -> u64 {
        self.next_rows_version = self.next_rows_version.wrapping_add(1).max(1);
        self.next_rows_version
    }

    fn apply_tracking(&mut self, u: &CacheUpdate) {
        if let Some(v) = self.recent_big_pots_lost.get_mut(&u.player_id) {
            *v = *v * RECENT_BIG_POT_DECAY + u.lost_big_pot as f64;
        } else if u.hands_played <= 1 {
            self.recent_big_pots_lost.insert(u.player_id.clone(), u.lost_big_pot as f64);
        }
        // If hands_played > 1 and not yet cached (reopened DB), leave uncached so the
        // next read lazily backfills from the last RECENT_BIG_POT_LOOKBACK hands.
        if !u.table_id.is_empty() {
            self.player_last_table.insert(u.player_id.clone(), Some(u.table_id.clone()));
        }
    }

    /// Apply the effects of a single committed hand (`record_hand`), updating cached
    /// `PlayerRows` in memory when present and numeric-clean so the next `profile()` avoids SQL.
    fn apply(&mut self, updates: Vec<CacheUpdate>, decay: f64) {
        if !updates.is_empty() {
            self.roster_order = None;
        }
        for u in updates {
            self.apply_tracking(&u);
            let updated_rows = match (self.rows.get(&u.player_id), u.session) {
                (Some(existing), Some(session)) if existing.numeric_clean => {
                    let mut next = (**existing).clone();
                    next.session = session;
                    for d in u.deltas {
                        match d {
                            RowDelta::Action { node_key, action_group } => {
                                match next.node_stats.iter_mut().find(|(k, _)| *k == node_key) {
                                    Some((_, groups)) => {
                                        let mut found = false;
                                        for (ag, c) in groups.iter_mut() {
                                            c.count_ewma *= decay;
                                            if ag == action_group {
                                                c.count_total += 1.0;
                                                c.count_ewma += 1.0;
                                                found = true;
                                            }
                                        }
                                        if !found {
                                            groups.push((
                                                action_group.to_string(),
                                                NodeCount { count_total: 1.0, count_ewma: 1.0 },
                                            ));
                                        }
                                    }
                                    None => {
                                        next.node_stats.push((
                                            node_key,
                                            vec![(
                                                action_group.to_string(),
                                                NodeCount { count_total: 1.0, count_ewma: 1.0 },
                                            )],
                                        ));
                                    }
                                }
                            }
                            RowDelta::Bet { bucket, censored } => {
                                match next.sizing_events.iter_mut().find(|(k, _)| k == bucket) {
                                    Some((_, ev)) => {
                                        ev.total_bets += 1;
                                        ev.censored_count += censored;
                                    }
                                    None => {
                                        next.sizing_events.push((
                                            bucket.to_string(),
                                            SizingEvent {
                                                total_bets: 1,
                                                shown_count: 0,
                                                censored_count: censored,
                                                strength_sum: 0.0,
                                            },
                                        ));
                                    }
                                }
                            }
                            RowDelta::Shown { bucket, add_total, score } => {
                                match next.sizing_events.iter_mut().find(|(k, _)| k == bucket) {
                                    Some((_, ev)) => {
                                        ev.total_bets += add_total;
                                        ev.shown_count += 1;
                                        ev.strength_sum += score;
                                    }
                                    None => {
                                        next.sizing_events.push((
                                            bucket.to_string(),
                                            SizingEvent {
                                                total_bets: add_total,
                                                shown_count: 1,
                                                censored_count: 0,
                                                strength_sum: score,
                                            },
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    next.version = self.alloc_version();
                    Some(Arc::new(next))
                }
                _ => None,
            };
            match updated_rows {
                Some(r) => {
                    self.rows.insert(u.player_id, r);
                }
                None => {
                    self.rows.remove(&u.player_id);
                }
            }
        }
    }

    /// Apply the effects of a committed batch (`record_tables_and_hands`).
    fn apply_batch(&mut self, updates: Vec<CacheUpdate>, touched_players: Vec<String>) {
        if !updates.is_empty() {
            self.roster_order = None;
        }
        for u in &updates {
            self.apply_tracking(u);
        }
        if !self.rows.is_empty() {
            for pid in touched_players {
                self.rows.remove(&pid);
            }
        }
    }
}

struct DbInner {
    conn: Option<Connection>,
    cache: DbCache,
}

/// Thread-safe SQLite database for poker hands, player profiles, and benchmarks
/// (Python `PokerDatabase`).
pub struct PoketextDb {
    inner: Mutex<DbInner>,
    ewma_decay: f64,
    is_memory: bool,
    db_path: String,
}

impl std::fmt::Debug for PoketextDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoketextDb")
            .field("db_path", &self.db_path)
            .field("ewma_decay", &self.ewma_decay)
            .finish()
    }
}

impl PoketextDb {
    /// `PokerDatabase(db_path)`: opens (creating parent folders and schema if needed).
    /// `":memory:"` gives an in-memory database.
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(db_path, EWMA_DECAY)
    }

    /// `PokerDatabase(":memory:")`.
    pub fn open_memory() -> Result<Self> {
        Self::open(":memory:")
    }

    /// `PokerDatabase(db_path, ewma_decay=...)`.
    pub fn open_with(db_path: impl AsRef<Path>, ewma_decay: f64) -> Result<Self> {
        if !(ewma_decay > 0.0 && ewma_decay < 1.0) {
            return Err(PoketextError::invalid(format!(
                "ewma_decay must be in (0, 1), got {ewma_decay}"
            )));
        }
        let path: PathBuf = db_path.as_ref().to_path_buf();
        let path_str = path.to_string_lossy().into_owned();
        let is_memory = path_str == ":memory:";
        if !is_memory {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| PoketextError::Other(anyhow::Error::new(e)))?;
                }
            }
        }
        let conn = if is_memory {
            Connection::open_in_memory().db()?
        } else {
            Connection::open(&path).db()?
        };
        conn.busy_timeout(Duration::from_secs(30)).db()?;
        // More distinct hot statements than rusqlite's default of 16: avoid re-preparing them.
        conn.set_prepared_statement_cache_capacity(64);
        let db = PoketextDb {
            inner: Mutex::new(DbInner { conn: Some(conn), cache: DbCache::default() }),
            ewma_decay,
            is_memory,
            db_path: path_str,
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn ewma_decay(&self) -> f64 {
        self.ewma_decay
    }

    pub fn db_path(&self) -> &str {
        &self.db_path
    }

    pub fn is_memory(&self) -> bool {
        self.is_memory
    }

    fn init_schema(&self) -> Result<()> {
        let mut g = self.inner.lock();
        let conn = g.conn.as_mut().ok_or_else(closed_err)?;
        if !self.is_memory {
            // journal_mode returns a row; query it so rusqlite does not complain.
            conn.query_row("PRAGMA journal_mode=WAL;", [], |_| Ok(())).db()?;
            // Every checkpoint syncs the file to disk. At the default 1000 pages that happens
            // about every 50 recorded hands; 4000 (a WAL of at most ~16 MB) makes it 4x rarer.
            conn.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA wal_autocheckpoint=4000;").db()?;
        }
        conn.execute_batch("PRAGMA foreign_keys=ON;").db()?;
        conn.execute_batch(SCHEMA).db()?;
        Ok(())
    }

    fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut g = self.inner.lock();
        let conn = g.conn.as_mut().ok_or_else(closed_err)?;
        f(conn)
    }

    fn with_inner<T>(&self, f: impl FnOnce(&mut Connection, &mut DbCache) -> Result<T>) -> Result<T> {
        let mut g = self.inner.lock();
        let DbInner { conn, cache } = &mut *g;
        let conn = conn.as_mut().ok_or_else(closed_err)?;
        f(conn, cache)
    }

    /// Close the underlying connection; later calls fail like Python's closed sqlite3 connection.
    pub fn close(&self) {
        let mut g = self.inner.lock();
        if let Some(conn) = g.conn.take() {
            drop(conn);
        }
    }

    // -- tables ------------------------------------------------------------

    /// Python `upsert_table(...)`.
    pub fn upsert_table(&self, t: &TableRecord) -> Result<()> {
        self.with_inner(|conn, cache| {
            upsert_table_row(conn, t)?;
            cache.table_meta.insert(t.table_id.clone(), Some(Arc::new(table_meta_of(t))));
            Ok(())
        })
    }

    /// Row of the `tables` table as the Python dict-ish shape (not exposed by Python; handy for tests/UI).
    pub fn get_table(&self, table_id: &str) -> Result<Option<Value>> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT table_id, game_type, small_blind, big_blind, ante, rake_pct,
                        rake_cap_bb, no_flop_no_drop, updated_at
                 FROM tables WHERE table_id = ?",
                [table_id],
                |r| {
                    Ok(json!({
                        "table_id": col_str(r, 0),
                        "game_type": col_str(r, 1),
                        "small_blind": json_f64(col_f64(r, 2)),
                        "big_blind": json_f64(col_f64(r, 3)),
                        "ante": json_f64(col_f64(r, 4)),
                        "rake_pct": json_f64(col_f64(r, 5)),
                        "rake_cap_bb": json_f64(col_f64(r, 6)),
                        "no_flop_no_drop": col_i64(r, 7) != 0,
                        "updated_at": json_f64(col_f64(r, 8)),
                    }))
                },
            )
            .optional()
            .db()
        })
    }

    // -- hands -------------------------------------------------------------

    /// Persist a completed hand and atomically update all behavioral aggregates
    /// (Python `record_hand`). A hand_id that already exists is ignored.
    pub fn record_hand(&self, rec: &HandRecord) -> Result<()> {
        self.with_inner(|conn, cache| {
            if hand_id_exists(conn, &rec.hand_id)? {
                return Ok(());
            }
            let track_deltas = !cache.rows.is_empty();
            let tx = conn.transaction().db()?;
            let mut stmts = HandStmts::prepare(&tx)?;
            let mut board_buf = String::with_capacity(2 + rec.board.len() * 6);
            let mut updates = Vec::new();
            insert_hand(
                &tx,
                &mut stmts,
                &mut board_buf,
                rec,
                self.ewma_decay,
                &mut Aggregates::Sql,
                track_deltas,
                &mut updates,
            )?;
            drop(stmts);
            tx.commit().db()?;
            cache.apply(updates, self.ewma_decay);
            Ok(())
        })
    }

    /// Persist many completed hands in **one** transaction; returns how many were new (hands whose
    /// `hand_id` already exists, or repeats inside `recs`, are ignored like in [`Self::record_hand`]).
    ///
    /// The resulting rows are identical to calling `record_hand` for each record in order. The
    /// batch is all-or-nothing: any error rolls back every hand of the batch.
    pub fn record_hands_batch(&self, recs: &[HandRecord]) -> Result<usize> {
        self.record_tables_and_hands(&[], recs)
    }

    /// [`Self::record_hands_batch`] that first upserts `tables`, all in the same transaction.
    pub fn record_tables_and_hands(&self, tables: &[TableRecord], recs: &[HandRecord]) -> Result<usize> {
        if tables.is_empty() && recs.is_empty() {
            return Ok(0);
        }
        self.with_inner(|conn, cache| {
            // IMMEDIATE: the aggregates are read before they are written back, so no other
            // connection may write in between.
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).db()?;
            for t in tables {
                upsert_table_row(&tx, t)?;
            }
            let mut agg = Aggregates::Memory(HashMap::new());
            let mut updates = Vec::with_capacity(recs.len().saturating_mul(2));
            let mut board_buf = String::with_capacity(48);
            let mut inserted = 0;
            {
                let mut stmts = HandStmts::prepare(&tx)?;
                for rec in recs {
                    if insert_hand(
                        &tx,
                        &mut stmts,
                        &mut board_buf,
                        rec,
                        self.ewma_decay,
                        &mut agg,
                        false,
                        &mut updates,
                    )? {
                        inserted += 1;
                    }
                }
            }
            let touched = agg.flush(&tx)?;
            tx.commit().db()?;
            for t in tables {
                cache.table_meta.insert(t.table_id.clone(), Some(Arc::new(table_meta_of(t))));
            }
            cache.apply_batch(updates, touched);
            Ok(inserted)
        })
    }

    // -- format & decaying tilt helpers --------------------------------------

    fn lookup_table_meta(
        conn: &mut Connection,
        cache: &mut DbCache,
        table_id: &str,
    ) -> Result<Option<Arc<TableMeta>>> {
        if let Some(meta) = cache.table_meta.get(table_id) {
            return Ok(meta.clone());
        }
        let meta: Option<Arc<TableMeta>> = conn
            .prepare_cached("SELECT game_type, rake_pct, rake_cap_bb FROM tables WHERE table_id = ?")
            .db()?
            .query_row([table_id], |r| {
                Ok(Arc::new(TableMeta {
                    game_type: col_opt_str(r, 0),
                    rake_pct: col_opt_f64(r, 1).unwrap_or(0.0),
                    rake_cap_bb: col_opt_f64(r, 2).unwrap_or(0.0),
                }))
            })
            .optional()
            .db()?;
        cache.table_meta.insert(table_id.to_string(), meta.clone());
        Ok(meta)
    }

    fn lookup_player_table_meta(
        conn: &mut Connection,
        cache: &mut DbCache,
        player_id: &str,
    ) -> Result<Option<Arc<TableMeta>>> {
        if let Some(cached) = cache.player_last_table.get(player_id) {
            let Some(tid) = cached.as_deref() else { return Ok(None) };
            if let Some(meta) = cache.table_meta.get(tid) {
                return Ok(meta.clone());
            }
            let tid_owned = tid.to_string();
            return Self::lookup_table_meta(conn, cache, &tid_owned);
        }
        // 1. Most recent hand where player was villain (indexed on villain_id).
        let mut found: Option<String> = conn
            .prepare_cached(
                "SELECT table_id FROM hands WHERE villain_id = ? ORDER BY rowid DESC LIMIT 1",
            )
            .db()?
            .query_row([player_id], |r| Ok(col_opt_str(r, 0)))
            .optional()
            .db()?
            .flatten()
            .filter(|s| !s.is_empty());
        // 2. Fallback: actions table (covers non-villain seats in 6-max / 9-max).
        if found.is_none() {
            found = conn
                .prepare_cached(
                    "SELECT h.table_id
                     FROM actions a
                     JOIN hands h ON a.hand_id = h.hand_id
                     WHERE a.player_id = ?
                     ORDER BY a.id DESC LIMIT 1",
                )
                .db()?
                .query_row([player_id], |r| Ok(col_opt_str(r, 0)))
                .optional()
                .db()?
                .flatten()
                .filter(|s| !s.is_empty());
        }
        // 3. Fallback: hero_id on hands.
        if found.is_none() {
            found = conn
                .prepare_cached(
                    "SELECT table_id FROM hands WHERE hero_id = ? ORDER BY rowid DESC LIMIT 1",
                )
                .db()?
                .query_row([player_id], |r| Ok(col_opt_str(r, 0)))
                .optional()
                .db()?
                .flatten()
                .filter(|s| !s.is_empty());
        }
        cache.player_last_table.insert(player_id.to_string(), found.clone());
        match found {
            Some(ref t) => Self::lookup_table_meta(conn, cache, t),
            None => Ok(None),
        }
    }

    fn lookup_recent_big_pots_lost(
        conn: &mut Connection,
        cache: &mut DbCache,
        player_id: &str,
    ) -> Result<f64> {
        if let Some(&v) = cache.recent_big_pots_lost.get(player_id) {
            return Ok(v);
        }
        // Lazy backfill from the most recent RECENT_BIG_POT_LOOKBACK hands for pre-existing DBs.
        let mut st = conn
            .prepare_cached(
                "SELECT pot_bb, rake_bb, hero_id, villain_id, hero_net_bb
                 FROM hands
                 WHERE villain_id = ? OR hero_id = ?
                 ORDER BY rowid DESC
                 LIMIT ?",
            )
            .db()?;
        let rows = st
            .query_map(params![player_id, player_id, RECENT_BIG_POT_LOOKBACK], |r| {
                Ok((
                    col_f64(r, 0),
                    col_f64(r, 1),
                    col_str(r, 2),
                    col_str(r, 3),
                    col_f64(r, 4),
                ))
            })
            .db()?;
        let mut ewma = 0.0f64;
        let mut w = 1.0f64;
        for row in rows {
            let (pot_bb, rake_bb, h_id, v_id, hero_net_bb) = row.db()?;
            let net_bb = if player_id == h_id {
                hero_net_bb
            } else if player_id == v_id {
                -hero_net_bb - rake_bb
            } else {
                0.0
            };
            if net_bb <= -25.0 || (pot_bb >= 50.0 && net_bb <= -15.0) {
                ewma += w;
            }
            w *= RECENT_BIG_POT_DECAY;
        }
        cache.recent_big_pots_lost.insert(player_id.to_string(), ewma);
        Ok(ewma)
    }

    /// Infer the `game_type` (e.g. `"nlhe_hu"`, `"nlhe_6max"`, `"nlhe_9max"`) of the player's
    /// most recent table, if recorded in `tables`.
    pub fn player_game_type(&self, player_id: &str) -> Result<Option<String>> {
        self.with_inner(|conn, cache| {
            Ok(Self::lookup_player_table_meta(conn, cache, player_id)?
                .and_then(|m| m.game_type.clone()))
        })
    }

    /// `(game_type, rake_pct, rake_cap_bb)` of the player's most recent table, if a `tables` row
    /// is recorded for it (`None` otherwise). Shares the in-memory cache used by the modeler.
    pub fn player_table_meta(&self, player_id: &str) -> Result<Option<TableMeta>> {
        self.with_inner(|conn, cache| {
            Ok(Self::lookup_player_table_meta(conn, cache, player_id)?.map(|m| (*m).clone()))
        })
    }

    /// Exponentially decayed recent big-pot-loss score for `player_id` (`RECENT_BIG_POT_DECAY`).
    pub fn player_recent_big_pots_lost(&self, player_id: &str) -> Result<f64> {
        self.with_inner(|conn, cache| Self::lookup_recent_big_pots_lost(conn, cache, player_id))
    }

    fn check_data_version(&self, conn: &Connection, cache: &mut DbCache) -> Result<()> {
        if !self.is_memory {
            let version = conn
                .prepare_cached("PRAGMA data_version")
                .db()?
                .query_row([], |r| Ok(col_i64(r, 0)))
                .db()?;
            if version != cache.data_version {
                cache.rows.clear();
                cache.table_meta.clear();
                cache.player_last_table.clear();
                cache.recent_big_pots_lost.clear();
                cache.roster_order = None;
                cache.study_reviews.clear();
                cache.study_summary = None;
                cache.data_version = version;
            }
        }
        Ok(())
    }

    fn load_player_rows(conn: &Connection, player_id: &str, version: u64) -> Result<PlayerRows> {
        let sess_row: Option<SessionRow> = conn
            .prepare_cached(
                "SELECT hands_played, showdowns, saw_flop, won_showdown, session_net_bb,
                        recent_net_bb_ewma, big_pots_lost, avg_decision_ms, last_updated
                 FROM player_sessions WHERE player_id = ?",
            )
            .db()?
            .query_row([player_id], |r| Ok(session_from_row(r, 0)))
            .optional()
            .db()?;

        let mut numeric_clean = true;
        let mut node_stats: Vec<(String, Vec<(String, NodeCount)>)> = Vec::with_capacity(9);
        {
            let mut st = conn
                .prepare_cached(
                    "SELECT node_key, action_group, count_total, count_ewma
                     FROM player_node_stats WHERE player_id = ?",
                )
                .db()?;
            let mut rows = st.query([player_id]).db()?;
            while let Some(r) = rows.next().db()? {
                if !matches!(r.get_ref(2), Ok(ValueRef::Integer(_) | ValueRef::Real(_)))
                    || !matches!(r.get_ref(3), Ok(ValueRef::Integer(_) | ValueRef::Real(_)))
                {
                    numeric_clean = false;
                }
                let nk = col_str(r, 0);
                let ag = col_str(r, 1);
                let count = NodeCount { count_total: col_f64(r, 2), count_ewma: col_f64(r, 3) };
                match node_stats.iter_mut().find(|(k, _)| *k == nk) {
                    Some((_, groups)) => match groups.iter_mut().find(|(a, _)| *a == ag) {
                        Some((_, c)) => *c = count,
                        None => groups.push((ag, count)),
                    },
                    None => node_stats.push((nk, vec![(ag, count)])),
                }
            }
        }

        let mut sizing_events: Vec<(String, SizingEvent)> = SIZING_BUCKETS
            .iter()
            .map(|b| (b.to_string(), SizingEvent::default()))
            .collect();
        {
            let mut st = conn
                .prepare_cached(
                    "SELECT sizing_bucket, total_bets, shown_count, censored_count, strength_sum
                     FROM player_sizing_events WHERE player_id = ?",
                )
                .db()?;
            let mut rows = st.query([player_id]).db()?;
            while let Some(r) = rows.next().db()? {
                if !matches!(r.get_ref(1), Ok(ValueRef::Integer(_)))
                    || !matches!(r.get_ref(2), Ok(ValueRef::Integer(_)))
                    || !matches!(r.get_ref(3), Ok(ValueRef::Integer(_)))
                    || !matches!(r.get_ref(4), Ok(ValueRef::Integer(_) | ValueRef::Real(_)))
                {
                    numeric_clean = false;
                }
                let b = col_str(r, 0);
                let ev = SizingEvent {
                    total_bets: col_i64(r, 1),
                    shown_count: col_i64(r, 2),
                    censored_count: col_i64(r, 3),
                    strength_sum: col_f64(r, 4),
                };
                match sizing_events.iter_mut().find(|(k, _)| *k == b) {
                    Some((_, e)) => *e = ev,
                    None => sizing_events.push((b, ev)),
                }
            }
        }

        Ok(PlayerRows {
            version,
            numeric_clean,
            session: sess_row.unwrap_or_default(),
            node_stats,
            sizing_events,
        })
    }

    /// Fast-path snapshot loader for `OpponentModeler` (skips unused `player_showdowns`). Rows are
    /// cached per player until that player is written to by this handle or the database file is
    /// changed by another connection.
    pub(crate) fn player_model_data(&self, player_id: &str) -> Result<PlayerModelData> {
        self.with_inner(|conn, cache| {
            self.check_data_version(conn, cache)?;
            let rows = match cache.rows.get(player_id) {
                Some(rows) => rows.clone(),
                None => {
                    let ver = cache.alloc_version();
                    let rows = Arc::new(Self::load_player_rows(conn, player_id, ver)?);
                    if cache.rows.len() >= MAX_CACHED_PLAYERS {
                        cache.rows.clear();
                    }
                    cache.rows.insert(player_id.to_string(), rows.clone());
                    rows
                }
            };
            let table = if rows.session.hands_played > 0 || !rows.node_stats.is_empty() {
                Self::lookup_player_table_meta(conn, cache, player_id)?
            } else {
                None
            };
            let recent_big_pots_lost = if rows.session.big_pots_lost > 0 {
                Self::lookup_recent_big_pots_lost(conn, cache, player_id)?
            } else {
                0.0
            };
            Ok(PlayerModelData { rows, table, recent_big_pots_lost })
        })
    }

    /// Single-pass bulk loader for all tracked players (in `list_players` order:
    /// `hands_played DESC, player_id ASC`). Fetches `player_sessions`, `player_node_stats`,
    /// `player_sizing_events`, `tables`, and recent big-pot tilt history in O(1) bulk SQL queries
    /// instead of O(N) per-player queries, populating the per-player cache in one shot.
    pub(crate) fn load_all_player_model_data(&self) -> Result<Vec<(String, PlayerModelData)>> {
        self.with_inner(|conn, cache| {
            self.check_data_version(conn, cache)?;

            // Warm fast path: roster order + all player rows already cached -> zero SQL queries!
            if let Some(order) = cache.roster_order.as_ref() {
                if order.iter().all(|pid| cache.rows.contains_key(pid.as_str())) {
                    let order = order.clone();
                    let mut out = Vec::with_capacity(order.len());
                    for pid in order {
                        let rows = cache.rows.get(&pid).unwrap().clone();
                        let table = if rows.session.hands_played > 0 || !rows.node_stats.is_empty() {
                            Self::lookup_player_table_meta(conn, cache, &pid)?
                        } else {
                            None
                        };
                        let recent_big_pots_lost = if rows.session.big_pots_lost > 0 {
                            Self::lookup_recent_big_pots_lost(conn, cache, &pid)?
                        } else {
                            0.0
                        };
                        out.push((pid, PlayerModelData { rows, table, recent_big_pots_lost }));
                    }
                    return Ok(out);
                }
            }

            // Query 1: ordered roster from player_sessions.
            let mut sessions: Vec<(String, SessionRow)> = Vec::new();
            {
                let mut st = conn
                    .prepare_cached(
                        "SELECT player_id, hands_played, showdowns, saw_flop, won_showdown,
                                session_net_bb, recent_net_bb_ewma, big_pots_lost,
                                avg_decision_ms, last_updated
                         FROM player_sessions
                         ORDER BY hands_played DESC, player_id ASC",
                    )
                    .db()?;
                let mut rows = st.query([]).db()?;
                while let Some(r) = rows.next().db()? {
                    sessions.push((col_str(r, 0), session_from_row(r, 1)));
                }
            }
            if sessions.is_empty() {
                cache.roster_order = Some(Vec::new());
                return Ok(Vec::new());
            }

            let n = sessions.len();
            let mut uncached_idx: HashMap<&str, usize> = HashMap::new();
            let mut resolved_rows: Vec<Option<Arc<PlayerRows>>> = Vec::with_capacity(n);
            for (i, (pid, _)) in sessions.iter().enumerate() {
                if let Some(hit) = cache.rows.get(pid.as_str()) {
                    resolved_rows.push(Some(hit.clone()));
                } else {
                    resolved_rows.push(None);
                    uncached_idx.insert(pid.as_str(), i);
                }
            }

            // Bulk-populate any uncached players in 2 SQL queries (node_stats + sizing_events).
            if !uncached_idx.is_empty() {
                let mut builders: Vec<Option<PlayerRows>> = Vec::with_capacity(n);
                for (i, (_, sess)) in sessions.iter().enumerate() {
                    if resolved_rows[i].is_none() {
                        builders.push(Some(PlayerRows {
                            version: 0,
                            numeric_clean: true,
                            session: sess.clone(),
                            node_stats: Vec::with_capacity(9),
                            sizing_events: SIZING_BUCKETS
                                .iter()
                                .map(|b| (b.to_string(), SizingEvent::default()))
                                .collect(),
                        }));
                    } else {
                        builders.push(None);
                    }
                }

                // Query 2: all player_node_stats in one scan.
                {
                    let mut st = conn
                        .prepare_cached(
                            "SELECT player_id, node_key, action_group, count_total, count_ewma
                             FROM player_node_stats",
                        )
                        .db()?;
                    let mut rows = st.query([]).db()?;
                    while let Some(r) = rows.next().db()? {
                        let pid = match r.get_ref(0) {
                            Ok(ValueRef::Text(t)) => std::str::from_utf8(t).ok(),
                            _ => None,
                        };
                        let idx = match pid {
                            Some(s) => uncached_idx.get(s).copied(),
                            None => uncached_idx.get(col_str(r, 0).as_str()).copied(),
                        };
                        let Some(i) = idx else { continue };
                        let pr = builders[i].as_mut().unwrap();
                        if !matches!(r.get_ref(3), Ok(ValueRef::Integer(_) | ValueRef::Real(_)))
                            || !matches!(r.get_ref(4), Ok(ValueRef::Integer(_) | ValueRef::Real(_)))
                        {
                            pr.numeric_clean = false;
                        }
                        let nk = col_str(r, 1);
                        let ag = col_str(r, 2);
                        let count = NodeCount {
                            count_total: col_f64(r, 3),
                            count_ewma: col_f64(r, 4),
                        };
                        match pr.node_stats.iter_mut().find(|(k, _)| *k == nk) {
                            Some((_, groups)) => match groups.iter_mut().find(|(a, _)| *a == ag) {
                                Some((_, c)) => *c = count,
                                None => groups.push((ag, count)),
                            },
                            None => pr.node_stats.push((nk, vec![(ag, count)])),
                        }
                    }
                }

                // Query 3: all player_sizing_events in one scan.
                {
                    let mut st = conn
                        .prepare_cached(
                            "SELECT player_id, sizing_bucket, total_bets, shown_count,
                                    censored_count, strength_sum
                             FROM player_sizing_events",
                        )
                        .db()?;
                    let mut rows = st.query([]).db()?;
                    while let Some(r) = rows.next().db()? {
                        let pid = match r.get_ref(0) {
                            Ok(ValueRef::Text(t)) => std::str::from_utf8(t).ok(),
                            _ => None,
                        };
                        let idx = match pid {
                            Some(s) => uncached_idx.get(s).copied(),
                            None => uncached_idx.get(col_str(r, 0).as_str()).copied(),
                        };
                        let Some(i) = idx else { continue };
                        let pr = builders[i].as_mut().unwrap();
                        if !matches!(r.get_ref(2), Ok(ValueRef::Integer(_)))
                            || !matches!(r.get_ref(3), Ok(ValueRef::Integer(_)))
                            || !matches!(r.get_ref(4), Ok(ValueRef::Integer(_)))
                            || !matches!(r.get_ref(5), Ok(ValueRef::Integer(_) | ValueRef::Real(_)))
                        {
                            pr.numeric_clean = false;
                        }
                        let b = col_str(r, 1);
                        let ev = SizingEvent {
                            total_bets: col_i64(r, 2),
                            shown_count: col_i64(r, 3),
                            censored_count: col_i64(r, 4),
                            strength_sum: col_f64(r, 5),
                        };
                        match pr.sizing_events.iter_mut().find(|(k, _)| *k == b) {
                            Some((_, e)) => *e = ev,
                            None => pr.sizing_events.push((b, ev)),
                        }
                    }
                }

                if cache.rows.len() + uncached_idx.len() > MAX_CACHED_PLAYERS {
                    cache.rows.clear();
                }
                for (i, b) in builders.into_iter().enumerate() {
                    if let Some(mut pr) = b {
                        pr.version = cache.alloc_version();
                        let arc = Arc::new(pr);
                        if cache.rows.len() < MAX_CACHED_PLAYERS {
                            cache.rows.insert(sessions[i].0.clone(), arc.clone());
                        }
                        resolved_rows[i] = Some(arc);
                    }
                }
            }

            // Collect which players still lack table metadata or recent_big_pots_lost.
            let mut need_tbl: HashSet<&str> = HashSet::new();
            let mut need_tilt: HashMap<&str, (f64, f64, i64)> = HashMap::new();
            for (i, (pid, _)) in sessions.iter().enumerate() {
                let r = resolved_rows[i].as_ref().unwrap();
                if (r.session.hands_played > 0 || !r.node_stats.is_empty())
                    && !cache.player_last_table.contains_key(pid.as_str())
                {
                    need_tbl.insert(pid.as_str());
                }
                if r.session.big_pots_lost > 0
                    && !cache.recent_big_pots_lost.contains_key(pid.as_str())
                {
                    need_tilt.insert(pid.as_str(), (0.0, 1.0, 0));
                }
            }

            // Query 4: preload all tables metadata in one shot when any player needs table meta.
            if !need_tbl.is_empty() {
                let mut st = conn
                    .prepare_cached("SELECT table_id, game_type, rake_pct, rake_cap_bb FROM tables")
                    .db()?;
                let mut rows = st.query([]).db()?;
                while let Some(r) = rows.next().db()? {
                    let tid = col_str(r, 0);
                    cache.table_meta.insert(
                        tid,
                        Some(Arc::new(TableMeta {
                            game_type: col_opt_str(r, 1),
                            rake_pct: col_opt_f64(r, 2).unwrap_or(0.0),
                            rake_cap_bb: col_opt_f64(r, 3).unwrap_or(0.0),
                        })),
                    );
                }
            }

            // Single reverse scan of `hands` resolves BOTH latest villain table_id AND decaying
            // recent_big_pots_lost for all uncached players at once (instead of O(N) full scans).
            if !need_tbl.is_empty() || !need_tilt.is_empty() {
                let mut remaining_tilt = need_tilt.len();
                let mut st = conn
                    .prepare_cached(
                        "SELECT table_id, pot_bb, rake_bb, hero_id, villain_id, hero_net_bb
                         FROM hands
                         ORDER BY rowid DESC",
                    )
                    .db()?;
                let mut rows = st.query([]).db()?;
                while let Some(r) = rows.next().db()? {
                    if remaining_tilt == 0 && need_tbl.is_empty() {
                        break;
                    }
                    let h_id = match r.get_ref(3) {
                        Ok(ValueRef::Text(t)) => std::str::from_utf8(t).ok().map(Cow::Borrowed),
                        _ => Some(Cow::Owned(col_str(r, 3))),
                    };
                    let v_id = match r.get_ref(4) {
                        Ok(ValueRef::Text(t)) => std::str::from_utf8(t).ok().map(Cow::Borrowed),
                        _ => Some(Cow::Owned(col_str(r, 4))),
                    };
                    let h_str = h_id.as_deref().unwrap_or("");
                    let v_str = v_id.as_deref().unwrap_or("");

                    if !v_str.is_empty() && need_tbl.contains(v_str) {
                        if let Some(tid) = col_opt_str(r, 0).filter(|s| !s.is_empty()) {
                            need_tbl.remove(v_str);
                            cache.player_last_table.insert(v_str.to_string(), Some(tid));
                        }
                    }

                    if remaining_tilt > 0 {
                        let hero_hit = need_tilt
                            .get(h_str)
                            .is_some_and(|&(_, _, seen)| seen < RECENT_BIG_POT_LOOKBACK);
                        let villain_hit = v_str != h_str
                            && need_tilt
                                .get(v_str)
                                .is_some_and(|&(_, _, seen)| seen < RECENT_BIG_POT_LOOKBACK);
                        if hero_hit || villain_hit {
                            let pot_bb = col_f64(r, 1);
                            let rake_bb = col_f64(r, 2);
                            let hero_net_bb = col_f64(r, 5);
                            if hero_hit {
                                let (ewma, w, seen) = need_tilt.get_mut(h_str).unwrap();
                                if hero_net_bb <= -25.0 || (pot_bb >= 50.0 && hero_net_bb <= -15.0) {
                                    *ewma += *w;
                                }
                                *w *= RECENT_BIG_POT_DECAY;
                                *seen += 1;
                                if *seen == RECENT_BIG_POT_LOOKBACK {
                                    remaining_tilt -= 1;
                                }
                            }
                            if villain_hit {
                                let net_bb = -hero_net_bb - rake_bb;
                                let (ewma, w, seen) = need_tilt.get_mut(v_str).unwrap();
                                if net_bb <= -25.0 || (pot_bb >= 50.0 && net_bb <= -15.0) {
                                    *ewma += *w;
                                }
                                *w *= RECENT_BIG_POT_DECAY;
                                *seen += 1;
                                if *seen == RECENT_BIG_POT_LOOKBACK {
                                    remaining_tilt -= 1;
                                }
                            }
                        }
                    }
                }
                for (pid, (ewma, _, _)) in need_tilt {
                    cache.recent_big_pots_lost.insert(pid.to_string(), ewma);
                }
            }

            if n <= MAX_CACHED_PLAYERS {
                cache.roster_order = Some(sessions.iter().map(|(pid, _)| pid.clone()).collect());
            }

            let mut out = Vec::with_capacity(n);
            for ((pid, _), rows_opt) in sessions.into_iter().zip(resolved_rows) {
                let rows = rows_opt.unwrap();
                let table = if rows.session.hands_played > 0 || !rows.node_stats.is_empty() {
                    Self::lookup_player_table_meta(conn, cache, &pid)?
                } else {
                    None
                };
                let recent_big_pots_lost = if rows.session.big_pots_lost > 0 {
                    Self::lookup_recent_big_pots_lost(conn, cache, &pid)?
                } else {
                    0.0
                };
                out.push((pid, PlayerModelData { rows, table, recent_big_pots_lost }));
            }
            Ok(out)
        })
    }

    // -- player snapshots ----------------------------------------------------

    /// Typed form of Python `get_player_snapshot`.
    pub fn player_snapshot(&self, player_id: &str) -> Result<PlayerSnapshot> {
        let pid = player_id.to_string();
        self.with_conn(|conn| {
            let sess_row: Option<SessionRow> = conn
                .prepare_cached(
                    "SELECT hands_played, showdowns, saw_flop, won_showdown, session_net_bb,
                            recent_net_bb_ewma, big_pots_lost, avg_decision_ms, last_updated
                     FROM player_sessions WHERE player_id = ?",
                )
                .db()?
                .query_row([&pid], |r| Ok(session_from_row(r, 0)))
                .optional()
                .db()?;

            let mut node_rows: Vec<(String, String, f64, f64)> = Vec::new();
            {
                let mut st = conn
                    .prepare_cached(
                        "SELECT node_key, action_group, count_total, count_ewma
                         FROM player_node_stats WHERE player_id = ?",
                    )
                    .db()?;
                let rows = st
                    .query_map([&pid], |r| {
                        Ok((col_str(r, 0), col_str(r, 1), col_f64(r, 2), col_f64(r, 3)))
                    })
                    .db()?;
                for r in rows {
                    node_rows.push(r.db()?);
                }
            }

            let mut sizing_rows: Vec<(String, SizingEvent)> = Vec::new();
            {
                let mut st = conn
                    .prepare_cached(
                        "SELECT sizing_bucket, total_bets, shown_count, censored_count, strength_sum
                         FROM player_sizing_events WHERE player_id = ?",
                    )
                    .db()?;
                let rows = st
                    .query_map([&pid], |r| {
                        Ok((
                            col_str(r, 0),
                            SizingEvent {
                                total_bets: col_i64(r, 1),
                                shown_count: col_i64(r, 2),
                                censored_count: col_i64(r, 3),
                                strength_sum: col_f64(r, 4),
                            },
                        ))
                    })
                    .db()?;
                for r in rows {
                    sizing_rows.push(r.db()?);
                }
            }

            let mut recent_showdowns: Vec<ShowdownRow> = Vec::new();
            {
                let mut st = conn
                    .prepare_cached(
                        "SELECT hand_id, hole_cards, strength_bucket,
                                final_bet_bucket, final_bet_frac, created_at
                         FROM player_showdowns WHERE player_id = ?
                         ORDER BY created_at DESC, id DESC LIMIT 50",
                    )
                    .db()?;
                let rows = st
                    .query_map([&pid], |r| {
                        Ok(ShowdownRow {
                            hand_id: col_str(r, 0),
                            hole_cards: col_str(r, 1),
                            strength_bucket: col_str(r, 2),
                            final_bet_bucket: col_str(r, 3),
                            final_bet_frac: col_f64(r, 4),
                            created_at: col_f64(r, 5),
                        })
                    })
                    .db()?;
                for r in rows {
                    recent_showdowns.push(r.db()?);
                }
            }

            let exists = sess_row.is_some() || !node_rows.is_empty() || !sizing_rows.is_empty();
            let session = sess_row.unwrap_or_default();

            let mut node_stats: Vec<(String, Vec<(String, NodeCount)>)> = Vec::new();
            for (nk, ag, total, ewma) in node_rows {
                let count = NodeCount { count_total: total, count_ewma: ewma };
                match node_stats.iter_mut().find(|(k, _)| *k == nk) {
                    Some((_, groups)) => match groups.iter_mut().find(|(a, _)| *a == ag) {
                        Some((_, c)) => *c = count,
                        None => groups.push((ag, count)),
                    },
                    None => node_stats.push((nk, vec![(ag, count)])),
                }
            }

            let mut sizing_events: Vec<(String, SizingEvent)> = SIZING_BUCKETS
                .iter()
                .map(|b| (b.to_string(), SizingEvent::default()))
                .collect();
            for (b, ev) in sizing_rows {
                match sizing_events.iter_mut().find(|(k, _)| *k == b) {
                    Some((_, e)) => *e = ev,
                    None => sizing_events.push((b, ev)),
                }
            }

            Ok(PlayerSnapshot {
                player_id: pid,
                exists,
                hands_played: session.hands_played,
                session,
                node_stats,
                sizing_events,
                recent_showdowns,
            })
        })
    }

    /// Python `get_player_snapshot` as the JSON dict.
    pub fn get_player_snapshot(&self, player_id: &str) -> Result<Value> {
        Ok(self.player_snapshot(player_id)?.to_value())
    }

    /// Python `list_players`: all tracked players ordered by sample size descending.
    pub fn list_players(&self) -> Result<Value> {
        self.with_conn(|conn| {
            let mut st = conn
                .prepare_cached(
                    "SELECT player_id, hands_played, showdowns, saw_flop, won_showdown,
                            session_net_bb, recent_net_bb_ewma, big_pots_lost,
                            avg_decision_ms, last_updated
                     FROM player_sessions
                     ORDER BY hands_played DESC, player_id ASC",
                )
                .db()?;
            let mut rows = st.query([]).db()?;
            let mut out = Vec::new();
            while let Some(r) = rows.next().db()? {
                let mut obj = Map::with_capacity(10);
                obj.insert("player_id".into(), Value::String(col_str(r, 0)));
                session_from_row(r, 1).insert_into(&mut obj);
                out.push(Value::Object(obj));
            }
            Ok(Value::Array(out))
        })
    }

    /// Python `get_pool_priors`: empirical population-level action distributions
    /// `{node_key: {action_group: probability}}`.
    pub fn get_pool_priors(&self) -> Result<Value> {
        let rows: Vec<(String, String, f64)> = self.with_conn(|conn| {
            let mut st = conn
                .prepare(
                    "SELECT node_key, action_group, SUM(count_total) AS total_cnt
                     FROM player_node_stats
                     GROUP BY node_key, action_group",
                )
                .db()?;
            let it = st
                .query_map([], |r| Ok((col_str(r, 0), col_str(r, 1), col_f64(r, 2))))
                .db()?;
            let mut v = Vec::new();
            for r in it {
                v.push(r.db()?);
            }
            Ok(v)
        })?;

        let mut grouped: Vec<(String, Vec<(String, f64)>)> = Vec::new();
        for (nk, ag, cnt) in rows {
            if cnt > 0.0 {
                match grouped.iter_mut().find(|(k, _)| *k == nk) {
                    Some((_, v)) => v.push((ag, cnt)),
                    None => grouped.push((nk, vec![(ag, cnt)])),
                }
            }
        }
        let mut priors = Map::new();
        for (nk, counts) in grouped {
            let total: f64 = counts.iter().map(|(_, c)| c).sum();
            if total > 0.0 {
                let mut m = Map::new();
                for (ag, c) in counts {
                    m.insert(ag, json_f64(c / total));
                }
                priors.insert(nk, Value::Object(m));
            }
        }
        Ok(Value::Object(priors))
    }

    // -- benchmarks ----------------------------------------------------------

    /// Python `record_benchmark_run(name, summary)`; returns the run id.
    pub fn record_benchmark_run(&self, name: &str, summary: &Value) -> Result<i64> {
        let now = unix_now();
        let hero_name = get_str(summary, "hero_name", "Hero");
        let villain_name = get_str(summary, "villain_name", "Villain");
        let hands = match summary.get("hands") {
            None | Some(Value::Null) => 0,
            Some(v) => py_i64(v)?,
        };
        let summary_json = py_json_dumps(summary, false);
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO benchmark_runs (
                    name, hero_name, villain_name, hands, summary_json, created_at
                 ) VALUES (?, ?, ?, ?, ?, ?)",
                params![name, hero_name, villain_name, hands, summary_json, now],
            )
            .db()?;
            Ok(conn.last_insert_rowid())
        })
    }

    /// Python `list_benchmark_runs(limit)`: newest first.
    pub fn list_benchmark_runs(&self, limit: i64) -> Result<Value> {
        self.with_conn(|conn| {
            let mut st = conn
                .prepare(
                    "SELECT id, name, hero_name, villain_name, hands, summary_json, created_at
                     FROM benchmark_runs
                     ORDER BY created_at DESC, id DESC
                     LIMIT ?",
                )
                .db()?;
            let rows = st
                .query_map([limit.max(0)], |r| {
                    let parsed: Value = serde_json::from_str(&col_str(r, 5))
                        .unwrap_or_else(|_| Value::Object(Map::new()));
                    Ok(json!({
                        "id": col_i64(r, 0),
                        "name": col_str(r, 1),
                        "hero_name": col_str(r, 2),
                        "villain_name": col_str(r, 3),
                        "hands": col_i64(r, 4),
                        "summary": parsed,
                        "created_at": json_f64(col_f64(r, 6)),
                    }))
                })
                .db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.db()?);
            }
            Ok(Value::Array(out))
        })
    }

    /// Python `get_recent_hands(limit)`: newest first.
    pub fn get_recent_hands(&self, limit: i64) -> Result<Value> {
        self.with_conn(|conn| {
            let mut st = conn
                .prepare(
                    "SELECT hand_id, table_id, deal_id, board, pot_bb, rake_bb,
                            final_street, went_to_showdown, hero_id, villain_id,
                            hero_net_bb, all_in_ev_bb, aivat_net_bb, created_at
                     FROM hands
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT ?",
                )
                .db()?;
            let rows = st
                .query_map([limit.max(0)], |r| {
                    let raw = col_opt_str(r, 3).filter(|s| !s.is_empty()).unwrap_or_else(|| "[]".into());
                    let board: Vec<Value> = match serde_json::from_str::<Value>(&raw) {
                        Ok(Value::Array(a)) => a.iter().map(|c| Value::String(py_str(c))).collect(),
                        Ok(_) => Vec::new(),
                        Err(_) => raw
                            .split_whitespace()
                            .map(|t| Value::String(t.to_string()))
                            .collect(),
                    };
                    Ok(json!({
                        "hand_id": col_str(r, 0),
                        "table_id": col_str(r, 1),
                        "deal_id": col_i64(r, 2),
                        "board": board,
                        "pot_bb": json_f64(col_f64(r, 4)),
                        "rake_bb": json_f64(col_f64(r, 5)),
                        "final_street": col_str(r, 6),
                        "went_to_showdown": col_i64(r, 7) != 0,
                        "hero_id": col_str(r, 8),
                        "villain_id": col_str(r, 9),
                        "hero_net_bb": json_f64(col_f64(r, 10)),
                        "all_in_ev_bb": json_f64(col_f64(r, 11)),
                        "aivat_net_bb": json_f64(col_f64(r, 12)),
                        "created_at": json_f64(col_f64(r, 13)),
                    }))
                })
                .db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.db()?);
            }
            Ok(Value::Array(out))
        })
    }

    // -- study journal --------------------------------------------------------

    pub fn hand_exists(&self, hand_id: &str) -> Result<bool> {
        self.with_conn(|conn| hand_id_exists(conn, hand_id))
    }

    /// Check existence of many `hand_id`s in a single mutex acquisition and cached statement.
    pub fn existing_hands_mask(&self, hand_ids: &[&str]) -> Result<Vec<bool>> {
        if hand_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.with_conn(|conn| {
            let mut st = conn.prepare_cached("SELECT 1 FROM hands WHERE hand_id = ?").db()?;
            let mut mask = Vec::with_capacity(hand_ids.len());
            for &id in hand_ids {
                mask.push(st.query_row([id], |_| Ok(())).optional().db()?.is_some());
            }
            Ok(mask)
        })
    }

    pub fn study_review_exists(&self, source: &str, source_ref: &str) -> Result<bool> {
        self.with_conn(|conn| {
            Ok(conn
                .prepare_cached("SELECT 1 FROM study_reviews WHERE source = ? AND source_ref = ?")
                .db()?
                .query_row([source, source_ref], |_| Ok(()))
                .optional()
                .db()?
                .is_some())
        })
    }

    /// Python `record_study_review(review_dict)`; returns the new id.
    /// Missing keys are stored as NULL; `*_json` values that are not strings are JSON-encoded.
    pub fn record_study_review(&self, review: &Value) -> Result<i64> {
        let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(STUDY_COLUMNS.len() + 1);
        values.push(rusqlite::types::Value::Real(unix_now()));
        for c in STUDY_COLUMNS {
            let v = review.get(c).unwrap_or(&Value::Null);
            values.push(to_sql_value(v, c.ends_with("_json")));
        }
        self.with_inner(|conn, cache| {
            conn.prepare_cached(INSERT_STUDY_REVIEW_SQL)
                .db()?
                .execute(params_from_iter(values.iter()))
                .db()?;
            cache.study_summary = None;
            Ok(conn.last_insert_rowid())
        })
    }

    pub fn delete_study_review(&self, review_id: i64) -> Result<bool> {
        self.with_inner(|conn, cache| {
            let n = conn
                .prepare_cached("DELETE FROM study_reviews WHERE id = ?")
                .db()?
                .execute([review_id])
                .db()?;
            if n > 0 {
                cache.study_reviews.remove(&review_id);
                cache.study_summary = None;
            }
            Ok(n > 0)
        })
    }

    fn parse_study_review_row(r: &rusqlite::Row<'_>) -> Result<(i64, Value)> {
        let mut item = Map::with_capacity(24);
        let id = col_i64(r, 0);
        for (i, &key) in STUDY_SCALAR_KEYS.iter().enumerate() {
            let val = match r.get_ref(i).db()? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(v) => Value::from(v),
                ValueRef::Real(v) => json_f64(v),
                ValueRef::Text(t) | ValueRef::Blob(t) => {
                    Value::String(String::from_utf8_lossy(t).into_owned())
                }
            };
            item.insert(key.to_string(), val);
        }
        for (col_idx, key) in [(21, "strategy"), (22, "advisor"), (23, "spot")] {
            let parsed = match r.get_ref(col_idx).db()? {
                ValueRef::Text(t) | ValueRef::Blob(t) if !t.is_empty() => {
                    serde_json::from_slice::<Value>(t).unwrap_or(Value::Null)
                }
                _ => Value::Null,
            };
            item.insert(key.to_string(), parsed);
        }
        Ok((id, Value::Object(item)))
    }

    /// Python `list_study_reviews(limit, source)`; the three `*_json` columns are replaced
    /// by parsed `strategy` / `advisor` / `spot` keys appended at the end of each row.
    pub fn list_study_reviews(&self, limit: i64, source: Option<&str>) -> Result<Value> {
        let limit = limit.max(0);
        if limit == 0 {
            return Ok(Value::Array(Vec::new()));
        }
        let source = source.filter(|s| !s.is_empty());
        self.with_inner(|conn, cache| {
            self.check_data_version(conn, cache)?;

            // Fast index-only scan for the ordered review ids.
            let mut ids: Vec<i64> = Vec::with_capacity((limit as usize).min(512));
            {
                let mut st = if source.is_some() {
                    conn.prepare_cached(
                        "SELECT id FROM study_reviews WHERE source = ? ORDER BY created_at DESC, id DESC LIMIT ?",
                    )
                    .db()?
                } else {
                    conn.prepare_cached(
                        "SELECT id FROM study_reviews ORDER BY created_at DESC, id DESC LIMIT ?",
                    )
                    .db()?
                };
                let mut rows = if let Some(s) = source {
                    st.query(params![s, limit]).db()?
                } else {
                    st.query(params![limit]).db()?
                };
                while let Some(r) = rows.next().db()? {
                    ids.push(col_i64(r, 0));
                }
            }
            if ids.is_empty() {
                return Ok(Value::Array(Vec::new()));
            }

            let missing_count = ids.iter().filter(|id| !cache.study_reviews.contains_key(id)).count();
            if missing_count == 0 {
                let out = ids.iter().map(|id| cache.study_reviews[id].clone()).collect();
                return Ok(Value::Array(out));
            }

            if missing_count <= 16 {
                let mut st = conn.prepare_cached(LIST_STUDY_REVIEWS_BY_ID_SQL).db()?;
                for &id in &ids {
                    if !cache.study_reviews.contains_key(&id) {
                        if let Some((rid, val)) = st
                            .query_row([id], |r| Ok(Self::parse_study_review_row(r)))
                            .optional()
                            .db()?
                            .transpose()?
                        {
                            if cache.study_reviews.len() >= MAX_CACHED_REVIEWS {
                                cache.study_reviews.clear();
                            }
                            cache.study_reviews.insert(rid, val);
                        }
                    }
                }
                let out = ids
                    .iter()
                    .filter_map(|id| cache.study_reviews.get(id).cloned())
                    .collect();
                return Ok(Value::Array(out));
            }

            // Cold bulk read: fetch all rows in one query and populate the row cache.
            let mut st = if source.is_some() {
                conn.prepare_cached(LIST_STUDY_REVIEWS_BY_SOURCE_SQL).db()?
            } else {
                conn.prepare_cached(LIST_STUDY_REVIEWS_ALL_SQL).db()?
            };
            let mut rows = if let Some(s) = source {
                st.query(params![s, limit]).db()?
            } else {
                st.query(params![limit]).db()?
            };
            if cache.study_reviews.len() + ids.len() > MAX_CACHED_REVIEWS {
                cache.study_reviews.clear();
            }
            let mut out = Vec::with_capacity(ids.len());
            while let Some(r) = rows.next().db()? {
                let (id, val) = Self::parse_study_review_row(r)?;
                if cache.study_reviews.len() < MAX_CACHED_REVIEWS {
                    cache.study_reviews.insert(id, val.clone());
                }
                out.push(val);
            }
            Ok(Value::Array(out))
        })
    }

    /// Python `study_summary()`.
    pub fn study_summary(&self) -> Result<Value> {
        self.with_inner(|conn, cache| {
            self.check_data_version(conn, cache)?;
            if let Some(cached) = &cache.study_summary {
                return Ok(cached.clone());
            }
            // Covered entirely by `idx_study_reviews_summary` (~30 bytes/row instead of scanning
            // multi-KB JSON blobs in the main table); aggregate all groupings in one Rust pass.
            let mut st = conn
                .prepare_cached(
                    "SELECT verdict, street, hero_action, hero_freq, ev_loss_bb
                     FROM study_reviews",
                )
                .db()?;
            #[derive(Default)]
            struct GroupAcc {
                n: i64,
                ok: i64,
                hero_freq_sum: f64,
                hero_freq_cnt: i64,
                ev_loss_sum: f64,
                ev_loss_cnt: i64,
            }
            fn col_opt_cow<'a>(r: &'a rusqlite::Row<'_>, i: usize) -> Option<Cow<'a, str>> {
                match r.get_ref(i) {
                    Ok(ValueRef::Null) | Err(_) => None,
                    Ok(ValueRef::Text(t)) | Ok(ValueRef::Blob(t)) => Some(String::from_utf8_lossy(t)),
                    Ok(ValueRef::Integer(v)) => Some(Cow::Owned(v.to_string())),
                    Ok(ValueRef::Real(v)) => Some(Cow::Owned(v.to_string())),
                }
            }
            fn get_group_mut<'a, T: Default>(
                groups: &'a mut Vec<(Option<String>, T)>,
                key: Option<&str>,
            ) -> &'a mut T {
                if let Some(pos) = groups.iter().position(|(k, _)| k.as_deref() == key) {
                    return &mut groups[pos].1;
                }
                groups.push((key.map(str::to_owned), T::default()));
                &mut groups.last_mut().unwrap().1
            }

            let mut total: i64 = 0;
            let mut verdicts: Vec<(Option<String>, i64)> = Vec::with_capacity(8);
            let mut streets: Vec<(Option<String>, GroupAcc)> = Vec::with_capacity(8);
            let mut actions: Vec<(Option<String>, GroupAcc)> = Vec::with_capacity(8);

            let mut rows = st.query([]).db()?;
            while let Some(r) = rows.next().db()? {
                total += 1;
                let verdict = col_opt_cow(r, 0);
                let ok = matches!(verdict.as_deref(), Some("principal" | "mixta")) as i64;
                let street = col_opt_cow(r, 1);
                let action = col_opt_cow(r, 2);
                let hero_freq = col_opt_f64(r, 3);
                let ev_loss = col_opt_f64(r, 4);

                *get_group_mut(&mut verdicts, verdict.as_deref()) += 1;

                let sa = get_group_mut(&mut streets, street.as_deref());
                sa.n += 1;
                sa.ok += ok;
                if let Some(hf) = hero_freq {
                    sa.hero_freq_sum += hf;
                    sa.hero_freq_cnt += 1;
                }
                if let Some(ev) = ev_loss {
                    sa.ev_loss_sum += ev;
                    sa.ev_loss_cnt += 1;
                }

                let aa = get_group_mut(&mut actions, action.as_deref());
                aa.n += 1;
                aa.ok += ok;
                if let Some(hf) = hero_freq {
                    aa.hero_freq_sum += hf;
                    aa.hero_freq_cnt += 1;
                }
            }

            verdicts.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            streets.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            actions.sort_unstable_by(|a, b| a.0.cmp(&b.0));

            let mut by_verdict = Map::with_capacity(verdicts.len());
            for (k, n) in verdicts {
                by_verdict.insert(k.unwrap_or_default(), Value::from(n));
            }
            let mut by_street = Vec::with_capacity(streets.len());
            for (k, acc) in streets {
                let mut m = Map::with_capacity(5);
                m.insert("street".into(), Value::String(k.unwrap_or_default()));
                m.insert("n".into(), Value::from(acc.n));
                m.insert(
                    "agree_pct".into(),
                    json_f64(py_round(100.0 * acc.ok as f64 / acc.n.max(1) as f64, 1)),
                );
                let avg_hf = if acc.hero_freq_cnt > 0 {
                    acc.hero_freq_sum / acc.hero_freq_cnt as f64
                } else {
                    0.0
                };
                m.insert("avg_hero_freq".into(), json_f64(py_round(avg_hf, 3)));
                m.insert(
                    "avg_ev_loss_bb".into(),
                    if acc.ev_loss_cnt > 0 {
                        json_f64(py_round(acc.ev_loss_sum / acc.ev_loss_cnt as f64, 3))
                    } else {
                        Value::Null
                    },
                );
                by_street.push(Value::Object(m));
            }
            let mut by_action = Vec::with_capacity(actions.len());
            for (k, acc) in actions {
                let mut m = Map::with_capacity(4);
                m.insert("hero_action".into(), Value::String(k.unwrap_or_default()));
                m.insert("n".into(), Value::from(acc.n));
                m.insert(
                    "agree_pct".into(),
                    json_f64(py_round(100.0 * acc.ok as f64 / acc.n.max(1) as f64, 1)),
                );
                let avg_hf = if acc.hero_freq_cnt > 0 {
                    acc.hero_freq_sum / acc.hero_freq_cnt as f64
                } else {
                    0.0
                };
                m.insert("avg_hero_freq".into(), json_f64(py_round(avg_hf, 3)));
                by_action.push(Value::Object(m));
            }

            let mut out = Map::with_capacity(4);
            out.insert("total".into(), Value::from(total));
            out.insert("by_verdict".into(), Value::Object(by_verdict));
            out.insert("by_street".into(), Value::Array(by_street));
            out.insert("by_action".into(), Value::Array(by_action));
            let val = Value::Object(out);
            cache.study_summary = Some(val.clone());
            Ok(val)
        })
    }
}

fn session_from_row(r: &rusqlite::Row<'_>, base: usize) -> SessionRow {
    SessionRow {
        hands_played: col_i64(r, base),
        showdowns: col_i64(r, base + 1),
        saw_flop: col_i64(r, base + 2),
        won_showdown: col_i64(r, base + 3),
        session_net_bb: col_f64(r, base + 4),
        recent_net_bb_ewma: col_f64(r, base + 5),
        big_pots_lost: col_i64(r, base + 6),
        avg_decision_ms: col_f64(r, base + 7),
        last_updated: col_f64(r, base + 8),
    }
}

/// JSON value -> SQLite value the way Python's sqlite3 binds the corresponding Python object.
fn to_sql_value(v: &Value, json_col: bool) -> rusqlite::types::Value {
    use rusqlite::types::Value as S;
    match v {
        Value::Null => S::Null,
        Value::String(s) => S::Text(s.clone()),
        _ if json_col => S::Text(py_json_dumps(v, false)),
        Value::Bool(b) => S::Integer(*b as i64),
        Value::Number(n) => match n.as_i64() {
            Some(i) => S::Integer(i),
            None => S::Real(n.as_f64().unwrap_or(0.0)),
        },
        other => S::Text(py_json_dumps(other, false)),
    }
}

impl Drop for PoketextDb {
    fn drop(&mut self) {
        self.close();
    }
}

impl HandStore for PoketextDb {
    fn upsert_table(&self, rec: &TableRecord) -> Result<()> {
        PoketextDb::upsert_table(self, rec)
    }

    fn record_hand(&self, rec: &HandRecord) -> Result<()> {
        PoketextDb::record_hand(self, rec)
    }
}

/// `TableRecord` with the Python `upsert_table` defaults (nlhe_hu, 0.5/1.0 blinds, no rake).
pub fn default_table_record(table_id: impl Into<String>) -> TableRecord {
    TableRecord {
        table_id: table_id.into(),
        game_type: "nlhe_hu".to_string(),
        small_blind: 0.5,
        big_blind: 1.0,
        ante: 0.0,
        rake_pct: 0.0,
        rake_cap_bb: 0.0,
        no_flop_no_drop: true,
    }
}
