//! Multi-threaded Track A2 campaign. Kept as an example so this can build against tables/core
//! without compiling the engine, storage, or SQLite crates.

#[path = "../tests/common/invariant_audit.rs"]
mod invariant_audit;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use invariant_audit::{audit_action_transition, audit_legal, audit_live_chips, audit_settlement, frame};
use poketext_core::cards::evaluate_hand;
use poketext_core::schema::{ActionType, DecisionResponse, GameState, Street};
use poketext_core::{Decider, PoketextError};
use poketext_tables::{run_duplicate_match_audited, CustomTableManager, MatchConfig, RandomLegalBaseline};
use rayon::prelude::*;
use serde_json::{json, Value};

const EPS: f64 = 1e-7;

#[derive(Clone, Copy)]
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0.max(1);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn index(&mut self, n: usize) -> usize { (self.next() as usize) % n }
    fn unit(&mut self) -> f64 { (self.next() >> 11) as f64 / ((1u64 << 53) as f64) }
    fn range(&mut self, lo: f64, hi: f64) -> f64 { lo + self.unit() * (hi - lo) }
    fn chance(&mut self, p: f64) -> bool { self.unit() < p }
}

struct RandomDecider(AtomicU64);
impl Decider for RandomDecider {
    fn decide(&self, state: &GameState) -> Result<DecisionResponse, PoketextError> {
        let mut x = self.0.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let legal = &state.legal_actions[x as usize % state.legal_actions.len()];
        let action = legal.action;
        let u = (x >> 11) as f64 / ((1u64 << 53) as f64);
        let pot_raise = state.current_bet() + state.pot() + state.to_call();
        let amount = if action.is_aggressive() {
            match (x >> 8) % 5 {
                0 => legal.min_amount,
                1 => ((legal.min_amount + legal.max_amount) * 0.5).clamp(legal.min_amount, legal.max_amount),
                2 => pot_raise.clamp(legal.min_amount, legal.max_amount),
                3 => legal.max_amount,
                _ => legal.min_amount + u * (legal.max_amount - legal.min_amount).max(0.0),
            }
        } else {
            legal.min_amount
        };
        Ok(DecisionResponse {
            hand_id: state.hand_id.clone(),
            recommended_action: action,
            amount,
            strategy: vec![(action.as_str().into(), 1.0)],
            action_evs: vec![],
            engine_tier: "tables-fuzz".into(),
            exploitability_pct_pot: None,
            iterations: 1,
            latency_ms: 0.0,
            metadata: Default::default(),
        })
    }
}

#[derive(Default, Clone)]
struct Stats {
    custom_hands: usize,
    custom_actions: usize,
    decisions: usize,
    folds: usize,
    checks: usize,
    calls: usize,
    bets: usize,
    raises: usize,
    all_ins: usize,
    min_raise_decisions: usize,
    closed_raise_checks: usize,
    short_all_in_raises: usize,
    custom_showdowns: usize,
    custom_fold_wins: usize,
    side_pots: usize,
    split_pots: usize,
    cap_checks: usize,
    no_flop_no_drop_checks: usize,
    lifecycle_adds: usize,
    lifecycle_removes: usize,
    lifecycle_sit_out_changes: usize,
    lifecycle_rebuys: usize,
    lifecycle_topups: usize,
    automatic_topups: usize,
    lifecycle_swaps: usize,
    lifecycle_updates: usize,
    sampled_undos: usize,
    hu_deals: usize,
    hu_hands: usize,
    hu_showdowns: usize,
    hu_fold_wins: usize,
    hu_ties: usize,
    hu_capped_rakes: usize,
    settlement_rounding_chips: f64,
}

