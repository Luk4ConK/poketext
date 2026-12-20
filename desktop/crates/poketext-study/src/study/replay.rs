//! Rebuild the action of the current street from a single snapshot taken at the hero's decision.
//!
//! Port of `src/poketext/study/replay.py`.
//!
//! A screenshot only shows each player's final bet on the street, not the order of the actions.
//! [`reconstruct_street_actions`] produces one legal sequence that ends with the hero to act; the
//! Custom Table engine then replays it and rejects anything inconsistent, so a wrong guess can never
//! silently produce a corrupted spot.

use std::collections::{BTreeMap, HashSet};

use poketext_core::schema::round_to;
use poketext_core::PoketextError;
use serde_json::{json, Value};
use thiserror::Error;

const EPS: f64 = 1e-6;

/// The snapshot cannot be turned into a legal sequence ending at the hero's decision.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct ReplayError(pub String);

impl ReplayError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl From<ReplayError> for PoketextError {
    fn from(err: ReplayError) -> Self {
        PoketextError::InvalidInput(err.0)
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

fn value_as_f64_or(v: Option<&Value>, default: f64) -> f64 {
    let parsed = match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<f64>().ok()
            }
        }
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { default }),
        _ => None,
    };
    parsed.filter(|x| x.is_finite()).unwrap_or(default)
}

/// Blinds posted automatically by the engine and the first seat to act (indices in `0..n`).
pub fn forced_bets(
    n: usize,
    button_seat: usize,
    street: &str,
    small_blind_bb: f64,
    straddle: bool,
) -> (BTreeMap<usize, f64>, usize) {
    if n == 0 {
        return (BTreeMap::new(), 0);
    }
    let btn = button_seat % n;
    if street != "preflop" {
        return (BTreeMap::new(), (btn + 1) % n);
    }
    let (sb_seat, bb_seat) = if n == 2 {
        (btn, (btn + 1) % n)
    } else {
        ((btn + 1) % n, (btn + 2) % n)
    };
    let mut posted = BTreeMap::new();
    posted.insert(sb_seat, small_blind_bb);
    posted.insert(bb_seat, 1.0);
    let mut last = bb_seat;
    if straddle && n >= 4 {
        last = (btn + 3) % n;
        posted.insert(last, 2.0);
    }
    (posted, (last + 1) % n)
}

pub fn seat_label(idx: usize) -> String {
    format!("#{idx}")
}

