//! Import exported hand histories by replaying each hand through the Custom Table engine
//! (Python `poketext.history.importer`).
//!
//! Replaying (instead of writing rows directly) reuses the exact persistence path of live tables.
//! The engine validates every action, so a hand that cannot be reproduced faithfully is reported
//! and skipped instead of polluting the database. Optionally each hero decision is compared with
//! the RTA (`review_hero_decisions`) and stored in the study journal.
//!
//! The client imports a file in chunks and sends the full text every time, so the parsed export is
//! kept between chunks. Without reviews, the hands of a chunk are written in one transaction.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use parking_lot::Mutex;
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use thiserror::Error;

use crate::history::parser::{parse_hand_histories, HHSeat, ParsedHand};
use crate::study::service::{short_id, StudyService, STUDY_SEED};
use crate::study::service_helpers::{
    evaluate_decision, review_record, value_as_f64_or, value_as_i64_or, value_to_string_lossy,
    value_truthy, StudyError,
};
use poketext_core::schema::{DecisionResponse, GameState};
use poketext_core::{Decider, HandRecord, HandStore, PoketextError, TableRecord};
use poketext_tables::CustomTableManager;

pub const MAX_CHUNK: usize = 50;

/// Python `HandReplayError(ValueError)`: a hand that cannot be reproduced (reported per hand).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct HandReplayError(pub String);

impl HandReplayError {
    fn new(m: impl Into<String>) -> Self {
        Self(m.into())
    }
}

/// Replay options (Python `opts` dict).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImportOptions {
    pub review_hero_decisions: bool,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            review_hero_decisions: false,
            rake_pct: 0.05,
            rake_cap_bb: 3.0,
        }
    }
}

/// Internal failure: a per-hand problem (reported) or a fatal one (database) that aborts the batch.
enum Fail {
    Hand(HandReplayError),
    Fatal(StudyError),
}

impl From<HandReplayError> for Fail {
    fn from(e: HandReplayError) -> Self {
        Fail::Hand(e)
    }
}

/// Python: manager `ValueError` -> "el simulador rechazó la mano"; DB/IO failures abort.
fn sim_fail(e: PoketextError) -> Fail {
    match e {
        PoketextError::Other(_) => Fail::Fatal(StudyError::from(e)),
        other => Fail::Hand(HandReplayError::new(format!(
            "el simulador rechazó la mano: {other}"
        ))),
    }
}

