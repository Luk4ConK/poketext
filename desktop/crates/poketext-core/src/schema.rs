//! Strict API-native data contracts. Port of `poketext/protocol/schema.py`.
//! JSON shape is identical to the Python `to_dict` / `from_dict`.

use std::borrow::Cow;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{PoketextError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Street {
    Preflop,
    Flop,
    Turn,
    River,
}

impl Street {
    pub fn expected_board_len(self) -> usize {
        match self {
            Street::Preflop => 0,
            Street::Flop => 3,
            Street::Turn => 4,
            Street::River => 5,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Street::Preflop => "preflop",
            Street::Flop => "flop",
            Street::Turn => "turn",
            Street::River => "river",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "preflop" => Ok(Street::Preflop),
            "flop" => Ok(Street::Flop),
            "turn" => Ok(Street::Turn),
            "river" => Ok(Street::River),
            _ => Err(PoketextError::InvalidInput(format!("'{s}' is not a valid Street"))),
        }
    }
    pub fn next(self) -> Option<Street> {
        match self {
            Street::Preflop => Some(Street::Flop),
            Street::Flop => Some(Street::Turn),
            Street::Turn => Some(Street::River),
            Street::River => None,
        }
    }
    pub const ALL: [Street; 4] = [Street::Preflop, Street::Flop, Street::Turn, Street::River];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionType {
    Fold,
    Check,
    Call,
    Bet,
    Raise,
    AllIn,
}

impl ActionType {
    pub fn as_str(self) -> &'static str {
        match self {
            ActionType::Fold => "fold",
            ActionType::Check => "check",
            ActionType::Call => "call",
            ActionType::Bet => "bet",
            ActionType::Raise => "raise",
            ActionType::AllIn => "all_in",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "fold" => Ok(ActionType::Fold),
            "check" => Ok(ActionType::Check),
            "call" => Ok(ActionType::Call),
            "bet" => Ok(ActionType::Bet),
            "raise" => Ok(ActionType::Raise),
            "all_in" => Ok(ActionType::AllIn),
            _ => Err(PoketextError::InvalidInput(format!("'{s}' is not a valid ActionType"))),
        }
    }
    pub fn is_aggressive(self) -> bool {
        matches!(self, ActionType::Bet | ActionType::Raise | ActionType::AllIn)
    }
}

fn f(v: Option<&Value>, default: f64) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => default,
    }
}

fn req<'a>(m: &'a Map<String, Value>, k: &str) -> Result<&'a Value> {
    m.get(k).ok_or_else(|| PoketextError::InvalidInput(format!("missing field '{k}'")))
}

fn as_obj(v: &Value) -> Result<&Map<String, Value>> {
    v.as_object().ok_or_else(|| PoketextError::InvalidInput("expected JSON object".into()))
}

fn as_int(v: &Value) -> Result<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|x| x as i64))
            .ok_or_else(|| PoketextError::InvalidInput(format!("invalid int {v}"))),
        Value::String(s) => s.trim().parse().map_err(|_| PoketextError::InvalidInput(format!("invalid int {s:?}"))),
        Value::Bool(b) => Ok(*b as i64),
        _ => Err(PoketextError::InvalidInput(format!("invalid int {v}"))),
    }
}

