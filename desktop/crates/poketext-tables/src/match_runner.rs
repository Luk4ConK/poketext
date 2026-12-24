//! Port of `poketext/evaluation/match_runner.py`: heads-up NLHE Duplicate Match arena with
//! AIVAT chance correction, all-in EV and optional hand persistence through [`HandStore`].

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use poketext_core::cards::{seeded_rng, Card};
use poketext_core::schema::{
    classify_node_key, ActionEvent, ActionType, GameState, LegalAction, SeatState, Street,
};
use poketext_core::{HandRecord, HandStore, PoketextError, Result, TableRecord};
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use serde_json::{json, Value};

use crate::baselines::PokerAgent;
use crate::fast_eval::{fast_eval_hole_board, fast_hu_equity};
use crate::stats::{summarize_match, HandOutcome, MatchSummary};
use crate::util::{card_static, card_str, cards_str, py_round, strength_bucket};

const STREETS: [Street; 4] = Street::ALL;
const FULL_DECK: [Card; 52] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48,
    49, 50, 51,
];

#[derive(Debug, Clone, PartialEq)]
pub struct MatchConfig {
    /// Each deal produces 2 mirrored hands if `duplicate`.
    pub num_deals: usize,
    pub duplicate: bool,
    pub starting_stack_bb: f64,
    pub small_blind: f64,
    pub big_blind: f64,
    pub rake_pct: f64,
    pub rake_cap_bb: f64,
    pub seed: u64,
    pub aivat_preflop_scale_bb: f64,
    pub aivat_mc_samples: usize,
    pub log_jsonl_path: Option<PathBuf>,
    pub table_id: String,
}

impl Default for MatchConfig {
    fn default() -> Self {
        Self {
            num_deals: 100,
            duplicate: true,
            starting_stack_bb: 100.0,
            small_blind: 0.5,
            big_blind: 1.0,
            rake_pct: 0.0,
            rake_cap_bb: 0.0,
            seed: 2026,
            aivat_preflop_scale_bb: 2.5,
            aivat_mc_samples: 200,
            log_jsonl_path: None,
            table_id: "arena_hu_100bb".into(),
        }
    }
}

/// Equity of h0 vs h1 on `board` (exact on turn/river and on the flop when samples >= 990, MC otherwise).
pub fn exact_or_mc_hu_equity(
    h0: (Card, Card),
    h1: (Card, Card),
    board: &[Card],
    mc_samples: usize,
    rng: &mut StdRng,
) -> f64 {
    fast_hu_equity(h0, h1, board, mc_samples, rng)
}

#[allow(clippy::too_many_arguments)]
fn action_log(
    player_id: &str,
    street: Street,
    node_key: &str,
    action: &str,
    bet_frac: f64,
    eff_spr: f64,
    decision_ms: f64,
    is_hero: bool,
) -> Value {
    json!({
        "player_id": player_id,
        "street": street.as_str(),
        "node_key": node_key,
        "action": action,
        "bet_frac_pot": py_round(bet_frac, 4),
        "effective_spr": py_round(eff_spr, 3),
        "decision_time_ms": py_round(decision_ms, 2),
        "is_hero": is_hero,
        "caused_fold": false,
    })
}

/// Exact chip accounting of one played HU hand, handed to the audit callback of
/// [`run_duplicate_match_audited`]. Seat 0 = BB (OOP), seat 1 = BTN/SB (IP). Amounts in chips.
/// Audit/test helper: not part of the JSON API.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct HuHandAudit<'a> {
    pub hand_id: &'a str,
    pub deal_id: i64,
    pub seat_assignment: i64,
    pub hero_seat: usize,
    pub names: &'a [String; 2],
    pub hole_by_seat: [(Card, Card); 2],
    pub board: [Card; 5],
    pub starting_stack: f64,
    /// Stacks after the payouts were applied.
    pub final_stacks: [f64; 2],
    pub committed_total: [f64; 2],
    pub payouts: [f64; 2],
    pub rake: f64,
    pub in_hand: [bool; 2],
    pub final_street: Street,
    pub actions: &'a [ActionEvent],
    pub outcome: &'a HandOutcome,
}

