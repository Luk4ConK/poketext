//! Pure helper functions from `src/poketext/study/service.py`.
//!
//! `StudyService` itself (which coordinates `CustomTableManager` and `HandStore`) is wired in wave 2.

use poketext_core::schema::round_to;
use poketext_core::PoketextError;
use serde_json::{json, Map, Value};
use thiserror::Error;

use crate::study::compare::{classify_hero_action, compare_with_strategy};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct StudyError {
    pub message: String,
    pub status: u16,
}

impl StudyError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: 400,
        }
    }

    pub fn with_status(message: impl Into<String>, status: u16) -> Self {
        Self {
            message: message.into(),
            status,
        }
    }
}

impl From<StudyError> for PoketextError {
    fn from(err: StudyError) -> Self {
        match err.status {
            404 => PoketextError::NotFound(err.message),
            400..=499 => PoketextError::InvalidInput(err.message),
            _ => PoketextError::Other(anyhow::anyhow!(err.message)),
        }
    }
}

impl From<PoketextError> for StudyError {
    fn from(err: PoketextError) -> Self {
        let status = err.http_status();
        Self {
            message: err.to_string(),
            status,
        }
    }
}

fn clean_round(x: f64, digits: i32) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return 0.0;
    }
    if x.abs() >= 1e15 / 10_f64.powi(digits) {
        return x;
    }
    let v = round_to(x, digits);
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

pub(crate) fn value_truthy(v: Option<&Value>, default: bool) -> bool {
    match v {
        None => default,
        Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub(crate) fn value_to_string_lossy(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub(crate) fn value_as_i64_or(v: Option<&Value>, default: i64) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|x| x as i64))
            .unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
        Some(Value::Bool(b)) => i64::from(*b),
        _ => default,
    }
}

pub(crate) fn value_as_f64_strict(v: &Value) -> Result<f64, StudyError> {
    let val = match v {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| StudyError::new(format!("invalid float {v}")))?,
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| StudyError::new(format!("invalid float {s:?}")))?,
        Value::Bool(b) => if *b { 1.0 } else { 0.0 },
        _ => return Err(StudyError::new(format!("invalid float {v}"))),
    };
    if !val.is_finite() {
        return Err(StudyError::new(format!("non-finite float {v}")));
    }
    Ok(val)
}

/// Mimics Python `float(d.get(k, default))` (preserves `0.0`, uses `default` only when key is absent).
pub(crate) fn value_as_f64_or(v: Option<&Value>, default: f64) -> f64 {
    match v {
        None | Some(Value::Null) => default,
        Some(val) => value_as_f64_strict(val).unwrap_or(default),
    }
}

/// Mimics Python `float(d.get(k) or default)` (replaces falsy `0`, `""`, `null`, `false` with `default`).
pub(crate) fn value_as_f64_or_if_falsy(v: Option<&Value>, default: f64) -> f64 {
    if !value_truthy(v, false) {
        return default;
    }
    v.and_then(|val| value_as_f64_strict(val).ok())
        .unwrap_or(default)
}

pub(crate) fn cards_list(raw: Option<&Value>) -> Vec<String> {
    if let Some(Value::Array(arr)) = raw {
        return arr.iter().map(value_to_string_lossy).collect();
    }
    let s = match raw {
        None | Some(Value::Null) => String::new(),
        Some(v) => value_to_string_lossy(v),
    };
    let chars: Vec<char> = s.chars().filter(|&c| c != ' ' && c != ',').collect();
    if !chars.len().is_multiple_of(2) {
        return Vec::new();
    }
    chars
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| pair.iter().collect())
        .collect()
}