fn as_str_lossy(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn truthy(v: Option<&Value>, default: bool) -> bool {
    match v {
        None | Some(Value::Null) => {
            if v.is_none() {
                default
            } else {
                false
            }
        }
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|x| x != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActionEvent {
    pub street: Street,
    pub seat: i64,
    pub action: ActionType,
    /// Normalized as total street commitment for bet/raise.
    pub amount: f64,
}

impl ActionEvent {
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "street": self.street.as_str(),
            "seat": self.seat,
            "action": self.action.as_str(),
            "amount": self.amount,
        })
    }
    pub fn from_value(v: &Value) -> Result<Self> {
        let m = as_obj(v)?;
        Ok(Self {
            street: Street::parse(&as_str_lossy(req(m, "street")?))?,
            seat: as_int(req(m, "seat")?)?,
            action: ActionType::parse(&as_str_lossy(req(m, "action")?))?,
            amount: f(m.get("amount"), 0.0),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LegalAction {
    pub action: ActionType,
    pub min_amount: f64,
    pub max_amount: f64,
}

impl LegalAction {
    pub fn new(action: ActionType, min_amount: f64, max_amount: f64) -> Self {
        Self { action, min_amount, max_amount }
    }
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "action": self.action.as_str(),
            "min_amount": self.min_amount,
            "max_amount": self.max_amount,
        })
    }
    pub fn from_value(v: &Value) -> Result<Self> {
        let m = as_obj(v)?;
        let min_amount = f(m.get("min_amount"), 0.0);
        Ok(Self {
            action: ActionType::parse(&as_str_lossy(req(m, "action")?))?,
            min_amount,
            max_amount: f(m.get("max_amount"), min_amount),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeatState {
    pub seat: i64,
    pub player_id: String,
    pub stack: f64,
    pub committed_street: f64,
    pub committed_total: f64,
    pub in_hand: bool,
    pub all_in: bool,
}

impl SeatState {
    pub fn new(seat: i64, player_id: impl Into<String>, stack: f64) -> Self {
        Self {
            seat,
            player_id: player_id.into(),
            stack,
            committed_street: 0.0,
            committed_total: 0.0,
            in_hand: true,
            all_in: false,
        }
    }
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "seat": self.seat,
            "player_id": self.player_id,
            "stack": self.stack,
            "committed_street": self.committed_street,
            "committed_total": self.committed_total,
            "in_hand": self.in_hand,
            "all_in": self.all_in,
        })
    }
    pub fn from_value(v: &Value) -> Result<Self> {
        let m = as_obj(v)?;
        let seat = as_int(req(m, "seat")?)?;
        let committed_street = f(m.get("committed_street"), 0.0);
        Ok(Self {
            seat,
            player_id: m.get("player_id").map(as_str_lossy).unwrap_or_else(|| format!("seat_{seat}")),
            stack: f(Some(req(m, "stack")?), 0.0),
            committed_street,
            committed_total: f(m.get("committed_total"), committed_street),
            in_hand: truthy(m.get("in_hand"), true),
            all_in: truthy(m.get("all_in"), false),
        })
    }
}

/// Canonical structured game state.
#[derive(Debug, Clone, PartialEq)]
pub struct GameState {
    pub hand_id: String,
    pub street: Street,
    pub hero_seat: i64,
    pub button_seat: i64,
    pub hole_cards: [String; 2],
    pub board: Vec<String>,
    pub seats: Vec<SeatState>,
    pub actions: Vec<ActionEvent>,
    pub legal_actions: Vec<LegalAction>,
    pub small_blind: f64,
    pub big_blind: f64,
    pub ante: f64,
    pub rake_pct: f64,
    pub rake_cap: f64,
    pub game_type: String,
    pub time_budget_ms: i64,
    /// Chips in the pot no current seat committed this hand.
    pub dead_money: f64,
}

pub fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

/// Python-style `round(x, n)` (half-to-even is not replicated; values are display-only).
pub fn round_to(x: f64, n: i32) -> f64 {
    let p = 10f64.powi(n);
    (x * p).round() / p
}

impl GameState {
    /// Constructor with Python defaults for optional fields.
    pub fn new(
        hand_id: impl Into<String>,
        street: Street,
        hero_seat: i64,
        button_seat: i64,
        hole_cards: [String; 2],
        board: Vec<String>,
        seats: Vec<SeatState>,
    ) -> Self {
        Self {
            hand_id: hand_id.into(),
            street,
            hero_seat,
            button_seat,
            hole_cards,
            board,
            seats,
            actions: Vec::new(),
            legal_actions: Vec::new(),
            small_blind: 0.5,
            big_blind: 1.0,
            ante: 0.0,
            rake_pct: 0.0,
            rake_cap: 0.0,
            game_type: "nlhe_hu".into(),
            time_budget_ms: 5000,
            dead_money: 0.0,
        }
    }

    pub fn pot(&self) -> f64 {
        round6(self.dead_money + self.seats.iter().map(|s| s.committed_total).sum::<f64>())
    }

    pub fn try_hero(&self) -> Result<&SeatState> {
        self.seats
            .iter()
            .find(|s| s.seat == self.hero_seat)
            .ok_or_else(|| PoketextError::InvalidInput(format!("hero_seat {} not found in seats", self.hero_seat)))
    }

    /// Panics if hero is missing; states built through `from_value` are validated.
    pub fn hero(&self) -> &SeatState {
        self.try_hero().expect("hero seat present")
    }

    pub fn seat(&self, seat_id: i64) -> Option<&SeatState> {
        self.seats.iter().find(|s| s.seat == seat_id)
    }

    pub fn active_seats(&self) -> Vec<&SeatState> {
        self.seats.iter().filter(|s| s.in_hand).collect()
    }

    pub fn is_heads_up_postflop(&self) -> bool {
        self.seats.iter().filter(|s| s.in_hand).count() == 2
    }

    pub fn current_bet(&self) -> f64 {
        self.seats.iter().map(|s| s.committed_street).fold(0.0, f64::max)
    }

    pub fn to_call(&self) -> f64 {
        (round6(self.current_bet() - self.hero().committed_street)).max(0.0)
    }

    pub fn effective_stack(&self) -> f64 {
        let hero_stack = self.hero().stack;
        let opp = self
            .seats
            .iter()
            .filter(|s| s.in_hand && s.seat != self.hero_seat)
            .map(|s| s.stack)
            .fold(None, |acc: Option<f64>, x| Some(acc.map_or(x, |a| a.max(x))));
        match opp {
            None => hero_stack,
            Some(m) => hero_stack.min(m),
        }
    }

    pub fn effective_stack_bb(&self) -> f64 {
        if self.big_blind > 0.0 {
            self.effective_stack() / self.big_blind
        } else {
            0.0
        }
    }

    pub fn hero_is_in_position(&self) -> bool {
        if self.seats.len() == 2 {
            return self.hero_seat == self.button_seat;
        }
        self.postflop_order().last() == Some(&self.hero_seat)
    }

    /// Active seat ids in postflop order (left of BTN first, BTN last).
    pub fn postflop_order(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self.seats.iter().map(|s| s.seat).collect();
        ids.sort_unstable();
        let Some(idx) = ids.iter().position(|&s| s == self.button_seat) else {
            return self.seats.iter().filter(|s| s.in_hand).map(|s| s.seat).collect();
        };
        let mut rotated: Vec<i64> = ids[idx + 1..].to_vec();
        rotated.extend_from_slice(&ids[..=idx]);
        rotated
            .into_iter()
            .filter(|sid| self.seats.iter().any(|s| s.seat == *sid && s.in_hand))
            .collect()
    }

    pub fn position_name(&self, seat_id: i64) -> String {
        self.position_label(seat_id).into_owned()
    }

    /// [`Self::position_name`], allocating only for tables of ten or more seats.
    pub fn position_label(&self, seat_id: i64) -> Cow<'static, str> {
        // Place of a seat among the sorted seat ids.
        let place = |id: i64| {
            let known = self.seats.iter().any(|s| s.seat == id);
            known.then(|| self.seats.iter().filter(|s| s.seat < id).count())
        };
        position_label_at(self.seats.len(), place(self.button_seat), place(seat_id))
    }

    pub fn validate(&self) -> Result<()> {
        if self.board.len() != self.street.expected_board_len() {
            return Err(PoketextError::InvalidInput(format!(
                "Street {} expects {} board cards, got {}",
                self.street.as_str(),
                self.street.expected_board_len(),
                self.board.len()
            )));
        }
        let mut all: Vec<&String> = self.hole_cards.iter().collect();
        all.extend(self.board.iter());
        let mut seen = std::collections::HashSet::new();
        for c in &all {
            if !seen.insert(c.as_str()) {
                let list: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
                return Err(PoketextError::InvalidInput(format!("Duplicate cards detected: {list:?}")));
            }
        }
        if self.big_blind <= 0.0 {
            return Err(PoketextError::InvalidInput("big_blind must be positive".into()));
        }
        self.try_hero()?;
        Ok(())
    }

    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "hand_id": self.hand_id,
            "game_type": self.game_type,
            "street": self.street.as_str(),
            "hero_seat": self.hero_seat,
            "button_seat": self.button_seat,
            "hole_cards": [self.hole_cards[0], self.hole_cards[1]],
            "board": self.board,
            "seats": self.seats.iter().map(|s| s.to_value()).collect::<Vec<_>>(),
            "actions": self.actions.iter().map(|a| a.to_value()).collect::<Vec<_>>(),
            "legal_actions": self.legal_actions.iter().map(|a| a.to_value()).collect::<Vec<_>>(),
            "small_blind": self.small_blind,
            "big_blind": self.big_blind,
            "ante": self.ante,
            "rake_pct": self.rake_pct,
            "rake_cap": self.rake_cap,
            "time_budget_ms": self.time_budget_ms,
            "dead_money": self.dead_money,
        })
    }

    pub fn from_value(v: &Value) -> Result<Self> {
        let m = as_obj(v)?;
        let hole: Vec<String> = req(m, "hole_cards")?
            .as_array()
            .ok_or_else(|| PoketextError::InvalidInput("hole_cards must be a list".into()))?
            .iter()
            .map(as_str_lossy)
            .collect();
        if hole.len() != 2 {
            return Err(PoketextError::InvalidInput("hole_cards must contain exactly 2 cards".into()));
        }
        let list = |k: &str| -> Vec<Value> {
            m.get(k).and_then(|x| x.as_array()).cloned().unwrap_or_default()
        };
        let seats = req(m, "seats")?
            .as_array()
            .ok_or_else(|| PoketextError::InvalidInput("seats must be a list".into()))?
            .iter()
            .map(SeatState::from_value)
            .collect::<Result<Vec<_>>>()?;
        let state = Self {
            hand_id: m.get("hand_id").map(as_str_lossy).unwrap_or_else(|| "hand_0".into()),
            game_type: m.get("game_type").map(as_str_lossy).unwrap_or_else(|| "nlhe_hu".into()),
            street: Street::parse(&as_str_lossy(req(m, "street")?))?,
            hero_seat: as_int(req(m, "hero_seat")?)?,
            button_seat: as_int(req(m, "button_seat")?)?,
            hole_cards: [hole[0].clone(), hole[1].clone()],
            board: list("board").iter().map(as_str_lossy).collect(),
            seats,
            actions: list("actions").iter().map(ActionEvent::from_value).collect::<Result<_>>()?,
            legal_actions: list("legal_actions").iter().map(LegalAction::from_value).collect::<Result<_>>()?,
            small_blind: f(m.get("small_blind"), 0.5),
            big_blind: f(m.get("big_blind"), 1.0),
            ante: f(m.get("ante"), 0.0),
            rake_pct: f(m.get("rake_pct"), 0.0),
            rake_cap: f(m.get("rake_cap"), 0.0),
            time_budget_ms: m.get("time_budget_ms").map(as_int).transpose()?.unwrap_or(5000),
            dead_money: f(m.get("dead_money"), 0.0).max(0.0),
        };
        state.validate()?;
        Ok(state)
    }
}