impl Stats {
    fn add(&mut self, x: &Stats) {
        macro_rules! sum_fields { ($($field:ident),* $(,)?) => { $(self.$field += x.$field;)* }; }
        sum_fields!(
            custom_hands, custom_actions, decisions, folds, checks, calls, bets, raises, all_ins,
            min_raise_decisions, closed_raise_checks, short_all_in_raises, custom_showdowns,
            custom_fold_wins, side_pots, split_pots, cap_checks, no_flop_no_drop_checks,
            lifecycle_adds, lifecycle_removes, lifecycle_sit_out_changes, lifecycle_rebuys,
            lifecycle_topups, automatic_topups, lifecycle_swaps, lifecycle_updates, sampled_undos, hu_deals,
            hu_hands, hu_showdowns, hu_fold_wins, hu_ties, hu_capped_rakes
        );
        self.settlement_rounding_chips += x.settlement_rounding_chips;
    }
}

#[derive(Default)]
struct Ledger {
    initial_bankroll: f64,
    total_rake: f64,
    settlement_rounding: f64,
    injected: f64,
    cashed_out: f64,
}

fn table_payload(rng: &mut Rng, worker: usize) -> Value {
    let n = 2 + rng.index(8);
    let seats: Vec<_> = (0..n).map(|seat| json!({
        "player_id": format!("W{worker}_P{seat}"),
        "controller": "human",
        "stack_bb": rng.range(12.0, 260.0),
    })).collect();
    json!({
        "name": format!("Track A2 worker {worker}"),
        "step_mode": true,
        "advisor_enabled": false,
        "dynamic_ecosystem": false,
        "auto_top_up": false,
        "seats": seats,
        "small_blind": 0.5,
        "big_blind": 1.0,
        "ante": rng.range(0.0, 0.25),
        "straddle": n >= 4 && rng.chance(0.5),
        "rake_pct": rng.range(0.0, 0.10),
        "rake_cap_bb": rng.range(0.1, 4.0),
        "no_flop_no_drop": rng.chance(0.5),
    })
}

fn gameplay_signature(mut value: Value) -> Value {
    if let Some(o) = value.as_object_mut() {
        for key in ["event_feed", "event_seq", "state_version", "advisor", "last_advisor_decision"] {
            o.remove(key);
        }
    }
    value
}

fn stack_sum(manager: &CustomTableManager, sid: &str) -> f64 {
    manager.inspect_session(sid, |s| s.seats.iter().map(|seat| seat.stack).sum()).unwrap()
}

fn account_transfer(
    manager: &CustomTableManager,
    sid: &str,
    before: f64,
    expected_delta: f64,
    ledger: &mut Ledger,
) {
    let after = stack_sum(manager, sid);
    let actual = after - before;
    assert!((actual - expected_delta).abs() < 1e-4,
        "lifecycle transfer drift: before={before} after={after} actual={actual} expected={expected_delta}");
    if actual >= 0.0 { ledger.injected += actual; } else { ledger.cashed_out -= actual; }
    audit_bankroll(manager, sid, ledger);
}

fn audit_bankroll(manager: &CustomTableManager, sid: &str, ledger: &Ledger) {
    let (finished, stacks, committed) = manager.inspect_session(sid, |s| (
        s.finished,
        s.seats.iter().map(|seat| seat.stack).sum::<f64>(),
        s.seats.iter().map(|seat| seat.committed_total).sum::<f64>(),
    )).unwrap();
    let held = if finished { stacks } else { stacks + committed };
    assert!((held + ledger.total_rake + ledger.cashed_out - ledger.injected - ledger.initial_bankroll - ledger.settlement_rounding).abs() < 1e-4,
        "session bankroll mismatch: held={held} rake={} rounding={} cashout={} injected={} initial={} finished={finished}",
        ledger.total_rake, ledger.settlement_rounding, ledger.cashed_out, ledger.injected, ledger.initial_bankroll);
}

fn choose_action(rng: &mut Rng, legal: &[poketext_core::schema::LegalAction], state: &GameState) -> (ActionType, f64) {
    let la = &legal[rng.index(legal.len())];
    let amount = if la.action.is_aggressive() {
        match rng.index(6) {
            0 => la.min_amount,
            1 => la.max_amount,
            2 => ((la.min_amount + la.max_amount) / 2.0).clamp(la.min_amount, la.max_amount),
            3 => (state.current_bet() + state.pot() + state.to_call()).clamp(la.min_amount, la.max_amount),
            4 => (la.min_amount + 0.75 * (la.max_amount - la.min_amount)).clamp(la.min_amount, la.max_amount),
            _ => la.min_amount + rng.unit() * (la.max_amount - la.min_amount).max(0.0),
        }
    } else {
        la.min_amount
    };
    (la.action, amount)
}