/// Custom table payload (start of the street) from a builder/screenshot draft.
pub fn build_create_payload(draft: &Value, session_id: &str) -> Result<Value, StudyError> {
    let empty_vec = Vec::new();
    let seats_in = draft
        .get("seats")
        .and_then(Value::as_array)
        .unwrap_or(&empty_vec);
    let hero_seat = value_as_i64_or(draft.get("hero_seat"), 0);

    let mut seats = Vec::with_capacity(seats_in.len());
    for (i, s) in seats_in.iter().enumerate() {
        let idx = i as i64;
        let player_id_raw = if value_truthy(s.get("player_id"), false) {
            value_to_string_lossy(s.get("player_id").unwrap())
        } else {
            format!("Jugador_{}", i + 1)
        };
        let player_id: String = player_id_raw.chars().take(32).collect();
        let stack_bb = 1.0_f64.max(value_as_f64_or_if_falsy(s.get("stack_bb"), 100.0));
        let is_hero = idx == hero_seat;

        let mut item = Map::new();
        item.insert("player_id".into(), Value::String(player_id));
        item.insert(
            "controller".into(),
            Value::String(if is_hero { "human" } else { "manual" }.into()),
        );
        item.insert("stack_bb".into(), json!(stack_bb));
        item.insert("is_hero".into(), Value::Bool(is_hero));
        if is_hero {
            let cards = cards_list(s.get("hole_cards"));
            if cards.len() != 2 {
                return Err(StudyError::new(
                    "Faltan las 2 cartas del Hero: el RTA las necesita para recomendar.",
                ));
            }
            item.insert("hole_cards".into(), json!(cards));
        }
        seats.push(Value::Object(item));
    }

    let board = cards_list(draft.get("initial_board"));
    let name = if value_truthy(draft.get("name"), false) {
        value_to_string_lossy(draft.get("name").unwrap())
    } else {
        "Estudio".to_string()
    };

    let mut payload = Map::new();
    payload.insert("session_id".into(), Value::String(session_id.to_string()));
    payload.insert("name".into(), Value::String(name));
    payload.insert(
        "small_blind".into(),
        json!(value_as_f64_or_if_falsy(draft.get("small_blind"), 0.5)),
    );
    payload.insert(
        "big_blind".into(),
        json!(value_as_f64_or_if_falsy(draft.get("big_blind"), 1.0)),
    );
    payload.insert(
        "ante".into(),
        json!(value_as_f64_or_if_falsy(draft.get("ante"), 0.0)),
    );
    payload.insert(
        "straddle".into(),
        Value::Bool(value_truthy(draft.get("straddle"), false)),
    );
    payload.insert(
        "rake_pct".into(),
        json!(value_as_f64_or(draft.get("rake_pct"), 0.05)),
    );
    payload.insert(
        "rake_cap_bb".into(),
        json!(value_as_f64_or(draft.get("rake_cap_bb"), 3.0)),
    );
    payload.insert("deck_mode".into(), Value::String("manual".into()));
    payload.insert("step_mode".into(), Value::Bool(false));
    payload.insert("dynamic_ecosystem".into(), Value::Bool(false));
    payload.insert("advisor_enabled".into(), Value::Bool(true));
    payload.insert("auto_top_up".into(), Value::Bool(false));
    payload.insert(
        "button_seat".into(),
        json!(value_as_i64_or(draft.get("button_seat"), 0)),
    );
    payload.insert("hero_seat".into(), json!(hero_seat));
    payload.insert("seats".into(), Value::Array(seats));

    if !board.is_empty() {
        payload.insert("initial_board".into(), json!(board));
        if let Some(pot) = draft.get("initial_pot_bb").filter(|v| !v.is_null()) {
            payload.insert("initial_pot_bb".into(), json!(value_as_f64_strict(pot)?));
        }
    }

    Ok(Value::Object(payload))
}

/// Build the normalized study spot snapshot from a table session JSON dict.
pub fn spot_snapshot(sess: &Value) -> Result<Value, StudyError> {
    let hero_idx = sess
        .get("hero_seat")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|x| x as i64)))
        .ok_or_else(|| StudyError::new("missing hero_seat in session"))?;
    let empty_vec = Vec::new();
    let seats = sess
        .get("seats")
        .and_then(Value::as_array)
        .unwrap_or(&empty_vec);
    let hero_u = usize::try_from(hero_idx)
        .ok()
        .filter(|&i| i < seats.len())
        .ok_or_else(|| StudyError::new("invalid hero_seat index"))?;
    let hero = &seats[hero_u];

    let in_hand: Vec<&Value> = seats
        .iter()
        .filter(|s| value_truthy(s.get("in_hand"), false))
        .collect();
    let hero_committed = value_as_f64_or(hero.get("committed_street_bb"), 0.0);
    let hero_total = value_as_f64_or(hero.get("stack_bb"), 0.0) + hero_committed;

    let mut eff = hero_total;
    for o in &in_hand {
        if value_as_i64_or(o.get("seat"), -1) != hero_idx {
            let other_total = value_as_f64_or(o.get("stack_bb"), 0.0)
                + value_as_f64_or(o.get("committed_street_bb"), 0.0);
            if other_total < eff {
                eff = other_total;
            }
        }
    }

    let seats_out: Vec<Value> = seats
        .iter()
        .map(|s| {
            json!({
                "player_id": s.get("player_id").cloned().unwrap_or(Value::Null),
                "position": s.get("position").cloned().unwrap_or(Value::Null),
                "stack_bb": s.get("stack_bb").cloned().unwrap_or(Value::Null),
                "committed_street_bb": s.get("committed_street_bb").cloned().unwrap_or(Value::Null),
                "in_hand": s.get("in_hand").cloned().unwrap_or(Value::Bool(false)),
                "is_hero": value_as_i64_or(s.get("seat"), -1) == hero_idx,
            })
        })
        .collect();

    Ok(json!({
        "street": sess.get("street").cloned().unwrap_or(Value::Null),
        "board": sess.get("board").filter(|v| value_truthy(Some(v), false)).cloned().unwrap_or_else(|| json!([])),
        "hero_cards": hero.get("cards").filter(|v| value_truthy(Some(v), false)).cloned().unwrap_or_else(|| json!([])),
        "position": hero.get("position").cloned().unwrap_or(Value::Null),
        "pot_bb": value_as_f64_or(sess.get("pot_bb"), 0.0),
        "to_call_bb": value_as_f64_or(sess.get("to_call_bb"), 0.0),
        "current_bet_bb": value_as_f64_or(sess.get("current_bet_bb"), 0.0),
        "hero_committed_bb": hero_committed,
        "hero_max_commit_bb": hero_total,
        "effective_stack_bb": clean_round(eff, 2),
        "players_in_hand": in_hand.len(),
        "seats": seats_out,
        "legal_actions": sess.get("legal_actions").filter(|v| value_truthy(Some(v), false)).cloned().unwrap_or_else(|| json!([])),
    }))
}