/// Standard position label for `seat_id` given sorted seat ids and the button.
pub fn position_name_for(sorted_ids: &[i64], button_seat: i64, seat_id: i64) -> String {
    let place = |id: i64| sorted_ids.iter().position(|&s| s == id);
    position_label_at(sorted_ids.len(), place(button_seat), place(seat_id)).into_owned()
}

fn position_label_at(n: usize, button: Option<usize>, seat: Option<usize>) -> Cow<'static, str> {
    let (Some(si), Some(bi)) = (seat, button) else {
        return "UNK".into();
    };
    let rel = (si + n - bi) % n;
    let labels: &[&str] = match n {
        2 => &["BTN", "BB"],
        3 => &["BTN", "SB", "BB"],
        4 => &["BTN", "SB", "BB", "CO"],
        5 => &["BTN", "SB", "BB", "HJ", "CO"],
        6 => &["BTN", "SB", "BB", "UTG", "HJ", "CO"],
        7 => &["BTN", "SB", "BB", "UTG", "LJ", "HJ", "CO"],
        8 => &["BTN", "SB", "BB", "UTG", "UTG+1", "LJ", "HJ", "CO"],
        9 => &["BTN", "SB", "BB", "UTG", "UTG+1", "MP", "LJ", "HJ", "CO"],
        _ => &["BTN", "SB", "BB"],
    };
    match labels.get(rel) {
        Some(&label) => label.into(),
        None => format!("EP{}", rel - 2).into(),
    }
}