fn build_actor_state(manager: &CustomTableManager, sid: &str, actor: usize, legal: &[poketext_core::schema::LegalAction]) -> GameState {
    manager.inspect_session(sid, |s| {
        let seat = &s.seats[actor];
        let mut state = GameState::new(
            format!("{}_h{}", s.session_id, s.hand_number),
            s.street(), actor as i64, s.button_seat as i64,
            seat.hole_cards.map(|(a,b)| [poketext_core::cards::card_to_str(a).unwrap(), poketext_core::cards::card_to_str(b).unwrap()])
                .unwrap_or(["As".into(), "Kd".into()]),
            s.board.iter().map(|c| poketext_core::cards::card_to_str(*c).unwrap()).collect(),
            s.seats.iter().map(|st| poketext_core::schema::SeatState {
                seat: st.seat as i64,
                player_id: st.player_id.clone(),
                stack: st.stack,
                committed_street: st.committed_street,
                committed_total: st.committed_total,
                in_hand: st.in_hand,
                all_in: st.all_in,
            }).collect(),
        );
        state.legal_actions = legal.to_vec();
        state.small_blind = s.small_blind;
        state.big_blind = s.big_blind;
        state.ante = s.ante;
        state.rake_pct = s.rake_pct;
        state.rake_cap = s.rake_cap_bb * s.big_blind;
        state.dead_money = s.dead_pot_bonus;
        state
    }).unwrap()
}

fn audit_finished_hand(manager: &CustomTableManager, sid: &str, hand_bankroll: f64, ledger: &mut Ledger, stats: &mut Stats) -> f64 {
    let (rake, rounding) = manager.inspect_session(sid, |s| {
        let (showdowns, rake) = audit_settlement(s);
        stats.custom_showdowns += showdowns;
        if s.seats.iter().filter(|seat| seat.in_hand).count() == 1 { stats.custom_fold_wins += 1; }
        stats.side_pots += s.side_pots_summary.len();
        stats.split_pots += s.side_pots_summary.iter().filter(|p| p["winners"].as_array().is_some_and(|a| a.len() > 1)).count();
        stats.cap_checks += 1;
        if s.no_flop_no_drop && s.board.len() < 3 { stats.no_flop_no_drop_checks += 1; }
        let final_stacks: f64 = s.seats.iter().map(|seat| seat.stack).sum();
        let rounding = final_stacks + rake - hand_bankroll - s.dead_pot_bonus;
        let rounding_bound = 1e-8;
        assert!(rounding.abs() <= rounding_bound,
            "settlement chip residual exceeds 1e-8: {rounding} bankroll={hand_bankroll} final_stacks={final_stacks} rake={rake}");
        (rake, rounding)
    }).unwrap();
    ledger.total_rake += rake;
    ledger.settlement_rounding += rounding;
    stats.settlement_rounding_chips += rounding;
    audit_bankroll(manager, sid, ledger);
    rake
}