/// Return `(spot, advisor, comparison)` for a session where the hero is to act.
pub fn evaluate_decision(
    sess: &Value,
    hero_action: &Value,
) -> Result<(Value, Value, Value), StudyError> {
    let advisor = sess
        .get("advisor")
        .filter(|v| value_truthy(Some(v), false))
        .ok_or_else(|| {
            StudyError::with_status("El RTA no devolvió recomendación para este spot.", 422)
        })?;

    let spot = spot_snapshot(sess)?;
    let empty_obj = json!({});
    let strategy = advisor
        .get("strategy")
        .filter(|v| value_truthy(Some(v), false))
        .unwrap_or(&empty_obj);

    let action_str = hero_action
        .get("action")
        .filter(|v| value_truthy(Some(v), false))
        .map(value_to_string_lossy)
        .unwrap_or_default();

    let amount_bb = match hero_action.get("amount_bb") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(v) => Some(value_as_f64_strict(v)?),
    };

    let hero_key = classify_hero_action(
        &action_str,
        amount_bb,
        strategy,
        value_as_f64_or(spot.get("pot_bb"), 0.0),
        value_as_f64_or(spot.get("to_call_bb"), 0.0),
        value_as_f64_or(spot.get("hero_committed_bb"), 0.0),
        value_as_f64_or(spot.get("current_bet_bb"), 0.0),
        value_as_f64_or(spot.get("hero_max_commit_bb"), 0.0),
    )
    .map_err(|e| StudyError::new(e.to_string()))?;

    let big_blind = value_as_f64_or_if_falsy(sess.get("big_blind"), 1.0);
    let comparison = compare_with_strategy(&hero_key, strategy, advisor.get("action_evs"), big_blind)
        .map_err(|e| StudyError::new(e.to_string()))?;

    Ok((spot, advisor.clone(), comparison))
}

fn join_cards(v: Option<&Value>) -> String {
    v.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(value_to_string_lossy)
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// Build the study journal database record dict matching Python `review_record(...)`.
pub fn review_record(
    source: &str,
    source_ref: &str,
    spot: &Value,
    advisor: &Value,
    comparison: &Value,
    hero_action: &Value,
    notes: &str,
) -> Value {
    let hero_amount_bb: Option<f64> = match hero_action.get("amount_bb") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(v) => value_as_f64_strict(v).ok(),
    };
    let hero_action_str = hero_action
        .get("action")
        .filter(|v| value_truthy(Some(v), false))
        .map(value_to_string_lossy)
        .unwrap_or_default()
        .to_ascii_lowercase();

    json!({
        "source": source,
        "source_ref": source_ref,
        "street": spot.get("street").cloned().unwrap_or(Value::Null),
        "position": spot.get("position").cloned().unwrap_or(Value::Null),
        "hero_cards": join_cards(spot.get("hero_cards")),
        "board": join_cards(spot.get("board")),
        "pot_bb": spot.get("pot_bb").cloned().unwrap_or(Value::Null),
        "to_call_bb": spot.get("to_call_bb").cloned().unwrap_or(Value::Null),
        "effective_stack_bb": spot.get("effective_stack_bb").cloned().unwrap_or(Value::Null),
        "players_in_hand": spot.get("players_in_hand").cloned().unwrap_or(Value::Null),
        "hero_action": hero_action_str,
        "hero_amount_bb": hero_amount_bb,
        "hero_key": comparison.get("hero_key").cloned().unwrap_or(Value::Null),
        "hero_freq": comparison.get("hero_freq").cloned().unwrap_or(Value::Null),
        "best_key": comparison.get("best_key").cloned().unwrap_or(Value::Null),
        "best_freq": comparison.get("best_freq").cloned().unwrap_or(Value::Null),
        "verdict": comparison.get("verdict").cloned().unwrap_or(Value::Null),
        "ev_loss_bb": comparison.get("ev_loss_bb").cloned().unwrap_or(Value::Null),
        "strategy_json": advisor.get("strategy").filter(|v| value_truthy(Some(v), false)).cloned().unwrap_or_else(|| json!({})),
        "advisor_json": advisor.clone(),
        "spot_json": spot.clone(),
        "notes": notes,
    })
}

/// Return `true` if `draft["street"]` is a postflop street (anything other than `"preflop"`).
pub fn street_is_postflop(draft: &Value) -> bool {
    let street = draft
        .get("street")
        .filter(|v| value_truthy(Some(v), false))
        .map(value_to_string_lossy)
        .unwrap_or_else(|| "preflop".to_string());
    street != "preflop"
}
