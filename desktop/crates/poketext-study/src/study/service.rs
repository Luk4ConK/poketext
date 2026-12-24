//! `StudyService` (Python `poketext.study.service.StudyService`).
//!
//! Replays a decision spot through a **private** [`CustomTableManager`] (so study replays never
//! show up as live tables), asks the RTA once the hero's real action is committed, compares both
//! and stores the result in the study journal.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use poketext_core::{Decider, HandStore, OpponentModel, PoketextError};
use poketext_storage::db::PoketextDb;
use poketext_tables::CustomTableManager;
use serde_json::{json, Map, Value};

use crate::history::importer::ParsedExport;
use crate::history::store::{ImportModel, ImportStore};
use crate::study::replay::reconstruct_street_actions;
use crate::study::service_helpers::{
    build_create_payload, evaluate_decision, review_record, street_is_postflop, value_as_f64_or,
    value_as_f64_or_if_falsy, value_as_i64_or, value_to_string_lossy, value_truthy, StudyError,
};

/// Seed of the study table manager in `server/api.py` (`CustomTableManager(..., seed=4242)`).
pub const STUDY_SEED: u64 = 4242;

static SID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `uuid.uuid4().hex[:10]` stand-in: 10 hex chars, unique per process.
pub(crate) fn short_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let n = SID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mixed = nanos.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ n.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    format!("{:010x}", mixed & 0xFF_FFFF_FFFF)
}

/// Python `str(x)[:n]` (character based).
fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Python `str(payload.get(key) or default)[:n]`.
fn payload_str(payload: &Value, key: &str, default: &str, n: usize) -> String {
    let v = payload.get(key);
    let s = if value_truthy(v, false) {
        value_to_string_lossy(v.unwrap())
    } else {
        default.to_string()
    };
    truncate_chars(&s, n)
}

/// Translate a manager error the way the Python service sees `ValueError` / `KeyError`.
fn sim_rejected(err: PoketextError) -> StudyError {
    match err {
        PoketextError::InvalidInput(m) => StudyError::new(format!("El simulador rechazó el spot: {m}")),
        // Python `KeyError` reaches api.py's generic handler -> 400.
        PoketextError::NotFound(m) => StudyError::new(m),
        other => StudyError::from(other),
    }
}

/// Owns a private `CustomTableManager` so study replays never show up as live tables.
pub struct StudyService {
    /// The private study table manager (also used by `history::importer`).
    pub manager: CustomTableManager,
    /// Study journal / hand store; `None` => every journal route answers 503.
    pub db: Option<Arc<PoketextDb>>,
    /// Serialises multi-step replays (Python `router_lock`). Share one with the live managers
    /// via [`StudyService::with_lock`] when the decider is not safe to call concurrently.
    pub lock: Arc<Mutex<()>>,
    /// The manager's store when built by [`StudyService::with_decider`]; lets the importer write
    /// a whole chunk of hands in one transaction.
    pub(crate) import_store: Option<Arc<ImportStore>>,
    /// Last export being imported chunk by chunk (see `history::importer`).
    pub(crate) parsed_export: Mutex<Option<Arc<ParsedExport>>>,
}

impl StudyService {
    /// Wrap an already-built manager (build it with the same `db` as `HandStore`, seed [`STUDY_SEED`]).
    pub fn new(manager: CustomTableManager, db: Option<Arc<PoketextDb>>) -> Self {
        Self {
            manager,
            db,
            lock: Arc::new(Mutex::new(())),
            import_store: None,
            parsed_export: Mutex::new(None),
        }
    }

    /// Convenience constructor mirroring `server/api.py`:
    /// `CustomTableManager(router, advisor_router, db, opponent_modeler, seed=4242)` + `StudyService`.
    pub fn with_decider(
        ai: Arc<dyn Decider>,
        advisor: Option<Arc<dyn Decider>>,
        opponent_model: Option<Arc<dyn OpponentModel>>,
        db: Option<Arc<PoketextDb>>,
    ) -> Self {
        let import_store = db.clone().map(ImportStore::new).map(Arc::new);
        let store = import_store.clone().map(|s| s as Arc<dyn HandStore>);
        let opponent_model = match (opponent_model, &import_store) {
            (Some(model), Some(store)) => {
                Some(Arc::new(ImportModel { model, store: store.clone() }) as Arc<dyn OpponentModel>)
            }
            (model, _) => model,
        };
        let manager = CustomTableManager::new(ai, advisor, opponent_model, store, STUDY_SEED);
        Self { import_store, ..Self::new(manager, db) }
    }

    /// Use an external lock (e.g. the app-wide router lock) instead of the private one.
    pub fn with_lock(mut self, lock: Arc<Mutex<()>>) -> Self {
        self.lock = lock;
        self
    }

    /// Python `_require_db`: 503 when the app runs without a database.
    pub fn require_db(&self) -> Result<&Arc<PoketextDb>, StudyError> {
        self.db.as_ref().ok_or_else(|| {
            StudyError::with_status("El servidor no tiene base de datos: inicialo con --db.", 503)
        })
    }