fn play_random_hand(
    manager: &CustomTableManager,
    sid: &str,
    rng: &mut Rng,
    hand_bankroll: f64,
    ledger: &mut Ledger,
    stats: &mut Stats,
) -> f64 {
    for decision_no in 0..512 {
        let Some((actor, legal)) = manager.actor_legal_actions(sid).unwrap() else {
            let done = manager.inspect_session(sid, |s| s.finished).unwrap();
            assert!(done, "session has no actor but has not finished");
            return audit_finished_hand(manager, sid, hand_bankroll, ledger, stats);
        };
        stats.decisions += 1;
        if legal.iter().any(|a| a.action == ActionType::Raise) { stats.min_raise_decisions += 1; }
        manager.inspect_session(sid, |s| {
            audit_legal(s, actor, &legal);
            if let Some(&last) = s.acted_at_bet.get(&actor) {
                if s.current_bet() > last + EPS && s.current_bet() - last + EPS < s.last_raise_delta {
                    stats.closed_raise_checks += 1;
                }
            }
        }).unwrap();
        let state = build_actor_state(manager, sid, actor, &legal);
        let (action, amount) = choose_action(rng, &legal, &state);
        let before_frame = manager.inspect_session(sid, |s| frame(s, actor, legal.clone())).unwrap();
        let sample_undo = rng.chance(0.002);
        let before_sig = if sample_undo { Some(gameplay_signature(manager.get_session(sid).unwrap())) } else { None };
        let after_value = manager.apply_action(sid, action.as_str(), amount, None, Some(0.0), Some(actor as i64)).unwrap();
        let (finished, event) = manager.inspect_session(sid, |s| {
            audit_action_transition(&before_frame, s);
            if s.finished {
                (true, s.actions.last().map(|a| a.action))
            } else {
                audit_live_chips(s, hand_bankroll, 0.0);
                (false, s.actions.last().map(|a| a.action))
            }
        }).unwrap();
        match event {
            Some(ActionType::Fold) => stats.folds += 1,
            Some(ActionType::Check) => stats.checks += 1,
            Some(ActionType::Call) => stats.calls += 1,
            Some(ActionType::Bet) => stats.bets += 1,
            Some(ActionType::Raise) => stats.raises += 1,
            Some(ActionType::AllIn) => {
                stats.all_ins += 1;
                let was_short = manager.inspect_session(sid, |s| {
                    let target = s.actions.last().map(|a| a.amount).unwrap_or(0.0);
                    target - before_frame.current_bet + EPS < before_frame.last_raise_delta
                }).unwrap();
                if was_short { stats.short_all_in_raises += 1; }
            }
            None => unreachable!("one action must have been recorded"),
        }
        stats.custom_actions += 1;
        if let Some(before_sig) = before_sig {
            if !finished && after_value["can_undo"] == true {
                let restored = manager.undo(sid).unwrap();
                assert_eq!(gameplay_signature(restored), before_sig, "sampled undo failed at decision {decision_no}");
                let replay = manager.apply_action(sid, action.as_str(), amount, None, Some(0.0), Some(actor as i64)).unwrap();
                assert_eq!(gameplay_signature(replay), gameplay_signature(after_value), "action replay differs after undo");
                stats.sampled_undos += 1;
            }
        }
        if finished {
            return audit_finished_hand(manager, sid, hand_bankroll, ledger, stats);
        }
        audit_bankroll(manager, sid, ledger);
    }
    assert!(manager.inspect_session(sid, |s| s.finished).unwrap(), "hand exceeded 512 decisions");
    0.0
}

