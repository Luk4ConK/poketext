//! Compare the hero's actual decision with the RTA mixed strategy (post-session study).
//!
//! Port of `src/poketext/study/compare.py`.

use poketext_core::schema::round_to;
use poketext_core::{PoketextError, Result};
use serde_json::{json, Value};

pub const HERO_ACTIONS: [&str; 6] = ["fold", "check", "call", "bet", "raise", "all_in"];

pub const VERDICT_LABELS: [(&str, &str); 4] = [
    ("principal", "Coincide con la jugada principal"),
    ("mixta", "Jugada válida dentro de una estrategia mixta"),
    ("poco_frecuente", "Jugada poco frecuente para el RTA"),
    ("desvio", "Desvío: el RTA casi nunca la elige"),
];

pub fn verdict_label(verdict: &str) -> Option<&'static str> {
    VERDICT_LABELS
        .iter()
        .find(|(k, _)| *k == verdict)
        .map(|(_, label)| *label)
}

/// Pot fraction of a `bet_<percent>p` / `raise_<percent>p` strategy key.
fn key_fraction(key: &str) -> Option<f64> {
    let size = key.strip_prefix("bet_").or_else(|| key.strip_prefix("raise_"))?;
    let digits = size.strip_suffix('p')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let pct: u64 = digits.parse().ok()?;
    Some(pct as f64 / 100.0)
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

fn value_as_f64(v: &Value) -> Result<f64> {
    let val = match v {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| PoketextError::InvalidInput(format!("invalid float {v}")))?,
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| PoketextError::InvalidInput(format!("invalid float {s:?}")))?,
        Value::Bool(b) => if *b { 1.0 } else { 0.0 },
        _ => return Err(PoketextError::InvalidInput(format!("invalid float {v}"))),
    };
    if !val.is_finite() {
        return Err(PoketextError::InvalidInput(format!(
            "non-finite float {v}"
        )));
    }
    Ok(val)
}

/// Map a real action (`amount_bb` = total committed on the street) to a strategy key.
#[allow(clippy::too_many_arguments)]
pub fn classify_hero_action(
    action: &str,
    amount_bb: Option<f64>,
    strategy: &Value,
    pot_bb: f64,
    to_call_bb: f64,
    committed_bb: f64,
    current_bet_bb: f64,
    max_commit_bb: f64,
) -> Result<String> {
    if !pot_bb.is_finite()
        || !to_call_bb.is_finite()
        || !committed_bb.is_finite()
        || !current_bet_bb.is_finite()
        || !max_commit_bb.is_finite()
    {
        return Err(PoketextError::InvalidInput(
            "Los montos del spot deben ser números finitos.".into(),
        ));
    }
    if let Some(amt) = amount_bb {
        if !amt.is_finite() {
            return Err(PoketextError::InvalidInput(
                "El monto de la acción debe ser un número finito.".into(),
            ));
        }
    }

    let mut act = action
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");
    if act == "allin" || act == "all" {
        act = "all_in".to_string();
    }
    if !HERO_ACTIONS.contains(&act.as_str()) {
        return Err(PoketextError::InvalidInput(format!(
            "Acción desconocida: {action:?}. Usá fold, check, call, bet, raise o all_in."
        )));
    }

    if act == "fold" {
        return Ok(if to_call_bb <= 1e-9 { "check" } else { "fold" }.to_string());
    }
    if act == "check" {
        if to_call_bb > 1e-9 {
            return Err(PoketextError::InvalidInput(
                "No se puede pasar (check) con una apuesta pendiente: elegí fold, call o raise."
                    .into(),
            ));
        }
        return Ok("check".to_string());
    }
    if act == "call" {
        return Ok(if to_call_bb <= 1e-9 { "check" } else { "call" }.to_string());
    }

    // Aggressive actions
    let target = if act == "all_in" {
        max_commit_bb
    } else {
        amount_bb.unwrap_or(0.0)
    };
    if !target.is_finite() || target <= 0.0 {
        return Err(PoketextError::InvalidInput(
            "Indicá el monto total de tu apuesta o subida en esta calle (en bb).".into(),
        ));
    }

    let strat_map = strategy.as_object();
    let has_key = |k: &str| strat_map.is_some_and(|m| m.contains_key(k));

    let is_all_in = act == "all_in" || target >= max_commit_bb - 1e-6;
    if is_all_in && has_key("all_in") {
        return Ok("all_in".to_string());
    }

    let (frac, prefix) = if to_call_bb <= 1e-9 {
        (
            (target.min(max_commit_bb) - committed_bb) / pot_bb.max(1e-9),
            "bet",
        )
    } else {
        (
            (target.min(max_commit_bb) - current_bet_bb) / (pot_bb + to_call_bb).max(1e-9),
            "raise",
        )
    };

    let sized: Vec<(&str, f64)> = strat_map
        .into_iter()
        .flat_map(|m| m.keys())
        .filter_map(|k| key_fraction(k).filter(|&f| f > 0.0).map(|f| (k.as_str(), f)))
        .collect();
    let same_kind: Vec<(&str, f64)> = {
        let filtered: Vec<(&str, f64)> = sized
            .iter()
            .copied()
            .filter(|(k, _)| k.starts_with(prefix))
            .collect();
        if filtered.is_empty() {
            sized
        } else {
            filtered
        }
    };

    if !same_kind.is_empty() && frac > 0.0 {
        let mut best_k = same_kind[0].0;
        let mut best_dist = (frac.max(1e-3) / same_kind[0].1).ln().abs();
        for &(k, f) in &same_kind[1..] {
            let d = (frac.max(1e-3) / f).ln().abs();
            if d < best_dist {
                best_dist = d;
                best_k = k;
            }
        }
        return Ok(best_k.to_string());
    }

    // Preflop engine uses unsized "raise" (or "bet") keys.
    for generic in [prefix, "raise", "bet"] {
        if has_key(generic) {
            return Ok(generic.to_string());
        }
    }
    if has_key("all_in") {
        return Ok("all_in".to_string());
    }
    Ok(prefix.to_string())
}