/// Return `[{"seat", "action", "amount_bb"}]` leading to the hero's decision.
///
/// `seats[i]` needs `status` (`active | folded | all_in`), `street_bet_bb` (final bet in front of
/// the player on this street) and `stack_bb` (stack at the start of the street, bet included).
/// `amount_bb` is the total committed on the street after the action, like the engine expects.
pub fn reconstruct_street_actions(
    seats: &[Value],
    button_seat: usize,
    hero_seat: usize,
    street: &str,
    small_blind_bb: f64,
    straddle: bool,
) -> Result<Vec<Value>, ReplayError> {
    let n = seats.len();
    if n < 2 {
        return Err(ReplayError::new("Se necesitan al menos 2 jugadores."));
    }
    if hero_seat >= n {
        return Err(ReplayError::new("Asiento del Hero inválido."));
    }
    if !small_blind_bb.is_finite() || small_blind_bb < 0.0 {
        return Err(ReplayError::new("Ciega pequeña inválida."));
    }
    if seats[hero_seat].get("status").and_then(Value::as_str) == Some("folded") {
        return Err(ReplayError::new(
            "El Hero figura foldeado: no hay decisión para estudiar.",
        ));
    }

    let (posted, first) = forced_bets(n, button_seat, street, small_blind_bb, straddle);
    let stack: Vec<f64> = seats
        .iter()
        .map(|s| value_as_f64_or(s.get("stack_bb"), 0.0).max(0.0))
        .collect();
    let mut committed: Vec<f64> = (0..n)
        .map(|i| stack[i].min(posted.get(&i).copied().unwrap_or(0.0)))
        .collect();
    let mut final_bets = Vec::with_capacity(n);
    for (i, s) in seats.iter().enumerate() {
        let mut f = value_as_f64_or(s.get("street_bet_bb"), 0.0).max(0.0);
        if stack[i] > 0.0 {
            f = f.max(committed[i]).min(stack[i]);
        }
        final_bets.push(f);
    }
    let status: Vec<String> = seats
        .iter()
        .map(|s| {
            s.get("status")
                .and_then(|v| match v {
                    Value::String(st) if !st.is_empty() => Some(st.clone()),
                    Value::Null => None,
                    Value::String(_) => None,
                    other => Some(other.to_string()),
                })
                .unwrap_or_else(|| "active".to_string())
        })
        .collect();

    let mut cur = committed.iter().copied().fold(0.0_f64, f64::max);
    let mut last_delta = 1.0_f64;
    let mut acted: HashSet<usize> = HashSet::new();
    let mut out_of_hand: HashSet<usize> = HashSet::new();
    let mut actions: Vec<Value> = Vec::new();

    let push = |actions: &mut Vec<Value>,
                acted: &mut HashSet<usize>,
                seat: usize,
                action: &str,
                amount: f64| {
        actions.push(json!({
            "seat": seat,
            "action": action,
            "amount_bb": clean_round(amount, 4),
        }));
        acted.insert(seat);
    };

    let raise_to = |seat: usize,
                    target: f64,
                    cur: &mut f64,
                    last_delta: &mut f64,
                    committed: &mut [f64],
                    actions: &mut Vec<Value>,
                    acted: &mut HashSet<usize>|
     -> Result<(), ReplayError> {
        if target > *cur + EPS {
            let act = if *cur <= EPS { "bet" } else { "raise" };
            push(actions, acted, seat, act, target);
            *last_delta = if street == "preflop" {
                last_delta.max(target - *cur)
            } else {
                1.0_f64.max(target - *cur)
            };
            *cur = target;
        } else if (target - *cur).abs() <= EPS {
            push(actions, acted, seat, "call", target);
        } else if status[seat] == "all_in" || target >= stack[seat] - EPS {
            push(actions, acted, seat, "call", target); // all-in for less than the current bet
        } else {
            return Err(ReplayError::new(format!(
                "Asiento {seat}: su apuesta ({target} bb) es menor a la apuesta vigente ({} bb) y no está all-in. Revisá las apuestas.",
                *cur
            )));
        }
        committed[seat] = target;
        Ok(())
    };

    let next_target = |seat: usize,
                       cur: f64,
                       last_delta: f64,
                       committed: &[f64],
                       out_of_hand: &HashSet<usize>|
     -> Result<f64, ReplayError> {
        let mut nxt: Option<f64> = None;
        for q in 0..n {
            let q_all_in = status[q] == "all_in" || final_bets[q] >= stack[q] - EPS;
            if q != seat
                && !out_of_hand.contains(&q)
                && !q_all_in
                && committed[q] < final_bets[q] - EPS
                && cur + EPS < final_bets[q]
                && final_bets[q] < final_bets[seat] - EPS
            {
                nxt = Some(match nxt {
                    Some(prev) => prev.min(final_bets[q]),
                    None => final_bets[q],
                });
            }
        }
        let Some(nxt) = nxt else {
            return Ok(final_bets[seat]);
        };
        let min_step = 1.0_f64.max(if cur > EPS { last_delta } else { 1.0 });
        let x = (nxt / 3.0).max(cur + min_step).min((nxt + cur) / 2.0);
        if x <= cur + EPS || x >= nxt - EPS {
            return Err(ReplayError::new(
                "Las apuestas de la calle no permiten una secuencia de subidas válida.",
            ));
        }
        Ok(clean_round(x, 4))
    };

    let mut idx = first;
    for _ in 0..(10 * n) {
        let p = idx;
        idx = (idx + 1) % n;
        if out_of_hand.contains(&p) {
            continue;
        }
        if p == hero_seat {
            if committed[p] >= final_bets[p] - EPS {
                if committed[p] >= stack[p] - EPS && stack[p] > 0.0 {
                    return Err(ReplayError::new(
                        "El Hero ya está all-in: no le queda decisión.",
                    ));
                }
                return Ok(actions);
            }
            let target = next_target(p, cur, last_delta, &committed, &out_of_hand)?;
            raise_to(
                p,
                target,
                &mut cur,
                &mut last_delta,
                &mut committed,
                &mut actions,
                &mut acted,
            )?;
            continue;
        }
        if committed[p] >= stack[p] - EPS && acted.contains(&p) {
            continue; // all-in, nothing left to do
        }
        if committed[p] < final_bets[p] - EPS {
            let target = next_target(p, cur, last_delta, &committed, &out_of_hand)?;
            raise_to(
                p,
                target,
                &mut cur,
                &mut last_delta,
                &mut committed,
                &mut actions,
                &mut acted,
            )?;
            continue;
        }
        if status[p] == "folded" {
            if cur > committed[p] + EPS {
                push(&mut actions, &mut acted, p, "fold", 0.0);
                out_of_hand.insert(p);
            } else if !acted.contains(&p) {
                push(&mut actions, &mut acted, p, "check", 0.0);
            } else {
                return Err(ReplayError::new(format!(
                    "Asiento {} figura foldeado sin apuesta a la que foldear.",
                    seat_label(p)
                )));
            }
            continue;
        }
        if !acted.contains(&p) && cur <= committed[p] + EPS {
            push(&mut actions, &mut acted, p, "check", 0.0);
            continue;
        }
        if cur > committed[p] + EPS {
            return Err(ReplayError::new(format!(
                "Asiento {} todavía debería actuar antes que el Hero frente a {cur} bb. Revisá estados y apuestas.",
                seat_label(p)
            )));
        }
    }

    Err(ReplayError::new(
        "No se pudo reconstruir la secuencia de acciones de la calle.",
    ))
}
