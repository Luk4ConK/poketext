//! Port of `poketext/server/custom_table.py`: 2-to-9 player custom cash tables and the 100%
//! manual live-hand simulator.
//!
//! - Dynamic 2..9 seats with live add/remove/edit, heterogeneous stacks, blinds, antes,
//!   optional straddle, rake & rake cap (no-flop-no-drop).
//! - Exact multi-way side-pot settlement (no rake on uncalled bets, folded dead money kept).
//! - Per-seat controllers: human, manual, ai_rta and bot archetypes.
//! - Auto deck or manual card entry (hero cards, flop/turn/river, showdown reveal) with strict
//!   duplicate prevention; mid-hand custom starting spots (initial board / pot).
//! - Undo stack, live RTA advisor (hero only, fog-of-war), opponent profiles and persistence of
//!   every hand through [`HandStore`].
//!
//! Every public method returns the exact JSON the Python `serialize_session` returns.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use indexmap::IndexMap;
use std::sync::LazyLock as Lazy;
use parking_lot::Mutex;
use poketext_core::cards::{evaluate_hand, hand_category_name, seeded_rng, Card};
use poketext_core::schema::{
    classify_node_key, ActionEvent, ActionType, GameState, LegalAction, SeatState, Street,
};
use poketext_core::{Decider, HandRecord, HandStore, OpponentModel, PoketextError, Result, TableRecord};
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::Rng;
use serde_json::{json, Map, Value};

use crate::baselines::{bot_for_controller, PokerAgent};
use crate::util::{
    as_obj, card_str, cards_str, choice, fmt_g, get_nn, get_or, jf, jr, parse_card_list, py_bool,
    py_float, py_float_repr, py_int, py_round, py_str, sample, short_hex, strength_bucket, truthy,
    truthy_opt,
};

const STREETS: [Street; 4] = Street::ALL;

pub const VALID_CONTROLLERS: [&str; 8] = [
    "human",
    "manual",
    "ai_rta",
    "bot_tag",
    "bot_lag",
    "bot_calling_station",
    "bot_nit",
    "bot_tilt",
];

fn valid_controllers_repr() -> String {
    let inner: Vec<String> = VALID_CONTROLLERS.iter().map(|c| format!("'{c}'")).collect();
    format!("({})", inner.join(", "))
}

fn is_human_like(ctrl: &str) -> bool {
    ctrl == "human" || ctrl == "manual"
}

fn position_labels(n: usize) -> Vec<String> {
    let t: &[&str] = match n {
        2 => &["BTN", "BB"],
        3 => &["BTN", "SB", "BB"],
        4 => &["BTN", "SB", "BB", "CO"],
        5 => &["BTN", "SB", "BB", "HJ", "CO"],
        6 => &["BTN", "SB", "BB", "UTG", "HJ", "CO"],
        7 => &["BTN", "SB", "BB", "UTG", "LJ", "HJ", "CO"],
        8 => &["BTN", "SB", "BB", "UTG", "UTG+1", "LJ", "HJ", "CO"],
        9 => &["BTN", "SB", "BB", "UTG", "UTG+1", "MP", "LJ", "HJ", "CO"],
        _ => {
            let mut v: Vec<String> = vec!["BTN".into(), "SB".into(), "BB".into()];
            let upper = (n as i64 - 2).max(1);
            for i in 1..upper {
                v.push(format!("EP{i}"));
            }
            return v;
        }
    };
    t.iter().map(|s| s.to_string()).collect()
}

const ECOSYSTEM_POOL: [(&str, &str); 14] = [
    ("Shark_MDQ", "ai_rta"),
    ("Reg_Latam", "bot_tag"),
    ("Agro_BA", "bot_lag"),
    ("Fish_Rec88", "bot_calling_station"),
    ("Nit_Rock99", "bot_nit"),
    ("Tilt_Maniac", "bot_tilt"),
    ("Grinder_CO", "bot_tag"),
    ("Loose_Whale", "bot_calling_station"),
    ("Blitz_3Bet", "bot_lag"),
    ("Solver_BotX", "ai_rta"),
    ("Casual_AR", "bot_calling_station"),
    ("Solid_VPIP", "bot_tag"),
    ("Steam_Pro", "bot_tilt"),
    ("Tight_Ace", "bot_nit"),
];

/// Built-in table presets (Python `CUSTOM_PRESETS`), insertion-ordered.
pub static CUSTOM_PRESETS: Lazy<Value> = Lazy::new(|| {
    let seat = |pid: &str, ctrl: &str, stack: f64| json!({"player_id": pid, "controller": ctrl, "stack_bb": stack});
    json!({
        "live_6max_autopilot": {
            "name": "6-Max En Vivo (Bot Simulador Continuo + RTA)",
            "small_blind": 0.5, "big_blind": 1.0, "ante": 0.0, "straddle": false,
            "rake_pct": 0.05, "rake_cap_bb": 3.0, "deck_mode": "auto",
            "step_mode": true, "dynamic_ecosystem": true, "advisor_enabled": true,
            "auto_top_up": false, "button_seat": 0, "hero_seat": 0,
            "seats": [
                seat("Human_Hero", "human", 100.0),
                seat("Poketext_RTA", "ai_rta", 120.0),
                seat("LAG_Baseline", "bot_lag", 150.0),
                seat("CallingStation_Baseline", "bot_calling_station", 75.0),
                seat("TAG_Baseline", "bot_tag", 105.0),
                seat("Nit_Baseline", "bot_nit", 90.0),
            ],
        },
        "hu_100bb": {
            "name": "Heads-Up 100bb (Humano vs Poketext RTA)",
            "small_blind": 0.5, "big_blind": 1.0, "ante": 0.0, "straddle": false,
            "rake_pct": 0.05, "rake_cap_bb": 3.0, "deck_mode": "auto", "advisor_enabled": true,
            "button_seat": 0, "hero_seat": 0,
            "seats": [seat("Human_Hero", "human", 100.0), seat("Poketext_RTA", "ai_rta", 100.0)],
        },
        "sixmax_mixed": {
            "name": "6-Max Cash Mixto (Stacks Variados + 5% Rake)",
            "small_blind": 0.5, "big_blind": 1.0, "ante": 0.0, "straddle": false,
            "rake_pct": 0.05, "rake_cap_bb": 3.0, "deck_mode": "auto", "advisor_enabled": true,
            "button_seat": 0, "hero_seat": 0,
            "seats": [
                seat("Human_Hero", "human", 100.0),
                seat("Poketext_RTA", "ai_rta", 120.0),
                seat("LAG_Baseline", "bot_lag", 150.0),
                seat("CallingStation_Baseline", "bot_calling_station", 65.0),
                seat("TAG_Baseline", "bot_tag", 100.0),
                seat("Nit_Baseline", "bot_nit", 85.0),
            ],
        },
        "sixmax_manual": {
            "name": "6-Max 100% Manual (Simulador de Mesa Real)",
            "small_blind": 0.5, "big_blind": 1.0, "ante": 0.0, "straddle": false,
            "rake_pct": 0.05, "rake_cap_bb": 3.0, "deck_mode": "manual", "advisor_enabled": true,
            "button_seat": 0, "hero_seat": 0,
            "seats": [
                seat("Hero_MesaReal", "human", 100.0),
                seat("Jugador_SB", "manual", 100.0),
                seat("Jugador_BB", "manual", 115.0),
                seat("Jugador_UTG", "manual", 95.0),
                seat("Jugador_HJ", "manual", 140.0),
                seat("Jugador_CO", "manual", 80.0),
            ],
        },
        "ninemax_fullring": {
            "name": "9-Max Full Ring (100bb + Ante 0.1bb)",
            "small_blind": 0.5, "big_blind": 1.0, "ante": 0.1, "straddle": false,
            "rake_pct": 0.05, "rake_cap_bb": 3.0, "deck_mode": "auto", "advisor_enabled": true,
            "button_seat": 0, "hero_seat": 0,
            "seats": [
                seat("Human_Hero", "human", 100.0),
                seat("Poketext_RTA", "ai_rta", 100.0),
                seat("TAG_Baseline", "bot_tag", 110.0),
                seat("Nit_Baseline", "bot_nit", 90.0),
                seat("CallingStation_Baseline", "bot_calling_station", 55.0),
                seat("LAG_Baseline", "bot_lag", 160.0),
                seat("Reg_MP", "bot_tag", 100.0),
                seat("Loose_LJ", "bot_calling_station", 75.0),
                seat("Agro_CO", "bot_lag", 125.0),
            ],
        },
    })
});

/// Queued seat replacement (Python `pending_replacement` dict).
#[derive(Debug, Clone, PartialEq)]
pub struct Replacement {
    pub player_id: String,
    pub controller: String,
    pub stack_bb: Option<f64>,
}

impl Replacement {
    fn to_value(&self) -> Value {
        json!({"player_id": self.player_id, "controller": self.controller, "stack_bb": self.stack_bb.map(jf)})
    }
}

#[derive(Debug, Clone)]
pub struct CustomSeatRuntime {
    /// Stable identity (Python object identity) used while seats are renumbered.
    uid: u64,
    pub seat: usize,
    pub player_id: String,
    /// human | manual | ai_rta | bot_*
    pub controller: String,
    pub initial_stack_bb: f64,
    pub stack: f64,
    pub committed_street: f64,
    pub committed_total: f64,
    pub in_hand: bool,
    pub all_in: bool,
    pub hole_cards: Option<(Card, Card)>,
    /// Explicitly assigned by the user.
    pub manual_hole_cards: Option<(Card, Card)>,
    pub net_bb_last_hand: f64,
    pub total_net_bb: f64,
    pub last_action_label: String,
    pub sitting_out: bool,
    pub waiting_for_next_hand: bool,
    pub leave_after_hand: bool,
    pub pending_rebuy_bb: f64,
    pub pending_set_stack_bb: Option<f64>,
    pub pending_replacement: Option<Replacement>,
    pub hands_sat_out: i64,
}

impl CustomSeatRuntime {
    /// Stable seat identity across renumbering (audit/test helper; not part of the JSON API).
    #[doc(hidden)]
    pub fn uid(&self) -> u64 {
        self.uid
    }

    fn new(uid: u64, seat: usize, player_id: String, controller: String, stack_bb: f64, bb: f64) -> Self {
        Self {
            uid,
            seat,
            player_id,
            controller,
            initial_stack_bb: stack_bb,
            stack: stack_bb * bb,
            committed_street: 0.0,
            committed_total: 0.0,
            in_hand: true,
            all_in: false,
            hole_cards: None,
            manual_hole_cards: None,
            net_bb_last_hand: 0.0,
            total_net_bb: 0.0,
            last_action_label: String::new(),
            sitting_out: false,
            waiting_for_next_hand: false,
            leave_after_hand: false,
            pending_rebuy_bb: 0.0,
            pending_set_stack_bb: None,
            pending_replacement: None,
            hands_sat_out: 0,
        }
    }
}

#[derive(Debug, Clone)]
struct UndoSnapshot {
    seats: Vec<CustomSeatRuntime>,
    street_idx: usize,
    board: Vec<Card>,
    remaining_deck: Vec<Card>,
    actor: Option<usize>,
    acted_this_street: BTreeSet<usize>,
    acted_at_bet: HashMap<usize, f64>,
    last_raise_delta: f64,
    actions: Vec<ActionEvent>,
    action_logs: Vec<Value>,
    awaiting_cards: Option<String>,
    finished: bool,
    winner_summary: String,
    rake_bb: f64,
    side_pots_summary: Vec<Value>,
    last_ai_telemetry: HashMap<usize, Value>,
    last_acted_seat: Option<usize>,
    last_stack_deltas: HashMap<usize, f64>,
}

#[derive(Debug, Clone)]
pub struct CustomTableSession {
    pub session_id: String,
    pub name: String,
    pub small_blind: f64,
    pub big_blind: f64,
    pub ante: f64,
    pub straddle: bool,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    pub no_flop_no_drop: bool,
    /// "auto" | "manual"
    pub deck_mode: String,
    /// Opponents act one action per `step_simulation` call.
    pub step_mode: bool,
    /// Live room churn (joins/leaves/swaps/rebuys/sit-outs).
    pub dynamic_ecosystem: bool,
    pub advisor_enabled: bool,
    pub auto_top_up: bool,
    pub button_seat: usize,
    pub hero_seat: usize,
    pub hand_number: i64,
    pub seats: Vec<CustomSeatRuntime>,
    pub active_hand_seats: Vec<usize>,
    pub street_idx: usize,
    pub board: Vec<Card>,
    pub preset_board: Vec<Card>,
    pub remaining_deck: Vec<Card>,
    /// Optional custom initial pot for mid-hand setups.
    pub dead_pot_bonus: f64,
    pub actor: Option<usize>,
    pub acted_this_street: BTreeSet<usize>,
    /// Bet level each seat faced when it last acted on this street. Used to determine whether
    /// cumulative short all-ins have reopened raising; absent when the seat has not acted.
    #[doc(hidden)]
    pub acted_at_bet: HashMap<usize, f64>,
    pub last_raise_delta: f64,
    pub actions: Vec<ActionEvent>,
    pub action_logs: Vec<Value>,
    /// None | "hero_cards" | "flop" | "turn" | "river" | "showdown"
    pub awaiting_cards: Option<String>,
    pub finished: bool,
    pub winner_summary: String,
    pub rake_bb: f64,
    pub side_pots_summary: Vec<Value>,
    pub last_advisor_decision: Option<Value>,
    pub last_ai_telemetry: HashMap<usize, Value>,
    pub turn_started: Instant,
    undo_stack: Vec<UndoSnapshot>,
    pub event_seq: i64,
    pub event_feed: VecDeque<Value>,
    pub last_acted_seat: Option<usize>,
    pub last_stack_deltas: HashMap<usize, f64>,
    pub pending_rules: Map<String, Value>,
    pub state_version: i64,
    /// Persisted as the hand_id when replaying an imported hand history (dedup key).
    pub external_hand_id: Option<String>,
    /// Exact chip payout per seat index of the last settled hand (audit helper; empty until a
    /// hand settles in this session's current hand). Not serialized.
    #[doc(hidden)]
    pub last_payouts: Vec<f64>,
    next_uid: u64,
}

impl CustomTableSession {
    pub fn street(&self) -> Street {
        STREETS[self.street_idx.min(3)]
    }

    pub fn game_type(&self) -> &'static str {
        let n = if self.active_hand_seats.is_empty() { self.seats.len() } else { self.active_hand_seats.len() };
        if n <= 2 {
            "nlhe_hu"
        } else if n <= 6 {
            "nlhe_6max"
        } else {
            "nlhe_9max"
        }
    }

    pub fn used_cards(&self) -> HashSet<Card> {
        let mut used: HashSet<Card> = self.board.iter().chain(self.preset_board.iter()).copied().collect();
        for s in &self.seats {
            if let Some((a, b)) = s.hole_cards {
                used.insert(a);
                used.insert(b);
            }
            if let Some((a, b)) = s.manual_hole_cards {
                used.insert(a);
                used.insert(b);
            }
        }
        used
    }

    pub fn position_of(&self, seat_idx: usize) -> String {
        if seat_idx >= self.seats.len() {
            return "?".into();
        }
        let s = &self.seats[seat_idx];
        if !self.active_hand_seats.is_empty() {
            if let Some(my_pos) = self.active_hand_seats.iter().position(|&x| x == seat_idx) {
                let m = self.active_hand_seats.len();
                let labels = position_labels(m);
                let btn_pos = self.active_hand_seats.iter().position(|&x| x == self.button_seat).unwrap_or(0);
                let rel = (my_pos + m - btn_pos) % m;
                return labels.get(rel).cloned().unwrap_or_else(|| "?".into());
            }
            if s.waiting_for_next_hand {
                return "WAIT".into();
            }
            if s.sitting_out {
                return "OUT".into();
            }
        }
        if s.sitting_out {
            return "OUT".into();
        }
        if s.waiting_for_next_hand {
            return "WAIT".into();
        }
        let n = self.seats.len();
        let labels = position_labels(n);
        let rel = (seat_idx + n - (self.button_seat % n)) % n;
        labels.get(rel).cloned().unwrap_or_else(|| "?".into())
    }

    pub fn current_bet(&self) -> f64 {
        self.seats.iter().map(|s| s.committed_street).fold(0.0, f64::max)
    }

    fn raise_reopened(&self, seat_idx: usize) -> bool {
        let Some(&bet_when_acted) = self.acted_at_bet.get(&seat_idx) else {
            return true;
        };
        self.current_bet() - bet_when_acted + 1e-9 >= self.last_raise_delta
    }

    pub fn pot_total(&self) -> f64 {
        py_round(self.dead_pot_bonus + self.seats.iter().map(|s| s.committed_total).sum::<f64>(), 6)
    }

    fn alloc_uid(&mut self) -> u64 {
        self.next_uid += 1;
        self.next_uid
    }

    fn idx_of_uid(&self, uid: u64) -> Option<usize> {
        self.seats.iter().position(|s| s.uid == uid)
    }
}

/// Mutable non-session state (Python `self.rng` and `self._bot_cache`).
struct Ctx {
    rng: StdRng,
    bots: HashMap<(String, usize), Box<dyn PokerAgent>>,
}

struct Inner {
    sessions: IndexMap<String, CustomTableSession>,
    ctx: Ctx,
}

/// Manages customizable 2..9-seat tables, manual simulators and live RTA guidance.
/// Thread-safe (`Send + Sync`): all state lives behind one `parking_lot::Mutex`.
pub struct CustomTableManager {
    ai: Arc<dyn Decider>,
    advisor: Arc<dyn Decider>,
    db: Option<Arc<dyn HandStore>>,
    opponent_model: Option<Arc<dyn OpponentModel>>,
    inner: Mutex<Inner>,
}

fn not_found(sid: &str) -> PoketextError {
    PoketextError::NotFound(format!("'Unknown custom table session_id: {sid}'"))
}

fn sorted_dedup(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v.dedup();
    v
}