/// Compare `hero_key` against the RTA strategy and optional action EVs.
pub fn compare_with_strategy(
    hero_key: &str,
    strategy: &Value,
    action_evs: Option<&Value>,
    big_blind: f64,
) -> Result<Value> {
    let mut strat: Vec<(&str, f64)> = Vec::new();
    if let Some(map) = strategy.as_object() {
        strat.reserve(map.len());
        for (k, v) in map {
            strat.push((k, value_as_f64(v)?));
        }
    }
    if strat.is_empty() {
        return Err(PoketextError::InvalidInput(
            "El RTA no devolvió una estrategia para este spot.".into(),
        ));
    }

    let (mut best_key, mut best_freq) = strat[0];
    for (k, v) in &strat[1..] {
        if *v > best_freq {
            best_key = k;
            best_freq = *v;
        }
    }

    let hero_entry = strat.iter().find(|(k, _)| *k == hero_key);
    let hero_freq = hero_entry.map(|(_, v)| *v).unwrap_or(0.0);

    let tied_for_best = hero_entry.is_some()
        && best_freq > 0.0
        && (hero_freq - best_freq).abs() <= 1e-12;

    let verdict = if hero_key == best_key || tied_for_best || hero_freq >= 0.5 {
        "principal"
    } else if hero_freq >= 0.15 {
        "mixta"
    } else if hero_freq >= 0.03 {
        "poco_frecuente"
    } else {
        "desvio"
    };

    let mut ev_loss_bb: Option<f64> = None;
    if let Some(ev_map) = action_evs.and_then(Value::as_object) {
        let mut evs: Vec<(&str, f64)> = Vec::with_capacity(ev_map.len());
        for (k, v) in ev_map {
            evs.push((k, value_as_f64(v)?));
        }
        if !evs.is_empty() && big_blind.is_finite() && big_blind > 0.0 {
            if let Some((_, hero_ev)) = evs.iter().find(|(k, _)| *k == hero_key) {
                let max_ev = evs
                    .iter()
                    .map(|(_, v)| *v)
                    .fold(f64::NEG_INFINITY, f64::max);
                let diff = (max_ev - hero_ev) / big_blind;
                if diff.is_finite() {
                    ev_loss_bb = Some(clean_round(diff.max(0.0), 3));
                }
            }
        }
    }

    Ok(json!({
        "hero_key": hero_key,
        "hero_freq": clean_round(hero_freq, 4),
        "best_key": best_key,
        "best_freq": clean_round(best_freq, 4),
        "verdict": verdict,
        "verdict_label": verdict_label(verdict).unwrap_or(""),
        "ev_loss_bb": ev_loss_bb,
    }))
}
