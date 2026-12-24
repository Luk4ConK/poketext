//! Pure post-processing and normalization helpers: vision `extraction` -> Custom Simulator builder draft.
//! Faithful port of the deterministic half of `poketext/vision/screenshot_reader.py`.

use std::collections::HashSet;

use once_cell::sync::Lazy;
use poketext_core::cards::card_from_str;
use serde_json::{json, Map, Value};

use crate::{Result, ScreenshotReaderError};

pub const DEFAULT_MODEL: &str = "claude-sonnet-5-6";
pub const DEFAULT_EFFORT: &str = "medium";
pub const DEFAULT_BACKEND: &str = "auto";
pub const CLAUDE_CODE_TIMEOUT_S: u64 = 300;
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
pub const SUPPORTED_MEDIA_TYPES: [&str; 4] = [
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
];

const IN_HAND: [&str; 2] = ["active", "all_in"];
const AT_TABLE: [&str; 3] = ["active", "folded", "all_in"];

/// Exact system prompt from `poketext.vision.screenshot_reader.SYSTEM_PROMPT`.
pub const SYSTEM_PROMPT: &str = concat!(
    "You digitize a single image of an online No-Limit Hold'em table so a player can ",
    "review the hand later in a study simulator. The image is either a screenshot or a phone photo of a ",
    "monitor (expect glare, moiré, perspective and blur). Report only what is visible; never guess hidden ",
    "information.\n\n",
    "Seats\n",
    "- List every seat position around the table in clockwise order (the direction the action moves), ",
    "starting with the hero seat (the player whose hole cards are face up, usually bottom center). If no ",
    "hero is visible, start at the bottom-most seat.\n",
    "- Include empty seats with status \"empty\" and players marked as away or sitting out with status ",
    "\"sitting_out\", so the clockwise order stays intact.\n",
    "- status \"folded\": cards mucked or greyed out in this hand. \"all_in\": stack shows 0 or an all-in badge.\n",
    "- stack: the chips behind (not counting the bet in front of the player). bet: the chips in front of ",
    "the player on the current street only, or null when there is none.\n",
    "- is_button: the seat with the dealer button. is_to_act: the seat with the active turn timer or highlight.\n",
    "- hole_cards: only face-up cards (hero, or players who showed their hand).\n\n",
    "Numbers\n",
    "- Write amounts as plain numbers in the units shown on screen (\"$1.25\" -> 1.25, \"12.5 BB\" -> 12.5, ",
    "\"1.2K\" -> 1200). stack_units: \"big_blinds\" when the client displays amounts in BB, \"currency\" for ",
    "money, \"chips\" for play or tournament chips.\n",
    "- small_blind, big_blind and ante come from the table title or info bar, in the same units as the stacks ",
    "when possible; use null when not visible.\n",
    "- pot: the pot amount displayed. pot_includes_current_bets: true if that figure already includes the ",
    "bets in front of players on this street (a \"Total pot\" label usually means true), false if it is only ",
    "the pot collected before this street, null if you cannot tell.\n\n",
    "Hero's decision\n",
    "- The image is usually taken right before the hero acts. hero_to_act: true when the hero's action ",
    "buttons are visible or the hero's turn timer is running.\n",
    "- action_buttons: the button labels exactly as shown (e.g. \"Fold\", \"Call 1.50\", \"Raise to 6\"). ",
    "call_amount: the amount on the Call button (the amount to call, not the total), null if there is no ",
    "Call button.\n",
    "- straddle: true if a straddle was posted this hand, false if clearly not, null if unknown.\n\n",
    "Cards\n",
    "- Format every card as rank + suit: ranks A K Q J T 9 8 7 6 5 4 3 2 (write \"10\" as \"T\"), suits ",
    "s h d c. Many clients use four colors (spades black, hearts red, diamonds blue, clubs green); read ",
    "the suit symbol first and use the color only to confirm.\n",
    "- board: the community cards in order. street follows the number of board cards.\n\n",
    "Quality\n",
    "- uncertain_fields: list every value you are not sure about with a short path and reason, e.g. ",
    "\"seats[2].stack: digits blurred\" or \"board[1]: suit unclear\".\n",
    "- notes: one or two short sentences in Spanish with anything the reviewer should check.\n",
    "- If the image is not a poker table, set is_poker_table to false and leave the rest empty or null."
);