fn apply_lifecycle(manager: &CustomTableManager, sid: &str, rng: &mut Rng, hand_no: usize,
    ledger: &mut Ledger, stats: &mut Stats) {
    let bb = manager.inspect_session(sid, |s| s.big_blind).unwrap();
    let target_seats = 2 + rng.index(8);
    loop {
        let n = manager.inspect_session(sid, |s| s.seats.len()).unwrap();
        if n <= target_seats { break; }
        let idx = rng.index(n);
        let cash = manager.inspect_session(sid, |s| s.seats[idx].stack).unwrap();
        let before = stack_sum(manager, sid);
        manager.remove_player(sid, idx as i64, false, false).unwrap();
        account_transfer(manager, sid, before, -cash, ledger);
        stats.lifecycle_removes += 1;
    }
    while manager.inspect_session(sid, |s| s.seats.len()).unwrap() < target_seats {
        let idx = manager.inspect_session(sid, |s| s.seats.len()).unwrap();
        let amount = rng.range(20.0, 170.0);
        let before = stack_sum(manager, sid);
        manager.add_player(sid, &json!({"player_id":format!("Join_{hand_no}_{idx}"), "controller":"human", "stack_bb":amount,
            "sitting_out":rng.chance(0.1)})).unwrap();
        account_transfer(manager, sid, before, amount * bb, ledger);
        stats.lifecycle_adds += 1;
    }
    // Exercise both seat entry and departure in every session cycle, including at the 9-seat cap.
    if manager.inspect_session(sid, |s| s.seats.len()).unwrap() >= 9 {
        let n = manager.inspect_session(sid, |s| s.seats.len()).unwrap();
        let idx = rng.index(n);
        let cash = manager.inspect_session(sid, |s| s.seats[idx].stack).unwrap();
        let before = stack_sum(manager, sid);
        manager.remove_player(sid, idx as i64, false, false).unwrap();
        account_transfer(manager, sid, before, -cash, ledger);
        stats.lifecycle_removes += 1;
    }
    let idx = manager.inspect_session(sid, |s| s.seats.len()).unwrap();
    let amount = rng.range(20.0, 170.0);
    let before = stack_sum(manager, sid);
    manager.add_player(sid, &json!({"player_id":format!("PairJoin_{hand_no}_{idx}"), "controller":"manual", "stack_bb":amount})).unwrap();
    account_transfer(manager, sid, before, amount * bb, ledger);
    stats.lifecycle_adds += 1;
    let n = manager.inspect_session(sid, |s| s.seats.len()).unwrap();
    let remove_idx = rng.index(n);
    let cash = manager.inspect_session(sid, |s| s.seats[remove_idx].stack).unwrap();
    let before = stack_sum(manager, sid);
    manager.remove_player(sid, remove_idx as i64, false, false).unwrap();
    account_transfer(manager, sid, before, -cash, ledger);
    stats.lifecycle_removes += 1;

    let n = manager.inspect_session(sid, |s| s.seats.len()).unwrap();
    for i in 0..n {
        let (old, active) = manager.inspect_session(sid, |s| (s.seats[i].sitting_out, s.seats.iter().filter(|p| !p.sitting_out).count())).unwrap();
        let desired = rng.chance(0.2);
        if old != desired && (!desired || active > 2) {
            let before = stack_sum(manager, sid);
            manager.set_sit_out(sid, i as i64, desired, false).unwrap();
            account_transfer(manager, sid, before, 0.0, ledger);
            stats.lifecycle_sit_out_changes += 1;
        }
    }
    let mut active: Vec<usize> = manager.inspect_session(sid, |s| s.seats.iter().filter(|p| !p.sitting_out).map(|p| p.seat).collect()).unwrap();
    while active.len() < 2 {
        let idx = manager.inspect_session(sid, |s| s.seats.iter().position(|p| p.sitting_out).unwrap()).unwrap();
        let before = stack_sum(manager, sid);
        manager.set_sit_out(sid, idx as i64, false, false).unwrap();
        account_transfer(manager, sid, before, 0.0, ledger);
        stats.lifecycle_sit_out_changes += 1;
        active = manager.inspect_session(sid, |s| s.seats.iter().filter(|p| !p.sitting_out).map(|p| p.seat).collect()).unwrap();
    }

    let n = manager.inspect_session(sid, |s| s.seats.len()).unwrap();
    let idx = rng.index(n);
    let before = stack_sum(manager, sid);
    let add = (rng.range(0.25, 12.0) * 100.0).round() / 100.0;
    manager.rebuy_player(sid, idx as i64, Some(add), None, "immediate").unwrap();
    account_transfer(manager, sid, before, add * bb, ledger);
    stats.lifecycle_rebuys += 1;

    let idx = rng.index(n);
    let old_stack = manager.inspect_session(sid, |s| s.seats[idx].stack).unwrap();
    let target = old_stack / bb + rng.range(0.25, 15.0);
    let before = stack_sum(manager, sid);
    manager.rebuy_player(sid, idx as i64, None, Some(target), "immediate").unwrap();
    let expected_delta = (target * bb * 10000.0).round() / 10000.0 - old_stack;
    account_transfer(manager, sid, before, expected_delta, ledger);
    stats.lifecycle_topups += 1;

    let idx = rng.index(n);
    let old_stack = manager.inspect_session(sid, |s| s.seats[idx].stack).unwrap();
    let target = rng.range(25.0, 180.0);
    let before = stack_sum(manager, sid);
    manager.swap_player(sid, idx as i64, &format!("Swap_{hand_no}_{idx}"), Some(if rng.chance(0.5) { "human" } else { "manual" }), Some(target), "immediate").unwrap();
    let expected_delta = (target * bb * 10000.0).round() / 10000.0 - old_stack;
    account_transfer(manager, sid, before, expected_delta, ledger);
    stats.lifecycle_swaps += 1;

    let idx = rng.index(n);
    let before = stack_sum(manager, sid);
    manager.update_player(sid, idx as i64, &json!({
        "player_id":format!("Edited_{hand_no}_{idx}"),
        "controller": if rng.chance(0.5) { "human" } else { "manual" },
    })).unwrap();
    account_transfer(manager, sid, before, 0.0, ledger);
    stats.lifecycle_updates += 1;

    let before = stack_sum(manager, sid);
    manager.update_options(sid, &json!({
        "apply_mode":"immediate",
        "ante":rng.range(0.0, 0.2),
        "straddle":rng.chance(0.5),
        "rake_pct":rng.range(0.0, 0.1),
        "rake_cap_bb":rng.range(0.1, 4.0),
        "no_flop_no_drop":rng.chance(0.5),
    })).unwrap();
    account_transfer(manager, sid, before, 0.0, ledger);
}