    /// Create the spot and replay the street up to the hero's decision (caller holds the lock).
    /// Returns `(session_json, replayed_actions)`; the session is left in the manager — the caller
    /// must `manager.remove_session(sid)` (done by [`StudyService::review_spot`]).
    pub fn replay_to_decision(&self, draft: &Value) -> Result<(Value, Vec<Value>), StudyError> {
        let sid = format!("study_{}", short_id());
        let payload = build_create_payload(draft, &sid)?;
        let street = if value_truthy(draft.get("street"), false) {
            value_to_string_lossy(draft.get("street").unwrap())
        } else {
            "preflop".to_string()
        };
        let empty = Vec::new();
        let seats = draft.get("seats").and_then(Value::as_array).unwrap_or(&empty);
        let seat_inputs: Vec<Value> = seats
            .iter()
            .map(|s| {
                json!({
                    "status": if value_truthy(s.get("status"), false) {
                        value_to_string_lossy(s.get("status").unwrap())
                    } else {
                        "active".to_string()
                    },
                    "street_bet_bb": value_as_f64_or_if_falsy(s.get("street_bet_bb"), 0.0),
                    "stack_bb": value_as_f64_or_if_falsy(s.get("stack_bb"), 100.0),
                })
            })
            .collect();
        let button_seat = value_as_i64_or(payload.get("button_seat"), 0);
        let hero_seat = value_as_i64_or(payload.get("hero_seat"), 0);
        let small_blind = value_as_f64_or(payload.get("small_blind"), 0.5);
        let bb = value_as_f64_or(payload.get("big_blind"), 1.0);
        let straddle = payload.get("straddle").and_then(Value::as_bool).unwrap_or(false);

        let actions = reconstruct_street_actions(
            &seat_inputs,
            usize::try_from(button_seat).map_err(|_| StudyError::new("button_seat inválido"))?,
            usize::try_from(hero_seat).map_err(|_| StudyError::new("hero_seat inválido"))?,
            &street,
            small_blind / bb,
            straddle,
        )
        .map_err(|e| StudyError::new(format!("No se pudo reconstruir la calle: {e}")))?;

        match self.play_to_decision(&sid, &payload, &street, &actions, bb, hero_seat) {
            Ok(sess) => Ok((sess, actions)),
            Err(e) => {
                self.manager.remove_session(&sid);
                Err(e)
            }
        }
    }

    fn play_to_decision(
        &self,
        sid: &str,
        payload: &Value,
        street: &str,
        actions: &[Value],
        bb: f64,
        hero_seat: i64,
    ) -> Result<Value, StudyError> {
        let mut sess = self.manager.create_table(payload).map_err(sim_rejected)?;
        let sess_street = sess.get("street").and_then(Value::as_str).unwrap_or("");
        if sess_street != street {
            return Err(StudyError::new(format!(
                "El board cargado corresponde a {sess_street}, pero el spot es {street}."
            )));
        }
        for a in actions {
            let action = a.get("action").and_then(Value::as_str).unwrap_or("");
            let amount = value_as_f64_or(a.get("amount_bb"), 0.0) * bb;
            let seat = a.get("seat").and_then(Value::as_i64);
            sess = self
                .manager
                .apply_action(sid, action, amount, None, Some(0.0), seat)
                .map_err(sim_rejected)?;
        }
        let finished = value_truthy(sess.get("finished"), false);
        let now_street = sess.get("street").and_then(Value::as_str).unwrap_or("");
        let actor = sess.get("actor_seat").and_then(Value::as_i64);
        if finished || now_street != street || actor != Some(hero_seat) {
            return Err(StudyError::new(
                "Al reproducir las apuestas la mano no quedó en tu decisión. Revisá estados y apuestas de la calle.",
            ));
        }
        Ok(sess)
    }