fn action_for_legal_check(act: ActionType, to_call: f64, max_commit: f64, cur_bet: f64) -> ActionType {
    match act {
        ActionType::AllIn if to_call > 1e-9 && max_commit <= cur_bet + 1e-9 => ActionType::Call,
        ActionType::AllIn if cur_bet > 1e-9 => ActionType::Raise,
        ActionType::AllIn => ActionType::Bet,
        ActionType::Fold if to_call <= 1e-9 => ActionType::Check,
        other => other,
    }
}

fn key_err(k: &str) -> PoketextError {
    PoketextError::NotFound(format!("'{k}'"))
}

impl CustomTableManager {
    /// `advisor` defaults to `ai`; `opponent_model` defaults to `ai.opponent_model()`.
    /// Python's default seed is 2026 (study manager uses 4242).
    pub fn new(
        ai: Arc<dyn Decider>,
        advisor: Option<Arc<dyn Decider>>,
        opponent_model: Option<Arc<dyn OpponentModel>>,
        db: Option<Arc<dyn HandStore>>,
        seed: u64,
    ) -> Self {
        let advisor = advisor.unwrap_or_else(|| ai.clone());
        let opponent_model = opponent_model.or_else(|| ai.opponent_model());
        Self {
            ai,
            advisor,
            db,
            opponent_model,
            inner: Mutex::new(Inner {
                sessions: IndexMap::new(),
                ctx: Ctx { rng: seeded_rng(seed), bots: HashMap::new() },
            }),
        }
    }

    // ------------------------------------------------------------------ public API

    /// Deep copy of the built-in presets (`/v1/custom-table/presets` -> `{"presets": ...}`).
    pub fn list_presets(&self) -> Value {
        CUSTOM_PRESETS.clone()
    }

    /// Summary of every live session (`/v1/custom-table/sessions` -> `{"sessions": [...]}`).
    pub fn list_sessions(&self) -> Value {
        let g = self.inner.lock();
        Value::Array(
            g.sessions
                .values()
                .map(|sess| {
                    json!({
                        "session_id": sess.session_id,
                        "name": sess.name,
                        "game_type": sess.game_type(),
                        "num_seats": sess.seats.len(),
                        "active_seats": sess.seats.iter().filter(|s| !s.sitting_out).count(),
                        "hand_number": sess.hand_number,
                        "street": sess.street().as_str(),
                        "pot_bb": jr(sess.pot_total() / sess.big_blind, 2),
                        "step_mode": sess.step_mode,
                        "dynamic_ecosystem": sess.dynamic_ecosystem,
                        "finished": sess.finished,
                        "state_version": sess.state_version,
                    })
                })
                .collect(),
        )
    }

    pub fn has_session(&self, session_id: &str) -> bool {
        self.inner.lock().sessions.contains_key(session_id)
    }

    /// Drop a session (Python `manager.sessions.pop(sid, None)`, used by the study service).
    pub fn remove_session(&self, session_id: &str) -> bool {
        self.inner.lock().sessions.shift_remove(session_id).is_some()
    }

    /// Copy of the session's action logs (test / study helper).
    pub fn action_logs(&self, session_id: &str) -> Result<Vec<Value>> {
        let g = self.inner.lock();
        Ok(g.sessions.get(session_id).ok_or_else(|| not_found(session_id))?.action_logs.clone())
    }

    /// Read-only access to the raw session (exact f64 chips, seat identities, payouts) for
    /// invariant audits and property tests. Not part of the JSON API; never on a hot path.
    #[doc(hidden)]
    pub fn inspect_session<R>(&self, session_id: &str, f: impl FnOnce(&CustomTableSession) -> R) -> Result<R> {
        let g = self.inner.lock();
        Ok(f(g.sessions.get(session_id).ok_or_else(|| not_found(session_id))?))
    }

    /// Current actor and the exact legal actions the engine offers it (audit helper).
    #[doc(hidden)]
    pub fn actor_legal_actions(&self, session_id: &str) -> Result<Option<(usize, Vec<LegalAction>)>> {
        let g = self.inner.lock();
        let sess = g.sessions.get(session_id).ok_or_else(|| not_found(session_id))?;
        match (sess.finished, sess.awaiting_cards.as_ref(), sess.actor) {
            (false, None, Some(a)) => Ok(Some((a, self.build_state_for_seat(sess, a)?.legal_actions))),
            _ => Ok(None),
        }
    }

    fn with_session<F>(&self, session_id: &str, f: F) -> Result<Value>
    where
        F: FnOnce(&Self, &mut Ctx, &mut CustomTableSession) -> Result<Value>,
    {
        let mut g = self.inner.lock();
        let Inner { sessions, ctx } = &mut *g;
        let sess = sessions.get_mut(session_id).ok_or_else(|| not_found(session_id))?;
        f(self, ctx, sess)
    }

    pub fn get_session(&self, session_id: &str) -> Result<Value> {
        self.with_session(session_id, |me, _, sess| me.serialize_session(sess))
    }

    /// Create and immediately deal hand #1 of a custom 2..9-player table.
    pub fn create_table(&self, payload: &Value) -> Result<Value> {
        let empty = Map::new();
        let pm = payload.as_object().unwrap_or(&empty);
        let mut cfg: Map<String, Value> = match pm.get("preset").and_then(|v| v.as_str()) {
            Some(k) => CUSTOM_PRESETS.get(k).and_then(|v| v.as_object()).cloned().unwrap_or_default(),
            None => Map::new(),
        };
        for (k, v) in pm {
            if !v.is_null() {
                cfg.insert(k.clone(), v.clone());
            }
        }

        let raw_seats: Vec<Value> = match cfg.get("seats").filter(|v| truthy(v)) {
            Some(Value::Array(a)) => a.clone(),
            Some(other) => return Err(PoketextError::invalid(format!("seats must be a list, got {other}"))),
            None => CUSTOM_PRESETS["sixmax_mixed"]["seats"].as_array().cloned().unwrap_or_default(),
        };
        if !(2..=9).contains(&raw_seats.len()) {
            return Err(PoketextError::invalid(format!("Custom table requires 2 to 9 players, got {}", raw_seats.len())));
        }

        let bb = py_float(get_or(&cfg, "big_blind", &json!(1.0)))?.max(0.01);
        let sb = py_float(get_or(&cfg, "small_blind", &json!(bb * 0.5)))?.max(0.0);
        let ante = py_float(get_or(&cfg, "ante", &json!(0.0)))?.max(0.0);
        let straddle = truthy_opt(cfg.get("straddle"));
        let rake_pct = py_float(get_or(&cfg, "rake_pct", &json!(0.05)))?.clamp(0.0, 0.25);
        let rake_cap_bb = py_float(get_or(&cfg, "rake_cap_bb", &json!(3.0)))?.max(0.0);
        let deck_mode = py_str(get_or(&cfg, "deck_mode", &json!("auto"))).to_lowercase();
        if deck_mode != "auto" && deck_mode != "manual" {
            return Err(PoketextError::invalid("deck_mode must be 'auto' or 'manual'"));
        }

        let preset_board = parse_card_list(cfg.get("initial_board"))?;
        if ![0, 3, 4, 5].contains(&preset_board.len()) {
            return Err(PoketextError::invalid("initial_board must have 0, 3, 4, or 5 cards"));
        }
        let mut used_manual: HashSet<Card> = HashSet::new();
        for c in &preset_board {
            if !used_manual.insert(*c) {
                return Err(PoketextError::invalid("Duplicate cards in initial_board"));
            }
        }

        let mut seats: Vec<CustomSeatRuntime> = Vec::new();
        let mut hero_seat = py_int(get_or(&cfg, "hero_seat", &json!(0)))?;
        let mut uid = 0u64;
        for (idx, sdata) in raw_seats.iter().enumerate() {
            let sd = as_obj(sdata, "seat entry")?;
            let ctrl = py_str(get_or(sd, "controller", &json!("manual"))).to_lowercase();
            if !VALID_CONTROLLERS.contains(&ctrl.as_str()) {
                return Err(PoketextError::invalid(format!(
                    "Invalid controller '{ctrl}'; expected one of {}",
                    valid_controllers_repr()
                )));
            }
            let stack_bb = py_float(get_or(sd, "stack_bb", &json!(100.0)))?.max(1.0);
            let hc = parse_card_list(sd.get("hole_cards"))?;
            let manual_hc = if !hc.is_empty() {
                if hc.len() != 2 || hc[0] == hc[1] {
                    return Err(PoketextError::invalid(format!("Seat {idx} hole_cards must be 2 distinct cards")));
                }
                if used_manual.contains(&hc[0]) || used_manual.contains(&hc[1]) {
                    return Err(PoketextError::invalid(format!("Seat {idx} hole_cards collide with another assigned card")));
                }
                used_manual.extend(hc.iter().copied());
                Some((hc[0], hc[1]))
            } else {
                None
            };
            let pid = match sd.get("player_id").filter(|v| truthy(v)) {
                Some(v) => py_str(v).trim().to_string(),
                None => format!("Player_{}", idx + 1),
            };
            if truthy_opt(sd.get("is_hero")) {
                hero_seat = idx as i64;
            }
            uid += 1;
            let mut seat = CustomSeatRuntime::new(uid, idx, pid, ctrl, stack_bb, bb);
            seat.manual_hole_cards = manual_hc;
            seat.sitting_out = truthy_opt(sd.get("sitting_out"));
            seats.push(seat);
        }

        let n = seats.len() as i64;
        let button_seat = py_int(get_or(&cfg, "button_seat", &json!(0)))?.rem_euclid(n) as usize;
        let hero_seat = hero_seat.rem_euclid(n) as usize;
        let sid = match cfg.get("session_id").filter(|v| truthy(v)) {
            Some(v) => py_str(v),
            None => format!("ctbl_{}", short_hex(8)),
        };
        let name = py_str(get_or(&cfg, "name", &json!(format!("Mesa Custom {n}-Max"))));

        let sess = CustomTableSession {
            session_id: sid.clone(),
            name,
            small_blind: sb,
            big_blind: bb,
            ante,
            straddle,
            rake_pct,
            rake_cap_bb,
            no_flop_no_drop: true,
            deck_mode,
            step_mode: truthy_opt(cfg.get("step_mode")),
            dynamic_ecosystem: truthy_opt(cfg.get("dynamic_ecosystem")),
            advisor_enabled: cfg.get("advisor_enabled").map(truthy).unwrap_or(true),
            auto_top_up: truthy_opt(cfg.get("auto_top_up")),
            button_seat,
            hero_seat,
            hand_number: 0,
            seats,
            active_hand_seats: Vec::new(),
            street_idx: 0,
            board: Vec::new(),
            preset_board,
            remaining_deck: Vec::new(),
            dead_pot_bonus: 0.0,
            actor: None,
            acted_this_street: BTreeSet::new(),
            acted_at_bet: HashMap::new(),
            last_raise_delta: 1.0,
            actions: Vec::new(),
            action_logs: Vec::new(),
            awaiting_cards: None,
            finished: false,
            winner_summary: String::new(),
            rake_bb: 0.0,
            side_pots_summary: Vec::new(),
            last_advisor_decision: None,
            last_ai_telemetry: HashMap::new(),
            turn_started: Instant::now(),
            undo_stack: Vec::new(),
            event_seq: 0,
            event_feed: VecDeque::new(),
            last_acted_seat: None,
            last_stack_deltas: HashMap::new(),
            pending_rules: Map::new(),
            state_version: 0,
            external_hand_id: cfg.get("external_hand_id").filter(|v| truthy(v)).map(py_str),
            last_payouts: Vec::new(),
            next_uid: uid,
        };
        let initial_pot_bb = get_nn(&cfg, "initial_pot_bb").map(py_float).transpose()?;

        let mut g = self.inner.lock();
        let Inner { sessions, ctx } = &mut *g;
        sessions.insert(sid.clone(), sess);
        let sess = sessions.get_mut(&sid).expect("just inserted");
        if let Some(db) = &self.db {
            db.upsert_table(&TableRecord {
                table_id: sid.clone(),
                game_type: sess.game_type().into(),
                small_blind: sb,
                big_blind: bb,
                ante,
                rake_pct,
                rake_cap_bb,
                no_flop_no_drop: true,
            })?;
        }
        self.start_hand(ctx, sess, false, initial_pot_bb)?;
        self.serialize_session(sess)
    }

    pub fn next_hand(&self, session_id: &str, payload: Option<&Value>) -> Result<Value> {
        let empty = Map::new();
        let opts = payload.and_then(|p| p.as_object()).unwrap_or(&empty);
        self.with_session(session_id, |me, ctx, sess| {
            if let Some(dm) = opts.get("deck_mode").and_then(|v| v.as_str()) {
                if dm == "auto" || dm == "manual" {
                    sess.deck_mode = dm.to_string();
                }
            }
            if let Some(v) = opts.get("step_mode") {
                sess.step_mode = truthy(v);
            }
            if let Some(v) = opts.get("advisor_enabled") {
                sess.advisor_enabled = truthy(v);
            }
            if let Some(v) = opts.get("auto_top_up") {
                sess.auto_top_up = truthy(v);
            }
            if let Some(v) = opts.get("rake_pct") {
                sess.rake_pct = py_float(v)?.clamp(0.0, 0.25);
            }
            if let Some(v) = opts.get("ante") {
                sess.ante = py_float(v)?.max(0.0);
            }
            if let Some(v) = opts.get("straddle") {
                sess.straddle = truthy(v);
            }
            for s in sess.seats.iter_mut() {
                s.manual_hole_cards = None;
            }
            sess.preset_board = parse_card_list(opts.get("initial_board"))?;
            if let Some(Value::Object(sc)) = opts.get("seat_cards") {
                let mut used: HashSet<Card> = sess.preset_board.iter().copied().collect();
                for (k, v) in sc {
                    let idx = py_int(&Value::String(k.clone()))?;
                    let n = sess.seats.len() as i64;
                    let real = if idx < 0 { idx + n } else { idx };
                    if real < 0 || real >= n {
                        return Err(PoketextError::invalid("list index out of range"));
                    }
                    let hc = parse_card_list(Some(v))?;
                    if hc.len() == 2 && hc[0] != hc[1] && !used.contains(&hc[0]) && !used.contains(&hc[1]) {
                        sess.seats[real as usize].manual_hole_cards = Some((hc[0], hc[1]));
                        used.extend(hc.iter().copied());
                    }
                }
            }
            let mut rotate = opts.get("rotate_button").map(truthy).unwrap_or(true);
            if let Some(b) = get_nn(opts, "button_seat") {
                sess.button_seat = py_int(b)?.rem_euclid(sess.seats.len() as i64) as usize;
                rotate = false;
            }
            let raw_ip = get_nn(opts, "initial_pot_bb").map(py_float).transpose()?;
            me.start_hand(ctx, sess, rotate, raw_ip)?;
            me.serialize_session(sess)
        })
    }

    /// Dynamically add a player seat (up to 9) without interrupting an active hand.
    pub fn add_player(&self, session_id: &str, payload: &Value) -> Result<Value> {
        let empty = Map::new();
        let p = payload.as_object().unwrap_or(&empty);
        self.with_session(session_id, |me, ctx, sess| {
            me.add_player_in(ctx, sess, p)?;
            me.serialize_session(sess)
        })
    }

    /// Remove a seat (minimum 2). Mid-hand (and `redeal=false`) it is queued as leave-after-hand.
    pub fn remove_player(&self, session_id: &str, seat_idx: i64, redeal: bool, fold_if_acting: bool) -> Result<Value> {
        self.with_session(session_id, |me, ctx, sess| {
            me.remove_player_in(ctx, sess, seat_idx, redeal, fold_if_acting)?;
            me.serialize_session(sess)
        })
    }

    /// Toggle sit-out live without stopping the active hand.
    pub fn set_sit_out(&self, session_id: &str, seat_idx: i64, sitting_out: bool, fold_if_acting: bool) -> Result<Value> {
        self.with_session(session_id, |me, ctx, sess| {
            me.set_sit_out_in(ctx, sess, seat_idx, sitting_out, fold_if_acting)?;
            me.serialize_session(sess)
        })
    }

    /// Add chips or set a stack live (`apply_mode`: "next_hand" | "immediate").
    pub fn rebuy_player(
        &self,
        session_id: &str,
        seat_idx: i64,
        add_bb: Option<f64>,
        set_stack_bb: Option<f64>,
        apply_mode: &str,
    ) -> Result<Value> {
        self.with_session(session_id, |me, _ctx, sess| {
            me.rebuy_in(sess, seat_idx, add_bb, set_stack_bb, apply_mode)?;
            me.serialize_session(sess)
        })
    }

    /// Swap the player occupying a seat without stopping the table.
    pub fn swap_player(
        &self,
        session_id: &str,
        seat_idx: i64,
        player_id: &str,
        controller: Option<&str>,
        stack_bb: Option<f64>,
        apply_mode: &str,
    ) -> Result<Value> {
        self.with_session(session_id, |me, ctx, sess| {
            me.swap_in(ctx, sess, seat_idx, player_id, controller, stack_bb, apply_mode)?;
            me.serialize_session(sess)
        })
    }

