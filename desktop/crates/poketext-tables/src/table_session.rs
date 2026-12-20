//! Port of `poketext/server/table_session.py`: private heads-up cash table (human vs the AI
//! decider) with optional live RTA advisor, persisting every completed hand via [`HandStore`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;
use poketext_core::cards::{card_to_str, evaluate_hand, hand_category_name, seeded_rng, Card};
use poketext_core::schema::{
    classify_node_key, ActionEvent, ActionType, GameState, LegalAction, SeatState, Street,
};
use poketext_core::{Decider, HandRecord, HandStore, PoketextError, Result, TableRecord};
use rand::rngs::StdRng;
use serde_json::{json, Value};

use crate::util::{
    cards_str, get_nn, py_float, py_round, py_str, sample, short_hex, strength_bucket, truthy, jr,
};

const STREETS: [Street; 4] = Street::ALL;

/// State machine for a single interactive HU cash-game hand.
#[derive(Debug, Clone)]
pub struct InteractiveHandSession {
    pub session_id: String,
    pub human_id: String,
    pub ai_id: String,
    pub hand_number: i64,
    pub human_is_btn: bool,
    pub starting_stack_bb: f64,
    pub small_blind: f64,
    pub big_blind: f64,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    pub advisor_enabled: bool,
    pub btn_cards: (Card, Card),
    pub bb_cards: (Card, Card),
    pub full_board: [Card; 5],
    pub street_idx: usize,
    pub stacks: [f64; 2],
    pub committed_total: [f64; 2],
    pub committed_street: [f64; 2],
    pub in_hand: [bool; 2],
    pub all_in: [bool; 2],
    pub acted_since_agg: [bool; 2],
    /// Seat 0 = BB, seat 1 = BTN/SB.
    pub actor: usize,
    pub last_raise_delta: f64,
    pub actions: Vec<ActionEvent>,
    pub action_logs: Vec<Value>,
    pub finished: bool,
    pub winner_summary: String,
    pub human_net_bb: f64,
    pub rake_bb: f64,
    pub last_ai_decision: Option<Value>,
    pub last_advisor_decision: Option<Value>,
    pub turn_started: Instant,
}

impl InteractiveHandSession {
    pub fn human_seat(&self) -> usize {
        if self.human_is_btn {
            1
        } else {
            0
        }
    }
    pub fn ai_seat(&self) -> usize {
        1 - self.human_seat()
    }
    pub fn street(&self) -> Street {
        STREETS[self.street_idx]
    }
    pub fn visible_board(&self) -> &[Card] {
        &self.full_board[..self.street().expected_board_len()]
    }
    fn hole_by_seat(&self) -> [(Card, Card); 2] {
        [self.bb_cards, self.btn_cards]
    }
    fn pid(&self, seat: usize) -> &str {
        if seat == self.human_seat() {
            &self.human_id
        } else {
            &self.ai_id
        }
    }
}

struct Inner {
    rng: StdRng,
    sessions: HashMap<String, InteractiveHandSession>,
    hand_counters: HashMap<String, i64>,
}

/// Manages active interactive HU tables, drives AI turns and persists completed hands.
pub struct InteractiveTableManager {
    ai: Arc<dyn Decider>,
    advisor: Arc<dyn Decider>,
    db: Option<Arc<dyn HandStore>>,
    inner: Mutex<Inner>,
}

/// Arguments of [`InteractiveTableManager::start_hand`] (Python defaults via `Default`).
#[derive(Debug, Clone)]
pub struct StartHandOptions {
    pub human_id: String,
    pub starting_stack_bb: f64,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    pub advisor_enabled: bool,
    pub session_id: Option<String>,
}

impl Default for StartHandOptions {
    fn default() -> Self {
        Self {
            human_id: "Human_Pro".into(),
            starting_stack_bb: 100.0,
            rake_pct: 0.05,
            rake_cap_bb: 3.0,
            advisor_enabled: true,
            session_id: None,
        }
    }
}