    /// `POST /v1/study/review` body already validated: replay, ask the RTA, compare, record.
    pub fn review_spot(
        &self,
        draft: &Value,
        hero_action: &Value,
        source: &str,
        source_ref: &str,
        notes: &str,
    ) -> Result<Value, StudyError> {
        let db = self.require_db()?;
        let (sess, actions, spot, advisor, comparison) = {
            let _guard = self.lock.lock();
            let (sess, actions) = self.replay_to_decision(draft)?;
            let sid = sess
                .get("session_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let evaluated = evaluate_decision(&sess, hero_action);
            self.manager.remove_session(&sid);
            let (spot, advisor, comparison) = evaluated?;
            (sess, actions, spot, advisor, comparison)
        };

        let mut warnings: Vec<Value> = Vec::new();
        let empty = Vec::new();
        let seats_in = draft.get("seats").and_then(Value::as_array).unwrap_or(&empty);
        let hero_i = value_as_i64_or(draft.get("hero_seat"), 0);
        if !seats_in.is_empty() && hero_i >= 0 && (hero_i as usize) < seats_in.len() {
            let bets: Vec<f64> = seats_in
                .iter()
                .map(|x| value_as_f64_or_if_falsy(x.get("street_bet_bb"), 0.0))
                .collect();
            let hero_i = hero_i as usize;
            let behind = value_as_f64_or_if_falsy(seats_in[hero_i].get("stack_bb"), 0.0) - bets[hero_i];
            let max_bet = bets.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let expected_call = (max_bet - bets[hero_i]).min(behind).max(0.0);
            let to_call = value_as_f64_or(spot.get("to_call_bb"), 0.0);
            if (street_is_postflop(draft) || max_bet > 0.0) && (expected_call - to_call).abs() > 0.05 {
                warnings.push(Value::String(format!(
                    "El monto a pagar reconstruido ({to_call:.2} bb) difiere de las apuestas cargadas \
                     ({expected_call:.2} bb): el simulador ajustó algún monto al mínimo legal."
                )));
            }
        }

        let session_id = sess
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let record = review_record(
            source,
            if source_ref.is_empty() { session_id } else { source_ref },
            &spot,
            &advisor,
            &comparison,
            hero_action,
            notes,
        );
        let review_id = db.record_study_review(&record)?;
        Ok(json!({
            "id": review_id,
            "spot": spot,
            "advisor": advisor,
            "comparison": comparison,
            "replayed_actions": actions,
            "hero_action": hero_action,
            "warnings": warnings,
        }))
    }

    /// `GET /v1/study/reviews`: `{"reviews": [...], "summary": {...}}`. `limit` is used as is
    /// (api.py clamps it to 1..=500; see [`StudyService::list_reviews_query`]).
    pub fn list_reviews(&self, limit: i64, source: Option<&str>) -> Result<Value, StudyError> {
        let db = self.require_db()?;
        Ok(json!({
            "reviews": db.list_study_reviews(limit, source)?,
            "summary": db.study_summary()?,
        }))
    }

    /// `delete_review(review_id)` -> `{"deleted": bool}`.
    pub fn delete_review(&self, review_id: i64) -> Result<Value, StudyError> {
        let db = self.require_db()?;
        Ok(json!({"deleted": db.delete_study_review(review_id)?}))
    }

    // -------------------------------------------------------------- route-level helpers

    /// `GET /v1/study/reviews?limit=..&source=..` (raw query values; `None` when absent).
    /// Same clamping and 400 for a non-integer limit as api.py.
    pub fn list_reviews_query(&self, limit: Option<&str>, source: Option<&str>) -> Result<Value, StudyError> {
        let limit = match limit {
            None => 100,
            Some(s) => s
                .trim()
                .parse::<i64>()
                .map_err(|_| StudyError::new(format!("invalid literal for int() with base 10: '{s}'")))?,
        };
        self.list_reviews(limit.clamp(1, 500), source)
    }

    /// `POST /v1/study/review` with the JSON body (validation + truncation exactly as api.py).
    pub fn review_from_payload(&self, payload: &Value) -> Result<Value, StudyError> {
        let draft = payload.get("draft").filter(|v| v.is_object());
        let hero_action = payload.get("hero_action").filter(|v| v.is_object());
        let (Some(draft), Some(hero_action)) = (draft, hero_action) else {
            return Err(StudyError::new("Faltan 'draft' y 'hero_action'."));
        };
        self.review_spot(
            draft,
            hero_action,
            &payload_str(payload, "source", "screenshot", 32),
            &payload_str(payload, "source_ref", "", 120),
            &payload_str(payload, "notes", "", 2000),
        )
    }

    /// `POST /v1/study/reviews/delete` with body `{"id": n}` (missing `id` -> 400 like `KeyError`).
    pub fn delete_from_payload(&self, payload: &Value) -> Result<Value, StudyError> {
        let id = payload.get("id").ok_or_else(|| StudyError::new("'id'"))?;
        let id = match id {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|x| x as i64)),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            Value::Bool(b) => Some(i64::from(*b)),
            _ => None,
        }
        .ok_or_else(|| StudyError::new(format!("invalid literal for int() with base 10: {id}")))?;
        self.delete_review(id)
    }

    /// Route a study/history POST (`/v1/study/review`, `/v1/study/reviews/delete`,
    /// `/v1/history/import`) like `_handle_study`; unknown path -> 404 `Unknown route: ...`.
    /// The body must already be a JSON object (otherwise answer 400 `JSON inválido: ...` yourself).
    pub fn handle_post(&self, path: &str, payload: &Value) -> Result<Value, StudyError> {
        match path {
            "/v1/study/review" => self.review_from_payload(payload),
            "/v1/study/reviews/delete" => self.delete_from_payload(payload),
            "/v1/history/import" => crate::history::importer::import_hand_histories(self, payload),
            _ => Err(StudyError::with_status(format!("Unknown route: {path}"), 404)),
        }
    }
}

/// `{"error": message}` body for an error answer.
pub fn error_body(err: &StudyError) -> Value {
    let mut m = Map::new();
    m.insert("error".into(), Value::String(err.message.clone()));
    Value::Object(m)
}