fn chars_prefix(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Dealt-in seats in clockwise order and the button index among them.
fn seat_layout(hand: &ParsedHand) -> Result<(Vec<HHSeat>, usize), HandReplayError> {
    let mut seats: Vec<HHSeat> = hand.seats.iter().filter(|s| !s.sitting_out).cloned().collect();
    seats.sort_by_key(|s| s.seat_no);
    if seats.len() < 2 {
        return Err(HandReplayError::new("menos de 2 jugadores repartidos"));
    }
    if seats.len() > 9 {
        return Err(HandReplayError::new("más de 9 jugadores"));
    }
    let names: Vec<&str> = seats.iter().map(|s| s.name.as_str()).collect();
    let n = seats.len();
    let unique_names: std::collections::HashSet<&str> = names.iter().copied().collect();
    if unique_names.len() != n {
        return Err(HandReplayError::new(
            "nombres de jugador duplicados en la mesa",
        ));
    }

    let sb_poster = hand.posts.iter().find(|p| p.kind == "sb").map(|p| p.player.as_str());
    let bb_poster = hand.posts.iter().find(|p| p.kind == "bb").map(|p| p.player.as_str());
    let pos = |who: Option<&str>| who.and_then(|w| names.iter().position(|nm| *nm == w));
    let mut btn_idx: Option<usize> = None;
    if let Some(sb_idx) = pos(sb_poster) {
        btn_idx = Some(if n == 2 { sb_idx } else { (sb_idx + n - 1) % n });
    } else if let Some(bb_idx) = pos(bb_poster) {
        btn_idx = Some(if n == 2 { (bb_idx + n - 1) % n } else { (bb_idx + n - 2) % n });
    }
    let btn_idx = match btn_idx {
        Some(b) => b,
        None => seats
            .iter()
            .position(|s| s.seat_no == hand.button_seat_no)
            .ok_or_else(|| HandReplayError::new("no se pudo ubicar el botón"))?,
    };
    let expected_sb = if n == 2 { btn_idx } else { (btn_idx + 1) % n };
    let expected_bb = if n == 2 { (btn_idx + 1) % n } else { (btn_idx + 2) % n };
    if let Some(sb) = sb_poster {
        if names[expected_sb] != sb {
            return Err(HandReplayError::new(
                "orden de ciegas no estándar (ciega pequeña muerta o botón muerto)",
            ));
        }
    }
    if let Some(bb) = bb_poster {
        if names[expected_bb] != bb {
            return Err(HandReplayError::new("orden de ciegas no estándar"));
        }
    }
    Ok((seats, btn_idx))
}

fn create_payload(
    hand: &ParsedHand,
    seats: &[HHSeat],
    btn_idx: usize,
    opts: &ImportOptions,
    sid: &str,
) -> Result<Value, HandReplayError> {
    if hand.posts.iter().any(|p| p.kind == "dead") {
        return Err(HandReplayError::new(
            "la mano tiene ciegas muertas, que el simulador no modela",
        ));
    }
    let bb = hand.big_blind;
    if !bb.is_finite() || bb <= 0.0 {
        return Err(HandReplayError::new("ciega grande inválida"));
    }
    let names: Vec<&str> = seats.iter().map(|s| s.name.as_str()).collect();
    let mut straddle = false;
    if hand.straddle > 0.0 {
        let st_poster = hand.posts.iter().find(|p| p.kind == "straddle").map(|p| p.player.as_str());
        let n = seats.len();
        let ok = n >= 4
            && (hand.straddle - 2.0 * bb).abs() < 1e-9
            && st_poster
                .and_then(|w| names.iter().position(|nm| *nm == w))
                .is_some_and(|i| i == (btn_idx + 3) % n);
        if ok {
            straddle = true;
        } else {
            return Err(HandReplayError::new(
                "straddle no estándar (el simulador solo modela 2 bb desde UTG)",
            ));
        }
    }

    let hero = hand.hero.as_deref().filter(|h| names.contains(h));
    let hero_idx = hero.and_then(|h| names.iter().position(|n| *n == h)).unwrap_or(0);
    let mut known = hand.shown_cards.clone();
    if let Some(h) = hero {
        if hand.hero_cards.len() == 2 {
            known.insert(h.to_string(), hand.hero_cards.clone());
        }
    }

    let mut seat_payloads = Vec::with_capacity(seats.len());
    for (i, s) in seats.iter().enumerate() {
        let stack_bb = s.stack / bb;
        if !stack_bb.is_finite() || stack_bb < 1.0 {
            return Err(HandReplayError::new(format!(
                "{} tiene menos de 1 bb ({stack_bb:.2})",
                s.name
            )));
        }
        let mut item = Map::new();
        item.insert("player_id".into(), json!(chars_prefix(&s.name, 32)));
        item.insert(
            "controller".into(),
            json!(if hero.is_some() && i == hero_idx { "human" } else { "manual" }),
        );
        item.insert("stack_bb".into(), json!(stack_bb));
        item.insert("is_hero".into(), json!(i == hero_idx));
        if let Some(cards) = known.get(&s.name) {
            if cards.len() == 2 {
                item.insert("hole_cards".into(), json!(cards));
            }
        }
        seat_payloads.push(Value::Object(item));
    }

    let mut payload = Map::with_capacity(17);
    payload.insert("session_id".into(), Value::String(sid.to_string()));
    payload.insert("name".into(), Value::String(chars_prefix(&format!("HH {}", hand.table_name), 64)));
    payload.insert("small_blind".into(), json!(hand.small_blind));
    payload.insert("big_blind".into(), json!(bb));
    payload.insert("ante".into(), json!(hand.ante));
    payload.insert("straddle".into(), Value::Bool(straddle));
    payload.insert("rake_pct".into(), json!(opts.rake_pct));
    payload.insert("rake_cap_bb".into(), json!(opts.rake_cap_bb));
    payload.insert("deck_mode".into(), Value::String("manual".into()));
    payload.insert("step_mode".into(), Value::Bool(false));
    payload.insert("dynamic_ecosystem".into(), Value::Bool(false));
    payload.insert("advisor_enabled".into(), Value::Bool(opts.review_hero_decisions && hero.is_some()));
    payload.insert("auto_top_up".into(), Value::Bool(false));
    payload.insert("button_seat".into(), Value::from(btn_idx));
    payload.insert("hero_seat".into(), Value::from(hero_idx));
    payload.insert("seats".into(), Value::Array(seat_payloads));
    payload.insert("external_hand_id".into(), Value::String(hand.hand_id.clone()));
    Ok(Value::Object(payload))
}

/// Deal the pending flop/turn/river from the history's board (Python `deal_pending`).
fn deal_pending(
    manager: &CustomTableManager,
    sid: &str,
    mut s: Value,
    board: &[String],
) -> Result<Value, Fail> {
    for _ in 0..4 {
        let target = match s.get("awaiting_cards").and_then(Value::as_str) {
            Some(t @ ("flop" | "turn" | "river")) => t.to_string(),
            _ => return Ok(s),
        };
        let have = s.get("board").and_then(Value::as_array).map_or(0, Vec::len);
        let need = if target == "flop" { 3 } else { 1 };
        if have + need > board.len() {
            return Err(HandReplayError::new(format!(
                "faltan cartas del {target} en el historial"
            ))
            .into());
        }
        let cards = &board[have..have + need];
        s = manager
            .set_cards(sid, &json!({"target": target, "cards": cards}))
            .map_err(sim_fail)?;
    }
    Ok(s)
}

fn is_true(v: Option<&Value>) -> bool {
    value_truthy(v, false)
}

#[allow(clippy::too_many_lines)]
fn replay_on_manager(
    manager: &CustomTableManager,
    review_svc: Option<&StudyService>,
    hand: &ParsedHand,
    opts: &ImportOptions,
    sid: &str,
    result: &mut Map<String, Value>,
) -> Result<(), Fail> {
    let (seats, btn_idx) = seat_layout(hand)?;
    let payload = create_payload(hand, &seats, btn_idx, opts, sid)?;
    let names: Vec<&str> = seats.iter().map(|s| s.name.as_str()).collect();
    let bb = hand.big_blind;
    let hero_seat = payload["hero_seat"].as_u64().unwrap_or(0) as usize;
    let hero_idx: Option<usize> =
        (payload["seats"][hero_seat]["controller"].as_str() == Some("human")).then_some(hero_seat);
    let board = &hand.board;
    let review = opts.review_hero_decisions;

    let _guard = review_svc.map(|s| s.lock.lock());
    let mut sess = manager.create_table(&payload).map_err(sim_fail)?;

    let mut decision_no = 0_u32;
    for a in &hand.actions {
        sess = deal_pending(manager, sid, sess, board)?;
        if is_true(sess.get("finished")) {
            return Err(HandReplayError::new(format!(
                "la mano terminó antes de la acción de {} ({})",
                a.player, a.action
            ))
            .into());
        }
        let Some(idx) = names.iter().position(|n| *n == a.player) else {
            return Err(HandReplayError::new(format!("jugador desconocido {}", a.player)).into());
        };
        let cur_street = sess.get("street").and_then(Value::as_str).unwrap_or("");
        if cur_street != a.street {
            return Err(HandReplayError::new(format!(
                "desfase de calle: el simulador está en {cur_street} y la acción es de {}",
                a.street
            ))
            .into());
        }
        let actor = sess.get("actor_seat").and_then(Value::as_i64);
        if review && hero_idx == Some(idx) && actor == Some(idx as i64) {
            if let Some(svc) = review_svc {
                decision_no += 1;
                let reference = format!("{}#{decision_no}", hand.hand_id);
                let db = svc.require_db().map_err(Fail::Fatal)?;
                if !db.study_review_exists("hand_history", &reference).map_err(|e| Fail::Fatal(e.into()))? {
                    let amount_bb = if a.amount_to != 0.0 { json!(a.amount_to / bb) } else { Value::Null };
                    let action = if a.all_in && (a.action == "bet" || a.action == "raise") {
                        "all_in"
                    } else {
                        a.action.as_str()
                    };
                    let hero_action = json!({"action": action, "amount_bb": amount_bb});
                    match evaluate_decision(&sess, &hero_action) {
                        Ok((spot, advisor, comparison)) => {
                            let record = review_record(
                                "hand_history",
                                &reference,
                                &spot,
                                &advisor,
                                &comparison,
                                &hero_action,
                                "",
                            );
                            db.record_study_review(&record).map_err(|e| Fail::Fatal(e.into()))?;
                            let n = result.get("reviews").and_then(Value::as_i64).unwrap_or(0);
                            result.insert("reviews".into(), json!(n + 1));
                        }
                        Err(exc) => {
                            push_warning(result, format!("decisión {decision_no}: {exc}"));
                        }
                    }
                }
            }
        }
        sess = match manager.apply_action(sid, &a.action, a.amount_to, None, Some(0.0), Some(idx as i64)) {
            Ok(s) => s,
            Err(PoketextError::Other(e)) => {
                return Err(Fail::Fatal(StudyError::from(PoketextError::Other(e))));
            }
            Err(e) => {
                return Err(HandReplayError::new(format!(
                    "acción rechazada ({} {}): {e}",
                    a.player, a.action
                ))
                .into());
            }
        };
    }

    for _ in 0..6 {
        if is_true(sess.get("finished")) {
            break;
        }
        sess = deal_pending(manager, sid, sess, board)?;
        if is_true(sess.get("finished")) {
            break;
        }
        let awaiting = sess.get("awaiting_cards").and_then(Value::as_str);
        let actor_none = sess.get("actor_seat").is_none_or(Value::is_null);
        if awaiting == Some("showdown") || (actor_none && awaiting.is_none()) {
            let mut seat_cards = Map::new();
            for (i, nm) in names.iter().enumerate() {
                let cards = hand
                    .shown_cards
                    .get(*nm)
                    .filter(|c| !c.is_empty())
                    .or_else(|| (hand.hero.as_deref() == Some(*nm)).then_some(&hand.hero_cards));
                if let Some(c) = cards {
                    if c.len() == 2 {
                        seat_cards.insert(i.to_string(), json!(c));
                    }
                }
            }
            let unknown = sess
                .get("seats")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|s| is_true(s.get("in_hand")))
                .any(|s| {
                    let key = value_as_i64_or(s.get("seat"), -1).to_string();
                    !seat_cards.contains_key(&key)
                });
            let mut body = Map::new();
            body.insert("seat_cards".into(), Value::Object(seat_cards));
            if unknown {
                let mut top: Option<(&String, f64)> = None;
                for (nm, amt) in &hand.collected {
                    if *amt > 0.0 && names.contains(&nm.as_str()) && top.is_none_or(|(_, best)| *amt > best) {
                        top = Some((nm, *amt));
                    }
                }
                if let Some((nm, _)) = top {
                    let widx = names.iter().position(|n| *n == nm.as_str()).unwrap_or(0);
                    body.insert("winner_seat".into(), json!(widx));
                    push_warning(
                        result,
                        "showdown con cartas no mostradas: se asignó el pozo al ganador del historial".into(),
                    );
                }
            }
            sess = manager
                .resolve_showdown(sid, &Value::Object(body))
                .map_err(sim_fail)?;
        } else if sess.get("actor_seat").is_some_and(|v| !v.is_null()) {
            return Err(HandReplayError::new(
                "el historial terminó pero el simulador espera otra acción",
            )
            .into());
        }
    }
    if !is_true(sess.get("finished")) {
        return Err(HandReplayError::new("la mano no se pudo cerrar").into());
    }
    result.insert("status".into(), json!("imported"));
    let hero_net = sess
        .get("seats")
        .and_then(Value::as_array)
        .and_then(|seats| seats.iter().find(|s| is_true(s.get("is_hero"))))
        .and_then(|s| s.get("net_bb_last_hand").cloned())
        .unwrap_or(Value::Null);
    result.insert("hero_net_bb".into(), hero_net);
    Ok(())
}