/// Audit callback type of [`run_duplicate_match_audited`].
#[doc(hidden)]
pub type HuAuditFn<'f> = dyn FnMut(&HuHandAudit<'_>) + 'f;

fn is_aggr_log(v: &Value) -> bool {
    matches!(v["action"].as_str(), Some("bet" | "raise" | "all_in"))
}

/// Play one complete HUNL hand. Seat 0 = BB (OOP), seat 1 = BTN/SB (IP).
#[allow(clippy::too_many_arguments)]
fn play_single_hu_hand(
    hand_id: &str,
    deal_id: i64,
    seat_assignment: i64,
    names: &[String; 2],
    agent_btn: &mut dyn PokerAgent,
    agent_bb: &mut dyn PokerAgent,
    hero_is_btn: bool,
    btn_cards: (Card, Card),
    bb_cards: (Card, Card),
    full_board: [Card; 5],
    cfg: &MatchConfig,
    eval_rng: &mut StdRng,
    db: Option<&Arc<dyn HandStore>>,
    audit: Option<&mut HuAuditFn<'_>>,
) -> Result<HandOutcome> {
    let bb = cfg.big_blind;
    let sb = cfg.small_blind;
    let stack_chips = cfg.starting_stack_bb * bb;
    let record_db = db.is_some();

    let agents: [&mut dyn PokerAgent; 2] = [agent_bb, agent_btn];
    let hole_by_seat = [bb_cards, btn_cards];
    let hole_strs = [
        [card_str(bb_cards.0), card_str(bb_cards.1)],
        [card_str(btn_cards.0), card_str(btn_cards.1)],
    ];
    let hero_seat: usize = if hero_is_btn { 1 } else { 0 };

    let mut stacks = [stack_chips - bb, stack_chips - sb];
    let mut committed_total = [bb, sb];
    let mut committed_street = [bb, sb];
    let mut in_hand = [true, true];
    let mut all_in = [stacks[0] <= 1e-9, stacks[1] <= 1e-9];
    let mut action_logs: Vec<Value> = Vec::new();
    let mut acted_at_bet = [0.0f64; 2];
    let mut hero_tiers: Vec<String> = Vec::with_capacity(4);
    let mut hero_latencies: Vec<f64> = Vec::with_capacity(4);

    // Reuse one GameState across the whole hand to eliminate per-action Vec/String churn.
    let mut state = GameState::new(
        hand_id,
        Street::Preflop,
        1,
        1,
        [String::new(), String::new()],
        Vec::with_capacity(5),
        vec![
            SeatState {
                seat: 0,
                player_id: names[0].clone(),
                stack: py_round(stacks[0], 6),
                committed_street: py_round(committed_street[0], 6),
                committed_total: py_round(committed_total[0], 6),
                in_hand: true,
                all_in: all_in[0],
            },
            SeatState {
                seat: 1,
                player_id: names[1].clone(),
                stack: py_round(stacks[1], 6),
                committed_street: py_round(committed_street[1], 6),
                committed_total: py_round(committed_total[1], 6),
                in_hand: true,
                all_in: all_in[1],
            },
        ],
    );
    state.game_type = "nlhe_hu".into();
    state.actions = Vec::with_capacity(16);
    state.legal_actions = Vec::with_capacity(3);
    state.small_blind = sb;
    state.big_blind = bb;
    state.rake_pct = cfg.rake_pct;
    state.rake_cap = cfg.rake_cap_bb * bb;

    let mut pot_at_street_deal: [Option<f64>; 4] = [None; 4];
    let mut all_in_street: Option<Street> = None;
    let mut final_street = Street::Preflop;

    for (s_idx, &street) in STREETS.iter().enumerate() {
        final_street = street;
        let target_board_len = street.expected_board_len();

        if s_idx > 0 {
            pot_at_street_deal[s_idx] = Some(committed_total[0] + committed_total[1]);
            committed_street = [0.0, 0.0];
        }

        if (all_in[0] && all_in[1])
            || ((all_in[0] || all_in[1]) && (committed_total[0] - committed_total[1]).abs() < 1e-9)
        {
            if all_in_street.is_none() {
                all_in_street = Some(STREETS[s_idx.saturating_sub(1)]);
            }
            continue;
        }

        while state.board.len() < target_board_len {
            state.board.push(card_str(full_board[state.board.len()]));
        }
        state.street = street;

        let mut actor: usize = if s_idx == 0 { 1 } else { 0 };
        let mut acted_since_agg = [false, false];
        let mut last_raise_delta = bb;

        for _ in 0..20 {
            let opp = 1 - actor;
            if !in_hand[0] || !in_hand[1] || all_in[actor] {
                break;
            }
            if acted_since_agg[actor]
                && acted_since_agg[opp]
                && (committed_street[0] - committed_street[1]).abs() < 1e-9
            {
                break;
            }

            let to_call = (committed_street[opp] - committed_street[actor]).max(0.0);
            let max_commit_street = committed_street[actor] + stacks[actor];
            let raise_reopened = !acted_since_agg[actor]
                || committed_street[opp] - acted_at_bet[actor] + 1e-9 >= last_raise_delta;
            state.legal_actions.clear();
            if to_call > 1e-9 {
                state.legal_actions.push(LegalAction::new(ActionType::Fold, 0.0, 0.0));
                let call_target = committed_street[actor] + to_call.min(stacks[actor]);
                state.legal_actions.push(LegalAction::new(ActionType::Call, call_target, call_target));
                if stacks[actor] > to_call + 1e-9 && !all_in[opp] && raise_reopened {
                    let min_raise = max_commit_street.min(committed_street[opp] + bb.max(last_raise_delta));
                    state.legal_actions.push(LegalAction::new(ActionType::Raise, min_raise, max_commit_street));
                }
            } else {
                state.legal_actions.push(LegalAction::new(ActionType::Check, 0.0, 0.0));
                if stacks[actor] > 1e-9 && !all_in[opp] {
                    if committed_street[opp] > 1e-9 {
                        if raise_reopened {
                            let min_raise = max_commit_street.min(committed_street[opp] + bb.max(last_raise_delta));
                            state.legal_actions.push(LegalAction::new(ActionType::Raise, min_raise, max_commit_street));
                        }
                    } else {
                        let min_bet = max_commit_street.min(committed_street[actor] + bb);
                        state.legal_actions.push(LegalAction::new(ActionType::Bet, min_bet, max_commit_street));
                    }
                }
            }

            state.hero_seat = actor as i64;
            state.hole_cards[0].clone_from(&hole_strs[actor][0]);
            state.hole_cards[1].clone_from(&hole_strs[actor][1]);
            for s in 0..2 {
                let seat = &mut state.seats[s];
                seat.stack = py_round(stacks[s], 6);
                seat.committed_street = py_round(committed_street[s], 6);
                seat.committed_total = py_round(committed_total[s], 6);
                seat.in_hand = in_hand[s];
                seat.all_in = all_in[s];
            }

            let pot_before = bb.max(committed_total[0] + committed_total[1]);
            let (node_key, eff_spr) = if record_db {
                let nk = classify_node_key(&state);
                let pot_rounded = bb.max(state.pot());
                (nk, state.effective_stack() / pot_rounded)
            } else {
                ("", 0.0)
            };

            let decision = agents[actor].act(&state)?;
            if actor == hero_seat {
                hero_tiers.push(decision.engine_tier);
                hero_latencies.push(decision.latency_ms);
            }

            let mut act = decision.recommended_action;
            let effective_action = match act {
                ActionType::AllIn if to_call > 1e-9 && max_commit_street <= committed_street[opp] + 1e-9 => ActionType::Call,
                ActionType::AllIn if committed_street[opp] > 1e-9 => ActionType::Raise,
                ActionType::AllIn => ActionType::Bet,
                other => other,
            };
            if !state.legal_actions.iter().any(|la| la.action == effective_action) {
                // Keep a malformed/stale agent recommendation within the legal action set.
                act = if to_call > 1e-9 { ActionType::Call } else { ActionType::Check };
            }
            let amt = decision.amount;
            let mut bet_frac = 0.0;
            let logged_act: &'static str;

            if act == ActionType::Fold {
                if to_call <= 1e-9 {
                    act = ActionType::Check;
                } else {
                    in_hand[actor] = false;
                    state.actions.push(ActionEvent { street, seat: actor as i64, action: ActionType::Fold, amount: 0.0 });
                    if record_db {
                        action_logs.push(action_log(&names[actor], street, node_key, "fold", 0.0, eff_spr, decision.latency_ms, actor == hero_seat));
                        let n = action_logs.len();
                        if n >= 2 && is_aggr_log(&action_logs[n - 2]) {
                            action_logs[n - 2]["caused_fold"] = json!(true);
                        }
                    }
                    break;
                }
            }

            let mut put_call = |stacks: &mut [f64; 2], committed_street: &mut [f64; 2], committed_total: &mut [f64; 2], all_in: &mut [bool; 2]| {
                let call_add = to_call.min(stacks[actor]);
                stacks[actor] -= call_add;
                committed_street[actor] += call_add;
                committed_total[actor] += call_add;
                if stacks[actor] <= 1e-9 {
                    stacks[actor] = 0.0;
                    all_in[actor] = true;
                }
                state.actions.push(ActionEvent { street, seat: actor as i64, action: ActionType::Call, amount: committed_street[actor] });
            };

            if act == ActionType::Check {
                state.actions.push(ActionEvent { street, seat: actor as i64, action: ActionType::Check, amount: 0.0 });
                acted_since_agg[actor] = true;
                acted_at_bet[actor] = committed_street[actor];
                logged_act = "check";
            } else if act == ActionType::Call {
                put_call(&mut stacks, &mut committed_street, &mut committed_total, &mut all_in);
                acted_since_agg[actor] = true;
                acted_at_bet[actor] = committed_street[actor];
                logged_act = "call";
            } else {
                let mut target = committed_street[actor].max(max_commit_street.min(amt));
                if target <= committed_street[opp] + 1e-9 && to_call > 1e-9 {
                    put_call(&mut stacks, &mut committed_street, &mut committed_total, &mut all_in);
                    acted_since_agg[actor] = true;
                    logged_act = "call";
                } else if committed_street[opp] <= 1e-9 {
                    let min_bet_target = max_commit_street.min(committed_street[actor] + bb);
                    if target <= committed_street[actor] + 1e-9 {
                        state.actions.push(ActionEvent { street, seat: actor as i64, action: ActionType::Check, amount: 0.0 });
                        acted_since_agg[actor] = true;
                        acted_at_bet[actor] = committed_street[actor];
                        logged_act = "check";
                    } else {
                        target = min_bet_target.max(max_commit_street.min(target));
                        let add = target - committed_street[actor];
                        bet_frac = add / pot_before;
                        last_raise_delta = last_raise_delta.max(add);
                        stacks[actor] -= add;
                        committed_street[actor] = target;
                        committed_total[actor] += add;
                        let ev_act = if stacks[actor] <= 1e-9 {
                            stacks[actor] = 0.0;
                            all_in[actor] = true;
                            ActionType::AllIn
                        } else {
                            ActionType::Bet
                        };
                        state.actions.push(ActionEvent { street, seat: actor as i64, action: ev_act, amount: committed_street[actor] });
                        acted_since_agg[actor] = true;
                        acted_at_bet[actor] = target;
                        acted_since_agg[opp] = false;
                        logged_act = ev_act.as_str();
                    }
                } else {
                    let min_raise_target = max_commit_street.min(committed_street[opp] + bb.max(last_raise_delta));
                    if target < min_raise_target && target < max_commit_street - 1e-9 {
                        target = min_raise_target;
                    }
                    let add = target - committed_street[actor];
                    bet_frac = add / pot_before;
                    let raise_inc = (target - committed_street[opp]).max(0.0);
                    let full_raise = raise_inc >= last_raise_delta - 1e-9;
                    if full_raise {
                        last_raise_delta = last_raise_delta.max(raise_inc);
                    }
                    stacks[actor] -= add;
                    committed_street[actor] = target;
                    committed_total[actor] += add;
                    let ev_act = if stacks[actor] <= 1e-9 {
                        stacks[actor] = 0.0;
                        all_in[actor] = true;
                        ActionType::AllIn
                    } else {
                        ActionType::Raise
                    };
                    state.actions.push(ActionEvent { street, seat: actor as i64, action: ev_act, amount: committed_street[actor] });
                    acted_since_agg[actor] = true;
                    acted_at_bet[actor] = target;
                    if full_raise || !acted_since_agg[opp] {
                        acted_since_agg[opp] = false;
                    }
                    logged_act = ev_act.as_str();
                }
            }

            if record_db {
                action_logs.push(action_log(&names[actor], street, node_key, logged_act, bet_frac, eff_spr, decision.latency_ms, actor == hero_seat));
            }

            if all_in[0] && all_in[1] {
                if all_in_street.is_none() {
                    all_in_street = Some(street);
                }
                break;
            }
            if acted_since_agg[0] && acted_since_agg[1] && (committed_street[0] - committed_street[1]).abs() < 1e-9 {
                break;
            }
            actor = opp;
        }

        if !in_hand[0] || !in_hand[1] {
            break;
        }
        if (all_in[0] || all_in[1]) && (committed_total[0] - committed_total[1]).abs() < 1e-9 && all_in_street.is_none() {
            all_in_street = Some(street);
        }
    }

    let pot_total = committed_total[0] + committed_total[1];
    // Rake is ONLY charged on the called pot (never on an uncalled bet).
    let called_pot = 2.0 * committed_total[0].min(committed_total[1]);
    let mut rake = 0.0;
    if cfg.rake_pct > 0.0 && final_street != Street::Preflop {
        let cap = if cfg.rake_cap_bb > 0.0 { cfg.rake_cap_bb * bb } else { called_pot };
        rake = (called_pot * cfg.rake_pct).min(cap);
    }
    let net_pot = pot_total - rake;

    let went_to_showdown = in_hand[0] && in_hand[1];
    let mut won_sd_players: Vec<String> = Vec::new();
    let mut river_scores: Option<(u32, u32)> = None;
    let payouts = if !in_hand[0] {
        [0.0, net_pot]
    } else if !in_hand[1] {
        [net_pot, 0.0]
    } else {
        let s0 = fast_eval_hole_board(hole_by_seat[0], &full_board);
        let s1 = fast_eval_hole_board(hole_by_seat[1], &full_board);
        river_scores = Some((s0, s1));
        if s0 > s1 {
            if record_db {
                won_sd_players.push(names[0].clone());
            }
            [net_pot, 0.0]
        } else if s1 > s0 {
            if record_db {
                won_sd_players.push(names[1].clone());
            }
            [0.0, net_pot]
        } else {
            if record_db {
                won_sd_players.extend([names[0].clone(), names[1].clone()]);
            }
            [0.5 * net_pot, 0.5 * net_pot]
        }
    };

    let hero_net_bb = (payouts[hero_seat] - committed_total[hero_seat]) / bb;
    let hero_hole = hole_by_seat[hero_seat];
    let opp_hole = hole_by_seat[1 - hero_seat];

    let eq_pre = fast_hu_equity(hero_hole, opp_hole, &[], cfg.aivat_mc_samples, eval_rng);
    let mut eq_by_street: [Option<f64>; 4] = [Some(eq_pre), None, None, None];
    for (s_idx, n) in [(1usize, 3usize), (2, 4), (3, 5)] {
        if pot_at_street_deal[s_idx].is_some() {
            let e = if s_idx == 3 {
                if let Some((s0, s1)) = river_scores {
                    let (hs, os) = if hero_seat == 0 { (s0, s1) } else { (s1, s0) };
                    if hs > os {
                        1.0
                    } else if hs == os {
                        0.5
                    } else {
                        0.0
                    }
                } else {
                    fast_hu_equity(hero_hole, opp_hole, &full_board[..n], cfg.aivat_mc_samples, eval_rng)
                }
            } else {
                fast_hu_equity(hero_hole, opp_hole, &full_board[..n], cfg.aivat_mc_samples, eval_rng)
            };
            eq_by_street[s_idx] = Some(e);
        }
    }

    let all_in_ev_bb = match all_in_street {
        Some(ais) if went_to_showdown && ais != Street::River => {
            let idx = match ais {
                Street::Preflop => 0,
                Street::Flop => 1,
                Street::Turn => 2,
                Street::River => 3,
            };
            let eq_at_allin = eq_by_street[idx].unwrap_or(eq_pre);
            (eq_at_allin * net_pot - committed_total[hero_seat]) / bb
        }
        _ => hero_net_bb,
    };

    let mut aivat_control = cfg.aivat_preflop_scale_bb * (eq_pre - 0.5);
    let mut prev_eq = eq_pre;
    for s_idx in 1..4 {
        if let Some(pot) = pot_at_street_deal[s_idx] {
            let cur_eq = eq_by_street[s_idx].unwrap_or(prev_eq);
            aivat_control += (pot / bb) * (cur_eq - prev_eq);
            prev_eq = cur_eq;
        }
    }

    if let Some(db) = db {
        let mut showdowns: Vec<Value> = Vec::new();
        if went_to_showdown {
            for seat in 0..2 {
                let pid = &names[seat];
                let last_bet = action_logs
                    .iter()
                    .rev()
                    .find(|a| a["player_id"].as_str() == Some(pid.as_str()) && is_aggr_log(a))
                    .map(|a| a["bet_frac_pot"].clone())
                    .unwrap_or(json!(0.0));
                let h = hole_by_seat[seat];
                showdowns.push(json!({
                    "player_id": pid,
                    "hole_cards": format!("{}{}", card_static(h.0), card_static(h.1)),
                    "strength_bucket": strength_bucket(h, &full_board),
                    "final_bet_frac": last_bet,
                }));
            }
        }
        let saw_flop = if pot_at_street_deal[1].is_some() { names.to_vec() } else { Vec::new() };
        db.record_hand(&HandRecord {
            hand_id: format!("{}_{}", cfg.table_id, hand_id),
            table_id: cfg.table_id.clone(),
            deal_id,
            board: cards_str(&full_board[..final_street.expected_board_len()]),
            pot_bb: pot_total / bb,
            rake_bb: rake / bb,
            final_street: final_street.as_str().into(),
            went_to_showdown,
            hero_id: names[hero_seat].clone(),
            villain_id: names[1 - hero_seat].clone(),
            hero_net_bb,
            all_in_ev_bb,
            aivat_net_bb: hero_net_bb - aivat_control,
            actions: action_logs,
            showdowns: Some(showdowns),
            saw_flop_players: Some(saw_flop),
            won_showdown_players: Some(won_sd_players),
        })?;
    }

    let outcome = HandOutcome {
        hand_id: hand_id.to_string(),
        deal_id,
        seat_assignment,
        hero_net_bb,
        all_in_ev_bb,
        aivat_control_bb: aivat_control,
        final_street: final_street.as_str().into(),
        went_to_showdown,
        tiers_used: hero_tiers,
        hero_latencies_ms: hero_latencies,
    };
    if let Some(audit) = audit {
        audit(&HuHandAudit {
            hand_id,
            deal_id,
            seat_assignment,
            hero_seat,
            names,
            hole_by_seat,
            board: full_board,
            starting_stack: stack_chips,
            final_stacks: [stacks[0] + payouts[0], stacks[1] + payouts[1]],
            committed_total,
            payouts,
            rake,
            in_hand,
            final_street,
            actions: &state.actions,
            outcome: &outcome,
        });
    }
    Ok(outcome)
}

