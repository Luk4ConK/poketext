//! Manual consecutive-capture RTA session (`Captura → RTA` tab).
//!
//! Each session owns an isolated in-memory SQLite database, Bayesian `OpponentModeler`,
//! RNR-enabled `HybridDecisionRouter`, and private `StudyService`. The user starts a session
//! manually, uploads screenshots one by one (strictly manual, no folder watcher or timers),
//! and finishes the session to reset everything back to zero without touching the main DB.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use poketext_core::{Decider, HandRecord, OpponentModel, TableRecord};
use poketext_engine::router::HybridDecisionRouter;
use poketext_storage::{OpponentModeler, PoketextDb};
use poketext_study::study::service::StudyService;
use poketext_study::study::service_helpers::{spot_snapshot, street_is_postflop, StudyError};

fn val_f64(v: Option<&Value>, default: f64) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()).unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()).unwrap_or(default),
        _ => default,
    }
}

fn val_i64(v: Option<&Value>, default: i64) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|x| x as i64)).unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(default),
        _ => default,
    }
}
use serde_json::{json, Value};

static QS_SEQ: AtomicU64 = AtomicU64::new(1);

const CANONICAL_NODES: [&str; 9] = [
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

fn round4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

fn table_format_from_game_type(game_type: &str) -> &'static str {
    match game_type {
        "nlhe_hu" => "heads_up",
        "nlhe_9max" => "full_ring",
        _ => "6max",
    }
}