fn push_warning(result: &mut Map<String, Value>, msg: String) {
    if let Some(Value::Array(w)) = result.get_mut("warnings") {
        w.push(Value::String(msg));
    }
}

fn init_hand_result(hand: &ParsedHand) -> Map<String, Value> {
    let mut result = Map::with_capacity(6);
    result.insert("hand_id".into(), Value::String(hand.hand_id.clone()));
    result.insert("status".into(), Value::String("failed".into()));
    result.insert("reviews".into(), Value::from(0));
    result.insert("warnings".into(), json!(hand.warnings));
    result
}

fn duplicate_result(hand_id: &str) -> Value {
    let mut m = Map::with_capacity(4);
    m.insert("hand_id".into(), Value::String(hand_id.to_string()));
    m.insert("status".into(), Value::String("duplicate".into()));
    m.insert("reviews".into(), Value::from(0));
    m.insert("warnings".into(), Value::Array(Vec::new()));
    Value::Object(m)
}

/// Replay one parsed hand; returns the per-hand result dict. Per-hand problems are reported in
/// `status: "failed"` + `error`; `Err` only for fatal database failures.
pub fn replay_hand(svc: &StudyService, hand: &ParsedHand, opts: &ImportOptions) -> Result<Value, StudyError> {
    let sid = format!("hh_{}", short_id());
    let mut result = init_hand_result(hand);

    let outcome = replay_on_manager(&svc.manager, Some(svc), hand, opts, &sid, &mut result);
    svc.manager.remove_session(&sid);
    match outcome {
        Ok(()) => {}
        Err(Fail::Hand(e)) => {
            result.insert("error".into(), Value::String(e.to_string()));
        }
        Err(Fail::Fatal(e)) => return Err(e),
    }
    Ok(Value::Object(result))
}