impl StartHandOptions {
    /// Parse the `/v1/table/new` JSON body exactly like api.py.
    pub fn from_payload(payload: &Value) -> Result<Self> {
        let d = Self::default();
        let empty = serde_json::Map::new();
        let m = payload.as_object().unwrap_or(&empty);
        Ok(Self {
            human_id: m.get("human_id").map(py_str).unwrap_or(d.human_id),
            starting_stack_bb: m.get("starting_stack_bb").map(py_float).transpose()?.unwrap_or(d.starting_stack_bb),
            rake_pct: m.get("rake_pct").map(py_float).transpose()?.unwrap_or(d.rake_pct),
            rake_cap_bb: m.get("rake_cap_bb").map(py_float).transpose()?.unwrap_or(d.rake_cap_bb),
            advisor_enabled: m.get("advisor_enabled").map(truthy).unwrap_or(true),
            session_id: get_nn(m, "session_id").map(py_str),
        })
    }
}

impl InteractiveTableManager {
    /// `advisor` defaults to `ai` (Python `advisor_router or ai_router`); Python seed default 2026.
    pub fn new(ai: Arc<dyn Decider>, advisor: Option<Arc<dyn Decider>>, db: Option<Arc<dyn HandStore>>, seed: u64) -> Self {
        let advisor = advisor.unwrap_or_else(|| ai.clone());
        Self {
            ai,
            advisor,
            db,
            inner: Mutex::new(Inner { rng: seeded_rng(seed), sessions: HashMap::new(), hand_counters: HashMap::new() }),
        }
    }

    pub fn start_hand(&self, opts: StartHandOptions) -> Result<Value> {
        let mut g = self.inner.lock();
        let sid = opts.session_id.clone().unwrap_or_else(|| format!("tbl_{}", short_hex(8)));
        let hand_num = g.hand_counters.get(&sid).copied().unwrap_or(0) + 1;
        g.hand_counters.insert(sid.clone(), hand_num);
        let human_is_btn = hand_num % 2 == 1;

        let deck: Vec<Card> = (0..52).collect();
        let cards = sample(&mut g.rng, &deck, 9)?;
        let bb = 1.0;
        let sb = 0.5;
        let stack_chips = opts.starting_stack_bb * bb;

        let sess = InteractiveHandSession {
            session_id: sid.clone(),
            human_id: opts.human_id,
            ai_id: "Poketext_RTA".into(),
            hand_number: hand_num,
            human_is_btn,
            starting_stack_bb: opts.starting_stack_bb,
            small_blind: sb,
            big_blind: bb,
            rake_pct: opts.rake_pct,
            rake_cap_bb: opts.rake_cap_bb,
            advisor_enabled: opts.advisor_enabled,
            btn_cards: (cards[0], cards[1]),
            bb_cards: (cards[2], cards[3]),
            full_board: [cards[4], cards[5], cards[6], cards[7], cards[8]],
            street_idx: 0,
            stacks: [stack_chips - bb, stack_chips - sb],
            committed_total: [bb, sb],
            committed_street: [bb, sb],
            in_hand: [true, true],
            all_in: [false, false],
            acted_since_agg: [false, false],
            actor: 1,
            last_raise_delta: bb,
            actions: Vec::new(),
            action_logs: Vec::new(),
            finished: false,
            winner_summary: String::new(),
            human_net_bb: 0.0,
            rake_bb: 0.0,
            last_ai_decision: None,
            last_advisor_decision: None,
            turn_started: Instant::now(),
        };
        if let Some(db) = &self.db {
            db.upsert_table(&TableRecord {
                table_id: sid.clone(),
                game_type: "nlhe_hu".into(),
                small_blind: sb,
                big_blind: bb,
                ante: 0.0,
                rake_pct: opts.rake_pct,
                rake_cap_bb: opts.rake_cap_bb,
                no_flop_no_drop: true,
            })?;
        }
        g.sessions.insert(sid.clone(), sess);
        let sess = g.sessions.get_mut(&sid).expect("just inserted");
        self.advance_until_human_or_done(sess)?;
        self.serialize_session(sess)
    }