/// Ordered string->float map (insertion order preserved, like Python dicts).
pub type StrategyMap = Vec<(String, f64)>;

pub fn strategy_get(m: &StrategyMap, k: &str) -> Option<f64> {
    m.iter().find(|(key, _)| key == k).map(|(_, v)| *v)
}

/// Structured real-time decision output.
#[derive(Debug, Clone, PartialEq)]
pub struct DecisionResponse {
    pub hand_id: String,
    pub recommended_action: ActionType,
    pub amount: f64,
    pub strategy: StrategyMap,
    pub action_evs: StrategyMap,
    pub engine_tier: String,
    pub exploitability_pct_pot: Option<f64>,
    pub iterations: i64,
    pub latency_ms: f64,
    pub metadata: Map<String, Value>,
}

impl DecisionResponse {
    pub fn to_value(&self) -> Value {
        let mut strategy = Map::new();
        for (k, v) in &self.strategy {
            strategy.insert(k.clone(), json_f64(round_to(*v, 6)));
        }
        let mut evs = Map::new();
        for (k, v) in &self.action_evs {
            evs.insert(k.clone(), json_f64(round_to(*v, 6)));
        }
        serde_json::json!({
            "hand_id": self.hand_id,
            "recommended_action": self.recommended_action.as_str(),
            "amount": round_to(self.amount, 4),
            "strategy": strategy,
            "action_evs": evs,
            "engine_tier": self.engine_tier,
            "exploitability_pct_pot": self.exploitability_pct_pot.map(|x| round_to(x, 6)),
            "iterations": self.iterations,
            "latency_ms": round_to(self.latency_ms, 3),
            "metadata": Value::Object(self.metadata.clone()),
        })
    }
}