/// Zero-cost decider for detached worker `CustomTableManager`s during bulk non-review imports.
/// All seats are `"human"`/`"manual"` with `advisor_enabled: false`, so `decide` is never called.
struct NoopDecider;

impl Decider for NoopDecider {
    fn decide(&self, _state: &GameState) -> poketext_core::Result<DecisionResponse> {
        Err(PoketextError::invalid(
            "NoopDecider should not be called during manual hand-history replay",
        ))
    }
}

/// Per-worker record collector (uncontended: owned by a single rayon thread).
#[derive(Default)]
struct LocalCapture(Mutex<(Vec<TableRecord>, Vec<HandRecord>)>);

impl HandStore for LocalCapture {
    fn upsert_table(&self, rec: &TableRecord) -> poketext_core::Result<()> {
        self.0.lock().0.push(rec.clone());
        Ok(())
    }

    fn record_hand(&self, rec: &HandRecord) -> poketext_core::Result<()> {
        self.0.lock().1.push(rec.clone());
        Ok(())
    }
}

fn new_replay_worker() -> (Arc<LocalCapture>, CustomTableManager) {
    let cap = Arc::new(LocalCapture::default());
    let mgr = CustomTableManager::new(
        Arc::new(NoopDecider),
        None,
        None,
        Some(cap.clone()),
        STUDY_SEED,
    );
    (cap, mgr)
}