fn node_key_for_spot(street: &str, to_call_bb: f64) -> &'static str {
    let facing_bet = to_call_bb > 1e-6;
    match street {
        "preflop" => {
            if facing_bet {
                "preflop_vs_open"
            } else {
                "preflop_rfi"
            }
        }
        "flop" => {
            if facing_bet {
                "flop_vs_cbet"
            } else {
                "flop_cbet"
            }
        }
        "turn" => {
            if facing_bet {
                "turn_vs_bet"
            } else {
                "turn_barrel"
            }
        }
        _ => {
            if facing_bet {
                "river_vs_bet"
            } else {
                "river_bet"
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CaptureHistoryEntry {
    capture_index: usize,
    hand_number: usize,
    continued_same_hand: bool,
    street: String,
    hero_cards: Vec<String>,
    board: Vec<String>,
    pot_bb: f64,
    effective_stack_bb: f64,
    recommended_action: String,
    recommended_amount_bb: f64,
    engine_tier: String,
    villain_id: String,
}

impl CaptureHistoryEntry {
    fn to_value(&self) -> Value {
        json!({
            "capture_index": self.capture_index,
            "hand_number": self.hand_number,
            "continued_same_hand": self.continued_same_hand,
            "street": self.street,
            "hero_cards": self.hero_cards,
            "board": self.board,
            "pot_bb": round4(self.pot_bb),
            "effective_stack_bb": round4(self.effective_stack_bb),
            "recommended_action": self.recommended_action,
            "recommended_amount_bb": round4(self.recommended_amount_bb),
            "engine_tier": self.engine_tier,
            "villain_id": self.villain_id,
        })
    }
}

#[derive(Debug, Clone)]
struct RecordedHand {
    hand_id: String,
    deal_id: i64,
    hero_cards: Vec<String>,
    board: Vec<String>,
    street_rank: u8,
    final_street: String,
    pot_bb: f64,
    hero_id: String,
    villain_id: String,
    seen_streets: BTreeSet<String>,
    actions: Vec<Value>,
    saw_flop_players: BTreeSet<String>,
}

struct ActiveQuickSession {
    session_id: String,
    name: String,
    table_id: String,
    game_type: String,
    small_blind: f64,
    big_blind: f64,
    rake_pct: f64,
    rake_cap_bb: f64,
    captures_count: usize,
    hands: Vec<RecordedHand>,
    history: Vec<CaptureHistoryEntry>,
    db: Arc<PoketextDb>,
    model: Arc<OpponentModeler>,
    study: StudyService,
}

impl ActiveQuickSession {
    fn new(name: String, rake_pct: f64, rake_cap_bb: f64) -> Result<Self, StudyError> {
        let seq = QS_SEQ.fetch_add(1, Ordering::Relaxed);
        let session_id = format!("qs_{seq}");
        let table_id = format!("quick_session_{seq}");
        let (db, model, study) = Self::build_runtime()?;
        let sess = Self {
            session_id,
            name,
            table_id,
            game_type: "nlhe_6max".to_string(),
            small_blind: 0.5,
            big_blind: 1.0,
            rake_pct: rake_pct.clamp(0.0, 0.25),
            rake_cap_bb: rake_cap_bb.max(0.0),
            captures_count: 0,
            hands: Vec::new(),
            history: Vec::new(),
            db,
            model,
            study,
        };
        sess.db.upsert_table(&sess.table_record())?;
        Ok(sess)
    }

    fn build_runtime() -> Result<(Arc<PoketextDb>, Arc<OpponentModeler>, StudyService), StudyError> {
        let db = Arc::new(
            PoketextDb::open_memory()
                .map_err(|e| StudyError::with_status(format!("No se pudo iniciar DB de sesión: {e}"), 500))?,
        );
        let model = Arc::new(OpponentModeler::new(db.clone()));
        let dyn_model: Arc<dyn OpponentModel> = model.clone();
        let mut router = HybridDecisionRouter::new();
        router.opponent_modeler = Some(dyn_model.clone());
        router.enable_rnr = true;
        router.enable_depth_limited_postflop = true;
        let router_arc: Arc<dyn Decider> = Arc::new(router);
        // Use the RNR-enabled router as the session advisor too so consecutive captures
        // leverage the opponent profiles accumulated during this manual session.
        let study = StudyService::with_decider(
            router_arc.clone(),
            Some(router_arc),
            Some(dyn_model),
            Some(db.clone()),
        );
        Ok((db, model, study))
    }

    fn table_record(&self) -> TableRecord {
        TableRecord {
            table_id: self.table_id.clone(),
            game_type: self.game_type.clone(),
            small_blind: self.small_blind,
            big_blind: self.big_blind,
            ante: 0.0,
            rake_pct: self.rake_pct,
            rake_cap_bb: self.rake_cap_bb,
            no_flop_no_drop: true,
        }
    }

    fn to_hand_record(&self, h: &RecordedHand) -> HandRecord {
        let saw_flop: Vec<String> = h.saw_flop_players.iter().cloned().collect();
        HandRecord {
            hand_id: h.hand_id.clone(),
            table_id: self.table_id.clone(),
            deal_id: h.deal_id,
            board: h.board.clone(),
            pot_bb: h.pot_bb,
            rake_bb: 0.0,
            final_street: h.final_street.clone(),
            went_to_showdown: false,
            hero_id: h.hero_id.clone(),
            villain_id: h.villain_id.clone(),
            hero_net_bb: 0.0,
            all_in_ev_bb: 0.0,
            aivat_net_bb: 0.0,
            actions: h.actions.clone(),
            showdowns: None,
            saw_flop_players: (!saw_flop.is_empty()).then_some(saw_flop),
            won_showdown_players: None,
        }
    }

    /// Rebuild the tiny in-memory SQLite DB when an existing hand receives a later street
    /// (e.g. preflop -> flop of the same hand), keeping `hands_played` exact without duplicates.
    fn rebuild_db_from_hands(&mut self) -> Result<(), StudyError> {
        let (db, model, study) = Self::build_runtime()?;
        db.upsert_table(&self.table_record())?;
        for h in &self.hands {
            db.record_hand(&self.to_hand_record(h))?;
        }
        self.db = db;
        self.model = model;
        self.study = study;
        Ok(())
    }

    fn max_rnr_p(&self, pid: &str) -> f64 {
        let mut best = 0.0_f64;
        for nk in CANONICAL_NODES {
            if let Ok(g) = self.model.rnr_guidance(pid, nk, None) {
                if g.rnr_p.is_finite() && g.rnr_p > best {
                    best = g.rnr_p;
                }
            }
        }
        round4(best)
    }

    fn players_summary(&self) -> Value {
        let players = self.db.list_players().unwrap_or_else(|_| json!([]));
        let enriched = players
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                let pid = row.get("player_id").and_then(Value::as_str).unwrap_or("");
                let prof = self.model.get_profile(pid);
                json!({
                    "player_id": pid,
                    "hands_played": prof.get("hands_played").cloned().unwrap_or(json!(0)),
                    "dominant_archetype": prof.get("dominant_archetype").cloned().unwrap_or(Value::Null),
                    "hud_stats": prof.get("hud_stats").cloned().unwrap_or(json!({})),
                    "drift_alert": prof.get("drift_alert").cloned().unwrap_or(Value::Null),
                    "table_format": prof.get("table_format").cloned().unwrap_or(json!("6max")),
                    "rnr_p": self.max_rnr_p(pid),
                })
            })
            .collect::<Vec<_>>();
        Value::Array(enriched)
    }

    fn table_summary(&self) -> Value {
        json!({
            "table_id": self.table_id,
            "game_type": self.game_type,
            "table_format": table_format_from_game_type(&self.game_type),
            "small_blind": self.small_blind,
            "big_blind": self.big_blind,
            "rake_pct": self.rake_pct,
            "rake_cap_bb": self.rake_cap_bb,
            "no_flop_no_drop": true,
        })
    }

    fn recent_history_values(&self) -> Vec<Value> {
        self.history
            .iter()
            .rev()
            .take(10)
            .map(CaptureHistoryEntry::to_value)
            .collect()
    }

    fn status_value(&self) -> Value {
        json!({
            "active": true,
            "session_id": self.session_id,
            "name": self.name,
            "game_type": self.game_type,
            "table_format": table_format_from_game_type(&self.game_type),
            "rake_pct": self.rake_pct,
            "rake_cap_bb": self.rake_cap_bb,
            "table": self.table_summary(),
            "captures_count": self.captures_count,
            "hands_count": self.hands.len(),
            "players": self.players_summary(),
            "history": self.recent_history_values(),
        })
    }
}

pub struct QuickSessionManager {
    active: std::sync::Mutex<Option<ActiveQuickSession>>,
}

impl Default for QuickSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickSessionManager {
    pub fn new() -> Self {
        Self {
            active: std::sync::Mutex::new(None),
        }
    }

    pub fn start(&self, body: &Value) -> Result<Value, StudyError> {
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Sesión manual")
            .chars()
            .take(80)
            .collect::<String>();
        let rake_pct = val_f64(body.get("rake_pct"), 0.0);
        let rake_cap_bb = val_f64(body.get("rake_cap_bb"), 0.0);
        let sess = ActiveQuickSession::new(name, rake_pct, rake_cap_bb)?;
        let out = sess.status_value();
        if let Ok(mut guard) = self.active.lock() {
            *guard = Some(sess);
        }
        Ok(out)
    }

    pub fn status(&self) -> Value {
        let guard = self.active.lock().ok();
        match guard.as_deref().and_then(|o| o.as_ref()) {
            Some(sess) => sess.status_value(),
            None => json!({
                "active": false,
                "session_id": Value::Null,
                "name": Value::Null,
                "rake_pct": 0.0,
                "rake_cap_bb": 0.0,
                "table": Value::Null,
                "captures_count": 0,
                "hands_count": 0,
                "players": [],
                "history": [],
            }),
        }
    }

    pub fn end(&self) -> Value {
        let prev = self.active.lock().ok().and_then(|mut g| g.take());
        json!({
            "active": false,
            "ended_session_id": prev.as_ref().map(|s| s.session_id.clone()),
            "captures_count": prev.as_ref().map(|s| s.captures_count).unwrap_or(0),
            "hands_count": prev.as_ref().map(|s| s.hands.len()).unwrap_or(0),
            "history": [],
        })
    }

    pub fn analyze_draft(&self, body: &Value) -> Result<Value, StudyError> {
        let draft = body
            .get("draft")
            .filter(|v| v.is_object())
            .ok_or_else(|| StudyError::new("Falta 'draft'."))?;
        let req_sid = body.get("session_id").and_then(Value::as_str);

        let mut guard = self
            .active
            .lock()
            .map_err(|_| StudyError::with_status("Error interno de bloqueo de sesión.", 500))?;
        let sess = guard.as_mut().ok_or_else(|| {
            StudyError::new("No hay una sesión activa. Tocá 'Iniciar sesión' primero.")
        })?;
        if let Some(sid) = req_sid.filter(|s| !s.is_empty()) {
            if sid != sess.session_id {
                return Err(StudyError::new(
                    "La sesión indicada ya no está activa. Iniciá una nueva sesión.",
                ));
            }
        }

        // Sync table metadata from the draft so TableFormat (HU / 6-max / 9-max) & rake match,
        // while preserving the session's configured rake whenever the draft omits explicit rake.
        let empty = Vec::new();
        let seats_in = draft.get("seats").and_then(Value::as_array).unwrap_or(&empty);
        let n_seats = seats_in.len();
        sess.game_type = if n_seats <= 2 {
            "nlhe_hu"
        } else if n_seats <= 6 {
            "nlhe_6max"
        } else {
            "nlhe_9max"
        }
        .to_string();
        let bb = val_f64(draft.get("big_blind"), 1.0).max(1e-6);
        let sb = val_f64(draft.get("small_blind"), 0.5 * bb).max(0.0);
        sess.big_blind = bb;
        sess.small_blind = sb;
        let mut draft_for_replay = draft.clone();
        if let Some(obj) = draft_for_replay.as_object_mut() {
            if let Some(r) = obj
                .get("rake_pct")
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite() && *x >= 0.0)
            {
                sess.rake_pct = r.min(0.25);
            } else {
                obj.insert("rake_pct".into(), json!(sess.rake_pct));
            }
            if let Some(c) = obj
                .get("rake_cap_bb")
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite() && *x >= 0.0)
            {
                sess.rake_cap_bb = c;
            } else {
                obj.insert("rake_cap_bb".into(), json!(sess.rake_cap_bb));
            }
        }
        sess.db.upsert_table(&sess.table_record())?;

        // Replay the street through the session's private StudyService (which uses the
        // session's RNR-enabled HybridDecisionRouter backed by accumulated session profiles).
        let (replayed_sess, replayed_actions) = {
            let _lock = sess.study.lock.lock();
            let (s, acts) = sess.study.replay_to_decision(&draft_for_replay)?;
            if let Some(sid) = s.get("session_id").and_then(Value::as_str) {
                sess.study.manager.remove_session(sid);
            }
            (s, acts)
        };

        let spot = spot_snapshot(&replayed_sess)?;
        let advisor = replayed_sess
            .get("advisor")
            .filter(|v| v.is_object())
            .cloned()
            .ok_or_else(|| StudyError::new("El RTA no devolvió una recomendación para este spot."))?;

        let mut warnings: Vec<Value> = Vec::new();
        let hero_i = val_i64(draft.get("hero_seat"), 0);
        if !seats_in.is_empty() && hero_i >= 0 && (hero_i as usize) < seats_in.len() {
            let bets: Vec<f64> = seats_in
                .iter()
                .map(|x| val_f64(x.get("street_bet_bb"), 0.0))
                .collect();
            let hi = hero_i as usize;
            let behind = val_f64(seats_in[hi].get("stack_bb"), 0.0) - bets[hi];
            let max_bet = bets.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let expected_call = (max_bet - bets[hi]).min(behind).max(0.0);
            let to_call = val_f64(spot.get("to_call_bb"), 0.0);
            if (street_is_postflop(draft) || max_bet > 0.0) && (expected_call - to_call).abs() > 0.05 {
                warnings.push(Value::String(format!(
                    "El monto a pagar reconstruido ({to_call:.2} bb) difiere de las apuestas cargadas \
                     ({expected_call:.2} bb): el simulador ajustó algún monto al mínimo legal."
                )));
            }
        }

        // Convert the visible street actions into canonical DB action dicts and merge into the
        // session hand history (same hand on a later street vs. a brand-new consecutive hand).
        let street = spot
            .get("street")
            .and_then(Value::as_str)
            .unwrap_or("preflop")
            .to_lowercase();
        let s_rank = street_rank(&street);
        let hero_cards = string_vec(spot.get("hero_cards"));
        let board = string_vec(spot.get("board"));
        let pot_bb = val_f64(spot.get("pot_bb"), 0.0);
        let to_call_bb = val_f64(spot.get("to_call_bb"), 0.0);
        let effective_stack_bb = val_f64(spot.get("effective_stack_bb"), 0.0);

        let (hero_id, villain_id, street_actions, flop_players) =
            extract_observed_actions(&replayed_sess, &street, bb);

        let continued_same_hand = sess.hands.last().is_some_and(|prev| {
            if hero_cards.is_empty() || prev.hero_cards != hero_cards {
                return false;
            }
            let same_prefix = board.len() >= prev.board.len() && board.starts_with(&prev.board);
            let next_street = s_rank > prev.street_rank && same_prefix;
            let same_street_reraise =
                s_rank == prev.street_rank && board == prev.board && pot_bb > prev.pot_bb + 0.05;
            next_street || same_street_reraise
        });

        if continued_same_hand {
            if let Some(last) = sess.hands.last_mut() {
                last.board = board.clone();
                last.street_rank = s_rank;
                last.final_street = street.clone();
                last.pot_bb = pot_bb.max(last.pot_bb);
                if last.seen_streets.contains(&street) {
                    // Same street revisited (e.g. Hero opened and now faces a 3-bet / check-raise):
                    // replace the earlier partial action snapshot for this street with the fuller one.
                    last.actions.retain(|a| {
                        a.get("street")
                            .and_then(Value::as_str)
                            .map(|s| s.to_lowercase())
                            .as_deref()
                            != Some(street.as_str())
                    });
                } else {
                    last.seen_streets.insert(street.clone());
                }
                last.actions.extend(street_actions);
                for p in flop_players {
                    last.saw_flop_players.insert(p);
                }
            }
            sess.rebuild_db_from_hands()?;
        } else {
            let deal_id = (sess.hands.len() as i64) + 1;
            let hand_id = format!("{}_h{deal_id}", sess.session_id);
            let mut seen_streets = BTreeSet::new();
            seen_streets.insert(street.clone());
            let mut saw_flop_players = BTreeSet::new();
            for p in flop_players {
                saw_flop_players.insert(p);
            }
            let rec = RecordedHand {
                hand_id,
                deal_id,
                hero_cards: hero_cards.clone(),
                board: board.clone(),
                street_rank: s_rank,
                final_street: street.clone(),
                pot_bb,
                hero_id,
                villain_id: villain_id.clone(),
                seen_streets,
                actions: street_actions,
                saw_flop_players,
            };
            let db_rec = sess.to_hand_record(&rec);
            sess.db.record_hand(&db_rec)?;
            sess.hands.push(rec);
        }

        sess.captures_count += 1;

        let active_villain_id = advisor
            .get("metadata")
            .and_then(|m| m.get("villain_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| villain_id.clone());

        let node_key = node_key_for_spot(&street, to_call_bb);
        let villain_prof = sess.model.get_profile(&active_villain_id);
        let guidance = sess.model.rnr_guidance(&active_villain_id, node_key, None).ok();
        let meta = advisor.get("metadata");
        let rnr_active = meta
            .and_then(|m| m.get("rnr_active"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let rnr_p = meta
            .and_then(|m| m.get("rnr_p"))
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite())
            .or_else(|| guidance.as_ref().map(|g| g.rnr_p))
            .unwrap_or(0.0);
        let rnr_reason = meta
            .and_then(|m| m.get("rnr_reason"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| guidance.as_ref().map(|g| g.reason.clone()))
            .unwrap_or_default();

        let active_villain = json!({
            "player_id": active_villain_id,
            "hands_played": villain_prof.get("hands_played").cloned().unwrap_or(json!(0)),
            "dominant_archetype": villain_prof.get("dominant_archetype").cloned().unwrap_or(Value::Null),
            "hud_stats": villain_prof.get("hud_stats").cloned().unwrap_or(json!({})),
            "drift_alert": villain_prof.get("drift_alert").cloned().unwrap_or(Value::Null),
            "table_format": villain_prof
                .get("table_format")
                .cloned()
                .unwrap_or_else(|| json!(table_format_from_game_type(&sess.game_type))),
            "rnr_active": rnr_active,
            "rnr_p": round4(rnr_p),
            "rnr_reason": rnr_reason,
            "node_key": node_key,
        });

        let rec_action = advisor
            .get("recommended_action")
            .and_then(Value::as_str)
            .unwrap_or("check")
            .to_string();
        let rec_amount_bb = val_f64(advisor.get("amount"), 0.0);
        let engine_tier = advisor
            .get("engine_tier")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let history_entry = CaptureHistoryEntry {
            capture_index: sess.captures_count,
            hand_number: sess.hands.len(),
            continued_same_hand,
            street,
            hero_cards,
            board,
            pot_bb,
            effective_stack_bb,
            recommended_action: rec_action,
            recommended_amount_bb: rec_amount_bb,
            engine_tier,
            villain_id: active_villain_id,
        };
        let history_entry_val = history_entry.to_value();
        sess.history.push(history_entry);
        if sess.history.len() > 20 {
            let excess = sess.history.len() - 20;
            sess.history.drain(0..excess);
        }

        Ok(json!({
            "advisor": advisor,
            "spot": spot,
            "active_villain": active_villain,
            "history_entry": history_entry_val,
            "replayed_actions": replayed_actions,
            "warnings": warnings,
            "continued_same_hand": continued_same_hand,
            "session": sess.status_value(),
        }))
    }
}

fn street_rank(street: &str) -> u8 {
    match street {
        "preflop" => 0,
        "flop" => 1,
        "turn" => 2,
        "river" => 3,
        _ => 0,
    }
}

fn string_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Build canonical `PoketextDb::record_hand` action dicts from the replayed table session.
fn extract_observed_actions(
    sess: &Value,
    street: &str,
    bb: f64,
) -> (String, String, Vec<Value>, Vec<String>) {
    let empty = Vec::new();
    let seats = sess.get("seats").and_then(Value::as_array).unwrap_or(&empty);
    let hero_seat = sess.get("hero_seat").and_then(Value::as_i64).unwrap_or(0);

    let mut seat_names = std::collections::HashMap::<i64, String>::new();
    let mut hero_id = "Hero".to_string();
    let mut villain_id = String::new();
    let mut active_names = Vec::new();
    for s in seats {
        let idx = s.get("seat").and_then(Value::as_i64).unwrap_or(-1);
        let pid = s
            .get("player_id")
            .and_then(Value::as_str)
            .unwrap_or("Player")
            .to_string();
        seat_names.insert(idx, pid.clone());
        if idx == hero_seat {
            hero_id = pid.clone();
        } else if villain_id.is_empty() && s.get("in_hand").and_then(Value::as_bool).unwrap_or(true) {
            villain_id = pid.clone();
        }
        if s.get("in_hand").and_then(Value::as_bool).unwrap_or(false) {
            active_names.push(pid);
        }
    }
    if villain_id.is_empty() {
        villain_id = seats
            .iter()
            .find(|s| s.get("seat").and_then(Value::as_i64) != Some(hero_seat))
            .and_then(|s| s.get("player_id").and_then(Value::as_str))
            .unwrap_or("Villain")
            .to_string();
    }

    let actions_raw = sess.get("actions").and_then(Value::as_array).unwrap_or(&empty);
    let mut raises_so_far: usize = 0;
    let mut bet_facing = false;
    let mut out = Vec::new();
    let mut flop_seen = HashSet::new();
    if street != "preflop" {
        for p in &active_names {
            flop_seen.insert(p.clone());
        }
    }
    let pot_bb = val_f64(sess.get("pot_bb"), 1.0).max(1.0);

    for act in actions_raw {
        let act_street = act
            .get("street")
            .and_then(Value::as_str)
            .unwrap_or(street)
            .to_lowercase();
        if act_street != street {
            continue;
        }
        let seat_idx = act.get("seat").and_then(Value::as_i64).unwrap_or(-1);
        let pid = act
            .get("player_id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| seat_names.get(&seat_idx).cloned())
            .unwrap_or_else(|| format!("Seat_{seat_idx}"));
        let raw_action = act
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        if !matches!(
            raw_action.as_str(),
            "fold" | "check" | "call" | "bet" | "raise" | "all_in"
        ) {
            continue;
        }
        let node_key = match street {
            "preflop" => match raises_so_far {
                0 => "preflop_rfi",
                1 => "preflop_vs_open",
                _ => "preflop_vs_3bet",
            },
            "flop" => {
                if bet_facing {
                    "flop_vs_cbet"
                } else {
                    "flop_cbet"
                }
            }
            "turn" => {
                if bet_facing {
                    "turn_vs_bet"
                } else {
                    "turn_barrel"
                }
            }
            _ => {
                if bet_facing {
                    "river_vs_bet"
                } else {
                    "river_bet"
                }
            }
        };
        let amount_bb = act
            .get("amount_bb")
            .and_then(Value::as_f64)
            .or_else(|| act.get("amount").and_then(Value::as_f64).map(|a| a / bb))
            .unwrap_or(0.0);
        let is_agg = matches!(raw_action.as_str(), "bet" | "raise" | "all_in");
        let bet_frac_pot = if is_agg && amount_bb > 0.0 {
            (amount_bb / pot_bb).clamp(0.0, 10.0)
        } else {
            0.0
        };
        out.push(json!({
            "player_id": pid,
            "street": street,
            "node_key": node_key,
            "action": raw_action,
            "bet_frac_pot": bet_frac_pot,
            "effective_spr": 0.0,
            "decision_time_ms": 0.0,
            "is_hero": seat_idx == hero_seat,
        }));
        if street != "preflop" {
            flop_seen.insert(pid);
        }
        if is_agg {
            raises_so_far += 1;
            bet_facing = true;
        }
    }

    (hero_id, villain_id, out, flop_seen.into_iter().collect())
}