/// Exact strict JSON schema from `poketext.vision.screenshot_reader.EXTRACTION_SCHEMA`.
pub static EXTRACTION_SCHEMA: Lazy<Value> = Lazy::new(|| {
    let nullable_number = json!({"type": ["number", "null"]});
    let nullable_string = json!({"type": ["string", "null"]});
    let card_list = json!({"type": "array", "items": {"type": "string"}});

    json!({
        "type": "object",
        "properties": {
            "is_poker_table": {"type": "boolean"},
            "game": {
                "type": "object",
                "properties": {
                    "variant": {"type": "string", "enum": ["nlhe", "plo", "other", "unknown"]},
                    "format": {"type": "string", "enum": ["cash", "tournament", "unknown"]},
                    "small_blind": nullable_number,
                    "big_blind": nullable_number,
                    "ante": nullable_number,
                    "stack_units": {
                        "type": "string",
                        "enum": ["currency", "chips", "big_blinds", "unknown"]
                    },
                    "table_name": nullable_string,
                    "straddle": {"type": ["boolean", "null"]}
                },
                "required": [
                    "variant",
                    "format",
                    "small_blind",
                    "big_blind",
                    "ante",
                    "stack_units",
                    "table_name",
                    "straddle"
                ],
                "additionalProperties": false
            },
            "street": {
                "type": "string",
                "enum": ["preflop", "flop", "turn", "river", "unknown"]
            },
            "board": card_list,
            "pot": nullable_number,
            "pot_includes_current_bets": {"type": ["boolean", "null"]},
            "hero_to_act": {"type": "boolean"},
            "call_amount": nullable_number,
            "action_buttons": {"type": "array", "items": {"type": "string"}},
            "seats": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "screen_position": {"type": "string"},
                        "name": nullable_string,
                        "stack": nullable_number,
                        "bet": nullable_number,
                        "status": {
                            "type": "string",
                            "enum": ["active", "folded", "all_in", "sitting_out", "empty"]
                        },
                        "is_hero": {"type": "boolean"},
                        "is_button": {"type": "boolean"},
                        "is_to_act": {"type": "boolean"},
                        "hole_cards": card_list
                    },
                    "required": [
                        "screen_position",
                        "name",
                        "stack",
                        "bet",
                        "status",
                        "is_hero",
                        "is_button",
                        "is_to_act",
                        "hole_cards"
                    ],
                    "additionalProperties": false
                }
            },
            "uncertain_fields": {"type": "array", "items": {"type": "string"}},
            "notes": {"type": "string"}
        },
        "required": [
            "is_poker_table",
            "game",
            "street",
            "board",
            "pot",
            "pot_includes_current_bets",
            "hero_to_act",
            "call_amount",
            "action_buttons",
            "seats",
            "uncertain_fields",
            "notes"
        ],
        "additionalProperties": false
    })
});

/// Return a clone of [`EXTRACTION_SCHEMA`].
pub fn extraction_schema() -> Value {
    EXTRACTION_SCHEMA.clone()
}

fn map_suit_alias(ch: char) -> Option<char> {
    match ch {
        's' | 'S' | '♠' | '♤' => Some('s'),
        'h' | 'H' | '♥' | '♡' => Some('h'),
        'd' | 'D' | '♦' | '♢' => Some('d'),
        'c' | 'C' | '♣' | '♧' => Some('c'),
        _ => None,
    }
}