struct DetachedReplay {
    result: Value,
    tables: Vec<TableRecord>,
    hands: Vec<HandRecord>,
}

fn replay_hand_detached(
    mgr: &CustomTableManager,
    cap: &LocalCapture,
    hand: &ParsedHand,
    opts: &ImportOptions,
) -> Result<DetachedReplay, StudyError> {
    let sid = format!("hh_{}", short_id());
    let mut result = init_hand_result(hand);
    let outcome = replay_on_manager(mgr, None, hand, opts, &sid, &mut result);
    mgr.remove_session(&sid);
    let (tables, hands) = std::mem::take(&mut *cap.0.lock());
    match outcome {
        Ok(()) => {}
        Err(Fail::Hand(e)) => {
            result.insert("error".into(), Value::String(e.to_string()));
        }
        Err(Fail::Fatal(e)) => return Err(e),
    }
    Ok(DetachedReplay { result: Value::Object(result), tables, hands })
}

/// Replay a chunk of hands in parallel across CPU cores (`review_hero_decisions == false`),
/// preserving exact deterministic hand order, duplicate semantics, error messages, and DB rows.
fn import_chunk_parallel(
    db: &poketext_storage::db::PoketextDb,
    chunk: &[ParsedHand],
    opts: &ImportOptions,
) -> Result<Vec<Value>, StudyError> {
    let ids: Vec<&str> = chunk.iter().map(|h| h.hand_id.as_str()).collect();
    let in_db = db.existing_hands_mask(&ids)?;

    let mut results: Vec<Option<Value>> = vec![None; chunk.len()];
    let mut per_slot: Vec<(Vec<TableRecord>, Vec<HandRecord>)> =
        (0..chunk.len()).map(|_| (Vec::new(), Vec::new())).collect();
    let mut seen_in_chunk: HashSet<&str> = HashSet::with_capacity(chunk.len());
    let mut first_pass: Vec<usize> = Vec::with_capacity(chunk.len());
    let mut intra_dups: Vec<usize> = Vec::new();

    for (i, hand) in chunk.iter().enumerate() {
        if in_db[i] {
            results[i] = Some(duplicate_result(&hand.hand_id));
        } else if seen_in_chunk.insert(hand.hand_id.as_str()) {
            first_pass.push(i);
        } else {
            intra_dups.push(i);
        }
    }

    let outcomes: Vec<Result<(usize, DetachedReplay), StudyError>> = if first_pass.len() >= 2 {
        first_pass
            .par_iter()
            .map_init(new_replay_worker, |(cap, mgr), &idx| {
                Ok((idx, replay_hand_detached(mgr, cap, &chunk[idx], opts)?))
            })
            .collect()
    } else if let Some(&idx) = first_pass.first() {
        let (cap, mgr) = new_replay_worker();
        vec![Ok((idx, replay_hand_detached(&mgr, &cap, &chunk[idx], opts)?))]
    } else {
        Vec::new()
    };

    let mut succeeded: HashSet<&str> = HashSet::with_capacity(first_pass.len());
    for outcome in outcomes {
        let (idx, rep) = outcome?;
        if rep.result.get("status").and_then(Value::as_str) == Some("imported") {
            succeeded.insert(chunk[idx].hand_id.as_str());
        }
        results[idx] = Some(rep.result);
        per_slot[idx] = (rep.tables, rep.hands);
    }

    // Handle any duplicate hand_id within the same chunk: skip if an earlier copy succeeded,
    // otherwise replay (matching sequential hand-by-hand semantics if an earlier copy failed).
    if !intra_dups.is_empty() {
        let mut fallback_worker: Option<(Arc<LocalCapture>, CustomTableManager)> = None;
        for idx in intra_dups {
            let hand = &chunk[idx];
            if succeeded.contains(hand.hand_id.as_str()) {
                results[idx] = Some(duplicate_result(&hand.hand_id));
            } else {
                let (cap, mgr) = fallback_worker.get_or_insert_with(new_replay_worker);
                let rep = replay_hand_detached(mgr, cap, hand, opts)?;
                if rep.result.get("status").and_then(Value::as_str) == Some("imported") {
                    succeeded.insert(hand.hand_id.as_str());
                }
                results[idx] = Some(rep.result);
                per_slot[idx] = (rep.tables, rep.hands);
            }
        }
    }

    let total_tables: usize = per_slot.iter().map(|(t, _)| t.len()).sum();
    let total_hands: usize = per_slot.iter().map(|(_, h)| h.len()).sum();
    if total_tables > 0 || total_hands > 0 {
        let mut all_tables = Vec::with_capacity(total_tables);
        let mut all_hands = Vec::with_capacity(total_hands);
        for (tables, hands) in per_slot {
            all_tables.extend(tables);
            all_hands.extend(hands);
        }
        if db.record_tables_and_hands(&all_tables, &all_hands).is_err() {
            for t in &all_tables {
                db.upsert_table(t)?;
            }
            for h in &all_hands {
                db.record_hand(h)?;
            }
        }
    }

    Ok(results.into_iter().map(Option::unwrap).collect())
}