    /// Atomic non-blocking live mutation endpoint (rules, update/swap/remove/add seats).
    /// The result carries an extra `applied_changes` list.
    pub fn live_patch(&self, session_id: &str, payload: &Value) -> Result<Value> {
        let empty = Map::new();
        let p = payload.as_object().unwrap_or(&empty);
        self.with_session(session_id, |me, ctx, sess| {
            let default_mode = py_str(get_or(p, "apply_mode", &json!("next_hand"))).to_lowercase();
            let mut changes: Vec<String> = Vec::new();

            if let Some(Value::Object(rules)) = p.get("rules") {
                if !rules.is_empty() {
                    changes.extend(me.apply_rules(sess, rules, &default_mode)?);
                }
            }

            let list = |k: &str| -> Vec<Value> {
                match p.get(k) {
                    Some(Value::Array(a)) => a.clone(),
                    _ => Vec::new(),
                }
            };

            for item in list("update_seats") {
                let Some(item) = item.as_object() else { continue };
                let idx = Self::resolve_seat_idx(sess, item)?;
                let mode = py_str(get_or(item, "apply_mode", &json!(default_mode))).to_lowercase();
                if let Some(v) = item.get("player_id") {
                    let pid = py_str(v).trim().to_string();
                    if !pid.is_empty() {
                        sess.seats[idx].player_id = pid.clone();
                        changes.push(format!("seat[{idx}].player_id={pid}"));
                    }
                }
                if let Some(v) = get_nn(item, "controller") {
                    let ctrl = py_str(v).to_lowercase();
                    if !VALID_CONTROLLERS.contains(&ctrl.as_str()) {
                        return Err(PoketextError::invalid(format!("Invalid controller: '{ctrl}'")));
                    }
                    sess.seats[idx].controller = ctrl.clone();
                    changes.push(format!("seat[{idx}].controller={ctrl}"));
                }
                if truthy_opt(item.get("is_hero")) {
                    sess.hero_seat = idx;
                    changes.push(format!("hero_seat={idx}"));
                }
                if let Some(v) = get_nn(item, "stack_bb") {
                    me.rebuy_in(sess, idx as i64, None, Some(py_float(v)?), &mode)?;
                    changes.push(format!("seat[{idx}].stack_bb={}({mode})", py_str(v)));
                } else if let Some(v) = get_nn(item, "add_bb") {
                    me.rebuy_in(sess, idx as i64, Some(py_float(v)?), None, &mode)?;
                    changes.push(format!("seat[{idx}].add_bb={}({mode})", py_str(v)));
                }
                if let Some(v) = get_nn(item, "sitting_out") {
                    me.set_sit_out_in(ctx, sess, idx as i64, truthy(v), truthy_opt(item.get("fold_if_acting")))?;
                    changes.push(format!("seat[{idx}].sitting_out={}", py_bool(truthy(v))));
                }
                if let Some(v) = get_nn(item, "leave_after_hand") {
                    if truthy(v) {
                        me.remove_player_in(ctx, sess, idx as i64, false, truthy_opt(item.get("fold_if_acting")))?;
                    } else if let Some(s) = sess.seats.get_mut(idx) {
                        s.leave_after_hand = false;
                    }
                    changes.push(format!("seat[{idx}].leave_after_hand={}", py_bool(truthy(v))));
                }
            }

            for item in list("swap_seats") {
                let Some(item) = item.as_object() else { continue };
                let idx = Self::resolve_seat_idx(sess, item)?;
                let mode = py_str(get_or(item, "apply_mode", &json!(default_mode))).to_lowercase();
                let pid = py_str(item.get("player_id").ok_or_else(|| key_err("player_id"))?);
                let ctrl = item.get("controller").filter(|v| truthy(v)).map(py_str);
                let stack = get_nn(item, "stack_bb").map(py_float).transpose()?;
                me.swap_in(ctx, sess, idx as i64, &pid, ctrl.as_deref(), stack, &mode)?;
                changes.push(format!("seat[{idx}].swap={pid}({mode})"));
            }

            let mut resolved: Vec<(usize, bool)> = Vec::new();
            for entry in list("remove_seats") {
                if let Some(e) = entry.as_object() {
                    resolved.push((Self::resolve_seat_idx(sess, e)?, truthy_opt(e.get("fold_if_acting"))));
                } else {
                    let idx = py_int(&entry)?;
                    if idx < 0 || idx as usize >= sess.seats.len() {
                        return Err(PoketextError::invalid(format!("Invalid seat index: {idx}")));
                    }
                    resolved.push((idx as usize, false));
                }
            }
            resolved.sort_by_key(|x| std::cmp::Reverse(x.0));
            for (idx, fold_act) in resolved {
                me.remove_player_in(ctx, sess, idx as i64, false, fold_act)?;
                changes.push(format!("remove_seat[{idx}]"));
            }

            for item in list("add_players") {
                let Some(item) = item.as_object() else { continue };
                let mut add_cfg = item.clone();
                add_cfg.insert("redeal".into(), json!(false));
                me.add_player_in(ctx, sess, &add_cfg)?;
                changes.push(format!("add_player={}", py_str(get_or(&add_cfg, "player_id", &json!("auto")))));
            }

            if !sess.finished && sess.awaiting_cards.is_none() {
                if !sess.step_mode {
                    me.advance_turns(ctx, sess)?;
                } else {
                    me.refresh_advisor(sess)?;
                }
            }
            Self::touch(sess);
            let mut out = me.serialize_session(sess)?;
            out["applied_changes"] = json!(changes);
            Ok(out)
        })
    }

    /// Edit name, controller, stack, sit-out, hero flag, or assign exact hero cards live.
    pub fn update_player(&self, session_id: &str, seat_idx: i64, payload: &Value) -> Result<Value> {
        let empty = Map::new();
        let p = payload.as_object().unwrap_or(&empty);
        self.with_session(session_id, |me, ctx, sess| {
            if seat_idx < 0 || seat_idx as usize >= sess.seats.len() {
                return Err(PoketextError::invalid(format!("Invalid seat index: {seat_idx}")));
            }
            let si = seat_idx as usize;
            let apply_mode = py_str(get_or(p, "apply_mode", &json!("immediate"))).to_lowercase();

            if let Some(v) = p.get("player_id") {
                let new_pid = py_str(v).trim().to_string();
                if !new_pid.is_empty() {
                    let old_pid = std::mem::replace(&mut sess.seats[si].player_id, new_pid.clone());
                    if new_pid != old_pid {
                        Self::push_event(sess, "seat_edit", format!("Asiento #{}: {old_pid} renombrado a {new_pid}", si + 1), Some(si), 0.0);
                    }
                }
            }
            if let Some(v) = p.get("controller") {
                let ctrl = py_str(v).to_lowercase();
                if !VALID_CONTROLLERS.contains(&ctrl.as_str()) {
                    return Err(PoketextError::invalid(format!("Invalid controller: '{ctrl}'")));
                }
                sess.seats[si].controller = ctrl;
            }
            if let Some(v) = get_nn(p, "stack_bb") {
                let new_bb = py_float(v)?.max(1.0);
                if apply_mode == "next_hand" && sess.seats[si].in_hand && !sess.finished {
                    me.rebuy_in(sess, seat_idx, None, Some(new_bb), "next_hand")?;
                } else {
                    let bb = sess.big_blind;
                    let finished_or_fresh = sess.finished || sess.actions.is_empty();
                    let s = &mut sess.seats[si];
                    let old_bb = s.stack / bb;
                    s.initial_stack_bb = new_bb;
                    if finished_or_fresh {
                        s.stack = (new_bb * bb - s.committed_total).max(0.0);
                    } else {
                        s.stack = new_bb * bb;
                        s.all_in = s.stack <= 1e-9;
                    }
                    let new_now = s.stack / bb;
                    let pid = s.player_id.clone();
                    if (new_now - old_bb).abs() > 1e-4 {
                        Self::push_event(
                            sess,
                            "rebuy",
                            format!("{pid} stack actualizado ({old_bb:.1} → {new_now:.1} bb)"),
                            Some(si),
                            py_round(new_now - old_bb, 2),
                        );
                    }
                }
            } else if let Some(v) = get_nn(p, "add_bb") {
                me.rebuy_in(sess, seat_idx, Some(py_float(v)?), None, &apply_mode)?;
            }

            if let Some(v) = get_nn(p, "sitting_out") {
                me.set_sit_out_in(ctx, sess, seat_idx, truthy(v), false)?;
            }
            if truthy_opt(p.get("is_hero")) {
                sess.hero_seat = si;
            }

            if p.contains_key("hole_cards") {
                if si != sess.hero_seat && !sess.finished {
                    return Err(PoketextError::invalid(
                        "No se pueden asignar ni ver cartas de rivales durante una mano activa",
                    ));
                }
                let hc = parse_card_list(p.get("hole_cards"))?;
                if hc.is_empty() {
                    sess.seats[si].manual_hole_cards = None;
                    if sess.deck_mode == "manual" {
                        sess.seats[si].hole_cards = None;
                    }
                } else {
                    if hc.len() != 2 || hc[0] == hc[1] {
                        return Err(PoketextError::invalid("hole_cards must contain 2 distinct cards"));
                    }
                    let public: HashSet<Card> = sess.board.iter().chain(sess.preset_board.iter()).copied().collect();
                    if public.contains(&hc[0]) || public.contains(&hc[1]) {
                        return Err(PoketextError::invalid("Assigned hole cards collide with board cards"));
                    }
                    Self::reclaim_hidden_cards(ctx, sess, &hc, Some(si))?;
                    sess.seats[si].manual_hole_cards = Some((hc[0], hc[1]));
                    sess.seats[si].hole_cards = Some((hc[0], hc[1]));
                    sess.remaining_deck.retain(|c| !hc.contains(c));
                }
            }

            let hero_has_cards = sess.seats.get(sess.hero_seat).map(|h| h.hole_cards.is_some()).unwrap_or(false);
            if sess.awaiting_cards.as_deref() == Some("hero_cards") && hero_has_cards {
                sess.awaiting_cards = None;
                me.advance_turns(ctx, sess)?;
            } else if !sess.finished && sess.awaiting_cards.is_none() {
                me.advance_turns(ctx, sess)?;
            }
            Self::touch(sess);
            me.serialize_session(sess)
        })
    }

    /// Update live simulation options & rules (step_mode, ecosystem, advisor, blinds/rake...).
    pub fn update_options(&self, session_id: &str, payload: &Value) -> Result<Value> {
        let empty = Map::new();
        let p = payload.as_object().unwrap_or(&empty);
        self.with_session(session_id, |me, ctx, sess| {
            let mode = py_str(get_or(p, "apply_mode", &json!("next_hand"))).to_lowercase();
            me.apply_rules(sess, p, &mode)?;
            if !sess.finished && sess.awaiting_cards.is_none() {
                if !sess.step_mode {
                    me.advance_turns(ctx, sess)?;
                } else {
                    me.refresh_advisor(sess)?;
                }
            }
            Self::touch(sess);
            me.serialize_session(sess)
        })
    }

    /// Advance the table by exactly one opponent/bot decision (or start the next hand).
    pub fn step_simulation(&self, session_id: &str, auto_next_hand: bool, simulate_manual: bool) -> Result<Value> {
        self.with_session(session_id, |me, ctx, sess| {
            me.step_in(ctx, sess, auto_next_hand, simulate_manual)?;
            me.serialize_session(sess)
        })
    }

    /// Manual hero cards, manual flop/turn/river, or auto-deal of the pending street.
    pub fn set_cards(&self, session_id: &str, payload: &Value) -> Result<Value> {
        let empty = Map::new();
        let p = payload.as_object().unwrap_or(&empty);
        self.with_session(session_id, |me, ctx, sess| {
            me.set_cards_in(ctx, sess, p)?;
            me.serialize_session(sess)
        })
    }

    /// Apply an action for the current human/manual actor (optional seat guard & timing tell).
    pub fn apply_action(
        &self,
        session_id: &str,
        action: &str,
        amount: f64,
        advisor_enabled: Option<bool>,
        decision_time_ms: Option<f64>,
        expected_seat: Option<i64>,
    ) -> Result<Value> {
        self.with_session(session_id, |me, ctx, sess| {
            if let Some(a) = advisor_enabled {
                sess.advisor_enabled = a;
            }
            let Some(actor) = sess.actor else { return me.serialize_session(sess) };
            if sess.finished || sess.awaiting_cards.is_some() {
                return me.serialize_session(sess);
            }
            if let Some(es) = expected_seat {
                if actor as i64 != es {
                    return Err(PoketextError::invalid(format!(
                        "Seat mismatch: expected actor seat {es}, but current actor is seat {actor}"
                    )));
                }
            }
            let act = ActionType::parse(&action.to_lowercase())?;
            let state = me.build_state_for_seat(sess, actor)?;
            let effective_action = action_for_legal_check(
                act,
                (sess.current_bet() - sess.seats[actor].committed_street).max(0.0),
                sess.seats[actor].committed_street + sess.seats[actor].stack,
                sess.current_bet(),
            );
            if !state.legal_actions.iter().any(|la| la.action == effective_action) {
                return Err(PoketextError::invalid(format!("Illegal action '{}' for seat {}", act.as_str(), actor)));
            }
            let snap = Self::make_undo_snapshot(sess);
            sess.undo_stack.push(snap);
            if sess.undo_stack.len() > 40 {
                sess.undo_stack.remove(0);
            }
            let decision_ms = match decision_time_ms {
                Some(d) => d.max(0.0),
                None => sess.turn_started.elapsed().as_secs_f64() * 1000.0,
            };
            me.execute_action(ctx, sess, actor, act, amount, decision_ms)?;
            me.advance_turns(ctx, sess)?;
            Self::touch(sess);
            me.serialize_session(sess)
        })
    }

    /// Revert the table to before the last manual/human action.
    pub fn undo(&self, session_id: &str) -> Result<Value> {
        self.with_session(session_id, |me, _ctx, sess| {
            let Some(snap) = sess.undo_stack.pop() else { return me.serialize_session(sess) };
            Self::restore_undo_snapshot(sess, snap);
            me.refresh_advisor(sess)?;
            Self::touch(sess);
            me.serialize_session(sess)
        })
    }

    /// Reveal manual opponent cards at showdown (or auto-fill) and settle the pots.
    pub fn resolve_showdown(&self, session_id: &str, payload: &Value) -> Result<Value> {
        let empty = Map::new();
        let p = payload.as_object().unwrap_or(&empty);
        self.with_session(session_id, |me, ctx, sess| {
            me.resolve_showdown_in(ctx, sess, p)?;
            me.serialize_session(sess)
        })
    }

    /// Route a `/v1/custom-table/<route>` POST body exactly like api.py does.
    /// Missing `session_id` / `seat` -> `NotFound` (Python `KeyError` -> 404); other errors -> 400.
    pub fn dispatch(&self, route: &str, payload: &Value) -> Result<Value> {
        let route = route.trim_start_matches("/v1/custom-table/").trim_matches('/');
        let empty = Map::new();
        let p = payload.as_object().unwrap_or(&empty);
        let sid = || p.get("session_id").map(py_str).ok_or_else(|| key_err("session_id"));
        let seat = || p.get("seat").ok_or_else(|| key_err("seat")).and_then(py_int);
        let opt_f = |k: &str| get_nn(p, k).map(py_float).transpose();
        let mode = || py_str(get_or(p, "apply_mode", &json!("next_hand")));
        match route {
            "create" => self.create_table(payload),
            "next-hand" => self.next_hand(&sid()?, Some(payload)),
            "action" => {
                let action = py_str(p.get("action").ok_or_else(|| key_err("action"))?);
                let amount = p.get("amount").map(py_float).transpose()?.unwrap_or(0.0);
                let adv = get_nn(p, "advisor_enabled").map(truthy);
                let expected = get_nn(p, "expected_seat").map(py_int).transpose()?;
                self.apply_action(&sid()?, &action, amount, adv, opt_f("decision_time_ms")?, expected)
            }
            "step" => self.step_simulation(
                &sid()?,
                truthy_opt(p.get("auto_next_hand")),
                truthy_opt(p.get("simulate_manual")),
            ),
            "options" => self.update_options(&sid()?, payload),
            "live-patch" => self.live_patch(&sid()?, payload),
            "undo" => self.undo(&sid()?),
            "cards" => self.set_cards(&sid()?, payload),
            "showdown" => self.resolve_showdown(&sid()?, payload),
            "players/add" => self.add_player(&sid()?, payload),
            "players/remove" => self.remove_player(
                &sid()?,
                seat()?,
                truthy_opt(p.get("redeal")),
                truthy_opt(p.get("fold_if_acting")),
            ),
            "players/sit-out" => self.set_sit_out(
                &sid()?,
                seat()?,
                p.get("sitting_out").map(truthy).unwrap_or(true),
                truthy_opt(p.get("fold_if_acting")),
            ),
            "players/rebuy" => self.rebuy_player(&sid()?, seat()?, opt_f("add_bb")?, opt_f("set_stack_bb")?, &mode()),
            "players/swap" => {
                let pid = py_str(p.get("player_id").ok_or_else(|| key_err("player_id"))?);
                let ctrl = p.get("controller").filter(|v| truthy(v)).map(py_str);
                self.swap_player(&sid()?, seat()?, &pid, ctrl.as_deref(), opt_f("stack_bb")?, &mode())
            }
            "players/update" => self.update_player(&sid()?, seat()?, payload),
            other => Err(PoketextError::NotFound(format!("Unknown route: /v1/custom-table/{other}"))),
        }
    }

    // ------------------------------------------------------------------ internals

    fn touch(sess: &mut CustomTableSession) {
        sess.state_version += 1;
    }

    fn check_seat(sess: &CustomTableSession, seat_idx: i64) -> Result<usize> {
        if seat_idx < 0 || seat_idx as usize >= sess.seats.len() {
            return Err(PoketextError::invalid(format!("Invalid seat index: {seat_idx}")));
        }
        Ok(seat_idx as usize)
    }

    fn resolve_seat_idx(sess: &CustomTableSession, item: &Map<String, Value>) -> Result<usize> {
        if let Some(v) = get_nn(item, "seat") {
            return Self::check_seat(sess, py_int(v)?);
        }
        let match_pid = item.get("match_player_id").filter(|v| truthy(v)).map(py_str).unwrap_or_default();
        let match_pid = match_pid.trim();
        if !match_pid.is_empty() {
            return sess
                .seats
                .iter()
                .find(|s| s.player_id == match_pid)
                .map(|s| s.seat)
                .ok_or_else(|| PoketextError::invalid(format!("Unknown match_player_id: '{match_pid}'")));
        }
        Err(PoketextError::invalid("Missing 'seat' or 'match_player_id'"))
    }

    fn sync_db_table(&self, sess: &CustomTableSession) -> Result<()> {
        if let Some(db) = &self.db {
            db.upsert_table(&TableRecord {
                table_id: sess.session_id.clone(),
                game_type: sess.game_type().into(),
                small_blind: sess.small_blind,
                big_blind: sess.big_blind,
                ante: sess.ante,
                rake_pct: sess.rake_pct,
                rake_cap_bb: sess.rake_cap_bb,
                no_flop_no_drop: true,
            })?;
        }
        Ok(())
    }