fn custom_chunk(root_seed: u64, worker: usize, hands: usize) -> Stats {
    let seed = root_seed ^ (0x9e37_79b9_7f4a_7c15u64.wrapping_mul(worker as u64 + 1));
    let mut rng = Rng(seed.max(1));
    let manager = CustomTableManager::new(Arc::new(RandomDecider(AtomicU64::new(seed))), None, None, None, seed);
    let table = manager.create_table(&table_payload(&mut rng, worker)).unwrap();
    let sid = table["session_id"].as_str().unwrap().to_owned();
    let initial_bankroll = manager.inspect_session(&sid, |s| s.seats.iter().map(|seat| seat.stack + seat.committed_total).sum()).unwrap();
    let mut ledger = Ledger { initial_bankroll, ..Ledger::default() };
    let mut stats = Stats::default();
    for hand_no in 0..hands {
        let hand_bankroll = manager.inspect_session(&sid, |s| s.seats.iter().map(|seat| seat.stack + seat.committed_total).sum()).unwrap();
        play_random_hand(&manager, &sid, &mut rng, hand_bankroll, &mut ledger, &mut stats);
        stats.custom_hands += 1;
        apply_lifecycle(&manager, &sid, &mut rng, hand_no, &mut ledger, &mut stats);
        let ante = rng.range(0.0, 0.2);
        let straddle = rng.chance(0.5);
        let rake_pct = rng.range(0.0, 0.1);
        let before_next = stack_sum(&manager, &sid);
        manager.next_hand(&sid, Some(&json!({"ante":ante,"straddle":straddle,"rake_pct":rake_pct,"step_mode":true}))).unwrap();
        let after_next = manager.inspect_session(&sid, |s| s.seats.iter().map(|seat| seat.stack + seat.committed_total).sum::<f64>()).unwrap();
        let auto_top_up = after_next - before_next;
        assert!(auto_top_up >= -0.001, "next hand removed chips: {auto_top_up}");
        if auto_top_up > 1e-8 {
            ledger.injected += auto_top_up;
            stats.automatic_topups += 1;
        }
        audit_bankroll(&manager, &sid, &ledger);
        if (hand_no + 1) % 25_000 == 0 { eprintln!("custom worker={worker} completed={}", hand_no + 1); }
    }
    manager.remove_session(&sid);
    stats
}