/// Run a HU Duplicate Match between `hero` and `villain`, optionally persisting every hand.
pub fn run_duplicate_match(
    hero: &mut dyn PokerAgent,
    villain: &mut dyn PokerAgent,
    config: &MatchConfig,
    db: Option<Arc<dyn HandStore>>,
) -> Result<(MatchSummary, Vec<HandOutcome>)> {
    run_match_inner(hero, villain, config, db, None)
}

/// [`run_duplicate_match`] that also hands the exact chip accounting of every hand to `audit`
/// (invariant audits and property tests). Same RNG streams and results as the plain runner.
#[doc(hidden)]
pub fn run_duplicate_match_audited(
    hero: &mut dyn PokerAgent,
    villain: &mut dyn PokerAgent,
    config: &MatchConfig,
    db: Option<Arc<dyn HandStore>>,
    audit: &mut HuAuditFn<'_>,
) -> Result<(MatchSummary, Vec<HandOutcome>)> {
    run_match_inner(hero, villain, config, db, Some(audit))
}

fn run_match_inner(
    hero: &mut dyn PokerAgent,
    villain: &mut dyn PokerAgent,
    config: &MatchConfig,
    db: Option<Arc<dyn HandStore>>,
    mut audit: Option<&mut HuAuditFn<'_>>,
) -> Result<(MatchSummary, Vec<HandOutcome>)> {
    let cfg = config;
    let mut deck_rng = seeded_rng(cfg.seed);
    let mut eval_rng = seeded_rng(cfg.seed.wrapping_add(99991));
    let total_hands = if cfg.duplicate { cfg.num_deals * 2 } else { cfg.num_deals };
    let mut outcomes: Vec<HandOutcome> = Vec::with_capacity(total_hands);

    let hero_name = hero.name();
    let villain_name = villain.name();
    let names_hero_btn = [villain_name.clone(), hero_name.clone()];
    let names_hero_bb = [hero_name.clone(), villain_name.clone()];

    if let Some(db) = &db {
        db.upsert_table(&TableRecord {
            table_id: cfg.table_id.clone(),
            game_type: "nlhe_hu".into(),
            small_blind: cfg.small_blind,
            big_blind: cfg.big_blind,
            ante: 0.0,
            rake_pct: cfg.rake_pct,
            rake_cap_bb: cfg.rake_cap_bb,
            no_flop_no_drop: true,
        })?;
    }

    let mut log_fh = match &cfg.log_jsonl_path {
        Some(p) => {
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| PoketextError::Other(e.into()))?;
                }
            }
            Some(std::io::BufWriter::new(std::fs::File::create(p).map_err(|e| PoketextError::Other(e.into()))?))
        }
        None => None,
    };
    let mut log = |o: &HandOutcome| -> Result<()> {
        if let Some(fh) = log_fh.as_mut() {
            writeln!(fh, "{}", o.to_value()).map_err(|e| PoketextError::Other(e.into()))?;
        }
        Ok(())
    };

    for deal_id in 0..cfg.num_deals {
        let mut deck = FULL_DECK;
        let (cards, _) = deck.partial_shuffle(&mut deck_rng, 9);
        let h_btn = (cards[0], cards[1]);
        let h_bb = (cards[2], cards[3]);
        let board = [cards[4], cards[5], cards[6], cards[7], cards[8]];

        let o0 = play_single_hu_hand(
            &format!("d{deal_id}_a"),
            deal_id as i64,
            0,
            &names_hero_btn,
            &mut *hero,
            &mut *villain,
            true,
            h_btn,
            h_bb,
            board,
            cfg,
            &mut eval_rng,
            db.as_ref(),
            audit.as_deref_mut(),
        )?;
        log(&o0)?;
        outcomes.push(o0);

        if cfg.duplicate {
            let o1 = play_single_hu_hand(
                &format!("d{deal_id}_b"),
                deal_id as i64,
                1,
                &names_hero_bb,
                &mut *villain,
                &mut *hero,
                false,
                h_btn,
                h_bb,
                board,
                cfg,
                &mut eval_rng,
                db.as_ref(),
                audit.as_deref_mut(),
            )?;
            log(&o1)?;
            outcomes.push(o1);
        }
    }
    drop(log);
    if let Some(mut fh) = log_fh {
        fh.flush().map_err(|e| PoketextError::Other(e.into()))?;
    }

    let summary = summarize_match(&outcomes, &hero_name, &villain_name);
    Ok((summary, outcomes))
}