/// Return a canonical `"As"`-style card or `None` when it cannot be parsed.
/// Port of `poketext.vision.screenshot_reader.normalize_card`.
pub fn normalize_card(raw: &str) -> Option<String> {
    let mut s = raw.trim().replace(' ', "");
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix("10") {
        s = format!("T{rest}");
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() != 2 {
        return None;
    }
    let rank = chars[0].to_ascii_uppercase();
    let suit = map_suit_alias(chars[1])?;
    let card = format!("{rank}{suit}");
    card_from_str(&card).ok()?;
    Some(card)
}

/// Convenience wrapper over [`normalize_card`] accepting an arbitrary JSON [`Value`]
/// (returns `None` for non-strings such as `Value::Null`, matching Python `normalize_card(None)`).
pub fn normalize_card_value(raw: &Value) -> Option<String> {
    raw.as_str().and_then(normalize_card)
}

pub(crate) fn num(value: Option<&Value>) -> Option<f64> {
    let out = match value? {
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => return None,
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
    };
    if !out.is_finite() || out < 0.0 {
        return None;
    }
    Some(out)
}

pub(crate) fn pos_num(value: Option<&Value>) -> Option<f64> {
    num(value).filter(|&x| x > 0.0)
}

pub(crate) fn is_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|x| x != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub(crate) fn value_to_py_str(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

pub(crate) fn py_repr_str(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        let escaped = s.replace('\\', "\\\\");
        format!("\"{escaped}\"")
    } else {
        let escaped = s.replace('\\', "\\\\").replace('\'', "\\'");
        format!("'{escaped}'")
    }
}

fn py_repr_value(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py_repr_str(s),
        Value::Array(arr) => {
            let items: Vec<String> = arr.iter().map(py_repr_value).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(obj) => serde_json::to_string(obj).unwrap_or_else(|_| "{}".into()),
    }
}

fn clean_name(raw: Option<&Value>, fallback: &str) -> String {
    let raw_str = match raw {
        Some(v) if is_truthy(Some(v)) => value_to_py_str(v),
        _ => String::new(),
    };
    let collapsed = raw_str.split_whitespace().collect::<Vec<_>>().join(" ");
    let chosen = if collapsed.is_empty() {
        fallback
    } else {
        collapsed.as_str()
    };
    chosen.chars().take(32).collect()
}

fn round_bb(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return 0.0;
    }
    if x.abs() >= 1e13 {
        return x;
    }
    let v = ((x + 0.0) * 100.0).round() / 100.0;
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

fn round4(x: f64) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return 0.0;
    }
    if x.abs() >= 1e11 {
        return x;
    }
    let v = ((x + 0.0) * 10_000.0).round() / 10_000.0;
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

fn street_by_board_len(len: usize) -> Option<&'static str> {
    match len {
        0 => Some("preflop"),
        3 => Some("flop"),
        4 => Some("turn"),
        5 => Some("river"),
        _ => None,
    }
}

fn is_known_street(s: &str) -> bool {
    matches!(s, "preflop" | "flop" | "turn" | "river")
}

fn non_empty_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

struct DraftSeat {
    player_id: String,
    controller: &'static str,
    stack_bb: f64,
    hole_cards: String,
    shown_cards: String,
    status: &'static str,
    street_bet_bb: f64,
    bet_bb: f64,
    all_in: bool,
}

impl DraftSeat {
    fn to_value(&self) -> Value {
        json!({
            "player_id": self.player_id,
            "controller": self.controller,
            "stack_bb": self.stack_bb,
            "hole_cards": self.hole_cards,
            "shown_cards": self.shown_cards,
            "status": self.status,
            "street_bet_bb": self.street_bet_bb,
        })
    }
}