#[derive(Clone)]
struct DealAudit {
    holes: [(u8, u8); 2],
    board: [u8; 5],
    assignment: i64,
    names: [String; 2],
}

fn hu_chunk(seed: u64, worker: usize, deals: usize) -> Stats {
    let s = seed ^ (0xd1b5_4a32_d192_ed03u64.wrapping_mul(worker as u64 + 1));
    let mut hero = RandomLegalBaseline::new(s ^ 0xD00D);
    let mut villain = RandomLegalBaseline::new(s ^ 0xBEEF);
    let cfg = MatchConfig {
        num_deals: deals,
        duplicate: true,
        starting_stack_bb: 100.0,
        small_blind: 0.5,
        big_blind: 1.0,
        rake_pct: 0.05,
        rake_cap_bb: 3.0,
        seed: s,
        aivat_mc_samples: 0,
        ..MatchConfig::default()
    };
    let mut stats = Stats { hu_deals: deals, ..Stats::default() };
    let mut pairs = HashMap::<i64, DealAudit>::with_capacity(deals);
    let mut audit = |h: &poketext_tables::HuHandAudit<'_>| {
        stats.hu_hands += 1;
        let called_pot = 2.0 * h.committed_total[0].min(h.committed_total[1]);
        let expected_rake = if cfg.rake_pct > 0.0 && h.final_street != Street::Preflop {
            (called_pot * cfg.rake_pct).min(cfg.rake_cap_bb * cfg.big_blind)
        } else { 0.0 };
        assert!((h.rake - expected_rake).abs() < 1e-8);
        assert!(h.rake >= -EPS && h.rake <= cfg.rake_cap_bb * cfg.big_blind + EPS);
        assert!((h.payouts.iter().sum::<f64>() + h.rake - h.committed_total.iter().sum::<f64>()).abs() < 1e-8);
        assert!((h.final_stacks.iter().sum::<f64>() + h.rake - 2.0 * h.starting_stack).abs() < 1e-8);
        let hero_net = (h.payouts[h.hero_seat] - h.committed_total[h.hero_seat]) / cfg.big_blind;
        let villain_net = (h.payouts[1 - h.hero_seat] - h.committed_total[1 - h.hero_seat]) / cfg.big_blind;
        assert!((hero_net + villain_net + h.rake / cfg.big_blind).abs() < 1e-8);
        if h.rake + EPS >= cfg.rake_cap_bb * cfg.big_blind { stats.hu_capped_rakes += 1; }
        if h.in_hand.iter().any(|live| !live) {
            let winner = if h.in_hand[0] { 0 } else { 1 };
            assert!(h.payouts[1 - winner].abs() < EPS, "folded seat was paid");
            assert!((h.payouts[winner] - (h.committed_total.iter().sum::<f64>() - h.rake)).abs() < 1e-8);
            stats.hu_fold_wins += 1;
        } else {
            stats.hu_showdowns += 1;
            assert_eq!(h.board.len(), 5);
            let score = |hole: (u8, u8)| {
                let mut cards = vec![hole.0, hole.1];
                cards.extend_from_slice(&h.board);
                evaluate_hand(&cards)
            };
            let scores = [score(h.hole_by_seat[0]), score(h.hole_by_seat[1])];
            let net = h.committed_total.iter().sum::<f64>() - h.rake;
            if scores[0] > scores[1] {
                assert!((h.payouts[0] - net).abs() < 1e-8 && h.payouts[1].abs() < EPS);
            } else if scores[1] > scores[0] {
                assert!((h.payouts[1] - net).abs() < 1e-8 && h.payouts[0].abs() < EPS);
            } else {
                stats.hu_ties += 1;
                assert!((h.payouts[0] - net / 2.0).abs() < 1e-8);
                assert!((h.payouts[1] - net / 2.0).abs() < 1e-8);
            }
        }
        let this = DealAudit { holes: h.hole_by_seat, board: h.board, assignment: h.seat_assignment, names: h.names.clone() };
        if let Some(previous) = pairs.remove(&h.deal_id) {
            assert_eq!(previous.holes, this.holes, "duplicate hole cards mismatch");
            assert_eq!(previous.board, this.board, "duplicate board mismatch");
            assert_ne!(previous.assignment, this.assignment, "duplicate seats were not swapped");
            assert_eq!(previous.names, [this.names[1].clone(), this.names[0].clone()], "duplicate player seats were not swapped");
        } else {
            pairs.insert(h.deal_id, this);
        }
    };
    let (_, outcomes) = run_duplicate_match_audited(&mut hero, &mut villain, &cfg, None, &mut audit).unwrap();
    assert_eq!(outcomes.len(), deals * 2);
    assert_eq!(stats.hu_hands, deals * 2);
    assert!(pairs.is_empty(), "unpaired duplicate deals remain");
    stats
}