    fn push_event(sess: &mut CustomTableSession, kind: &str, text: String, seat: Option<usize>, delta_bb: f64) {
        sess.event_seq += 1;
        let valid = seat.filter(|&s| s < sess.seats.len());
        let entry = json!({
            "seq": sess.event_seq,
            "kind": kind,
            "hand_number": sess.hand_number,
            "street": sess.street().as_str(),
            "seat": seat,
            "player_id": valid.map(|s| sess.seats[s].player_id.clone()),
            "position": valid.map(|s| sess.position_of(s)),
            "delta_bb": jr(delta_bb, 2),
            "stack_after_bb": valid.map(|s| jr(sess.seats[s].stack / sess.big_blind, 2)),
            "pot_bb": jr(sess.pot_total() / sess.big_blind, 2),
            "text": text,
        });
        sess.event_feed.push_back(entry);
        if sess.event_feed.len() > 40 {
            sess.event_feed.pop_front();
        }
    }

    fn add_player_in(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, p: &Map<String, Value>) -> Result<()> {
        if sess.seats.len() >= 9 {
            return Err(PoketextError::invalid("Maximum of 9 seats reached"));
        }
        let ctrl = py_str(get_or(p, "controller", &json!("manual"))).to_lowercase();
        if !VALID_CONTROLLERS.contains(&ctrl.as_str()) {
            return Err(PoketextError::invalid(format!("Invalid controller: '{ctrl}'")));
        }
        let stack_bb = py_float(get_or(p, "stack_bb", &json!(100.0)))?.max(1.0);
        let new_idx = sess.seats.len();
        let pid = match p.get("player_id").filter(|v| truthy(v)) {
            Some(v) => py_str(v).trim().to_string(),
            None => format!("Jugador_{}", new_idx + 1),
        };
        let hc = parse_card_list(p.get("hole_cards"))?;
        let manual_hc = if !hc.is_empty() {
            let used = sess.used_cards();
            if hc.len() != 2 || hc[0] == hc[1] || used.contains(&hc[0]) || used.contains(&hc[1]) {
                return Err(PoketextError::invalid("Invalid or duplicate hole_cards for new player"));
            }
            Some((hc[0], hc[1]))
        } else {
            None
        };
        let sit_out = truthy_opt(p.get("sitting_out"));
        let redeal = truthy_opt(p.get("redeal"));
        let wait_next = !sess.finished && !redeal && !sit_out;

        let uid = sess.alloc_uid();
        let mut seat = CustomSeatRuntime::new(uid, new_idx, pid.clone(), ctrl, stack_bb, sess.big_blind);
        seat.in_hand = false;
        seat.manual_hole_cards = manual_hc;
        seat.sitting_out = sit_out;
        seat.waiting_for_next_hand = wait_next;
        seat.last_action_label = if sit_out {
            "Sit-Out".into()
        } else if wait_next {
            "Próx. mano".into()
        } else {
            String::new()
        };
        sess.seats.push(seat);
        sess.undo_stack.clear();
        let suffix = if wait_next { " · entra en próxima mano" } else { "" };
        Self::push_event(
            sess,
            "seat_join",
            format!("{pid} se sentó en Asiento #{} ({stack_bb:.1} bb){suffix}", new_idx + 1),
            Some(new_idx),
            0.0,
        );
        Self::touch(sess);
        if redeal {
            self.start_hand(ctx, sess, false, None)?;
        }
        Ok(())
    }

    fn remove_seat_now(sess: &mut CustomTableSession, seat_idx: usize) -> String {
        let removed = sess.seats.remove(seat_idx);
        for (i, s) in sess.seats.iter_mut().enumerate() {
            s.seat = i;
        }
        let n = sess.seats.len().max(1);
        if sess.button_seat == seat_idx {
            sess.button_seat = seat_idx % n;
        } else if sess.button_seat > seat_idx {
            sess.button_seat -= 1;
        }
        if sess.hero_seat == seat_idx {
            sess.hero_seat = 0;
        } else if sess.hero_seat > seat_idx {
            sess.hero_seat -= 1;
        }
        sess.active_hand_seats = sess
            .active_hand_seats
            .iter()
            .filter(|&&i| i != seat_idx)
            .map(|&i| if i > seat_idx { i - 1 } else { i })
            .collect();
        sess.acted_this_street = sess.acted_this_street.iter().copied()
            .filter(|&i| i != seat_idx)
            .map(|i| if i > seat_idx { i - 1 } else { i })
            .collect();
        sess.acted_at_bet = sess.acted_at_bet.drain()
            .filter(|(i, _)| *i != seat_idx)
            .map(|(i, bet)| (if i > seat_idx { i - 1 } else { i }, bet))
            .collect();
        // Keep per-seat maps aligned with the renumbered seats.
        let remap = |m: &mut HashMap<usize, Value>| {
            *m = m
                .drain()
                .filter(|(k, _)| *k != seat_idx)
                .map(|(k, v)| (if k > seat_idx { k - 1 } else { k }, v))
                .collect();
        };
        remap(&mut sess.last_ai_telemetry);
        sess.undo_stack.clear();
        removed.player_id
    }

    fn remove_player_in(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, seat_idx: i64, redeal: bool, fold_if_acting: bool) -> Result<()> {
        let si = Self::check_seat(sess, seat_idx)?;
        if sess.seats.len() <= 2 {
            return Err(PoketextError::invalid("Table requires at least 2 players"));
        }
        if !redeal && !sess.finished {
            let staying = sess.seats.iter().filter(|s| !s.leave_after_hand && s.seat != si).count();
            if staying < 2 {
                return Err(PoketextError::invalid("Table must keep at least 2 players for the next hand"));
            }
            sess.seats[si].leave_after_hand = true;
            let pid = sess.seats[si].player_id.clone();
            Self::push_event(sess, "seat_leave_queued", format!("{pid} dejará la mesa al terminar la mano"), Some(si), 0.0);
            if fold_if_acting && sess.actor == Some(si) && sess.seats[si].in_hand && sess.awaiting_cards.is_none() {
                let act = if sess.current_bet() > sess.seats[si].committed_street + 1e-9 { ActionType::Fold } else { ActionType::Check };
                self.execute_action(ctx, sess, si, act, 0.0, 0.0)?;
                self.advance_turns(ctx, sess)?;
            }
            Self::touch(sess);
            return Ok(());
        }
        let pid = Self::remove_seat_now(sess, si);
        Self::push_event(sess, "seat_leave", format!("{pid} dejó la mesa"), None, 0.0);
        Self::touch(sess);
        if redeal {
            self.start_hand(ctx, sess, false, None)?;
        }
        Ok(())
    }

    fn set_sit_out_in(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, seat_idx: i64, sitting_out: bool, fold_if_acting: bool) -> Result<()> {
        let si = Self::check_seat(sess, seat_idx)?;
        sess.seats[si].sitting_out = sitting_out;
        if sitting_out {
            let finished = sess.finished;
            let s = &mut sess.seats[si];
            s.waiting_for_next_hand = false;
            if !s.in_hand || finished {
                s.last_action_label = "Sit-Out".into();
            }
            let suffix = if s.in_hand && !finished { " (al cierre)" } else { "" };
            let pid = s.player_id.clone();
            Self::push_event(sess, "sit_out", format!("{pid} pasó a Sit-Out{suffix}"), Some(si), 0.0);
            if fold_if_acting && !sess.finished && sess.actor == Some(si) && sess.seats[si].in_hand && sess.awaiting_cards.is_none() {
                let act = if sess.current_bet() > sess.seats[si].committed_street + 1e-9 { ActionType::Fold } else { ActionType::Check };
                self.execute_action(ctx, sess, si, act, 0.0, 0.0)?;
                self.advance_turns(ctx, sess)?;
            }
        } else {
            let finished = sess.finished;
            let s = &mut sess.seats[si];
            s.hands_sat_out = 0;
            if !finished && !s.in_hand {
                s.waiting_for_next_hand = true;
                s.last_action_label = "Próx. mano".into();
            } else if s.last_action_label == "Sit-Out" {
                s.last_action_label = String::new();
            }
            let suffix = if s.waiting_for_next_hand { " (entra próxima mano)" } else { "" };
            let pid = s.player_id.clone();
            Self::push_event(sess, "sit_in", format!("{pid} vuelve a la mesa{suffix}"), Some(si), 0.0);
        }
        Self::touch(sess);
        Ok(())
    }