/// JSON number from f64; non-finite values become null (Python json emits NaN/Infinity, browsers can't parse them).
pub fn json_f64(x: f64) -> Value {
    serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
}

/// Map any GameState to one of the 9 canonical behavioral node keys (port of router.classify_node_key).
pub fn classify_node_key(state: &GameState) -> &'static str {
    if state.street == Street::Preflop {
        let raises = state
            .actions
            .iter()
            .filter(|a| a.street == Street::Preflop && a.action.is_aggressive())
            .count();
        return match raises {
            0 => "preflop_rfi",
            1 => "preflop_vs_open",
            _ => "preflop_vs_3bet",
        };
    }
    let facing = state.to_call() > 1e-9;
    match (state.street, facing) {
        (Street::Flop, true) => "flop_vs_cbet",
        (Street::Flop, false) => "flop_cbet",
        (Street::Turn, true) => "turn_vs_bet",
        (Street::Turn, false) => "turn_barrel",
        (_, true) => "river_vs_bet",
        (_, false) => "river_bet",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let v = serde_json::json!({
            "hand_id": "h1", "street": "flop", "hero_seat": 0, "button_seat": 0,
            "hole_cards": ["As", "Kd"], "board": ["2c", "7h", "9s"],
            "seats": [{"seat": 0, "stack": 98, "committed_street": 0, "committed_total": 2},
                      {"seat": 1, "stack": 96, "committed_street": 4, "committed_total": 6}],
        });
        let s = GameState::from_value(&v).unwrap();
        assert_eq!(s.pot(), 8.0);
        assert_eq!(s.to_call(), 4.0);
        assert_eq!(classify_node_key(&s), "flop_vs_cbet");
        assert!(s.hero_is_in_position());
        assert_eq!(s.position_name(1), "BB");
        let back = GameState::from_value(&s.to_value()).unwrap();
        assert_eq!(back, s);
    }
}