    /// Unknown session -> `NotFound` (Python `KeyError`).
    pub fn apply_human_action(&self, session_id: &str, action: &str, amount: f64, advisor_enabled: Option<bool>) -> Result<Value> {
        let mut g = self.inner.lock();
        let sess = g
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| PoketextError::NotFound(format!("'Unknown session_id: {session_id}'")))?;
        if let Some(a) = advisor_enabled {
            sess.advisor_enabled = a;
        }
        if sess.finished {
            return self.serialize_session(sess);
        }
        if sess.actor != sess.human_seat() {
            self.advance_until_human_or_done(sess)?;
            return self.serialize_session(sess);
        }
        let decision_ms = sess.turn_started.elapsed().as_secs_f64() * 1000.0;
        let act_type = ActionType::parse(&action.to_lowercase())?;
        let hs = sess.human_seat();
        self.execute_action(sess, hs, act_type, amount, decision_ms)?;
        self.advance_until_human_or_done(sess)?;
        self.serialize_session(sess)
    }

    /// Parse the `/v1/table/action` JSON body like api.py and apply it.
    pub fn apply_human_action_payload(&self, payload: &Value) -> Result<Value> {
        let m = payload.as_object().ok_or_else(|| PoketextError::invalid("JSON object expected"))?;
        let sid = m.get("session_id").map(py_str).ok_or_else(|| PoketextError::invalid("'session_id'"))?;
        let action = m.get("action").map(py_str).ok_or_else(|| PoketextError::invalid("'action'"))?;
        let amount = m.get("amount").map(py_float).transpose()?.unwrap_or(0.0);
        let adv = get_nn(m, "advisor_enabled").map(truthy);
        self.apply_human_action(&sid, &action, amount, adv)
    }

    pub fn session_ids(&self) -> Vec<String> {
        self.inner.lock().sessions.keys().cloned().collect()
    }

    fn build_state_for_seat(&self, sess: &InteractiveHandSession, seat: usize) -> Result<GameState> {
        let opp = 1 - seat;
        let to_call = (sess.committed_street[opp] - sess.committed_street[seat]).max(0.0);
        let max_commit_street = sess.committed_street[seat] + sess.stacks[seat];
        let mut legal = Vec::new();
        if to_call > 1e-9 {
            legal.push(LegalAction::new(ActionType::Fold, 0.0, 0.0));
            let call_target = sess.committed_street[seat] + to_call.min(sess.stacks[seat]);
            legal.push(LegalAction::new(ActionType::Call, call_target, call_target));
            if sess.stacks[seat] > to_call + 1e-9 && !sess.all_in[opp] {
                let min_raise = max_commit_street.min(sess.committed_street[opp] + sess.big_blind.max(sess.last_raise_delta));
                legal.push(LegalAction::new(ActionType::Raise, min_raise, max_commit_street));
            }
        } else {
            legal.push(LegalAction::new(ActionType::Check, 0.0, 0.0));
            if sess.stacks[seat] > 1e-9 && !sess.all_in[opp] {
                let min_bet = max_commit_street.min(sess.big_blind);
                legal.push(LegalAction::new(ActionType::Bet, min_bet, max_commit_street));
            }
        }
        let hole = sess.hole_by_seat()[seat];
        let seats = (0..2)
            .map(|s| SeatState {
                seat: s as i64,
                player_id: sess.pid(s).to_string(),
                stack: py_round(sess.stacks[s], 4),
                committed_street: py_round(sess.committed_street[s], 4),
                committed_total: py_round(sess.committed_total[s], 4),
                in_hand: sess.in_hand[s],
                all_in: sess.all_in[s],
            })
            .collect();
        let mut st = GameState::new(
            format!("{}_h{}", sess.session_id, sess.hand_number),
            sess.street(),
            seat as i64,
            1,
            [card_to_str(hole.0)?, card_to_str(hole.1)?],
            cards_str(sess.visible_board()),
            seats,
        );
        st.game_type = "nlhe_hu".into();
        st.actions = sess.actions.clone();
        st.legal_actions = legal;
        st.small_blind = sess.small_blind;
        st.big_blind = sess.big_blind;
        st.rake_pct = sess.rake_pct;
        st.rake_cap = sess.rake_cap_bb * sess.big_blind;
        Ok(st)
    }

    fn execute_action(&self, sess: &mut InteractiveHandSession, seat: usize, mut act: ActionType, amount: f64, decision_ms: f64) -> Result<()> {
        let state_before = self.build_state_for_seat(sess, seat)?;
        let node_key = classify_node_key(&state_before);
        let pot_before = sess.big_blind.max(state_before.pot());
        let eff_spr = state_before.effective_stack() / pot_before;
        let player_id = sess.pid(seat).to_string();
        let street = sess.street();
        let ai_seat = sess.ai_seat();

        let opp = 1 - seat;
        let to_call = (sess.committed_street[opp] - sess.committed_street[seat]).max(0.0);
        let max_commit_street = sess.committed_street[seat] + sess.stacks[seat];
        let mut bet_frac = 0.0;
        let log = |action: &str, bet_frac: f64| {
            json!({
                "player_id": player_id,
                "street": street.as_str(),
                "node_key": node_key,
                "action": action,
                "bet_frac_pot": py_round(bet_frac, 4),
                "effective_spr": py_round(eff_spr, 3),
                "decision_time_ms": py_round(decision_ms, 2),
                "is_hero": seat == ai_seat,
                "caused_fold": false,
            })
        };

        if act == ActionType::Fold {
            if to_call <= 1e-9 {
                act = ActionType::Check;
            } else {
                sess.in_hand[seat] = false;
                sess.actions.push(ActionEvent { street, seat: seat as i64, action: ActionType::Fold, amount: 0.0 });
                sess.action_logs.push(log("fold", 0.0));
                let n = sess.action_logs.len();
                if n >= 2 && matches!(sess.action_logs[n - 2]["action"].as_str(), Some("bet" | "raise" | "all_in")) {
                    sess.action_logs[n - 2]["caused_fold"] = json!(true);
                }
                return self.finish_hand(sess);
            }
        }

        let do_call = |sess: &mut InteractiveHandSession| {
            let add = to_call.min(sess.stacks[seat]);
            sess.stacks[seat] -= add;
            sess.committed_street[seat] += add;
            sess.committed_total[seat] += add;
            if sess.stacks[seat] <= 1e-9 {
                sess.stacks[seat] = 0.0;
                sess.all_in[seat] = true;
            }
            sess.actions.push(ActionEvent { street, seat: seat as i64, action: ActionType::Call, amount: sess.committed_street[seat] });
            sess.acted_since_agg[seat] = true;
        };

        let logged_action: String;
        if act == ActionType::Check {
            sess.actions.push(ActionEvent { street, seat: seat as i64, action: ActionType::Check, amount: 0.0 });
            sess.acted_since_agg[seat] = true;
            logged_action = "check".into();
        } else if act == ActionType::Call {
            do_call(sess);
            logged_action = "call".into();
        } else {
            let target = if act == ActionType::AllIn {
                max_commit_street
            } else if to_call <= 1e-9 {
                let min_bet_target = max_commit_street.min(sess.committed_street[seat] + sess.big_blind);
                min_bet_target.max(max_commit_street.min(amount))
            } else {
                let min_raise_target =
                    max_commit_street.min(sess.committed_street[opp] + sess.big_blind.max(sess.last_raise_delta));
                min_raise_target.max(max_commit_street.min(amount))
            };
            if to_call > 1e-9 && target <= sess.committed_street[opp] + 1e-9 {
                do_call(sess);
                logged_action = "call".into();
            } else {
                let add = target - sess.committed_street[seat];
                bet_frac = add / pot_before;
                let raise_inc = (target - sess.committed_street[opp]).max(0.0);
                let full_raise = to_call <= 1e-9 || raise_inc >= sess.last_raise_delta - 1e-9;
                if full_raise && raise_inc > 0.0 {
                    sess.last_raise_delta = sess.last_raise_delta.max(raise_inc);
                }
                sess.stacks[seat] -= add;
                sess.committed_street[seat] = target;
                sess.committed_total[seat] += add;
                let ev_act = if sess.stacks[seat] <= 1e-9 {
                    sess.stacks[seat] = 0.0;
                    sess.all_in[seat] = true;
                    ActionType::AllIn
                } else if to_call <= 1e-9 {
                    ActionType::Bet
                } else {
                    ActionType::Raise
                };
                sess.actions.push(ActionEvent { street, seat: seat as i64, action: ev_act, amount: sess.committed_street[seat] });
                sess.acted_since_agg[seat] = true;
                if full_raise || !sess.acted_since_agg[opp] {
                    sess.acted_since_agg[opp] = false;
                }
                logged_action = ev_act.as_str().into();
            }
        }
        sess.action_logs.push(log(&logged_action, bet_frac));

        if sess.all_in[0] && sess.all_in[1] {
            sess.street_idx = 3;
            return self.finish_hand(sess);
        }
        if sess.acted_since_agg[0] && sess.acted_since_agg[1] && (sess.committed_street[0] - sess.committed_street[1]).abs() < 1e-9 {
            if sess.street_idx >= 3 || sess.all_in[0] || sess.all_in[1] {
                sess.street_idx = 3;
                return self.finish_hand(sess);
            }
            sess.street_idx += 1;
            sess.committed_street = [0.0, 0.0];
            sess.acted_since_agg = [false, false];
            sess.last_raise_delta = sess.big_blind;
            sess.actor = 0; // OOP (BB) acts first postflop
        } else {
            sess.actor = opp;
        }
        Ok(())
    }

    fn advance_until_human_or_done(&self, sess: &mut InteractiveHandSession) -> Result<()> {
        let mut guard = 0;
        while !sess.finished && sess.actor == sess.ai_seat() && guard < 12 {
            guard += 1;
            let ai_state = self.build_state_for_seat(sess, sess.ai_seat())?;
            let dec = self.ai.decide(&ai_state)?;
            sess.last_ai_decision = Some(dec.to_value());
            let ai_seat = sess.ai_seat();
            self.execute_action(sess, ai_seat, dec.recommended_action, dec.amount, dec.latency_ms)?;
        }
        if !sess.finished && sess.actor == sess.human_seat() {
            sess.turn_started = Instant::now();
            if sess.advisor_enabled {
                let hs = self.build_state_for_seat(sess, sess.human_seat())?;
                let adv = self.advisor.decide(&hs)?;
                sess.last_advisor_decision = Some(adv.to_value());
            } else {
                sess.last_advisor_decision = None;
            }
        }
        Ok(())
    }

    fn finish_hand(&self, sess: &mut InteractiveHandSession) -> Result<()> {
        sess.finished = true;
        sess.last_advisor_decision = None;
        let pot_total = sess.committed_total[0] + sess.committed_total[1];
        let called_pot = 2.0 * sess.committed_total[0].min(sess.committed_total[1]);
        let mut rake = 0.0;
        if sess.rake_pct > 0.0 && sess.street_idx > 0 {
            let cap = if sess.rake_cap_bb > 0.0 { sess.rake_cap_bb * sess.big_blind } else { called_pot };
            rake = (called_pot * sess.rake_pct).min(cap);
        }
        let net_pot = pot_total - rake;
        sess.rake_bb = rake / sess.big_blind;

        let went_sd = sess.in_hand[0] && sess.in_hand[1];
        let hole_by_seat = sess.hole_by_seat();
        let mut won_players: Vec<String> = Vec::new();
        let hs = sess.human_seat();
        let who = |seat: usize| if hs == seat { "Humano" } else { "Poketext RTA" };

        let payouts: [f64; 2];
        if !sess.in_hand[0] {
            payouts = [0.0, net_pot];
            sess.winner_summary = format!("{} gana por fold (+{:.2} bb)", who(1), net_pot);
        } else if !sess.in_hand[1] {
            payouts = [net_pot, 0.0];
            sess.winner_summary = format!("{} gana por fold (+{:.2} bb)", who(0), net_pot);
        } else {
            let ev = |h: (Card, Card)| {
                let mut v = vec![h.0, h.1];
                v.extend_from_slice(&sess.full_board);
                evaluate_hand(&v)
            };
            let s0 = ev(hole_by_seat[0]);
            let s1 = ev(hole_by_seat[1]);
            if s0 > s1 {
                payouts = [net_pot, 0.0];
                won_players.push(sess.pid(0).to_string());
                sess.winner_summary =
                    format!("{} gana al showdown con {} (bote {:.2} bb)", who(0), hand_category_name(s0), net_pot);
            } else if s1 > s0 {
                payouts = [0.0, net_pot];
                won_players.push(sess.pid(1).to_string());
                sess.winner_summary =
                    format!("{} gana al showdown con {} (bote {:.2} bb)", who(1), hand_category_name(s1), net_pot);
            } else {
                payouts = [0.5 * net_pot, 0.5 * net_pot];
                won_players.extend([sess.human_id.clone(), sess.ai_id.clone()]);
                sess.winner_summary = format!("Empate ({}), bote repartido", hand_category_name(s0));
            }
        }
        let ai_seat = sess.ai_seat();
        sess.human_net_bb = (payouts[hs] - sess.committed_total[hs]) / sess.big_blind;
        let ai_net_bb = (payouts[ai_seat] - sess.committed_total[ai_seat]) / sess.big_blind;

        if let Some(db) = &self.db {
            let mut showdowns = Vec::new();
            if went_sd {
                for (seat, &h) in hole_by_seat.iter().enumerate() {
                    let pid = sess.pid(seat).to_string();
                    let last_bet = sess
                        .action_logs
                        .iter()
                        .rev()
                        .find(|a| a["player_id"].as_str() == Some(pid.as_str()) && matches!(a["action"].as_str(), Some("bet" | "raise" | "all_in")))
                        .map(|a| a["bet_frac_pot"].clone())
                        .unwrap_or(json!(0.0));
                    showdowns.push(json!({
                        "player_id": pid,
                        "hole_cards": format!("{}{}", card_to_str(h.0)?, card_to_str(h.1)?),
                        "strength_bucket": strength_bucket(h, &sess.full_board),
                        "final_bet_frac": last_bet,
                    }));
                }
            }
            let saw_flop = if sess.street_idx > 0 { vec![sess.human_id.clone(), sess.ai_id.clone()] } else { Vec::new() };
            db.record_hand(&HandRecord {
                hand_id: format!("{}_h{}_{}", sess.session_id, sess.hand_number, short_hex(6)),
                table_id: sess.session_id.clone(),
                deal_id: sess.hand_number,
                board: cards_str(sess.visible_board()),
                pot_bb: pot_total / sess.big_blind,
                rake_bb: sess.rake_bb,
                final_street: sess.street().as_str().into(),
                went_to_showdown: went_sd,
                hero_id: sess.ai_id.clone(),
                villain_id: sess.human_id.clone(),
                hero_net_bb: ai_net_bb,
                all_in_ev_bb: ai_net_bb,
                aivat_net_bb: ai_net_bb,
                actions: sess.action_logs.clone(),
                showdowns: Some(showdowns),
                saw_flop_players: Some(saw_flop),
                won_showdown_players: Some(won_players),
            })?;
        }
        Ok(())
    }

    /// Same keys as Python `serialize_session`.
    pub fn serialize_session(&self, sess: &InteractiveHandSession) -> Result<Value> {
        let hole_by_seat = sess.hole_by_seat();
        let hs = sess.human_seat();
        let ai = sess.ai_seat();
        let human_hole = cards_str(&[hole_by_seat[hs].0, hole_by_seat[hs].1]);
        let ai_hole = if sess.finished && sess.in_hand[0] && sess.in_hand[1] {
            cards_str(&[hole_by_seat[ai].0, hole_by_seat[ai].1])
        } else {
            vec!["??".to_string(), "??".to_string()]
        };
        let legal_actions: Vec<Value> = if sess.finished || sess.actor != hs {
            Vec::new()
        } else {
            self.build_state_for_seat(sess, hs)?.legal_actions.iter().map(|l| l.to_value()).collect()
        };
        let bb = sess.big_blind;
        Ok(json!({
            "session_id": sess.session_id,
            "hand_number": sess.hand_number,
            "street": sess.street().as_str(),
            "finished": sess.finished,
            "human_id": sess.human_id,
            "ai_id": sess.ai_id,
            "human_position": if sess.human_is_btn { "BTN/SB" } else { "BB" },
            "ai_position": if sess.human_is_btn { "BB" } else { "BTN/SB" },
            "human_cards": human_hole,
            "ai_cards": ai_hole,
            "board": cards_str(sess.visible_board()),
            "pot_bb": jr((sess.committed_total[0] + sess.committed_total[1]) / bb, 2),
            "rake_pct": sess.rake_pct,
            "rake_bb": jr(sess.rake_bb, 3),
            "human_stack_bb": jr(sess.stacks[hs] / bb, 2),
            "ai_stack_bb": jr(sess.stacks[ai] / bb, 2),
            "human_committed_street_bb": jr(sess.committed_street[hs] / bb, 2),
            "ai_committed_street_bb": jr(sess.committed_street[ai] / bb, 2),
            "to_call_bb": jr((sess.committed_street[ai] - sess.committed_street[hs]).max(0.0) / bb, 2),
            "legal_actions": legal_actions,
            "actions": sess.actions.iter().map(|a| a.to_value()).collect::<Vec<_>>(),
            "winner_summary": sess.winner_summary,
            "human_net_bb": jr(sess.human_net_bb, 2),
            "advisor_enabled": sess.advisor_enabled,
            "advisor": sess.last_advisor_decision,
            "ai_last_telemetry": sess.last_ai_decision,
        }))
    }
}