/// Map a vision `extraction` JSON object to a Custom Simulator builder draft.
///
/// Returns `{"draft": {...}, "warnings": [...], "uncertain_fields": [...], "notes": str}`
/// with identical keys and warnings to Python `build_builder_draft`.
pub fn build_builder_draft(extraction: &Value, hints: Option<&Value>) -> Result<Value> {
    let empty_map = Map::new();
    let ext = extraction.as_object().unwrap_or(&empty_map);
    let hints_map = hints.and_then(Value::as_object).unwrap_or(&empty_map);
    let mut warnings: Vec<String> = Vec::new();

    if !is_truthy(ext.get("is_poker_table")) {
        return Err(ScreenshotReaderError::new(
            "La imagen no parece una mesa de póker. Probá con una captura más nítida y completa.",
            422,
        ));
    }

    let game = ext
        .get("game")
        .and_then(Value::as_object)
        .unwrap_or(&empty_map);
    let variant = non_empty_str(game.get("variant")).unwrap_or("unknown");
    if matches!(variant, "plo" | "other") {
        warnings.push(format!(
            "La captura parece ser {}, pero el simulador solo modela No-Limit Hold'em.",
            variant.to_uppercase()
        ));
    }
    if game.get("format").and_then(Value::as_str) == Some("tournament") {
        warnings.push(
            "Parece una mesa de torneo: el simulador es de cash game (sin ICM ni estructura de ciegas)."
                .into(),
        );
    }

    // ---- Stakes and unit conversion -------------------------------------------------
    let units = non_empty_str(hints_map.get("stack_units"))
        .or_else(|| non_empty_str(game.get("stack_units")))
        .unwrap_or("unknown");

    let sb_raw = pos_num(hints_map.get("small_blind"))
        .or_else(|| pos_num(game.get("small_blind")))
        .filter(|&s| round4(s) > 0.0);
    let bb_raw = pos_num(hints_map.get("big_blind"))
        .or_else(|| pos_num(game.get("big_blind")))
        .filter(|&b| round4(b) > 0.0 && (1.0 / b).is_finite());
    let ante = if matches!(hints_map.get("ante"), Some(v) if !v.is_null()) {
        num(hints_map.get("ante"))
    } else {
        num(game.get("ante"))
    };
    let straddle = if matches!(hints_map.get("straddle"), Some(v) if !v.is_null()) {
        is_truthy(hints_map.get("straddle"))
    } else {
        is_truthy(game.get("straddle"))
    };

    let (factor, sb, bb): (Option<f64>, f64, f64) = if units == "big_blinds" {
        let resolved_bb = bb_raw.unwrap_or(1.0);
        let resolved_sb = sb_raw.unwrap_or(resolved_bb / 2.0);
        (Some(1.0), resolved_sb, resolved_bb)
    } else if let Some(b) = bb_raw {
        let resolved_sb = sb_raw.unwrap_or(b / 2.0);
        (Some(1.0 / b), resolved_sb, b)
    } else {
        warnings.push(
            "No se pudo leer la ciega grande: los stacks quedan en 100 bb. Cargá el valor de la BB y volvé a analizar."
                .into(),
        );
        (None, 0.5, 1.0)
    };

    let to_bb = |amount: Option<f64>| -> Option<f64> {
        match (amount, factor) {
            (Some(a), Some(f)) => {
                let v = a * f;
                if v.is_finite() {
                    Some(v)
                } else {
                    None
                }
            }
            _ => None,
        }
    };

    // ---- Board ----------------------------------------------------------------------
    let mut used: HashSet<String> = HashSet::new();
    let mut board: Vec<String> = Vec::new();
    if let Some(raw_board) = ext.get("board").and_then(Value::as_array) {
        for raw in raw_board {
            let Some(card) = normalize_card_value(raw) else {
                warnings.push(format!(
                    "Carta del board ilegible ({}): revisala a mano.",
                    py_repr_value(raw)
                ));
                continue;
            };
            if used.contains(&card) {
                warnings.push(format!("Carta repetida en el board ({card})."));
                continue;
            }
            used.insert(card.clone());
            board.push(card);
        }
    }
    let street = if let Some(st) = street_by_board_len(board.len()) {
        st
    } else {
        warnings.push(format!(
            "El board tiene {} cartas legibles; el simulador necesita 0, 3, 4 o 5. Se cargó vacío.",
            board.len()
        ));
        board.clear();
        used.clear();
        "preflop"
    };
    if let Some(seen_street) = ext.get("street").and_then(Value::as_str) {
        if is_known_street(seen_street) && seen_street != street {
            warnings.push(format!(
                "La calle detectada ({seen_street}) no coincide con las cartas del board ({street}); se usa {street}."
            ));
        }
    }

    // ---- Seats at the table (clockwise) ---------------------------------------------
    let raw_seats: Vec<&Map<String, Value>> = ext
        .get("seats")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();

    let mut at_table: Vec<&Map<String, Value>> = raw_seats
        .iter()
        .copied()
        .filter(|s| {
            s.get("status")
                .and_then(Value::as_str)
                .map(|st| AT_TABLE.contains(&st))
                .unwrap_or(false)
        })
        .collect();

    let sitting_out: Vec<&Map<String, Value>> = raw_seats
        .iter()
        .copied()
        .filter(|s| s.get("status").and_then(Value::as_str) == Some("sitting_out"))
        .collect();

    let mut excluded: Vec<String> = sitting_out
        .iter()
        .map(|s| clean_name(s.get("name"), "?"))
        .collect();
    if !sitting_out.is_empty() {
        warnings.push(format!(
            "Se excluyeron {} jugadores ausentes / sit-out: {}.",
            sitting_out.len(),
            excluded.join(", ")
        ));
    }
    if at_table.len() < 2 {
        return Err(ScreenshotReaderError::new(
            "Se detectaron menos de 2 jugadores en la mano: no se puede armar la mesa.",
            422,
        ));
    }
    if at_table.len() > 9 {
        warnings.push("Se detectaron más de 9 jugadores; se usan los primeros 9.".into());
        at_table.truncate(9);
    }

    let n_all = at_table.len();
    let mut hero_all = at_table
        .iter()
        .position(|s| is_truthy(s.get("is_hero")))
        .or_else(|| {
            at_table.iter().position(|s| {
                s.get("hole_cards")
                    .and_then(Value::as_array)
                    .map(|c| c.len() == 2)
                    .unwrap_or(false)
            })
        })
        .unwrap_or_else(|| {
            warnings.push(
                "No se identificó al Hero: se asignó el primer asiento. Corregilo en el builder."
                    .into(),
            );
            0
        });

    let mut btn_all = at_table
        .iter()
        .position(|s| is_truthy(s.get("is_button")))
        .unwrap_or_else(|| {
            warnings.push(
                "No se vio el botón de dealer: se asignó el primer asiento. Corregilo en el builder."
                    .into(),
            );
            0
        });

    // ---- Postflop: keep only players still in the hand ------------------------------
    let mut keep: Vec<usize> = (0..n_all).collect();
    let mut dead_bets = 0.0_f64;
    if street != "preflop" {
        let in_hand: Vec<usize> = (0..n_all)
            .filter(|&i| {
                at_table[i]
                    .get("status")
                    .and_then(Value::as_str)
                    .map(|st| IN_HAND.contains(&st))
                    .unwrap_or(false)
            })
            .collect();
        if in_hand.len() >= 2 {
            let folded: Vec<usize> = (0..n_all).filter(|i| !in_hand.contains(i)).collect();
            if !folded.is_empty() {
                let names: Vec<String> = folded
                    .iter()
                    .map(|&i| clean_name(at_table[i].get("name"), &format!("Asiento {}", i + 1)))
                    .collect();
                warnings.push(format!(
                    "Spot postflop: se excluyeron {} jugadores que ya foldearon ({}). El orden de acción entre los que siguen se mantiene.",
                    folded.len(),
                    names.join(", ")
                ));
                excluded.extend(names);
                for &i in &folded {
                    let b = to_bb(num(at_table[i].get("bet"))).unwrap_or(0.0);
                    if (dead_bets + b).is_finite() {
                        dead_bets += b;
                    }
                }
            }
            let btn_remaining = (0..n_all)
                .map(|k| (btn_all + n_all - k) % n_all)
                .find(|cand| in_hand.contains(cand))
                .unwrap_or(in_hand[0]);
            if !in_hand.contains(&hero_all) {
                warnings.push(
                    "El Hero ya foldeó en esta mano: se asignó Hero al primer jugador restante."
                        .into(),
                );
                hero_all = in_hand[0];
            }
            keep = in_hand;
            btn_all = btn_remaining;
        } else {
            warnings.push(
                "No quedó claro quién sigue en la mano postflop: se cargaron todos los jugadores."
                    .into(),
            );
        }
    }

    let seats_src: Vec<&Map<String, Value>> = keep.iter().map(|&i| at_table[i]).collect();
    let button_seat = keep
        .iter()
        .position(|&i| i == btn_all)
        .expect("btn_all in keep");
    let hero_seat = keep
        .iter()
        .position(|&i| i == hero_all)
        .expect("hero_all in keep");
    let n = seats_src.len();

    // ---- Build seat payloads --------------------------------------------------------
    // Reserve Hero's valid non-board cards first so an earlier villain seat with a
    // hallucinated duplicate card cannot steal the Hero's hole cards.
    let mut hero_hole_resolved = String::new();
    let mut hero_hole_warning: Option<String> = None;
    {
        let hero_src = seats_src[hero_seat];
        let raw_hole = hero_src.get("hole_cards").and_then(Value::as_array);
        let cards: Vec<Option<String>> = raw_hole
            .map(|arr| arr.iter().map(normalize_card_value).collect())
            .unwrap_or_default();
        let valid: Vec<String> = cards.iter().filter_map(|c| c.clone()).collect();
        if cards.len() == 2
            && valid.len() == 2
            && valid[0] != valid[1]
            && !used.contains(&valid[0])
            && !used.contains(&valid[1])
        {
            hero_hole_resolved = format!("{}{}", valid[0], valid[1]);
            used.insert(valid[0].clone());
            used.insert(valid[1].clone());
        } else if !cards.is_empty() {
            let repr = hero_src
                .get("hole_cards")
                .map(py_repr_value)
                .unwrap_or_else(|| "None".into());
            hero_hole_warning = Some(format!(
                "Cartas del Hero ilegibles o repetidas ({repr}): cargalas a mano."
            ));
        }
    }

    let mut seats: Vec<DraftSeat> = Vec::with_capacity(n);
    let mut names_seen: HashSet<String> = HashSet::new();
    for (idx, s) in seats_src.iter().enumerate() {
        let fallback = if idx == hero_seat {
            "Hero".to_string()
        } else {
            format!("Jugador_{}", idx + 1)
        };
        let base = clean_name(s.get("name"), &fallback);
        let mut name = base.clone();
        let mut k = 2usize;
        while names_seen.contains(&name.to_lowercase()) {
            let prefix: String = base.chars().take(29).collect();
            name = format!("{prefix}_{k}");
            k += 1;
        }
        names_seen.insert(name.to_lowercase());

        let stack_bb = to_bb(num(s.get("stack")));
        let bet_bb = to_bb(num(s.get("bet"))).unwrap_or(0.0);
        let mut start_bb = match stack_bb {
            None => {
                if factor.is_some() {
                    warnings.push(format!("Stack ilegible para {name}: se cargó 100 bb."));
                }
                100.0_f64.max(bet_bb)
            }
            Some(st_bb) => {
                let sum = st_bb + bet_bb;
                if sum.is_finite() {
                    sum
                } else {
                    st_bb.max(bet_bb)
                }
            }
        };
        if !start_bb.is_finite() || start_bb < 1.0 {
            warnings.push(format!(
                "{name} figura con {start_bb:.2} bb (all-in en una calle anterior); el simulador exige al menos 1 bb."
            ));
            start_bb = 1.0;
        }

        let mut hole = String::new();
        let mut shown = String::new();
        let raw_hole = s.get("hole_cards").and_then(Value::as_array);
        if idx == hero_seat {
            hole = std::mem::take(&mut hero_hole_resolved);
            if let Some(w) = hero_hole_warning.take() {
                warnings.push(w);
            }
        } else if let Some(arr) = raw_hole.filter(|a| !a.is_empty()) {
            let valid: Vec<String> = arr.iter().filter_map(normalize_card_value).collect();
            if arr.len() == 2
                && valid.len() == 2
                && valid[0] != valid[1]
                && !used.contains(&valid[0])
                && !used.contains(&valid[1])
            {
                shown = format!("{}{}", valid[0], valid[1]);
                used.insert(valid[0].clone());
                used.insert(valid[1].clone());
                warnings.push(format!(
                    "{name} mostró {shown}: queda anotado para el showdown."
                ));
            } else {
                let repr = s
                    .get("hole_cards")
                    .map(py_repr_value)
                    .unwrap_or_else(|| "None".into());
                warnings.push(format!(
                    "Cartas mostradas de {name} ilegibles o repetidas ({repr}): se omitieron."
                ));
            }
        }

        let raw_status = s.get("status").and_then(Value::as_str).unwrap_or("active");
        let status = match raw_status {
            "all_in" => "all_in",
            "folded" => "folded",
            _ => "active",
        };

        seats.push(DraftSeat {
            player_id: name,
            controller: if idx == hero_seat { "human" } else { "manual" },
            stack_bb: round_bb(start_bb),
            hole_cards: hole,
            shown_cards: shown,
            status,
            street_bet_bb: round_bb(bet_bb),
            bet_bb,
            all_in: raw_status == "all_in",
        });
    }

    // ---- Pot at the start of the street ---------------------------------------------
    let mut initial_pot_bb: Option<f64> = None;
    if street != "preflop" {
        let pot_bb = to_bb(num(ext.get("pot")));
        let live_bets: f64 = seats.iter().map(|st| st.bet_bb).sum();
        match pot_bb {
            None => {
                if factor.is_some() {
                    warnings.push(
                        "No se pudo leer el pozo: el simulador usará 6 bb por defecto. Corregilo."
                            .into(),
                    );
                }
            }
            Some(p_bb) => {
                let includes = ext.get("pot_includes_current_bets");
                let mut start_pot = p_bb;
                if includes == Some(&Value::Bool(true)) {
                    start_pot = p_bb - live_bets - dead_bets;
                } else if matches!(includes, None | Some(Value::Null))
                    && (live_bets + dead_bets) > 0.0
                {
                    warnings.push(
                        "No queda claro si el pozo mostrado incluye las apuestas de esta calle; se asumió que no. Revisalo."
                            .into(),
                    );
                }
                if dead_bets > 0.0 {
                    start_pot += dead_bets;
                    warnings.push(format!(
                        "Se sumaron {dead_bets:.2} bb de apuestas de jugadores que foldearon como dinero muerto al pozo."
                    ));
                }
                if !start_pot.is_finite() || start_pot < 0.0 {
                    warnings.push(
                        "El pozo calculado dio negativo; revisá el pozo y las apuestas.".into(),
                    );
                    start_pot = 0.0;
                }
                initial_pot_bb = Some(round_bb(start_pot));
            }
        }
    }

    // ---- Bets to replay by hand on the current street -------------------------------
    let mut pending: Vec<Value> = Vec::new();
    if n >= 2 {
        let (sb_seat, bb_seat, str_seat, first) = if street == "preflop" {
            let sb_s = if n == 2 {
                button_seat
            } else {
                (button_seat + 1) % n
            };
            let bb_s = if n == 2 {
                (button_seat + 1) % n
            } else {
                (button_seat + 2) % n
            };
            if straddle && n >= 4 {
                let str_s = (button_seat + 3) % n;
                (Some(sb_s), Some(bb_s), Some(str_s), (str_s + 1) % n)
            } else {
                (Some(sb_s), Some(bb_s), None, (bb_s + 1) % n)
            }
        } else {
            (None, None, None, (button_seat + 1) % n)
        };
        let sb_bb = factor.map(|f| sb * f).unwrap_or(0.5);
        for k in 0..n {
            let idx = (first + k) % n;
            let st = &seats[idx];
            let bet = st.bet_bb;
            if bet <= 1e-9 {
                continue;
            }
            if Some(idx) == sb_seat && (bet - sb_bb).abs() < 1e-6 {
                continue;
            }
            if Some(idx) == bb_seat && (bet - 1.0).abs() < 1e-6 {
                continue;
            }
            if Some(idx) == str_seat && (bet - 2.0).abs() < 1e-6 {
                continue;
            }
            pending.push(json!({
                "seat": idx,
                "player_id": st.player_id,
                "amount_bb": round_bb(bet),
                "all_in": st.all_in,
            }));
        }
    }

    let hero_to_act = is_truthy(ext.get("hero_to_act"));
    let call_amount_bb = to_bb(num(ext.get("call_amount")));
    if !hero_to_act {
        warnings.push(
            "La captura no parece tomada en tu turno: para comparar con el RTA usá una captura justo antes de actuar."
                .into(),
        );
    } else if let Some(call_bb) = call_amount_bb {
        if !seats.is_empty() {
            let hero_st = &seats[hero_seat];
            let max_bet = seats.iter().map(|st| st.bet_bb).fold(0.0_f64, f64::max);
            let mut expected = (max_bet - hero_st.bet_bb).max(0.0);
            let behind = hero_st.stack_bb - hero_st.bet_bb;
            expected = expected.min(behind.max(0.0));
            if (expected - call_bb).abs() > 0.05 + 0.02 * call_bb {
                warnings.push(format!(
                    "El botón Call indica {call_bb:.2} bb, pero las apuestas leídas dan {expected:.2} bb. Revisá las apuestas de la calle."
                ));
            }
        }
    }

    let seats_json: Vec<Value> = seats.iter().map(DraftSeat::to_value).collect();
    let table_name = clean_name(game.get("table_name"), "");
    let draft_name = if table_name.is_empty() {
        format!("Captura {n}J")
    } else {
        format!("Captura {n}J · {table_name}")
    };

    let action_buttons: Vec<String> = ext
        .get("action_buttons")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(8)
                .map(|b| value_to_py_str(b).chars().take(40).collect::<String>())
                .collect()
        })
        .unwrap_or_default();

    let uncertain_fields: Vec<String> = ext
        .get("uncertain_fields")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(value_to_py_str).collect())
        .unwrap_or_default();

    let notes = ext
        .get("notes")
        .filter(|v| is_truthy(Some(v)))
        .map(value_to_py_str)
        .unwrap_or_default();

    let draft = json!({
        "name": draft_name,
        "small_blind": round4(sb),
        "big_blind": round4(bb),
        "ante": round4(ante.unwrap_or(0.0)),
        "straddle": straddle,
        "deck_mode": "manual",
        "step_mode": false,
        "dynamic_ecosystem": false,
        "advisor_enabled": true,
        "auto_top_up": false,
        "button_seat": button_seat,
        "hero_seat": hero_seat,
        "seats": seats_json,
        "initial_board": board.join(""),
        "initial_pot_bb": initial_pot_bb,
        "street": street,
        "pending_actions": pending,
        "excluded_players": excluded,
        "hero_to_act": hero_to_act,
        "call_amount_bb": call_amount_bb.map(round_bb),
        "action_buttons": action_buttons,
    });

    Ok(json!({
        "draft": draft,
        "warnings": warnings,
        "uncertain_fields": uncertain_fields,
        "notes": notes,
    }))
}
