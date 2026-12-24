//! Port of `src/poketext/storage/db.py` (`PokerDatabase`): persistent, thread-safe SQLite
//! storage for cash-game history, opponent stats, benchmark runs and the study journal.
//!
//! The schema is byte-for-byte the one Python creates, so an existing `data/poketext.db`
//! opens without migration. Every public method returns the same JSON shapes (key names,
//! key order, number kinds) as the Python dicts, as `serde_json::Value` (`preserve_order`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use poketext_core::schema::json_f64;
use poketext_core::{HandRecord, HandStore, PoketextError, Result, TableRecord};
use rusqlite::{params, params_from_iter, types::ValueRef, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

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

const SESSION_PNL_EWMA_DECAY: f64 = 0.90;
const DECISION_MS_EWMA_DECAY: f64 = 0.90;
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
fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}

/// Python truthiness of a JSON value.
fn truthy(v: &Value) -> bool {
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
fn get_f64(obj: &Value, key: &str, default: f64) -> Result<f64> {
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

fn required<'a>(obj: &'a Value, key: &str) -> Result<&'a Value> {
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

fn dump_str(s: &str, ascii: bool, out: &mut String) {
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

trait DbExt<T> {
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
fn col_i64(row: &rusqlite::Row<'_>, i: usize) -> i64 {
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

fn col_f64(row: &rusqlite::Row<'_>, i: usize) -> f64 {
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
    pub fn to_value(&self) -> Value {
        json!({
            "hands_played": self.hands_played,
            "showdowns": self.showdowns,
            "saw_flop": self.saw_flop,
            "won_showdown": self.won_showdown,
            "session_net_bb": json_f64(self.session_net_bb),
            "recent_net_bb_ewma": json_f64(self.recent_net_bb_ewma),
            "big_pots_lost": self.big_pots_lost,
            "avg_decision_ms": json_f64(self.avg_decision_ms),
            "last_updated": json_f64(self.last_updated),
        })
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

/// Lightweight modeler input snapshot (omits unused `player_showdowns` query).
#[derive(Debug, Clone)]
pub(crate) struct PlayerModelData {
    pub session: SessionRow,
    pub node_stats: Vec<(String, Vec<(String, NodeCount)>)>,
    pub sizing_events: Vec<(String, SizingEvent)>,
    /// Metadata of the player's most recent table (`None` when no `tables` row is known).
    pub table: Option<TableMeta>,
    pub recent_big_pots_lost: f64,
}

#[derive(Default)]
struct DbCache {
    /// `table_id -> tables row metadata` (`None` = no row) cached from `upsert_table` and lazy
    /// lookups (same single indexed query as before: zero extra hot-path queries).
    table_meta: HashMap<String, Option<TableMeta>>,
    /// `player_id -> most recent table_id` cached from `record_hand` and lazy lookups.
    player_last_table: HashMap<String, Option<String>>,
    /// `player_id -> exponentially decayed recent big pots lost`.
    recent_big_pots_lost: HashMap<String, f64>,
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
            conn.execute_batch("PRAGMA synchronous=NORMAL;").db()?;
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
        let now = unix_now();
        self.with_inner(|conn, cache| {
            conn.execute(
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
                params![
                    t.table_id,
                    t.game_type,
                    t.small_blind,
                    t.big_blind,
                    t.ante,
                    t.rake_pct,
                    t.rake_cap_bb,
                    t.no_flop_no_drop as i64,
                    now
                ],
            )
            .db()?;
            cache.table_meta.insert(
                t.table_id.clone(),
                Some(TableMeta {
                    game_type: Some(t.game_type.clone()),
                    rake_pct: t.rake_pct,
                    rake_cap_bb: t.rake_cap_bb,
                }),
            );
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
        let now = unix_now();
        let board_list: Vec<String> = rec.board.clone();
        let final_street_norm = rec.final_street.trim().to_lowercase();
        let showdown_list: &[Value] = rec.showdowns.as_deref().unwrap_or(&[]);
        let showdown_player_ids: HashSet<String> = showdown_list
            .iter()
            .filter_map(|sd| {
                let p = sd.get("player_id")?;
                truthy(p).then(|| py_str(p))
            })
            .collect();
        let decay = self.ewma_decay;
        let hero_id = rec.hero_id.as_str();
        let villain_id = rec.villain_id.as_str();
        let went_to_showdown = rec.went_to_showdown;

        self.with_inner(|conn, cache| {
            let existing = conn
                .prepare_cached("SELECT 1 FROM hands WHERE hand_id = ?")
                .db()?
                .query_row([&rec.hand_id], |_| Ok(()))
                .optional()
                .db()?;
            if existing.is_some() {
                return Ok(());
            }

            let tx = conn.transaction().db()?;

            let board_json = py_json_dumps(
                &Value::Array(board_list.iter().map(|c| Value::String(c.clone())).collect()),
                true,
            );
            tx.execute(
                "INSERT INTO hands (
                    hand_id, table_id, deal_id, board, pot_bb, rake_bb,
                    final_street, went_to_showdown, hero_id, villain_id,
                    hero_net_bb, all_in_ev_bb, aivat_net_bb, created_at
                )
                VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    rec.hand_id,
                    rec.table_id,
                    rec.deal_id,
                    board_json,
                    rec.pot_bb,
                    rec.rake_bb,
                    final_street_norm,
                    went_to_showdown as i64,
                    rec.hero_id,
                    rec.villain_id,
                    rec.hero_net_bb,
                    rec.all_in_ev_bb,
                    rec.aivat_net_bb,
                    now
                ],
            )
            .db()?;

            let mut participants: HashSet<String> = HashSet::new();
            if !hero_id.is_empty() {
                participants.insert(hero_id.to_string());
            }
            if !villain_id.is_empty() {
                participants.insert(villain_id.to_string());
            }

            let mut preflop_folders: HashSet<String> = HashSet::new();
            let mut all_folders: HashSet<String> = HashSet::new();
            let mut postflop_actors: HashSet<String> = HashSet::new();
            let mut decision_times: HashMap<String, Vec<f64>> = HashMap::new();
            let mut hand_bet_buckets_seen: HashSet<(String, String)> = HashSet::new();

            for act in &rec.actions {
                let pid = py_str(required(act, "player_id")?);
                let street = get_str(act, "street", "preflop").trim().to_lowercase();
                let node_key = py_str(required(act, "node_key")?);
                let raw_action = py_str(required(act, "action")?).trim().to_lowercase();
                let action_group = normalize_action_group(&raw_action, &node_key)?;
                let bet_frac_pot = get_f64(act, "bet_frac_pot", 0.0)?;
                let effective_spr = get_f64(act, "effective_spr", 0.0)?;
                let decision_time_ms = get_f64(act, "decision_time_ms", 0.0)?;
                let is_hero = act.get("is_hero").map(truthy).unwrap_or(false) as i64;
                let caused_fold = act.get("caused_fold").map(truthy).unwrap_or(false);

                participants.insert(pid.clone());
                if street != "preflop" {
                    postflop_actors.insert(pid.clone());
                }
                if action_group == "fold" {
                    all_folders.insert(pid.clone());
                    if street == "preflop" {
                        preflop_folders.insert(pid.clone());
                    }
                }
                if decision_time_ms > 0.0 {
                    decision_times.entry(pid.clone()).or_default().push(decision_time_ms);
                }

                tx.prepare_cached(
                    "INSERT INTO actions (
                        hand_id, player_id, street, node_key, action,
                        bet_frac_pot, effective_spr, decision_time_ms, is_hero
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .db()?
                .execute(params![
                    rec.hand_id,
                    pid,
                    street,
                    node_key,
                    raw_action,
                    bet_frac_pot,
                    effective_spr,
                    decision_time_ms,
                    is_hero
                ])
                .db()?;

                // EWMA update: decay all existing action groups at (player_id, node_key),
                // then add 1.0 to the observed action_group.
                tx.prepare_cached(
                    "UPDATE player_node_stats
                     SET count_ewma = count_ewma * ?
                     WHERE player_id = ? AND node_key = ?",
                )
                .db()?
                .execute(params![decay, pid, node_key])
                .db()?;
                tx.prepare_cached(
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

                // Track bet sizing events and showdown censoring.
                if (action_group == "bet" || action_group == "raise") && bet_frac_pot > 0.0 {
                    let bucket = sizing_bucket_for_frac(bet_frac_pot);
                    hand_bet_buckets_seen.insert((pid.clone(), bucket.to_string()));
                    let is_censored = (caused_fold
                        && (!went_to_showdown || !showdown_player_ids.contains(&pid)))
                        as i64;
                    tx.prepare_cached(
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
                    .execute(params![pid, bucket, is_censored])
                    .db()?;
                }
            }

            for sd in showdown_list {
                let pid = py_str(required(sd, "player_id")?);
                participants.insert(pid.clone());
                let hole_cards = get_str(sd, "hole_cards", "");
                let strength_bucket =
                    normalize_strength_bucket(&get_str(sd, "strength_bucket", "bluff_catcher"));
                let final_bet_frac = get_f64(sd, "final_bet_frac", 0.0)?;
                let final_bet_bucket: String = match sd.get("final_bet_bucket") {
                    Some(Value::String(b)) if SIZING_BUCKETS.contains(&b.as_str()) => b.clone(),
                    _ if final_bet_frac > 0.0 => sizing_bucket_for_frac(final_bet_frac).to_string(),
                    _ => String::new(),
                };

                tx.prepare_cached(
                    "INSERT INTO player_showdowns (
                        hand_id, player_id, hole_cards, strength_bucket,
                        final_bet_bucket, final_bet_frac, created_at
                    )
                    VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .db()?
                .execute(params![
                    rec.hand_id,
                    pid,
                    hole_cards,
                    strength_bucket,
                    final_bet_bucket,
                    final_bet_frac,
                    now
                ])
                .db()?;

                if SIZING_BUCKETS.contains(&final_bet_bucket.as_str()) {
                    let score = strength_score(strength_bucket).unwrap_or(0.4);
                    let key = (pid.clone(), final_bet_bucket.clone());
                    let add_total: i64 = if hand_bet_buckets_seen.contains(&key) { 0 } else { 1 };
                    hand_bet_buckets_seen.insert(key);
                    tx.prepare_cached(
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
                    .execute(params![pid, final_bet_bucket, add_total, score])
                    .db()?;
                }
            }

            // Determine saw_flop, showdown, and won_showdown sets for player_sessions.
            let saw_flop_set: HashSet<String> = match &rec.saw_flop_players {
                Some(list) => {
                    let s: HashSet<String> = list.iter().cloned().collect();
                    participants.extend(s.iter().cloned());
                    s
                }
                None => {
                    if matches!(final_street_norm.as_str(), "flop" | "turn" | "river")
                        || board_list.len() >= 3
                    {
                        let mut s: HashSet<String> =
                            participants.difference(&preflop_folders).cloned().collect();
                        s.extend(postflop_actors.iter().cloned());
                        s
                    } else {
                        HashSet::new()
                    }
                }
            };

            let mut showdown_set: HashSet<String> = showdown_player_ids.clone();
            if went_to_showdown {
                for pid in &participants {
                    if !all_folders.contains(pid) {
                        showdown_set.insert(pid.clone());
                    }
                }
            }

            let won_sd_set: HashSet<String> = match &rec.won_showdown_players {
                Some(list) => {
                    let s: HashSet<String> = list.iter().cloned().collect();
                    participants.extend(s.iter().cloned());
                    s
                }
                None => {
                    let mut s = HashSet::new();
                    if went_to_showdown {
                        if rec.hero_net_bb > 0.0 && !hero_id.is_empty() {
                            s.insert(hero_id.to_string());
                        } else if rec.hero_net_bb < 0.0 && !villain_id.is_empty() {
                            s.insert(villain_id.to_string());
                        }
                    }
                    s
                }
            };

            // Update player_sessions for each participating player.
            let mut cache_updates: Vec<(String, i64, i64)> = Vec::with_capacity(participants.len());
            for pid in &participants {
                let net_bb = if pid == hero_id {
                    rec.hero_net_bb
                } else if pid == villain_id {
                    -rec.hero_net_bb - rec.rake_bb
                } else {
                    0.0
                };

                let lost_big_pot: i64 =
                    (net_bb <= -25.0 || (rec.pot_bb >= 50.0 && net_bb <= -15.0)) as i64;
                let hand_avg_ms = match decision_times.get(pid) {
                    Some(t) if !t.is_empty() => t.iter().sum::<f64>() / t.len() as f64,
                    _ => 0.0,
                };

                let row = tx
                    .prepare_cached(
                        "SELECT hands_played, showdowns, saw_flop, won_showdown,
                                session_net_bb, recent_net_bb_ewma, big_pots_lost,
                                avg_decision_ms
                         FROM player_sessions
                         WHERE player_id = ?",
                    )
                    .db()?
                    .query_row([pid], |r| {
                        Ok((
                            col_i64(r, 0),
                            col_i64(r, 1),
                            col_i64(r, 2),
                            col_i64(r, 3),
                            col_f64(r, 4),
                            col_f64(r, 5),
                            col_i64(r, 6),
                            col_f64(r, 7),
                        ))
                    })
                    .optional()
                    .db()?;

                let in_sd = showdown_set.contains(pid) as i64;
                let in_sf = saw_flop_set.contains(pid) as i64;
                let in_won = won_sd_set.contains(pid) as i64;

                let (hands_played, sd_cnt, sf_cnt, wsd_cnt, sess_net, rec_ewma, big_lost, avg_ms) =
                    match row {
                        None => (1, in_sd, in_sf, in_won, net_bb, net_bb, lost_big_pot, hand_avg_ms),
                        Some((hp, sd, sf, wsd, sn, re, bl, old_ms)) => {
                            let avg_ms = if hand_avg_ms > 0.0 {
                                if old_ms <= 0.0 {
                                    hand_avg_ms
                                } else {
                                    DECISION_MS_EWMA_DECAY * old_ms
                                        + (1.0 - DECISION_MS_EWMA_DECAY) * hand_avg_ms
                                }
                            } else {
                                old_ms
                            };
                            (
                                hp + 1,
                                sd + in_sd,
                                sf + in_sf,
                                wsd + in_won,
                                sn + net_bb,
                                SESSION_PNL_EWMA_DECAY * re + net_bb,
                                bl + lost_big_pot,
                                avg_ms,
                            )
                        }
                    };

                tx.prepare_cached(
                    "INSERT INTO player_sessions (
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
                        last_updated = excluded.last_updated",
                )
                .db()?
                .execute(params![
                    pid, hands_played, sd_cnt, sf_cnt, wsd_cnt, sess_net, rec_ewma, big_lost,
                    avg_ms, now
                ])
                .db()?;
                cache_updates.push((pid.clone(), hands_played, lost_big_pot));
            }

            tx.commit().db()?;

            let table_id_opt = (!rec.table_id.is_empty()).then(|| rec.table_id.clone());
            for (pid, hands_played, lost_big_pot) in cache_updates {
                if table_id_opt.is_some() {
                    cache.player_last_table.insert(pid.clone(), table_id_opt.clone());
                }
                if let Some(v) = cache.recent_big_pots_lost.get_mut(&pid) {
                    *v = *v * RECENT_BIG_POT_DECAY + lost_big_pot as f64;
                } else if hands_played <= 1 {
                    cache.recent_big_pots_lost.insert(pid, lost_big_pot as f64);
                }
                // If hands_played > 1 and not yet cached (reopened DB), leave uncached so the
                // next read lazily backfills from the last RECENT_BIG_POT_LOOKBACK hands.
            }
            Ok(())
        })
    }

    // -- format & decaying tilt helpers --------------------------------------

    fn lookup_table_meta(
        conn: &mut Connection,
        cache: &mut DbCache,
        table_id: &str,
    ) -> Result<Option<TableMeta>> {
        if let Some(meta) = cache.table_meta.get(table_id) {
            return Ok(meta.clone());
        }
        let meta: Option<TableMeta> = conn
            .prepare_cached("SELECT game_type, rake_pct, rake_cap_bb FROM tables WHERE table_id = ?")
            .db()?
            .query_row([table_id], |r| {
                Ok(TableMeta {
                    game_type: col_opt_str(r, 0),
                    rake_pct: col_opt_f64(r, 1).unwrap_or(0.0),
                    rake_cap_bb: col_opt_f64(r, 2).unwrap_or(0.0),
                })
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
    ) -> Result<Option<TableMeta>> {
        let tid = if let Some(cached) = cache.player_last_table.get(player_id) {
            cached.clone()
        } else {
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
            found
        };
        match tid {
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
            Ok(Self::lookup_player_table_meta(conn, cache, player_id)?.and_then(|m| m.game_type))
        })
    }

    /// `(game_type, rake_pct, rake_cap_bb)` of the player's most recent table, if a `tables` row
    /// is recorded for it (`None` otherwise). Shares the in-memory cache used by the modeler.
    pub fn player_table_meta(&self, player_id: &str) -> Result<Option<TableMeta>> {
        self.with_inner(|conn, cache| Self::lookup_player_table_meta(conn, cache, player_id))
    }

    /// Exponentially decayed recent big-pot-loss score for `player_id` (`RECENT_BIG_POT_DECAY`).
    pub fn player_recent_big_pots_lost(&self, player_id: &str) -> Result<f64> {
        self.with_inner(|conn, cache| Self::lookup_recent_big_pots_lost(conn, cache, player_id))
    }

    /// Fast-path snapshot loader for `OpponentModeler` (skips unused `player_showdowns` and
    /// optionally skips `player_sizing_events` for `rnr_guidance`).
    pub(crate) fn player_model_data(
        &self,
        player_id: &str,
        include_sizing: bool,
    ) -> Result<PlayerModelData> {
        self.with_inner(|conn, cache| {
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

            let mut node_stats: Vec<(String, Vec<(String, NodeCount)>)> = Vec::with_capacity(9);
            {
                let mut st = conn
                    .prepare_cached(
                        "SELECT node_key, action_group, count_total, count_ewma
                         FROM player_node_stats WHERE player_id = ?",
                    )
                    .db()?;
                let rows = st
                    .query_map([player_id], |r| {
                        Ok((col_str(r, 0), col_str(r, 1), col_f64(r, 2), col_f64(r, 3)))
                    })
                    .db()?;
                for r in rows {
                    let (nk, ag, total, ewma) = r.db()?;
                    let count = NodeCount { count_total: total, count_ewma: ewma };
                    match node_stats.iter_mut().find(|(k, _)| *k == nk) {
                        Some((_, groups)) => match groups.iter_mut().find(|(a, _)| *a == ag) {
                            Some((_, c)) => *c = count,
                            None => groups.push((ag, count)),
                        },
                        None => node_stats.push((nk, vec![(ag, count)])),
                    }
                }
            }

            let sizing_events = if include_sizing {
                let mut se: Vec<(String, SizingEvent)> = SIZING_BUCKETS
                    .iter()
                    .map(|b| (b.to_string(), SizingEvent::default()))
                    .collect();
                let mut st = conn
                    .prepare_cached(
                        "SELECT sizing_bucket, total_bets, shown_count, censored_count, strength_sum
                         FROM player_sizing_events WHERE player_id = ?",
                    )
                    .db()?;
                let rows = st
                    .query_map([player_id], |r| {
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
                    let (b, ev) = r.db()?;
                    match se.iter_mut().find(|(k, _)| *k == b) {
                        Some((_, e)) => *e = ev,
                        None => se.push((b, ev)),
                    }
                }
                se
            } else {
                Vec::new()
            };

            let session = sess_row.unwrap_or_default();
            let table = if session.hands_played > 0 || !node_stats.is_empty() {
                Self::lookup_player_table_meta(conn, cache, player_id)?
            } else {
                None
            };
            let recent_big_pots_lost = if session.big_pots_lost > 0 {
                Self::lookup_recent_big_pots_lost(conn, cache, player_id)?
            } else {
                0.0
            };

            Ok(PlayerModelData {
                session,
                node_stats,
                sizing_events,
                table,
                recent_big_pots_lost,
            })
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
                .prepare(
                    "SELECT player_id, hands_played, showdowns, saw_flop, won_showdown,
                            session_net_bb, recent_net_bb_ewma, big_pots_lost,
                            avg_decision_ms, last_updated
                     FROM player_sessions
                     ORDER BY hands_played DESC, player_id ASC",
                )
                .db()?;
            let rows = st
                .query_map([], |r| {
                    let mut obj = Map::new();
                    obj.insert("player_id".into(), Value::String(col_str(r, 0)));
                    if let Value::Object(rest) = session_from_row(r, 1).to_value() {
                        obj.extend(rest);
                    }
                    Ok(Value::Object(obj))
                })
                .db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.db()?);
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
        self.with_conn(|conn| {
            Ok(conn
                .query_row("SELECT 1 FROM hands WHERE hand_id = ?", [hand_id], |_| Ok(()))
                .optional()
                .db()?
                .is_some())
        })
    }

    pub fn study_review_exists(&self, source: &str, source_ref: &str) -> Result<bool> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT 1 FROM study_reviews WHERE source = ? AND source_ref = ?",
                    [source, source_ref],
                    |_| Ok(()),
                )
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
        let sql = format!(
            "INSERT INTO study_reviews (created_at, {}) VALUES (?, {})",
            STUDY_COLUMNS.join(", "),
            STUDY_COLUMNS.iter().map(|_| "?").collect::<Vec<_>>().join(", ")
        );
        self.with_conn(|conn| {
            conn.execute(&sql, params_from_iter(values.iter())).db()?;
            Ok(conn.last_insert_rowid())
        })
    }

    pub fn delete_study_review(&self, review_id: i64) -> Result<bool> {
        self.with_conn(|conn| {
            let n = conn
                .execute("DELETE FROM study_reviews WHERE id = ?", [review_id])
                .db()?;
            Ok(n > 0)
        })
    }

    /// Python `list_study_reviews(limit, source)`; the three `*_json` columns are replaced
    /// by parsed `strategy` / `advisor` / `spot` keys appended at the end of each row.
    pub fn list_study_reviews(&self, limit: i64, source: Option<&str>) -> Result<Value> {
        let source = source.filter(|s| !s.is_empty());
        self.with_conn(|conn| {
            let mut sql = String::from("SELECT * FROM study_reviews");
            if source.is_some() {
                sql.push_str(" WHERE source = ?");
            }
            sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ?");
            let mut st = conn.prepare(&sql).db()?;
            let names: Vec<String> = st.column_names().iter().map(|s| s.to_string()).collect();
            let mut bind: Vec<rusqlite::types::Value> = Vec::new();
            if let Some(s) = source {
                bind.push(rusqlite::types::Value::Text(s.to_string()));
            }
            bind.push(rusqlite::types::Value::Integer(limit.max(0)));
            let rows = st
                .query_map(params_from_iter(bind.iter()), |r| {
                    let mut item = Map::new();
                    let mut json_cols: Vec<(String, Option<String>)> = Vec::new();
                    for (i, name) in names.iter().enumerate() {
                        let val = match r.get_ref(i)? {
                            ValueRef::Null => Value::Null,
                            ValueRef::Integer(v) => json!(v),
                            ValueRef::Real(v) => json_f64(v),
                            ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
                            ValueRef::Blob(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
                        };
                        if matches!(name.as_str(), "strategy_json" | "advisor_json" | "spot_json") {
                            let raw = match val {
                                Value::String(s) if !s.is_empty() => Some(s),
                                _ => None,
                            };
                            json_cols.push((name.clone(), raw));
                        } else {
                            item.insert(name.clone(), val);
                        }
                    }
                    for (name, raw) in json_cols {
                        let key = name.trim_end_matches("_json").to_string();
                        let parsed = raw
                            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                            .unwrap_or(Value::Null);
                        item.insert(key, parsed);
                    }
                    Ok(Value::Object(item))
                })
                .db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.db()?);
            }
            Ok(Value::Array(out))
        })
    }

    /// Python `study_summary()`.
    pub fn study_summary(&self) -> Result<Value> {
        self.with_conn(|conn| {
            let total: i64 = conn
                .query_row("SELECT COUNT(*) FROM study_reviews", [], |r| Ok(col_i64(r, 0)))
                .db()?;

            let mut by_verdict = Map::new();
            {
                let mut st = conn
                    .prepare("SELECT verdict, COUNT(*) AS n FROM study_reviews GROUP BY verdict")
                    .db()?;
                let rows = st
                    .query_map([], |r| Ok((col_str(r, 0), col_i64(r, 1))))
                    .db()?;
                for r in rows {
                    let (v, n) = r.db()?;
                    by_verdict.insert(v, json!(n));
                }
            }

            let mut by_street = Vec::new();
            {
                let mut st = conn
                    .prepare(
                        "SELECT street, COUNT(*) AS n, AVG(hero_freq) AS avg_freq,
                                SUM(CASE WHEN verdict IN ('principal', 'mixta') THEN 1 ELSE 0 END) AS ok,
                                AVG(ev_loss_bb) AS avg_ev_loss
                         FROM study_reviews GROUP BY street",
                    )
                    .db()?;
                let rows = st
                    .query_map([], |r| {
                        let n = col_i64(r, 1);
                        let ok = col_i64(r, 3);
                        Ok(json!({
                            "street": col_str(r, 0),
                            "n": n,
                            "agree_pct": json_f64(py_round(100.0 * ok as f64 / n.max(1) as f64, 1)),
                            "avg_hero_freq": json_f64(py_round(col_f64(r, 2), 3)),
                            "avg_ev_loss_bb": match col_opt_f64(r, 4) {
                                None => Value::Null,
                                Some(x) => json_f64(py_round(x, 3)),
                            },
                        }))
                    })
                    .db()?;
                for r in rows {
                    by_street.push(r.db()?);
                }
            }

            let mut by_action = Vec::new();
            {
                let mut st = conn
                    .prepare(
                        "SELECT hero_action, COUNT(*) AS n, AVG(hero_freq) AS avg_freq,
                                SUM(CASE WHEN verdict IN ('principal', 'mixta') THEN 1 ELSE 0 END) AS ok
                         FROM study_reviews GROUP BY hero_action",
                    )
                    .db()?;
                let rows = st
                    .query_map([], |r| {
                        let n = col_i64(r, 1);
                        let ok = col_i64(r, 3);
                        Ok(json!({
                            "hero_action": col_str(r, 0),
                            "n": n,
                            "agree_pct": json_f64(py_round(100.0 * ok as f64 / n.max(1) as f64, 1)),
                            "avg_hero_freq": json_f64(py_round(col_f64(r, 2), 3)),
                        }))
                    })
                    .db()?;
                for r in rows {
                    by_action.push(r.db()?);
                }
            }

            Ok(json!({
                "total": total,
                "by_verdict": Value::Object(by_verdict),
                "by_street": by_street,
                "by_action": by_action,
            }))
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