fn split(total: usize, n: usize, idx: usize) -> usize {
    total / n + usize::from(idx < total % n)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seed = args.first().and_then(|s| s.parse().ok()).unwrap_or(659_918u64);
    let custom_hands = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1_000_000usize);
    let hu_deals = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(100_000usize);
    let threads = args.get(3).and_then(|s| s.parse().ok()).unwrap_or_else(rayon::current_num_threads);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads.max(1)).build()?;
    eprintln!("seed={seed} custom_hands={custom_hands} hu_deals={hu_deals} rayon_threads={threads}");

    let custom: Vec<Stats> = pool.install(|| (0..threads.max(1)).into_par_iter()
        .map(|worker| custom_chunk(seed, worker, split(custom_hands, threads.max(1), worker))).collect());
    let hu: Vec<Stats> = pool.install(|| (0..threads.max(1)).into_par_iter()
        .map(|worker| hu_chunk(seed ^ 0xA2_2026, worker, split(hu_deals, threads.max(1), worker))).collect());
    let mut total = Stats::default();
    for stats in custom.iter().chain(&hu) { total.add(stats); }
    assert_eq!(total.custom_hands, custom_hands);
    assert_eq!(total.hu_deals, hu_deals);
    assert_eq!(total.hu_hands, hu_deals * 2);
    println!("{}", json!({
        "seed": seed,
        "rayon_threads": threads.max(1),
        "custom_hands": total.custom_hands,
        "custom_actions": total.custom_actions,
        "custom_decisions": total.decisions,
        "folds": total.folds,
        "checks": total.checks,
        "calls": total.calls,
        "bets": total.bets,
        "raises": total.raises,
        "all_ins": total.all_ins,
        "min_raise_decisions": total.min_raise_decisions,
        "closed_raise_decisions_checked": total.closed_raise_checks,
        "short_all_in_raises": total.short_all_in_raises,
        "custom_showdowns": total.custom_showdowns,
        "custom_fold_wins": total.custom_fold_wins,
        "side_pots": total.side_pots,
        "split_pots": total.split_pots,
        "settlement_rounding_chips": total.settlement_rounding_chips,
        "rake_cap_checks": total.cap_checks,
        "no_flop_no_drop_checks": total.no_flop_no_drop_checks,
        "lifecycle": {
            "adds": total.lifecycle_adds,
            "removes_cashouts": total.lifecycle_removes,
            "sit_out_changes": total.lifecycle_sit_out_changes,
            "rebuys": total.lifecycle_rebuys,
            "topups": total.lifecycle_topups,
            "automatic_topups": total.automatic_topups,
            "swaps": total.lifecycle_swaps,
            "updates": total.lifecycle_updates,
            "sampled_undo_restore_and_replay": total.sampled_undos,
        },
        "hu_duplicate_deals": total.hu_deals,
        "hu_hands": total.hu_hands,
        "hu_showdowns": total.hu_showdowns,
        "hu_fold_wins": total.hu_fold_wins,
        "hu_ties": total.hu_ties,
        "hu_rake_cap_hits": total.hu_capped_rakes,
        "hu_pairing_checks": total.hu_deals,
    }));
    Ok(())
}