    fn rebuy_in(&self, sess: &mut CustomTableSession, seat_idx: i64, add_bb: Option<f64>, set_stack_bb: Option<f64>, apply_mode: &str) -> Result<()> {
        let si = Self::check_seat(sess, seat_idx)?;
        if add_bb.is_none() && set_stack_bb.is_none() {
            return Err(PoketextError::invalid("rebuy_player requires 'add_bb' or 'set_stack_bb'"));
        }
        let mode = if apply_mode.is_empty() { "next_hand".to_string() } else { apply_mode.to_lowercase() };
        let immediate = mode == "immediate" || sess.finished || !sess.seats[si].in_hand;
        let bb = sess.big_blind;

        if immediate {
            let finished = sess.finished;
            let s = &mut sess.seats[si];
            let old_bb = s.stack / bb;
            if let Some(t) = set_stack_bb {
                let target_bb = t.max(0.0);
                s.stack = py_round(target_bb * bb, 4);
                if target_bb >= 1.0 {
                    s.initial_stack_bb = target_bb;
                }
                s.pending_set_stack_bb = None;
                s.pending_rebuy_bb = 0.0;
            }
            if let Some(delta) = add_bb {
                s.stack = py_round((s.stack + delta * bb).max(0.0), 4);
                s.pending_rebuy_bb = 0.0;
            }
            if s.in_hand && !finished {
                s.all_in = s.stack <= 1e-9;
            }
            let new_bb = s.stack / bb;
            let delta_bb = py_round(new_bb - old_bb, 2);
            let pid = s.player_id.clone();
            sess.last_stack_deltas.insert(si, delta_bb);
            sess.undo_stack.clear();
            Self::push_event(sess, "rebuy", format!("{pid} ajusta stack en vivo ({old_bb:.1} → {new_bb:.1} bb)"), Some(si), delta_bb);
            if !sess.finished && sess.awaiting_cards.is_none() {
                self.refresh_advisor(sess)?;
            }
        } else {
            let s = &mut sess.seats[si];
            let msg = if let Some(t) = set_stack_bb {
                let v = t.max(1.0);
                s.pending_set_stack_bb = Some(v);
                s.pending_rebuy_bb = 0.0;
                format!("{} fijará stack a {v:.1} bb en próxima mano", s.player_id)
            } else {
                s.pending_rebuy_bb = py_round(s.pending_rebuy_bb + add_bb.unwrap_or(0.0), 3);
                format!("{} recarga {:+.1} bb programada (próx. mano)", s.player_id, s.pending_rebuy_bb)
            };
            Self::push_event(sess, "rebuy_queued", msg, Some(si), 0.0);
        }
        Self::touch(sess);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn swap_in(
        &self,
        ctx: &mut Ctx,
        sess: &mut CustomTableSession,
        seat_idx: i64,
        player_id: &str,
        controller: Option<&str>,
        stack_bb: Option<f64>,
        apply_mode: &str,
    ) -> Result<()> {
        let si = Self::check_seat(sess, seat_idx)?;
        let new_pid = player_id.trim().to_string();
        if new_pid.is_empty() {
            return Err(PoketextError::invalid("swap_player requires non-empty 'player_id'"));
        }
        let new_ctrl = controller.filter(|c| !c.is_empty()).unwrap_or(&sess.seats[si].controller).to_lowercase();
        if !VALID_CONTROLLERS.contains(&new_ctrl.as_str()) {
            return Err(PoketextError::invalid(format!("Invalid controller: '{new_ctrl}'")));
        }
        let new_stack_bb = stack_bb.map(|x| x.max(1.0));
        let mode = if apply_mode.is_empty() { "next_hand".to_string() } else { apply_mode.to_lowercase() };
        let immediate = mode == "immediate" || sess.finished || !sess.seats[si].in_hand;
        let bb = sess.big_blind;
        if immediate {
            let finished = sess.finished;
            let s = &mut sess.seats[si];
            let old_pid = std::mem::replace(&mut s.player_id, new_pid.clone());
            s.controller = new_ctrl.clone();
            s.total_net_bb = 0.0;
            s.net_bb_last_hand = 0.0;
            s.leave_after_hand = false;
            s.pending_replacement = None;
            s.hands_sat_out = 0;
            if let Some(nb) = new_stack_bb {
                s.initial_stack_bb = nb;
                s.stack = py_round(nb * bb, 4);
                if s.in_hand && !finished {
                    s.all_in = s.stack <= 1e-9;
                }
            }
            let stack_now = s.stack / bb;
            sess.undo_stack.clear();
            Self::push_event(
                sess,
                "seat_swap",
                format!("Asiento #{}: {old_pid} → {new_pid} ({new_ctrl}, {stack_now:.1} bb)", si + 1),
                Some(si),
                0.0,
            );
            if !sess.finished && sess.awaiting_cards.is_none() {
                self.advance_turns(ctx, sess)?;
            }
        } else {
            let s = &mut sess.seats[si];
            s.pending_replacement = Some(Replacement { player_id: new_pid.clone(), controller: new_ctrl, stack_bb: new_stack_bb });
            s.leave_after_hand = false;
            let old = s.player_id.clone();
            Self::push_event(
                sess,
                "seat_swap_queued",
                format!("Asiento #{}: {new_pid} relevará a {old} en próxima mano", si + 1),
                Some(si),
                0.0,
            );
        }
        Self::touch(sess);
        Ok(())
    }

    fn set_rule(sess: &mut CustomTableSession, k: &str, v: &Value) {
        let f = v.as_f64().unwrap_or(0.0);
        let b = truthy(v);
        match k {
            "small_blind" => sess.small_blind = f,
            "big_blind" => sess.big_blind = f,
            "ante" => sess.ante = f,
            "straddle" => sess.straddle = b,
            "rake_pct" => sess.rake_pct = f,
            "rake_cap_bb" => sess.rake_cap_bb = f,
            "no_flop_no_drop" => sess.no_flop_no_drop = b,
            _ => {}
        }
    }

    fn rule_value_repr(v: &Value) -> String {
        match v {
            Value::Bool(b) => py_bool(*b).into(),
            Value::Number(n) => py_float_repr(n.as_f64().unwrap_or(0.0)),
            other => py_str(other),
        }
    }

    fn apply_rules(&self, sess: &mut CustomTableSession, rules: &Map<String, Value>, apply_mode: &str) -> Result<Vec<String>> {
        let mut changes = Vec::new();
        if let Some(v) = rules.get("name") {
            let name = py_str(v).trim().to_string();
            if !name.is_empty() {
                sess.name = name;
                changes.push(format!("name={}", sess.name));
            }
        }
        if let Some(v) = rules.get("step_mode") {
            sess.step_mode = truthy(v);
            changes.push(format!("step_mode={}", py_bool(sess.step_mode)));
        }
        if let Some(v) = rules.get("dynamic_ecosystem") {
            sess.dynamic_ecosystem = truthy(v);
            changes.push(format!("dynamic_ecosystem={}", py_bool(sess.dynamic_ecosystem)));
        }
        if let Some(v) = rules.get("advisor_enabled") {
            sess.advisor_enabled = truthy(v);
            changes.push(format!("advisor_enabled={}", py_bool(sess.advisor_enabled)));
        }
        if let Some(v) = rules.get("auto_top_up") {
            sess.auto_top_up = truthy(v);
            changes.push(format!("auto_top_up={}", py_bool(sess.auto_top_up)));
        }
        if let Some(v) = rules.get("deck_mode") {
            let dm = py_str(v).to_lowercase();
            if dm == "auto" || dm == "manual" {
                sess.deck_mode = dm;
                changes.push(format!("deck_mode={}", sess.deck_mode));
            }
        }
        if let Some(v) = rules.get("hero_autopilot") {
            let hs = sess.hero_seat;
            if hs < sess.seats.len() {
                let auto = truthy(v);
                sess.seats[hs].controller = if auto { "ai_rta".into() } else { "human".into() };
                let needs_cards = auto && sess.seats[hs].hole_cards.is_none() && sess.seats[hs].in_hand && sess.remaining_deck.len() >= 2;
                if needs_cards {
                    let a = sess.remaining_deck.pop().expect("len checked");
                    let b = sess.remaining_deck.pop().expect("len checked");
                    sess.seats[hs].hole_cards = Some((a, b));
                    if sess.awaiting_cards.as_deref() == Some("hero_cards") {
                        sess.awaiting_cards = None;
                    }
                }
                changes.push(format!("hero_autopilot={}", py_bool(sess.seats[hs].controller == "ai_rta")));
            }
        }

        let structural = ["small_blind", "big_blind", "ante", "straddle", "rake_pct", "rake_cap_bb", "no_flop_no_drop"];
        let mut patch: Vec<(String, Value)> = Vec::new();
        for k in structural {
            if let Some(v) = get_nn(rules, k) {
                let val = match k {
                    "big_blind" => jf(py_float(v)?.max(0.01)),
                    "small_blind" | "ante" | "rake_cap_bb" => jf(py_float(v)?.max(0.0)),
                    "rake_pct" => jf(py_float(v)?.clamp(0.0, 0.25)),
                    _ => Value::Bool(truthy(v)),
                };
                patch.push((k.to_string(), val));
            }
        }
        if !patch.is_empty() {
            let immediate = apply_mode.to_lowercase() == "immediate" || sess.finished;
            if immediate {
                for (k, v) in &patch {
                    Self::set_rule(sess, k, v);
                    sess.pending_rules.remove(k);
                    changes.push(format!("{k}={}", Self::rule_value_repr(v)));
                }
                sess.last_raise_delta = sess.last_raise_delta.max(sess.big_blind);
                self.sync_db_table(sess)?;
                let text = format!(
                    "Reglas actualizadas en vivo: SB/BB {}/{} · Ante {} · Rake {:.1}%",
                    fmt_g(sess.small_blind, 6),
                    fmt_g(sess.big_blind, 6),
                    fmt_g(sess.ante, 6),
                    sess.rake_pct * 100.0
                );
                Self::push_event(sess, "table_rule", text, None, 0.0);
            } else {
                for (k, v) in &patch {
                    sess.pending_rules.insert(k.clone(), v.clone());
                    changes.push(format!("queued:{k}={}", Self::rule_value_repr(v)));
                }
                let keys: Vec<&str> = patch.iter().map(|(k, _)| k.as_str()).collect();
                Self::push_event(
                    sess,
                    "table_rule_queued",
                    format!("Cambio de reglas programado para próxima mano ({})", keys.join(", ")),
                    None,
                    0.0,
                );
            }
        }
        Ok(changes)
    }

    fn bot_decide(&self, ctx: &mut Ctx, controller: &str, seat: usize, state: &GameState) -> Result<poketext_core::schema::DecisionResponse> {
        let bot = ctx
            .bots
            .entry((controller.to_string(), seat))
            .or_insert_with(|| bot_for_controller(controller, seat));
        bot.act(state)
    }

    fn step_in(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, auto_next_hand: bool, simulate_manual: bool) -> Result<()> {
        if sess.finished {
            if auto_next_hand {
                self.start_hand(ctx, sess, true, None)?;
            }
            return Ok(());
        }
        if let Some(aw) = sess.awaiting_cards.clone() {
            if simulate_manual && matches!(aw.as_str(), "hero_cards" | "flop" | "turn" | "river") {
                let mut p = Map::new();
                p.insert("target".into(), json!(aw));
                p.insert("auto_deal".into(), json!(true));
                return self.set_cards_in(ctx, sess, &p);
            }
            if simulate_manual && aw == "showdown" {
                let mut p = Map::new();
                p.insert("auto_fill".into(), json!(true));
                return self.resolve_showdown_in(ctx, sess, &p);
            }
            return Ok(());
        }
        let Some(actor) = sess.actor else { return Ok(()) };

        let ctrl = sess.seats[actor].controller.clone();
        let is_bot = !is_human_like(&ctrl);
        let can_auto_sim_manual = simulate_manual && ctrl == "manual";
        if !is_bot && !can_auto_sim_manual {
            self.refresh_advisor(sess)?;
            return Ok(());
        }

        if sess.seats[actor].hole_cards.is_none() {
            let used = sess.used_cards();
            let avail: Vec<Card> = (0..52u8).filter(|c| !used.contains(c)).collect();
            let picked = sample(&mut ctx.rng, &avail, 2)?;
            sess.seats[actor].hole_cards = Some((picked[0], picked[1]));
            sess.remaining_deck.retain(|c| !picked.contains(c));
        }

        let state = self.build_state_for_seat(sess, actor)?;
        let dec = if ctrl == "ai_rta" {
            self.ai.decide(&state)?
        } else {
            let bot_ctrl = if is_bot { ctrl.as_str() } else { "bot_tag" };
            self.bot_decide(ctx, bot_ctrl, actor, &state)?
        };
        let dv = dec.to_value();
        sess.last_ai_telemetry.insert(actor, dv.clone());
        if actor == sess.hero_seat && sess.advisor_enabled {
            sess.last_advisor_decision = Some(dv);
        }
        self.execute_action(ctx, sess, actor, dec.recommended_action, dec.amount, dec.latency_ms)?;

        if sess.dynamic_ecosystem && !sess.finished && sess.awaiting_cards.is_none() {
            self.maybe_run_midhand_ecosystem(ctx, sess)?;
        }

        if !sess.finished && sess.awaiting_cards.is_none() {
            if let Some(nxt) = sess.actor {
                if nxt == sess.hero_seat && is_human_like(&sess.seats[nxt].controller) {
                    sess.turn_started = Instant::now();
                    self.refresh_advisor(sess)?;
                }
            }
        }
        Self::touch(sess);
        Ok(())
    }

    fn pick_ecosystem_player(ctx: &mut Ctx, sess: &CustomTableSession) -> Result<(String, String)> {
        let seated: HashSet<&str> = sess.seats.iter().map(|s| s.player_id.as_str()).collect();
        let available: Vec<(&str, &str)> = ECOSYSTEM_POOL.iter().copied().filter(|(n, _)| !seated.contains(n)).collect();
        if !available.is_empty() {
            let (n, c) = *choice(&mut ctx.rng, &available)?;
            return Ok((n.to_string(), c.to_string()));
        }
        let (base, ctrl) = *choice(&mut ctx.rng, &ECOSYSTEM_POOL)?;
        let suffix: i64 = ctx.rng.gen_range(10..=99);
        Ok((format!("{base}_{suffix}"), ctrl.to_string()))
    }

    fn maybe_run_midhand_ecosystem(&self, ctx: &mut Ctx, sess: &mut CustomTableSession) -> Result<()> {
        if ctx.rng.gen::<f64>() > 0.14 {
            return Ok(());
        }
        if sess.seats.len() < 9 && ctx.rng.gen::<f64>() < 0.45 {
            let (pid, ctrl) = Self::pick_ecosystem_player(ctx, sess)?;
            let stack_bb = *choice(&mut ctx.rng, &[50.0, 65.0, 80.0, 100.0, 115.0, 130.0, 150.0])?;
            let mut p = Map::new();
            p.insert("player_id".into(), json!(pid));
            p.insert("controller".into(), json!(ctrl));
            p.insert("stack_bb".into(), json!(stack_bb));
            p.insert("redeal".into(), json!(false));
            return self.add_player_in(ctx, sess, &p);
        }
        let folded: Vec<usize> = sess
            .seats
            .iter()
            .filter(|s| s.seat != sess.hero_seat && !s.in_hand && !s.sitting_out && !s.waiting_for_next_hand && !s.leave_after_hand)
            .map(|s| s.seat)
            .collect();
        if folded.is_empty() {
            return Ok(());
        }
        let opp = *choice(&mut ctx.rng, &folded)?;
        let roll: f64 = ctx.rng.gen();
        if roll < 0.45 && sess.seats[opp].stack < 140.0 * sess.big_blind {
            let add_bb = *choice(&mut ctx.rng, &[20.0, 25.0, 40.0, 50.0])?;
            self.rebuy_in(sess, opp as i64, Some(add_bb), None, "immediate")?;
        } else if roll < 0.72 && sess.seats.len() > 3 {
            let staying = sess.seats.iter().filter(|x| !x.leave_after_hand && x.seat != opp).count();
            if staying >= 3 {
                self.remove_player_in(ctx, sess, opp as i64, false, false)?;
            }
        } else {
            let active_remaining = sess.seats.iter().filter(|x| !x.sitting_out && x.seat != opp).count();
            if active_remaining >= 3 {
                self.set_sit_out_in(ctx, sess, opp as i64, true, false)?;
            }
        }
        Ok(())
    }

    fn run_ecosystem_between_hands(ctx: &mut Ctx, sess: &mut CustomTableSession) -> Result<()> {
        let bb = sess.big_blind;
        // 1. Long-sitting-out opponents either return or leave.
        let uids: Vec<u64> = sess.seats.iter().map(|s| s.uid).collect();
        for uid in uids {
            let Some(i) = sess.idx_of_uid(uid) else { continue };
            if i == sess.hero_seat || !sess.seats[i].sitting_out {
                continue;
            }
            if sess.seats[i].hands_sat_out >= 2 {
                if sess.seats.len() > 3 && ctx.rng.gen::<f64>() < 0.45 {
                    let pid = Self::remove_seat_now(sess, i);
                    Self::push_event(sess, "seat_leave", format!("{pid} dejó la mesa tras Sit-Out"), None, 0.0);
                } else {
                    sess.seats[i].sitting_out = false;
                    sess.seats[i].hands_sat_out = 0;
                    let pid = sess.seats[i].player_id.clone();
                    Self::push_event(sess, "sit_in", format!("{pid} vuelve al juego"), Some(i), 0.0);
                }
            }
        }

        // 2. Busted or short opponents (<20bb) rebuy or get swapped.
        for i in 0..sess.seats.len() {
            if i == sess.hero_seat || sess.seats[i].sitting_out {
                continue;
            }
            if sess.seats[i].stack < 20.0 * bb {
                if ctx.rng.gen::<f64>() < 0.50 {
                    let (new_pid, new_ctrl) = Self::pick_ecosystem_player(ctx, sess)?;
                    let new_bb = *choice(&mut ctx.rng, &[60.0, 80.0, 100.0, 120.0, 150.0])?;
                    let s = &mut sess.seats[i];
                    let old_pid = std::mem::replace(&mut s.player_id, new_pid.clone());
                    s.controller = new_ctrl;
                    s.initial_stack_bb = new_bb;
                    s.stack = new_bb * bb;
                    s.total_net_bb = 0.0;
                    s.net_bb_last_hand = 0.0;
                    Self::push_event(sess, "seat_swap", format!("{old_pid} salió short · entra {new_pid} ({new_bb:.0} bb)"), Some(i), 0.0);
                } else {
                    let target_bb = *choice(&mut ctx.rng, &[80.0, 100.0, 120.0])?;
                    let s = &mut sess.seats[i];
                    let old_bb = s.stack / bb;
                    s.initial_stack_bb = target_bb;
                    s.stack = target_bb * bb;
                    let pid = s.player_id.clone();
                    Self::push_event(
                        sess,
                        "rebuy",
                        format!("{pid} recarga ({old_bb:.1} → {target_bb:.0} bb)"),
                        Some(i),
                        py_round(target_bb - old_bb, 2),
                    );
                }
            }
        }

        // 3. Organic random churn (0-1 room event per hand boundary).
        let roll: f64 = ctx.rng.gen();
        let non_hero: Vec<usize> = (0..sess.seats.len()).filter(|&i| i != sess.hero_seat).collect();
        if roll < 0.28 && sess.seats.len() < 9 {
            let (pid, ctrl) = Self::pick_ecosystem_player(ctx, sess)?;
            let stack_bb = *choice(&mut ctx.rng, &[50.0, 75.0, 100.0, 125.0, 160.0])?;
            let new_idx = sess.seats.len();
            let uid = sess.alloc_uid();
            sess.seats.push(CustomSeatRuntime::new(uid, new_idx, pid.clone(), ctrl, stack_bb, bb));
            Self::push_event(sess, "seat_join", format!("{pid} se incorporó a la mesa ({stack_bb:.0} bb)"), Some(new_idx), 0.0);
        } else if roll < 0.48 && sess.seats.len() > 3 && !non_hero.is_empty() {
            let leaver = *choice(&mut ctx.rng, &non_hero)?;
            let pid = Self::remove_seat_now(sess, leaver);
            Self::push_event(sess, "seat_leave", format!("{pid} dejó la mesa"), None, 0.0);
        } else if roll < 0.66 && !non_hero.is_empty() {
            let opp = *choice(&mut ctx.rng, &non_hero)?;
            if sess.seats[opp].sitting_out {
                sess.seats[opp].sitting_out = false;
                sess.seats[opp].hands_sat_out = 0;
                let pid = sess.seats[opp].player_id.clone();
                Self::push_event(sess, "sit_in", format!("{pid} regresa del Sit-Out"), Some(opp), 0.0);
            } else {
                let active_cnt = sess.seats.iter().filter(|x| !x.sitting_out).count();
                if active_cnt >= 4 {
                    sess.seats[opp].sitting_out = true;
                    let pid = sess.seats[opp].player_id.clone();
                    Self::push_event(sess, "sit_out", format!("{pid} se pone en Sit-Out"), Some(opp), 0.0);
                }
            }
        } else if roll < 0.82 && !non_hero.is_empty() {
            let playing: Vec<usize> = non_hero.iter().copied().filter(|&i| !sess.seats[i].sitting_out).collect();
            let pool = if playing.is_empty() { &non_hero } else { &playing };
            let opp = *choice(&mut ctx.rng, pool)?;
            if ctx.rng.gen::<f64>() < 0.55 && sess.seats[opp].stack < 180.0 * bb {
                let add_bb = *choice(&mut ctx.rng, &[25.0, 40.0, 50.0])?;
                let s = &mut sess.seats[opp];
                let old_bb = s.stack / bb;
                s.stack = py_round(s.stack + add_bb * bb, 4);
                let (pid, now) = (s.player_id.clone(), s.stack / bb);
                Self::push_event(sess, "rebuy", format!("{pid} agrega fichas ({old_bb:.1} → {now:.1} bb)"), Some(opp), add_bb);
            } else {
                let (new_pid, new_ctrl) = Self::pick_ecosystem_player(ctx, sess)?;
                let new_bb = *choice(&mut ctx.rng, &[70.0, 100.0, 125.0, 150.0])?;
                let s = &mut sess.seats[opp];
                let old_pid = std::mem::replace(&mut s.player_id, new_pid.clone());
                s.controller = new_ctrl;
                s.initial_stack_bb = new_bb;
                s.stack = new_bb * bb;
                s.total_net_bb = 0.0;
                s.net_bb_last_hand = 0.0;
                s.sitting_out = false;
                Self::push_event(
                    sess,
                    "seat_swap",
                    format!("Asiento #{}: {old_pid} salió · entra {new_pid} ({new_bb:.0} bb)", opp + 1),
                    Some(opp),
                    0.0,
                );
            }
        }

        // Guarantee at least 2 active (non-sitting-out) players.
        let mut active = sess.seats.iter().filter(|s| !s.sitting_out).count();
        if active < 2 {
            for s in sess.seats.iter_mut() {
                if s.sitting_out {
                    s.sitting_out = false;
                    s.hands_sat_out = 0;
                    active += 1;
                    if active >= 2 {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// If the user enters a card currently held by an unrevealed seat, silently swap it.
    fn reclaim_hidden_cards(ctx: &mut Ctx, sess: &mut CustomTableSession, desired: &[Card], exclude_seat: Option<usize>) -> Result<()> {
        let want: HashSet<Card> = desired.iter().copied().collect();
        let mut used_all = sess.used_cards();
        used_all.extend(want.iter().copied());
        let mut avail: Vec<Card> = (0..52u8).filter(|c| !used_all.contains(c)).collect();
        avail.shuffle(&mut ctx.rng);
        let no_card = || PoketextError::invalid("pop from empty list");
        for other in sess.seats.iter_mut() {
            if Some(other.seat) == exclude_seat {
                continue;
            }
            let Some((c0, c1)) = other.hole_cards else { continue };
            if want.contains(&c0) || want.contains(&c1) {
                let nc0 = if want.contains(&c0) { avail.pop().ok_or_else(no_card)? } else { c0 };
                let nc1 = if want.contains(&c1) { avail.pop().ok_or_else(no_card)? } else { c1 };
                other.hole_cards = Some((nc0, nc1));
                if other.manual_hole_cards.is_some() {
                    other.manual_hole_cards = Some((nc0, nc1));
                }
            }
        }
        Ok(())
    }

    fn set_cards_in(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, p: &Map<String, Value>) -> Result<()> {
        let auto_deal = truthy_opt(p.get("auto_deal"));
        let target = match p.get("target").filter(|v| truthy(v)) {
            Some(v) => py_str(v),
            None => sess.awaiting_cards.clone().unwrap_or_default(),
        }
        .to_lowercase();

        if target == "hero_cards" {
            let hs = sess.hero_seat;
            if auto_deal {
                let used = sess.used_cards();
                let avail: Vec<Card> = (0..52u8).filter(|c| !used.contains(c)).collect();
                let picked = sample(&mut ctx.rng, &avail, 2)?;
                sess.seats[hs].hole_cards = Some((picked[0], picked[1]));
                // Keep the hidden deck consistent with the new hero cards.
                sess.remaining_deck.retain(|c| !picked.contains(c));
            } else {
                let cards = parse_card_list(p.get("cards"))?;
                if cards.len() != 2 || cards[0] == cards[1] {
                    return Err(PoketextError::invalid("Hero requires 2 distinct cards"));
                }
                let public: HashSet<Card> = sess.board.iter().chain(sess.preset_board.iter()).copied().collect();
                if public.contains(&cards[0]) || public.contains(&cards[1]) {
                    return Err(PoketextError::invalid("Selected hero cards already on the board"));
                }
                Self::reclaim_hidden_cards(ctx, sess, &cards, Some(hs))?;
                sess.seats[hs].hole_cards = Some((cards[0], cards[1]));
                sess.seats[hs].manual_hole_cards = Some((cards[0], cards[1]));
                sess.remaining_deck.retain(|c| !cards.contains(c));
            }
            sess.awaiting_cards = None;
            self.advance_turns(ctx, sess)?;
            Self::touch(sess);
            return Ok(());
        }

        if matches!(target.as_str(), "flop" | "turn" | "river") {
            let needed = if target == "flop" { 3 } else { 1 };
            let expected_before = match target.as_str() {
                "flop" => 0,
                "turn" => 3,
                _ => 4,
            };
            if sess.board.len() != expected_before {
                return Err(PoketextError::invalid(format!(
                    "Cannot deal {target}: board currently has {} cards",
                    sess.board.len()
                )));
            }
            let mut public: HashSet<Card> = sess.board.iter().copied().collect();
            if let Some((a, b)) = sess.seats.get(sess.hero_seat).and_then(|h| h.hole_cards) {
                public.insert(a);
                public.insert(b);
            }
            let new_cards = if auto_deal {
                let used = sess.used_cards();
                let avail: Vec<Card> = (0..52u8).filter(|c| !used.contains(c)).collect();
                sample(&mut ctx.rng, &avail, needed)?
            } else {
                let nc = parse_card_list(p.get("cards"))?;
                let distinct: HashSet<Card> = nc.iter().copied().collect();
                if nc.len() != needed || distinct.len() != needed {
                    return Err(PoketextError::invalid(format!("{target} requires {needed} distinct card(s)")));
                }
                if nc.iter().any(|c| public.contains(c)) {
                    return Err(PoketextError::invalid("One or more selected board cards are already in use"));
                }
                Self::reclaim_hidden_cards(ctx, sess, &nc, None)?;
                nc
            };
            sess.board.extend_from_slice(&new_cards);
            sess.remaining_deck.retain(|c| !new_cards.contains(c));
            sess.awaiting_cards = None;
            Self::push_event(sess, "street", format!("{}: {}", target.to_uppercase(), cards_str(&new_cards).join(" ")), None, 0.0);
            self.begin_postflop_street_or_runout(ctx, sess)?;
            Self::touch(sess);
            return Ok(());
        }
        Err(PoketextError::invalid(format!("Unexpected card target: '{target}'")))
    }

    fn resolve_showdown_in(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, p: &Map<String, Value>) -> Result<()> {
        if sess.finished {
            return Ok(());
        }
        let auto_fill = truthy_opt(p.get("auto_fill"));
        let manual_winner = get_nn(p, "winner_seat").map(py_int).transpose()?;
        let mut used = sess.used_cards();
        match p.get("seat_cards").filter(|v| truthy(v)) {
            None => {}
            Some(Value::Object(sc)) => {
                for (k, v) in sc {
                    let idx = py_int(&Value::String(k.clone()))?;
                    if idx < 0 || idx as usize >= sess.seats.len() {
                        continue;
                    }
                    let i = idx as usize;
                    let hc = parse_card_list(Some(v))?;
                    if hc.len() == 2 && hc[0] != hc[1] {
                        let mut other_used = used.clone();
                        if let Some((a, b)) = sess.seats[i].hole_cards {
                            other_used.remove(&a);
                            other_used.remove(&b);
                        }
                        if other_used.contains(&hc[0]) || other_used.contains(&hc[1]) {
                            return Err(PoketextError::invalid(format!("Duplicate showdown cards for seat {i}")));
                        }
                        sess.seats[i].hole_cards = Some((hc[0], hc[1]));
                        used.extend(hc.iter().copied());
                    }
                }
            }
            Some(_) => return Err(PoketextError::invalid("seat_cards must be an object")),
        }

        if let Some(w) = manual_winner {
            return self.finish_hand(sess, Some(w));
        }

        if sess.board.len() < 5 {
            let avail: Vec<Card> = (0..52u8).filter(|c| !used.contains(c)).collect();
            let draw = sample(&mut ctx.rng, &avail, 5 - sess.board.len())?;
            sess.board.extend_from_slice(&draw);
            used.extend(draw.iter().copied());
        }

        let missing: Vec<usize> = sess.seats.iter().filter(|s| s.in_hand && s.hole_cards.is_none()).map(|s| s.seat).collect();
        if !missing.is_empty() {
            if !auto_fill {
                return Err(PoketextError::invalid(format!(
                    "Missing hole cards for active seat(s): {missing:?}. Reveal cards or set auto_fill=true."
                )));
            }
            let mut avail: Vec<Card> = (0..52u8).filter(|c| !used.contains(c)).collect();
            for i in missing {
                let pair = sample(&mut ctx.rng, &avail, 2)?;
                sess.seats[i].hole_cards = Some((pair[0], pair[1]));
                avail.retain(|c| !pair.contains(c));
                used.extend(pair.iter().copied());
            }
        }
        sess.awaiting_cards = None;
        self.finish_hand(sess, None)?;
        Self::touch(sess);
        Ok(())
    }

    fn make_undo_snapshot(sess: &CustomTableSession) -> UndoSnapshot {
        UndoSnapshot {
            seats: sess.seats.clone(),
            street_idx: sess.street_idx,
            board: sess.board.clone(),
            remaining_deck: sess.remaining_deck.clone(),
            actor: sess.actor,
            acted_this_street: sess.acted_this_street.clone(),
            acted_at_bet: sess.acted_at_bet.clone(),
            last_raise_delta: sess.last_raise_delta,
            actions: sess.actions.clone(),
            action_logs: sess.action_logs.clone(),
            awaiting_cards: sess.awaiting_cards.clone(),
            finished: sess.finished,
            winner_summary: sess.winner_summary.clone(),
            rake_bb: sess.rake_bb,
            side_pots_summary: sess.side_pots_summary.clone(),
            last_ai_telemetry: sess.last_ai_telemetry.clone(),
            last_acted_seat: sess.last_acted_seat,
            last_stack_deltas: sess.last_stack_deltas.clone(),
        }
    }

    fn restore_undo_snapshot(sess: &mut CustomTableSession, snap: UndoSnapshot) {
        sess.seats = snap.seats;
        sess.street_idx = snap.street_idx;
        sess.board = snap.board;
        sess.remaining_deck = snap.remaining_deck;
        sess.actor = snap.actor;
        sess.acted_this_street = snap.acted_this_street;
        sess.acted_at_bet = snap.acted_at_bet;
        sess.last_raise_delta = snap.last_raise_delta;
        sess.actions = snap.actions;
        sess.action_logs = snap.action_logs;
        sess.awaiting_cards = snap.awaiting_cards;
        sess.finished = snap.finished;
        sess.winner_summary = snap.winner_summary;
        sess.rake_bb = snap.rake_bb;
        sess.side_pots_summary = snap.side_pots_summary;
        sess.last_ai_telemetry = snap.last_ai_telemetry;
        sess.last_acted_seat = snap.last_acted_seat;
        sess.last_stack_deltas = snap.last_stack_deltas;
        sess.turn_started = Instant::now();
    }

    fn start_hand(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, rotate_button: bool, initial_pot_bb: Option<f64>) -> Result<()> {
        // 1. Queued table rules.
        if !sess.pending_rules.is_empty() {
            let rules = std::mem::take(&mut sess.pending_rules);
            let keys: Vec<String> = rules.keys().cloned().collect();
            for (k, v) in &rules {
                Self::set_rule(sess, k, v);
            }
            self.sync_db_table(sess)?;
            let text = format!(
                "Nuevas reglas activas ({}): SB/BB {}/{} · Ante {} · Rake {:.1}%",
                keys.join(", "),
                fmt_g(sess.small_blind, 6),
                fmt_g(sess.big_blind, 6),
                fmt_g(sess.ante, 6),
                sess.rake_pct * 100.0
            );
            Self::push_event(sess, "table_rule", text, None, 0.0);
        }

        // 2. Queued departures (keeping >= 2 seats).
        let mut button_was_removed = false;
        let mut idx = sess.seats.len();
        while idx > 0 {
            idx -= 1;
            if idx >= sess.seats.len() || !sess.seats[idx].leave_after_hand {
                continue;
            }
            if sess.seats.len() > 2 {
                if idx == sess.button_seat {
                    button_was_removed = true;
                }
                let pid = Self::remove_seat_now(sess, idx);
                Self::push_event(sess, "seat_leave", format!("{pid} dejó la mesa"), None, 0.0);
            } else {
                sess.seats[idx].leave_after_hand = false;
            }
        }

        let bb = sess.big_blind;
        // 3. Queued seat replacements.
        for i in 0..sess.seats.len() {
            let Some(rep) = sess.seats[i].pending_replacement.take() else { continue };
            let s = &mut sess.seats[i];
            let old_pid = std::mem::replace(&mut s.player_id, rep.player_id.clone());
            s.controller = rep.controller.clone();
            if let Some(sb) = rep.stack_bb {
                let nb = sb.max(1.0);
                s.initial_stack_bb = nb;
                s.stack = py_round(nb * bb, 4);
            }
            s.total_net_bb = 0.0;
            s.net_bb_last_hand = 0.0;
            s.sitting_out = false;
            s.waiting_for_next_hand = false;
            s.hands_sat_out = 0;
            s.pending_rebuy_bb = 0.0;
            s.pending_set_stack_bb = None;
            let now = s.stack / bb;
            let new_pid = s.player_id.clone();
            Self::push_event(sess, "seat_swap", format!("Asiento #{}: {old_pid} → {new_pid} ({now:.1} bb)", i + 1), Some(i), 0.0);
        }

        // 4. Queued stack adjustments.
        for i in 0..sess.seats.len() {
            let s = &mut sess.seats[i];
            if let Some(t) = s.pending_set_stack_bb {
                let old_bb = s.stack / bb;
                let target_bb = t.max(1.0);
                s.initial_stack_bb = target_bb;
                s.stack = py_round(target_bb * bb, 4);
                s.pending_set_stack_bb = None;
                s.pending_rebuy_bb = 0.0;
                let pid = s.player_id.clone();
                Self::push_event(
                    sess,
                    "rebuy",
                    format!("{pid} fija stack ({old_bb:.1} → {target_bb:.1} bb)"),
                    Some(i),
                    py_round(target_bb - old_bb, 2),
                );
            } else if s.pending_rebuy_bb.abs() > 1e-9 {
                let old_bb = s.stack / bb;
                let delta = s.pending_rebuy_bb;
                s.stack = py_round(bb.max(s.stack + delta * bb), 4);
                s.pending_rebuy_bb = 0.0;
                let (pid, now) = (s.player_id.clone(), s.stack / bb);
                Self::push_event(sess, "rebuy", format!("{pid} recarga ({old_bb:.1} → {now:.1} bb)"), Some(i), py_round(now - old_bb, 2));
            }
        }

        // 5. Mid-hand joiners enter the new hand.
        for s in sess.seats.iter_mut() {
            s.waiting_for_next_hand = false;
        }

        // 6. Ecosystem churn between hands.
        if sess.dynamic_ecosystem && sess.hand_number >= 1 {
            Self::run_ecosystem_between_hands(ctx, sess)?;
        }

        // 7. Active (non-sitting-out) seats.
        let active_seats: Vec<usize> = sess.seats.iter().filter(|s| !s.sitting_out).map(|s| s.seat).collect();
        for s in sess.seats.iter_mut() {
            if s.sitting_out {
                s.hands_sat_out += 1;
            } else {
                s.hands_sat_out = 0;
            }
        }
        if active_seats.len() < 2 {
            sess.active_hand_seats.clear();
            sess.finished = true;
            sess.actor = None;
            sess.awaiting_cards = None;
            sess.last_advisor_decision = None;
            sess.winner_summary =
                "Mesa en pausa: se requieren al menos 2 jugadores activos (quita Sit-Out o agrega jugadores)".into();
            let last_is_pause = sess.event_feed.back().map(|e| e["kind"] == "table_pause").unwrap_or(false);
            if !last_is_pause {
                let text = sess.winner_summary.clone();
                Self::push_event(sess, "table_pause", text, None, 0.0);
                Self::touch(sess);
            }
            return Ok(());
        }

        sess.hand_number += 1;
        sess.active_hand_seats = active_seats.clone();
        let m = active_seats.len();

        if !active_seats.contains(&sess.button_seat) {
            sess.button_seat = active_seats.iter().copied().find(|&i| i >= sess.button_seat).unwrap_or(active_seats[0]);
        } else if rotate_button && sess.hand_number > 1 && !button_was_removed {
            let btn_pos = active_seats.iter().position(|&x| x == sess.button_seat).unwrap_or(0);
            sess.button_seat = active_seats[(btn_pos + 1) % m];
        }

        sess.actions.clear();
        sess.action_logs.clear();
        sess.undo_stack.clear();
        sess.acted_this_street.clear();
        sess.acted_at_bet.clear();
        sess.finished = false;
        sess.winner_summary.clear();
        sess.rake_bb = 0.0;
        sess.side_pots_summary.clear();
        sess.last_advisor_decision = None;
        sess.last_ai_telemetry.clear();
        sess.awaiting_cards = None;
        sess.last_acted_seat = None;
        sess.last_stack_deltas.clear();
        sess.last_payouts.clear();
        sess.dead_pot_bonus = initial_pot_bb.map(|p| (p * bb).max(0.0)).unwrap_or(0.0);

        let active_set: HashSet<usize> = active_seats.iter().copied().collect();
        let hand_number = sess.hand_number;
        let auto_top_up = sess.auto_top_up;
        for i in 0..sess.seats.len() {
            let s = &mut sess.seats[i];
            s.committed_street = 0.0;
            s.committed_total = 0.0;
            s.all_in = false;
            s.net_bb_last_hand = 0.0;
            if !active_set.contains(&s.seat) {
                s.in_hand = false;
                s.hole_cards = None;
                s.last_action_label = "Sit-Out".into();
                continue;
            }
            let needs_top_up = auto_top_up || s.stack < bb || (!is_human_like(&s.controller) && s.stack < 25.0 * bb);
            let mut event: Option<(String, f64)> = None;
            if needs_top_up && s.stack < s.initial_stack_bb * bb - 1e-6 {
                let old_bb = s.stack / bb;
                s.stack = s.initial_stack_bb * bb;
                if hand_number > 1 {
                    event = Some((
                        format!("{} recarga stack ({old_bb:.1} → {:.1} bb)", s.player_id, s.initial_stack_bb),
                        s.initial_stack_bb - old_bb,
                    ));
                }
            }
            s.in_hand = true;
            s.hole_cards = s.manual_hole_cards;
            s.last_action_label = String::new();
            if let Some((text, d)) = event {
                Self::push_event(sess, "rebuy", text, Some(i), d);
            }
        }

        // Deck excluding preset board / manual seat cards.
        let mut used: HashSet<Card> = sess.preset_board.iter().copied().collect();
        for s in &sess.seats {
            if s.in_hand {
                if let Some((a, b)) = s.hole_cards {
                    used.insert(a);
                    used.insert(b);
                }
            }
        }
        let mut deck: Vec<Card> = (0..52u8).filter(|c| !used.contains(c)).collect();
        deck.shuffle(&mut ctx.rng);
        let auto = sess.deck_mode == "auto";
        for s in sess.seats.iter_mut() {
            if s.in_hand && s.hole_cards.is_none() && (auto || !is_human_like(&s.controller)) {
                let a = deck.pop().ok_or_else(|| PoketextError::invalid("pop from empty list"))?;
                let b = deck.pop().ok_or_else(|| PoketextError::invalid("pop from empty list"))?;
                s.hole_cards = Some((a, b));
            }
        }
        sess.remaining_deck = deck;

        if matches!(sess.preset_board.len(), 3..=5) {
            sess.board = sess.preset_board.clone();
            sess.street_idx = sess.preset_board.len() - 2;
            if initial_pot_bb.is_none() {
                sess.dead_pot_bonus = 6.0 * bb;
            }
            sess.acted_this_street.clear();
            sess.last_raise_delta = bb;
            sess.actor = Self::first_postflop_actor(sess);
        } else {
            sess.board.clear();
            sess.street_idx = 0;
            if sess.ante > 0.0 {
                let ante = sess.ante;
                for &i in &active_seats {
                    let s = &mut sess.seats[i];
                    let paid = s.stack.min(ante);
                    s.stack -= paid;
                    s.committed_total += paid;
                    if s.stack <= 1e-9 {
                        s.all_in = true;
                    }
                }
            }
            let btn_pos = active_seats.iter().position(|&x| x == sess.button_seat).unwrap_or(0);
            let sb_seat = if m == 2 { active_seats[btn_pos] } else { active_seats[(btn_pos + 1) % m] };
            let bb_seat = if m == 2 { active_seats[(btn_pos + 1) % 2] } else { active_seats[(btn_pos + 2) % m] };
            let (sbv, bbv) = (sess.small_blind, sess.big_blind);
            Self::post_blind(&mut sess.seats[sb_seat], sbv, "SB");
            Self::post_blind(&mut sess.seats[bb_seat], bbv, "BB");
            let mut last_forced = bb_seat;
            if sess.straddle && m >= 4 {
                let str_seat = active_seats[(btn_pos + 3) % m];
                Self::post_blind(&mut sess.seats[str_seat], 2.0 * bbv, "STR");
                last_forced = str_seat;
            }
            sess.acted_this_street.clear();
            sess.last_raise_delta = bb;
            sess.actor = Self::next_able_seat(sess, last_forced);
        }

        let btn = sess.button_seat;
        let text = format!("Mano #{} ({m} activos) · BTN: {}", sess.hand_number, sess.seats[btn].player_id);
        Self::push_event(sess, "hand_start", text, Some(btn), 0.0);
        Self::touch(sess);

        let hs = sess.hero_seat;
        if sess.deck_mode == "manual" && sess.seats.get(hs).map(|h| h.in_hand && h.hole_cards.is_none()).unwrap_or(false) {
            sess.awaiting_cards = Some("hero_cards".into());
            return Ok(());
        }
        if sess.actor.is_none() && !sess.finished {
            return self.begin_postflop_street_or_runout(ctx, sess);
        }
        self.advance_turns(ctx, sess)
    }

    fn post_blind(seat: &mut CustomSeatRuntime, amount: f64, label: &str) {
        let paid = seat.stack.min(amount);
        seat.stack -= paid;
        seat.committed_street += paid;
        seat.committed_total += paid;
        seat.last_action_label = format!("{label} {}", fmt_g(paid, 2));
        if seat.stack <= 1e-9 {
            seat.all_in = true;
        }
    }

    fn next_able_seat(sess: &CustomTableSession, from_seat: usize) -> Option<usize> {
        let n = sess.seats.len();
        (1..=n).map(|step| (from_seat + step) % n).find(|&i| sess.seats[i].in_hand && !sess.seats[i].all_in)
    }

    fn first_postflop_actor(sess: &CustomTableSession) -> Option<usize> {
        Self::next_able_seat(sess, sess.button_seat)
    }

    fn build_state_for_seat(&self, sess: &CustomTableSession, seat_idx: usize) -> Result<GameState> {
        let s = &sess.seats[seat_idx];
        let cur_bet = sess.current_bet();
        let to_call = (cur_bet - s.committed_street).max(0.0);
        let max_commit_street = s.committed_street + s.stack;
        let other_able = sess.seats.iter().any(|o| o.in_hand && !o.all_in && o.seat != seat_idx);
        let mut legal = Vec::new();
        if to_call > 1e-9 {
            legal.push(LegalAction::new(ActionType::Fold, 0.0, 0.0));
            let call_target = s.committed_street + to_call.min(s.stack);
            legal.push(LegalAction::new(ActionType::Call, call_target, call_target));
            if s.stack > to_call + 1e-9 && other_able && sess.raise_reopened(seat_idx) {
                let min_raise = max_commit_street.min(cur_bet + sess.big_blind.max(sess.last_raise_delta));
                legal.push(LegalAction::new(ActionType::Raise, min_raise, max_commit_street));
            }
        } else {
            legal.push(LegalAction::new(ActionType::Check, 0.0, 0.0));
            if s.stack > 1e-9 && other_able {
                if cur_bet > 1e-9 && sess.raise_reopened(seat_idx) {
                    let min_raise = max_commit_street.min(cur_bet + sess.big_blind.max(sess.last_raise_delta));
                    legal.push(LegalAction::new(ActionType::Raise, min_raise, max_commit_street));
                } else if cur_bet <= 1e-9 {
                    let min_bet = max_commit_street.min(sess.big_blind);
                    legal.push(LegalAction::new(ActionType::Bet, min_bet, max_commit_street));
                }
            }
        }
        let hole = match s.hole_cards {
            Some((a, b)) => [card_str(a), card_str(b)],
            None => ["As".to_string(), "Kd".to_string()],
        };
        let seats = sess
            .seats
            .iter()
            .map(|st| SeatState {
                seat: st.seat as i64,
                player_id: st.player_id.clone(),
                stack: py_round(st.stack, 4),
                committed_street: py_round(st.committed_street, 4),
                committed_total: py_round(st.committed_total, 4),
                in_hand: st.in_hand,
                all_in: st.all_in,
            })
            .collect();
        let mut gs = GameState::new(
            format!("{}_h{}", sess.session_id, sess.hand_number),
            sess.street(),
            seat_idx as i64,
            sess.button_seat as i64,
            hole,
            cards_str(&sess.board),
            seats,
        );
        gs.game_type = sess.game_type().into();
        gs.actions = sess.actions.clone();
        gs.legal_actions = legal;
        gs.small_blind = sess.small_blind;
        gs.big_blind = sess.big_blind;
        gs.ante = sess.ante;
        gs.rake_pct = sess.rake_pct;
        gs.rake_cap = sess.rake_cap_bb * sess.big_blind;
        gs.dead_money = py_round(sess.dead_pot_bonus, 6);
        Ok(gs)
    }

    #[allow(clippy::too_many_arguments)]
    fn action_log(sess: &CustomTableSession, seat_idx: usize, node_key: &str, action: &str, bet_frac: f64, eff_spr: f64, decision_ms: f64) -> Value {
        json!({
            "player_id": sess.seats[seat_idx].player_id,
            "street": sess.street().as_str(),
            "node_key": node_key,
            "action": action,
            "bet_frac_pot": py_round(bet_frac, 4),
            "effective_spr": py_round(eff_spr, 3),
            "decision_time_ms": py_round(decision_ms, 2),
            "is_hero": seat_idx == sess.hero_seat,
            "caused_fold": false,
        })
    }

    fn execute_action(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, seat_idx: usize, mut act: ActionType, amount: f64, decision_ms: f64) -> Result<()> {
        let bb = sess.big_blind;
        let stack_before = sess.seats[seat_idx].stack;
        let state_before = self.build_state_for_seat(sess, seat_idx)?;
        let node_key = classify_node_key(&state_before);
        let pot_before = bb.max(sess.pot_total());
        let eff_spr = state_before.effective_stack() / pot_before;
        let street = sess.street();

        let cur_bet = sess.current_bet();
        let to_call = (cur_bet - sess.seats[seat_idx].committed_street).max(0.0);
        let max_commit_street = sess.seats[seat_idx].committed_street + sess.seats[seat_idx].stack;
        let mut bet_frac = 0.0;

        if act == ActionType::Fold {
            if to_call <= 1e-9 {
                act = ActionType::Check;
            } else {
                sess.seats[seat_idx].in_hand = false;
                sess.seats[seat_idx].last_action_label = "Fold".into();
                sess.last_acted_seat = Some(seat_idx);
                sess.last_stack_deltas.clear();
                sess.actions.push(ActionEvent { street, seat: seat_idx as i64, action: ActionType::Fold, amount: 0.0 });
                let log = Self::action_log(sess, seat_idx, node_key, "fold", 0.0, eff_spr, decision_ms);
                sess.action_logs.push(log);
                let text = format!("{} ({}): Fold", sess.seats[seat_idx].player_id, sess.position_of(seat_idx));
                Self::push_event(sess, "action", text, Some(seat_idx), 0.0);
                let alive = sess.seats.iter().filter(|x| x.in_hand).count();
                if alive == 1 {
                    let n = sess.action_logs.len();
                    if let Some(prev) = sess.action_logs[..n - 1]
                        .iter_mut()
                        .rev()
                        .find(|a| matches!(a["action"].as_str(), Some("bet" | "raise" | "all_in")))
                    {
                        prev["caused_fold"] = json!(true);
                    }
                    return self.finish_hand(sess, None);
                }
                return self.advance_after_single_action(ctx, sess, seat_idx);
            }
        }

        // A player's previous action is not reopened by a short all-in. Multiple short
        // all-ins do reopen it once the cumulative increase reaches a full raise.
        let effective_action = action_for_legal_check(act, to_call, max_commit_street, cur_bet);
        if !state_before.legal_actions.iter().any(|la| la.action == effective_action) {
            return Err(PoketextError::invalid(format!(
                "Illegal action '{}' for seat {}",
                act.as_str(), seat_idx
            )));
        }

        let logged_act: String;
        {
            let s = &mut sess.seats[seat_idx];
            let call = |s: &mut CustomSeatRuntime, label_allin: bool| {
                let add = to_call.min(s.stack);
                s.stack -= add;
                s.committed_street += add;
                s.committed_total += add;
                if s.stack <= 1e-9 {
                    s.all_in = true;
                    s.last_action_label = if label_allin {
                        format!("All-In ({:.1}bb)", s.committed_street / bb)
                    } else {
                        format!("Call {:.1}bb", add / bb)
                    };
                } else {
                    s.last_action_label = format!("Call {:.1}bb", add / bb);
                }
            };
            if act == ActionType::Check {
                s.last_action_label = "Check".into();
                sess.actions.push(ActionEvent { street, seat: seat_idx as i64, action: ActionType::Check, amount: 0.0 });
                sess.acted_this_street.insert(seat_idx);
                sess.acted_at_bet.insert(seat_idx, cur_bet);
                logged_act = "check".into();
            } else if act == ActionType::Call {
                call(s, true);
                let cs = s.committed_street;
                sess.actions.push(ActionEvent { street, seat: seat_idx as i64, action: ActionType::Call, amount: cs });
                sess.acted_this_street.insert(seat_idx);
                sess.acted_at_bet.insert(seat_idx, cs);
                logged_act = "call".into();
            } else {
                let requested_target = if act == ActionType::AllIn {
                    max_commit_street
                } else if cur_bet <= 1e-9 {
                    let min_bet = max_commit_street.min(s.committed_street + bb);
                    min_bet.max(max_commit_street.min(amount))
                } else {
                    let min_raise = max_commit_street.min(cur_bet + bb.max(sess.last_raise_delta));
                    min_raise.max(max_commit_street.min(amount))
                };
                if to_call > 1e-9 && requested_target <= cur_bet + 1e-9 {
                    call(s, false);
                    let cs = s.committed_street;
                    sess.actions.push(ActionEvent { street, seat: seat_idx as i64, action: ActionType::Call, amount: cs });
                    sess.acted_this_street.insert(seat_idx);
                    sess.acted_at_bet.insert(seat_idx, cs);
                    logged_act = "call".into();
                } else {
                    let add = (requested_target - s.committed_street).max(0.0).min(s.stack);
                    let target = s.committed_street + add;
                    bet_frac = add / pot_before;
                    let raise_inc = (target - cur_bet).max(0.0);
                    let full_raise = cur_bet <= 1e-9 || raise_inc >= sess.last_raise_delta - 1e-9;
                    if full_raise && raise_inc > 0.0 {
                        sess.last_raise_delta = sess.last_raise_delta.max(raise_inc);
                    }
                    s.stack -= add;
                    s.committed_street = target;
                    s.committed_total += add;
                    let ev_act = if s.stack <= 1e-9 {
                        s.all_in = true;
                        s.last_action_label = format!("All-In {:.1}bb", target / bb);
                        ActionType::AllIn
                    } else {
                        let ev = if cur_bet <= 1e-9 { ActionType::Bet } else { ActionType::Raise };
                        let verb = if ev == ActionType::Bet { "Bet" } else { "Raise" };
                        s.last_action_label = format!("{verb} {:.1}bb", target / bb);
                        ev
                    };
                    let cs = s.committed_street;
                    sess.actions.push(ActionEvent { street, seat: seat_idx as i64, action: ev_act, amount: cs });
                    if full_raise {
                        sess.acted_this_street = BTreeSet::from([seat_idx]);
                        sess.acted_at_bet.clear();
                        sess.acted_at_bet.insert(seat_idx, target);
                    } else {
                        sess.acted_this_street.insert(seat_idx);
                        sess.acted_at_bet.insert(seat_idx, target);
                    }
                    logged_act = ev_act.as_str().into();
                }
            }
        }

        let log = Self::action_log(sess, seat_idx, node_key, &logged_act, bet_frac, eff_spr, decision_ms);
        sess.action_logs.push(log);
        let s = &sess.seats[seat_idx];
        let delta_bb = (s.stack - stack_before) / bb;
        sess.last_acted_seat = Some(seat_idx);
        sess.last_stack_deltas.clear();
        if delta_bb.abs() > 1e-6 {
            sess.last_stack_deltas.insert(seat_idx, py_round(delta_bb, 2));
        }
        let s = &sess.seats[seat_idx];
        let text = format!(
            "{} ({}): {} · Stack {:.1}bb",
            s.player_id,
            sess.position_of(seat_idx),
            s.last_action_label,
            s.stack / bb
        );
        Self::push_event(sess, "action", text, Some(seat_idx), delta_bb);
        self.advance_after_single_action(ctx, sess, seat_idx)
    }

    fn betting_round_complete(sess: &CustomTableSession) -> bool {
        let alive: Vec<&CustomSeatRuntime> = sess.seats.iter().filter(|s| s.in_hand).collect();
        if alive.len() <= 1 {
            return true;
        }
        let cur_bet = sess.current_bet();
        let able: Vec<&&CustomSeatRuntime> = alive.iter().filter(|s| !s.all_in).collect();
        if able.is_empty() {
            return true;
        }
        if able.len() == 1 && (able[0].committed_street - cur_bet).abs() < 1e-9 {
            return true;
        }
        able.iter()
            .all(|s| sess.acted_this_street.contains(&s.seat) && (s.committed_street - cur_bet).abs() < 1e-9)
    }

    fn advance_after_single_action(&self, ctx: &mut Ctx, sess: &mut CustomTableSession, last_seat: usize) -> Result<()> {
        if sess.seats.iter().filter(|s| s.in_hand).count() <= 1 {
            return self.finish_hand(sess, None);
        }
        if !Self::betting_round_complete(sess) {
            sess.actor = Self::next_able_seat(sess, last_seat);
            return Ok(());
        }
        if sess.street_idx >= 3 {
            return self.enter_showdown_or_finish(sess);
        }
        sess.street_idx += 1;
        for s in sess.seats.iter_mut() {
            s.committed_street = 0.0;
        }
        sess.acted_this_street.clear();
        sess.acted_at_bet.clear();
        sess.last_raise_delta = sess.big_blind;

        let expected_len = sess.street().expected_board_len();
        if sess.board.len() < expected_len {
            if sess.deck_mode == "manual" {
                if sess.preset_board.len() >= expected_len {
                    sess.board = sess.preset_board[..expected_len].to_vec();
                } else {
                    sess.actor = None;
                    sess.awaiting_cards = Some(sess.street().as_str().into());
                    sess.last_advisor_decision = None;
                    return Ok(());
                }
            } else {
                let needed = expected_len - sess.board.len();
                let new_cards: Vec<Card> = if sess.preset_board.len() >= expected_len {
                    let nc = sess.preset_board[sess.board.len()..expected_len].to_vec();
                    sess.board = sess.preset_board[..expected_len].to_vec();
                    nc
                } else {
                    let mut nc = Vec::with_capacity(needed);
                    for _ in 0..needed {
                        nc.push(sess.remaining_deck.pop().ok_or_else(|| PoketextError::invalid("pop from empty list"))?);
                    }
                    sess.board.extend_from_slice(&nc);
                    nc
                };
                let text = format!(
                    "{}: {} · Bote {:.1}bb",
                    sess.street().as_str().to_uppercase(),
                    cards_str(&new_cards).join(" "),
                    sess.pot_total() / sess.big_blind
                );
                Self::push_event(sess, "street", text, None, 0.0);
            }
        }
        self.begin_postflop_street_or_runout(ctx, sess)
    }

    fn begin_postflop_street_or_runout(&self, ctx: &mut Ctx, sess: &mut CustomTableSession) -> Result<()> {
        let able = sess.seats.iter().filter(|s| s.in_hand && !s.all_in).count();
        if able <= 1 {
            if sess.street_idx < 3 {
                sess.street_idx += 1;
                let expected_len = sess.street().expected_board_len();
                if sess.board.len() < expected_len {
                    if sess.deck_mode == "manual" && sess.preset_board.len() < expected_len {
                        sess.actor = None;
                        sess.awaiting_cards = Some(sess.street().as_str().into());
                        sess.last_advisor_decision = None;
                        return Ok(());
                    }
                    if sess.preset_board.len() >= expected_len {
                        sess.board = sess.preset_board[..expected_len].to_vec();
                    } else {
                        while sess.board.len() < expected_len {
                            let c = sess.remaining_deck.pop().ok_or_else(|| PoketextError::invalid("pop from empty list"))?;
                            sess.board.push(c);
                        }
                    }
                }
                return self.begin_postflop_street_or_runout(ctx, sess);
            }
            return self.enter_showdown_or_finish(sess);
        }
        sess.actor = Self::first_postflop_actor(sess);
        self.advance_turns(ctx, sess)
    }

    fn enter_showdown_or_finish(&self, sess: &mut CustomTableSession) -> Result<()> {
        let alive = sess.seats.iter().filter(|s| s.in_hand).count();
        let missing = sess.seats.iter().any(|s| s.in_hand && s.hole_cards.is_none());
        if alive >= 2 && missing && sess.deck_mode == "manual" {
            sess.actor = None;
            sess.awaiting_cards = Some("showdown".into());
            sess.last_advisor_decision = None;
            return Ok(());
        }
        self.finish_hand(sess, None)
    }

    fn advance_turns(&self, ctx: &mut Ctx, sess: &mut CustomTableSession) -> Result<()> {
        if sess.step_mode {
            if !sess.finished && sess.awaiting_cards.is_none() {
                if let Some(a) = sess.actor {
                    if is_human_like(&sess.seats[a].controller) {
                        sess.turn_started = Instant::now();
                        self.refresh_advisor(sess)?;
                    }
                }
            }
            return Ok(());
        }
        let mut guard = 0;
        while !sess.finished && sess.awaiting_cards.is_none() && guard < 40 {
            let Some(a) = sess.actor else { break };
            guard += 1;
            let ctrl = sess.seats[a].controller.clone();
            if is_human_like(&ctrl) {
                sess.turn_started = Instant::now();
                return self.refresh_advisor(sess);
            }
            let state = self.build_state_for_seat(sess, a)?;
            let dec = if ctrl == "ai_rta" { self.ai.decide(&state)? } else { self.bot_decide(ctx, &ctrl, a, &state)? };
            sess.last_ai_telemetry.insert(a, dec.to_value());
            self.execute_action(ctx, sess, a, dec.recommended_action, dec.amount, dec.latency_ms)?;
        }
        Ok(())
    }

    fn refresh_advisor(&self, sess: &mut CustomTableSession) -> Result<()> {
        let Some(a) = sess.actor else {
            sess.last_advisor_decision = None;
            return Ok(());
        };
        if sess.finished || sess.awaiting_cards.is_some() || !sess.advisor_enabled {
            sess.last_advisor_decision = None;
            return Ok(());
        }
        // Strict fog-of-war: live advice only for the hero's own cards.
        if a == sess.hero_seat && sess.seats[a].hole_cards.is_some() {
            let st = self.build_state_for_seat(sess, a)?;
            let adv = self.advisor.decide(&st)?;
            sess.last_advisor_decision = Some(adv.to_value());
        } else {
            sess.last_advisor_decision = None;
        }
        Ok(())
    }

    fn finish_hand(&self, sess: &mut CustomTableSession, forced_winner_seat: Option<i64>) -> Result<()> {
        sess.finished = true;
        sess.actor = None;
        sess.awaiting_cards = None;
        sess.last_advisor_decision = None;
        let bb = sess.big_blind;

        let alive: Vec<usize> = sess.seats.iter().filter(|s| s.in_hand).map(|s| s.seat).collect();
        let mut payouts = vec![0.0f64; sess.seats.len()];
        let mut side_pots: Vec<Value> = Vec::new();
        let mut won_sd: Vec<String> = Vec::new();
        let rake_applies = sess.rake_pct > 0.0 && (sess.street_idx > 0 || !sess.no_flop_no_drop);
        let went_sd;

        if alive.len() == 1 {
            let w = alive[0];
            let mut commits: Vec<f64> = sess.seats.iter().map(|s| s.committed_total).collect();
            commits.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
            let second = commits.get(1).copied().unwrap_or(0.0);
            let uncalled = (sess.seats[w].committed_total - second).max(0.0);
            let pot_total = sess.dead_pot_bonus + sess.seats.iter().map(|s| s.committed_total).sum::<f64>();
            let called_pot = (pot_total - uncalled).max(0.0);
            let mut rake = 0.0;
            if rake_applies {
                let cap = if sess.rake_cap_bb > 0.0 { sess.rake_cap_bb * bb } else { called_pot };
                rake = (called_pot * sess.rake_pct).min(cap);
            }
            sess.rake_bb = rake / bb;
            payouts[w] = pot_total - rake;
            sess.winner_summary = format!(
                "{} ({}) gana por fold (+{:.2} bb)",
                sess.seats[w].player_id,
                sess.position_of(w),
                (pot_total - rake) / bb
            );
            went_sd = false;
        } else {
            went_sd = true;
            let live_levels = sorted_dedup(
                alive.iter().map(|&i| sess.seats[i].committed_total).filter(|&c| c > 1e-9).collect(),
            );
            let mut contested: Vec<(f64, Vec<usize>)> = Vec::new();
            let mut prev = 0.0;
            for &lvl in &live_levels {
                let slice_amt: f64 = sess.seats.iter().map(|s| (s.committed_total.min(lvl) - prev).max(0.0)).sum();
                let eligible: Vec<usize> = alive.iter().copied().filter(|&i| sess.seats[i].committed_total >= lvl - 1e-9).collect();
                if eligible.len() == 1 {
                    payouts[eligible[0]] += slice_amt;
                } else if eligible.len() >= 2 && slice_amt > 1e-9 {
                    contested.push((slice_amt, eligible));
                }
                prev = lvl;
            }
            let max_live = live_levels.last().copied().unwrap_or(0.0);
            let folded_excess: f64 = sess.seats.iter().filter(|s| !s.in_hand).map(|s| (s.committed_total - max_live).max(0.0)).sum();
            let extra_dead = sess.dead_pot_bonus + folded_excess;
            if extra_dead > 1e-9 {
                if let Some(first) = contested.first_mut() {
                    first.0 += extra_dead;
                } else {
                    contested.push((extra_dead, alive.clone()));
                }
            }
            let total_called: f64 = contested.iter().map(|(a, _)| a).sum();
            let mut rake = 0.0;
            if rake_applies {
                let cap = if sess.rake_cap_bb > 0.0 { sess.rake_cap_bb * bb } else { total_called };
                rake = (total_called * sess.rake_pct).min(cap);
            }
            sess.rake_bb = rake / bb;

            let mut scores: HashMap<usize, u32> = HashMap::new();
            if sess.board.len() == 5 {
                for &i in &alive {
                    if let Some((a, b)) = sess.seats[i].hole_cards {
                        let mut v = vec![a, b];
                        v.extend_from_slice(&sess.board);
                        scores.insert(i, evaluate_hand(&v));
                    }
                }
            }
            let mut descs: Vec<String> = Vec::new();
            for (p_idx, (slice_amt, eligible)) in contested.iter().enumerate() {
                let slice_rake = if total_called > 1e-9 { rake * (slice_amt / total_called) } else { 0.0 };
                let net_slice = slice_amt - slice_rake;
                let (winners, hand_desc): (Vec<usize>, String) = match forced_winner_seat {
                    Some(fw) if eligible.iter().any(|&i| i as i64 == fw) => {
                        (eligible.iter().copied().filter(|&i| i as i64 == fw).collect(), "ganador manual".into())
                    }
                    _ if eligible.iter().all(|i| scores.contains_key(i)) => {
                        let best = eligible.iter().map(|i| scores[i]).max().unwrap_or(0);
                        (
                            eligible.iter().copied().filter(|i| scores[i] == best).collect(),
                            hand_category_name(best).to_string(),
                        )
                    }
                    _ => (eligible.clone(), "empate (cartas ocultas)".into()),
                };
                let share = net_slice / winners.len() as f64;
                for &w in &winners {
                    payouts[w] += share;
                    let pid = &sess.seats[w].player_id;
                    if !won_sd.contains(pid) {
                        won_sd.push(pid.clone());
                    }
                }
                let pot_name = if p_idx == 0 { "Main Pot".to_string() } else { format!("Side Pot #{p_idx}") };
                let names: Vec<String> = winners.iter().map(|&w| sess.seats[w].player_id.clone()).collect();
                side_pots.push(json!({
                    "name": pot_name,
                    "amount_bb": jr(net_slice / bb, 2),
                    "winners": names,
                    "hand": hand_desc,
                }));
                descs.push(format!("{pot_name} ({:.1}bb): {} ({hand_desc})", net_slice / bb, names.join(", ")));
            }
            sess.winner_summary = descs.join(" | ");
            sess.side_pots_summary = side_pots;
        }

        sess.undo_stack.clear();

        let mut win_deltas: HashMap<usize, f64> = HashMap::new();
        for (i, s) in sess.seats.iter_mut().enumerate() {
            // Keep the internal chip balance exact; serialization handles display rounding.
            // Rounding each player's stack here creates cumulative chips over long sessions.
            s.stack += payouts[i];
            let net_bb = (payouts[i] - s.committed_total) / bb;
            s.net_bb_last_hand = py_round(net_bb, 3);
            s.total_net_bb = py_round(s.total_net_bb + net_bb, 3);
            if payouts[i] > 1e-6 {
                win_deltas.insert(i, py_round(payouts[i] / bb, 2));
            }
        }
        sess.last_stack_deltas = win_deltas;
        sess.last_payouts = payouts;
        let text = sess.winner_summary.clone();
        Self::push_event(sess, "hand_end", text, None, 0.0);
        Self::touch(sess);

        if let Some(db) = &self.db {
            let hero = sess.seats.get(sess.hero_seat).cloned().unwrap_or_else(|| sess.seats[0].clone());
            let villain_id = sess
                .seats
                .iter()
                .find(|s| s.seat != sess.hero_seat)
                .map(|s| s.player_id.clone())
                .unwrap_or_else(|| "Table".into());
            let mut showdowns = Vec::new();
            if went_sd && sess.board.len() >= 3 {
                for &i in &alive {
                    let s = &sess.seats[i];
                    let Some(h) = s.hole_cards else { continue };
                    let last_bet = sess
                        .action_logs
                        .iter()
                        .rev()
                        .find(|a| a["player_id"].as_str() == Some(s.player_id.as_str()) && matches!(a["action"].as_str(), Some("bet" | "raise" | "all_in")))
                        .map(|a| a["bet_frac_pot"].clone())
                        .unwrap_or(json!(0.0));
                    showdowns.push(json!({
                        "player_id": s.player_id,
                        "hole_cards": format!("{}{}", card_str(h.0), card_str(h.1)),
                        "strength_bucket": strength_bucket(h, &sess.board),
                        "final_bet_frac": last_bet,
                    }));
                }
            }
            let saw_flop: Vec<String> = sess
                .seats
                .iter()
                .filter(|s| {
                    sess.street_idx > 0
                        && (s.in_hand
                            || sess.action_logs.iter().any(|a| {
                                a["player_id"].as_str() == Some(s.player_id.as_str()) && a["street"].as_str() != Some("preflop")
                            }))
                })
                .map(|s| s.player_id.clone())
                .collect();
            let hand_id = match &sess.external_hand_id {
                Some(e) if sess.hand_number == 1 => e.clone(),
                _ => format!("{}_h{}_{}", sess.session_id, sess.hand_number, short_hex(6)),
            };
            db.record_hand(&HandRecord {
                hand_id,
                table_id: sess.session_id.clone(),
                deal_id: sess.hand_number,
                board: cards_str(&sess.board),
                pot_bb: sess.pot_total() / bb,
                rake_bb: sess.rake_bb,
                final_street: sess.street().as_str().into(),
                went_to_showdown: went_sd,
                hero_id: hero.player_id.clone(),
                villain_id,
                hero_net_bb: hero.net_bb_last_hand,
                all_in_ev_bb: hero.net_bb_last_hand,
                aivat_net_bb: hero.net_bb_last_hand,
                actions: sess.action_logs.clone(),
                showdowns: Some(showdowns),
                saw_flop_players: Some(saw_flop),
                won_showdown_players: Some(won_sd),
            })?;
        }
        Ok(())
    }

    fn profile_brief(&self, player_id: &str) -> Value {
        let Some(model) = &self.opponent_model else { return Value::Null };
        let p = model.get_profile(player_id);
        let Some(m) = p.as_object() else { return Value::Null };
        let hud = |k: &str| m.get("hud_stats").and_then(|h| h.get(k)).and_then(|v| v.as_f64()).unwrap_or(0.0);
        json!({
            "hands_played": m.get("hands_played").cloned().unwrap_or(json!(0)),
            "dominant_archetype": m.get("dominant_archetype").cloned().unwrap_or(Value::Null),
            "vpip": jr(hud("vpip"), 3),
            "pfr": jr(hud("pfr"), 3),
            "drift_alert": m.get("drift_alert").cloned().unwrap_or(Value::Null),
        })
    }

    /// Exact port of Python `serialize_session` (strict fog-of-war on opponent cards).
    pub fn serialize_session(&self, sess: &CustomTableSession) -> Result<Value> {
        let bb = sess.big_blind;
        let cur_bet = sess.current_bet();
        let mut legal_actions: Vec<Value> = Vec::new();
        let mut to_call_bb = 0.0;
        if let (false, None, Some(a)) = (sess.finished, sess.awaiting_cards.as_ref(), sess.actor) {
            let st = self.build_state_for_seat(sess, a)?;
            legal_actions = st.legal_actions.iter().map(|l| l.to_value()).collect();
            to_call_bb = py_round(st.to_call() / bb, 2);
        }

        let alive_count = sess.seats.iter().filter(|s| s.in_hand).count();
        let mut visible: HashSet<Card> = sess.board.iter().copied().collect();
        let mut seat_dicts = Vec::with_capacity(sess.seats.len());
        for s in &sess.seats {
            let reveal = s.seat == sess.hero_seat || (sess.finished && s.in_hand && alive_count >= 2);
            let cards_out = match s.hole_cards {
                Some((a, b)) if reveal => {
                    visible.insert(a);
                    visible.insert(b);
                    json!([card_str(a), card_str(b)])
                }
                _ if (s.hole_cards.is_some() || s.in_hand) && !s.sitting_out && !s.waiting_for_next_hand => json!(["??", "??"]),
                _ => Value::Null,
            };
            seat_dicts.push(json!({
                "seat": s.seat,
                "player_id": s.player_id,
                "controller": s.controller,
                "position": sess.position_of(s.seat),
                "is_button": s.seat == sess.button_seat,
                "is_hero": s.seat == sess.hero_seat,
                "is_actor": !sess.finished && sess.actor == Some(s.seat),
                "just_acted": sess.last_acted_seat == Some(s.seat),
                "last_stack_delta_bb": jf(sess.last_stack_deltas.get(&s.seat).copied().unwrap_or(0.0)),
                "stack_bb": jr(s.stack / bb, 2),
                "initial_stack_bb": jr(s.initial_stack_bb, 2),
                "committed_street_bb": jr(s.committed_street / bb, 2),
                "committed_total_bb": jr(s.committed_total / bb, 2),
                "in_hand": s.in_hand,
                "all_in": s.all_in,
                "sitting_out": s.sitting_out,
                "waiting_for_next_hand": s.waiting_for_next_hand,
                "leave_after_hand": s.leave_after_hand,
                "pending_rebuy_bb": jr(s.pending_rebuy_bb, 2),
                "pending_set_stack_bb": s.pending_set_stack_bb.map(|x| jr(x, 2)),
                "pending_replacement": s.pending_replacement.as_ref().map(|r| r.to_value()),
                "hands_sat_out": s.hands_sat_out,
                "cards": cards_out,
                "has_known_cards": reveal && s.hole_cards.is_some(),
                "net_bb_last_hand": jr(s.net_bb_last_hand, 2),
                "total_net_bb": jr(s.total_net_bb, 2),
                "last_action_label": s.last_action_label,
                "profile": self.profile_brief(&s.player_id),
                "ai_telemetry": sess.last_ai_telemetry.get(&s.seat).cloned(),
            }));
        }

        let actor_seat = sess.actor.filter(|&a| a < sess.seats.len());
        let pending_bot_step = !sess.finished
            && sess.awaiting_cards.is_none()
            && actor_seat.map(|a| !is_human_like(&sess.seats[a].controller)).unwrap_or(false);
        let active_seats_count = sess.seats.iter().filter(|x| !x.sitting_out).count();
        let dealt_count = if sess.active_hand_seats.is_empty() { active_seats_count } else { sess.active_hand_seats.len() };
        let mut used: Vec<String> = visible.iter().map(|&c| card_str(c)).collect();
        used.sort();

        Ok(json!({
            "session_id": sess.session_id,
            "name": sess.name,
            "game_type": sess.game_type(),
            "num_seats": sess.seats.len(),
            "active_seats": active_seats_count,
            "active_hand_seats": sess.active_hand_seats,
            "hand_number": sess.hand_number,
            "street": sess.street().as_str(),
            "small_blind": jf(sess.small_blind),
            "big_blind": jf(sess.big_blind),
            "ante": jf(sess.ante),
            "straddle": sess.straddle,
            "straddle_active": sess.straddle && dealt_count >= 4,
            "rake_pct": jf(sess.rake_pct),
            "rake_cap_bb": jf(sess.rake_cap_bb),
            "deck_mode": sess.deck_mode,
            "step_mode": sess.step_mode,
            "dynamic_ecosystem": sess.dynamic_ecosystem,
            "pending_rules": Value::Object(sess.pending_rules.clone()),
            "state_version": sess.state_version,
            "pending_bot_step": pending_bot_step,
            "hero_autopilot": sess.seats.get(sess.hero_seat).map(|h| h.controller == "ai_rta").unwrap_or(false),
            "advisor_enabled": sess.advisor_enabled,
            "auto_top_up": sess.auto_top_up,
            "button_seat": sess.button_seat,
            "hero_seat": sess.hero_seat,
            "actor_seat": sess.actor,
            "actor_player_id": actor_seat.map(|a| sess.seats[a].player_id.clone()),
            "actor_controller": actor_seat.map(|a| sess.seats[a].controller.clone()),
            "last_acted_seat": sess.last_acted_seat,
            "board": cards_str(&sess.board),
            "used_cards": used,
            "pot_bb": jr(sess.pot_total() / bb, 2),
            "current_bet_bb": jr(cur_bet / bb, 2),
            "to_call_bb": jf(to_call_bb),
            "rake_bb": jr(sess.rake_bb, 3),
            "awaiting_cards": sess.awaiting_cards,
            "finished": sess.finished,
            "can_undo": !sess.undo_stack.is_empty(),
            "winner_summary": sess.winner_summary,
            "side_pots": sess.side_pots_summary,
            "seats": seat_dicts,
            "legal_actions": legal_actions,
            "actions": sess.actions.iter().map(|a| a.to_value()).collect::<Vec<_>>(),
            "event_feed": sess.event_feed.iter().cloned().collect::<Vec<_>>(),
            "advisor": sess.last_advisor_decision,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::schema::DecisionResponse;

    struct CheckCall;
    impl Decider for CheckCall {
        fn decide(&self, state: &GameState) -> Result<DecisionResponse> {
            let act = if state.legal_actions.iter().any(|l| l.action == ActionType::Check) { ActionType::Check } else { ActionType::Call };
            Ok(DecisionResponse {
                hand_id: state.hand_id.clone(),
                recommended_action: act,
                amount: 0.0,
                strategy: vec![(act.as_str().into(), 1.0)],
                action_evs: vec![],
                engine_tier: "stub".into(),
                exploitability_pct_pot: None,
                iterations: 0,
                latency_ms: 0.0,
                metadata: Map::new(),
            })
        }
    }

    #[test]
    fn folded_biggest_contributor_dead_money_goes_to_winner() {
        let mgr = CustomTableManager::new(Arc::new(CheckCall), None, None, None, 2026);
        let t = mgr
            .create_table(&json!({
                "deck_mode": "manual",
                "rake_pct": 0.0,
                "initial_board": ["2c", "5d", "9h", "Js", "3c"],
                "initial_pot_bb": 0.0,
                "seats": [
                    {"player_id": "L0", "controller": "human", "stack_bb": 50.0, "hole_cards": ["As", "Ah"]},
                    {"player_id": "L1", "controller": "manual", "stack_bb": 50.0, "hole_cards": ["Ks", "Kh"]},
                    {"player_id": "F2", "controller": "manual", "stack_bb": 100.0, "hole_cards": ["4c", "4d"]},
                ],
            }))
            .unwrap();
        let sid = t["session_id"].as_str().unwrap().to_string();
        let mut g = mgr.inner.lock();
        let sess = g.sessions.get_mut(&sid).unwrap();
        sess.seats[0].committed_total = 50.0;
        sess.seats[0].stack = 0.0;
        sess.seats[1].committed_total = 50.0;
        sess.seats[1].stack = 0.0;
        sess.seats[2].committed_total = 100.0;
        sess.seats[2].stack = 0.0;
        sess.seats[2].in_hand = false;
        mgr.finish_hand(sess, None).unwrap();
        assert!((sess.seats[0].stack - 200.0).abs() < 1e-6);
        let total: f64 = sess.seats.iter().map(|s| s.stack).sum();
        assert!((total - 200.0).abs() < 1e-6);
    }

    #[test]
    fn blind_posting_preserves_sub_nanostack_remainder() {
        let mgr = CustomTableManager::new(Arc::new(CheckCall), None, None, None, 2026);
        let t = mgr.create_table(&json!({
            "seats": [
                {"player_id": "Dust", "controller": "human", "stack_bb": 50.0},
                {"player_id": "Other", "controller": "manual", "stack_bb": 50.0},
            ],
        })).unwrap();
        let sid = t["session_id"].as_str().unwrap().to_string();
        let mut g = mgr.inner.lock();
        let sess = g.sessions.get_mut(&sid).unwrap();
        let initial = 1.0 + 5e-10;
        sess.seats[0].stack = initial;
        sess.seats[0].committed_street = 0.0;
        sess.seats[0].committed_total = 0.0;
        sess.seats[0].all_in = false;

        CustomTableManager::post_blind(&mut sess.seats[0], 1.0, "test blind");

        assert!(sess.seats[0].all_in);
        assert!(sess.seats[0].stack > 0.0 && sess.seats[0].stack < 1e-9);
        assert!((sess.seats[0].stack + sess.seats[0].committed_total - initial).abs() < 1e-15);
    }

    #[test]
    fn labels() {
        assert_eq!(position_labels(9).len(), 9);
        assert_eq!(position_labels(10), vec!["BTN", "SB", "BB", "EP1", "EP2", "EP3", "EP4", "EP5", "EP6", "EP7"]);
        assert_eq!(position_labels(1), vec!["BTN", "SB", "BB"]);
    }
}