/// A parsed export together with the text it came from.
pub(crate) struct ParsedExport {
    text: String,
    hands: Vec<ParsedHand>,
    errors: Vec<Value>,
    /// Distinct heroes and sites, sorted.
    heroes: Vec<String>,
    sites: Vec<String>,
}

impl ParsedExport {
    fn new(text: &str) -> Self {
        let (hands, errors) = parse_hand_histories(text);
        let distinct = |names: &mut dyn Iterator<Item = &String>| {
            let set: std::collections::BTreeSet<&String> = names.collect();
            set.into_iter().cloned().collect()
        };
        Self {
            heroes: distinct(&mut hands.iter().filter_map(|h| h.hero.as_ref()).filter(|h| !h.is_empty())),
            sites: distinct(&mut hands.iter().map(|h| &h.site)),
            text: text.to_string(),
            hands,
            errors,
        }
    }
}

/// The parsed form of `text`, reused while a client imports the same export chunk by chunk.
fn parsed_export(svc: &StudyService, text: &str) -> Arc<ParsedExport> {
    if let Some(hit) = svc.parsed_export.lock().as_ref().filter(|e| e.text == text) {
        return hit.clone();
    }
    let parsed = Arc::new(ParsedExport::new(text));
    *svc.parsed_export.lock() = Some(parsed.clone());
    parsed
}

/// Import one chunk of hands (`POST /v1/history/import`). The client loops with `next_offset`.
pub fn import_hand_histories(svc: &StudyService, payload: &Value) -> Result<Value, StudyError> {
    let db = svc.require_db()?;
    let text = match payload.get("text") {
        Some(Value::String(s)) => Cow::Borrowed(s.as_str()),
        Some(v) if value_truthy(Some(v), false) => Cow::Owned(value_to_string_lossy(v)),
        _ => Cow::Borrowed(""),
    };
    if text.trim().is_empty() {
        return Err(StudyError::new("El archivo está vacío."));
    }
    let offset = value_as_i64_or(payload.get("offset"), 0).max(0) as usize;
    let limit = value_as_i64_or(payload.get("limit"), 20).clamp(1, MAX_CHUNK as i64) as usize;
    let opts = ImportOptions {
        review_hero_decisions: is_true(payload.get("review_hero_decisions")),
        rake_pct: value_as_f64_or(payload.get("rake_pct"), 0.05).clamp(0.0, 0.25),
        rake_cap_bb: value_as_f64_or(payload.get("rake_cap_bb"), 3.0).max(0.0),
    };

    let export = parsed_export(svc, &text);
    let hands = &export.hands;
    let start = offset.min(hands.len());
    let end = (offset.saturating_add(limit)).min(hands.len());
    let chunk = &hands[start..end];

    // Reviews ask the RTA, which may look up opponents in the database: every hand has to be
    // there before the next one is reviewed, so only plain imports run in parallel and batch.
    let results = if !opts.review_hero_decisions && svc.parallel_import {
        import_chunk_parallel(db, chunk, &opts)?
    } else {
        let mut results: Vec<Value> = Vec::with_capacity(chunk.len());
        for hand in chunk {
            if db.hand_exists(&hand.hand_id)? {
                results.push(duplicate_result(&hand.hand_id));
                continue;
            }
            results.push(replay_hand(svc, hand, &opts)?);
        }
        results
    };

    let next_offset = offset.saturating_add(chunk.len());
    if next_offset >= hands.len() {
        // Last chunk: do not keep the export in memory.
        *svc.parsed_export.lock() = None;
    }
    let count = |status: &str| results.iter().filter(|r| r["status"] == status).count();
    let reviews_created: i64 = results.iter().map(|r| r["reviews"].as_i64().unwrap_or(0)).sum();

    let mut out = Map::with_capacity(11);
    out.insert("total_hands".into(), Value::from(hands.len()));
    out.insert("offset".into(), Value::from(offset));
    out.insert(
        "next_offset".into(),
        if next_offset < hands.len() { Value::from(next_offset) } else { Value::Null },
    );
    out.insert(
        "parse_errors".into(),
        if offset == 0 { Value::Array(export.errors.clone()) } else { Value::Array(Vec::new()) },
    );
    out.insert(
        "heroes".into(),
        Value::Array(export.heroes.iter().cloned().map(Value::String).collect()),
    );
    out.insert(
        "sites".into(),
        Value::Array(export.sites.iter().cloned().map(Value::String).collect()),
    );
    out.insert("imported".into(), Value::from(count("imported")));
    out.insert("duplicates".into(), Value::from(count("duplicate")));
    out.insert("failed".into(), Value::from(count("failed")));
    out.insert("reviews_created".into(), Value::from(reviews_created));
    out.insert("results".into(), Value::Array(results));
    Ok(Value::Object(out))
}
