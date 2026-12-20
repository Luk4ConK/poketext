mod common;
#[path = "common/invariant_audit.rs"]
mod invariant_audit;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use common::stub;
use invariant_audit::{audit_action_transition, audit_legal, audit_live_chips, audit_settlement, frame};
use poketext_core::schema::{ActionType, DecisionResponse, GameState};
use poketext_core::{Decider, PoketextError};
use poketext_tables::{run_duplicate_match_audited, CustomTableManager, MatchConfig, RandomLegalBaseline};
use serde_json::{json, Value};

struct TestRng(u64);
impl TestRng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn index(&mut self, n: usize) -> usize { (self.next() as usize) % n }
    fn unit(&mut self) -> f64 { (self.next() >> 11) as f64 / ((1u64 << 53) as f64) }
    fn between(&mut self, min: f64, max: f64) -> f64 { min + self.unit() * (max - min) }
    fn chance(&mut self, p: f64) -> bool { self.unit() < p }
}

struct RandomDecider(AtomicU64);
impl Decider for RandomDecider {
    fn decide(&self, s: &GameState) -> Result<DecisionResponse, PoketextError> {
        let mut x = self.0.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let la = &s.legal_actions[x as usize % s.legal_actions.len()];
        let u = (x >> 11) as f64 / ((1u64 << 53) as f64);
        let pot_raise = s.current_bet() + s.pot() + s.to_call();
        let amount = if la.action.is_aggressive() {
            match (x >> 7) % 5 {
                0 => la.min_amount,
                1 => ((la.min_amount + la.max_amount) * 0.5).clamp(la.min_amount, la.max_amount),
                2 => pot_raise.clamp(la.min_amount, la.max_amount),
                3 => la.max_amount,
                _ => la.min_amount + u * (la.max_amount - la.min_amount).max(0.0),
            }
        } else {
            la.min_amount
        };
        Ok(DecisionResponse {
            hand_id: s.hand_id.clone(),
            recommended_action: la.action,
            amount,
            strategy: vec![(la.action.as_str().into(), 1.0)],
            action_evs: vec![],
            engine_tier: "invariant_test".into(),
            exploitability_pct_pot: None,
            iterations: 1,
            latency_ms: 0.0,
            metadata: Default::default(),
        })
    }
}

fn random_manager(seed: u64) -> CustomTableManager {
    CustomTableManager::new(Arc::new(RandomDecider(AtomicU64::new(seed))), None, None, None, seed)
}

fn table_payload(rng: &mut TestRng, n: usize, hand: usize) -> Value {
    let seats: Vec<_> = (0..n).map(|i| json!({
        "player_id": format!("H{hand}_P{i}"),
        "controller": "ai_rta",
        "stack_bb": rng.between(3.0, 180.0),
    })).collect();
    json!({
        "name": "invariant fixed seed",
        "seats": seats,
        "step_mode": true,
        "ante": rng.between(0.0, 0.2),
        "straddle": n >= 4 && rng.chance(0.5),
        "rake_pct": rng.between(0.0, 0.08),
        "rake_cap_bb": rng.between(0.1, 3.0),
        "no_flop_no_drop": rng.chance(0.5),
    })
}

fn assert_external_bankroll(mgr: &CustomTableManager, id: &str, initial: f64, rake: f64, injected: f64, cashout: f64) {
    let (finished, stacks, committed) = mgr.inspect_session(id, |s| (
        s.finished,
        s.seats.iter().map(|seat| seat.stack).sum::<f64>(),
        s.seats.iter().map(|seat| seat.committed_total).sum::<f64>(),
    )).unwrap();
    let held = if finished { stacks } else { stacks + committed };
    assert!((held + rake + cashout - injected - initial).abs() < 0.002,
        "lifecycle chip ledger drift: held={held} rake={rake} cashout={cashout} injected={injected} initial={initial}");
}

#[test]
fn incomplete_all_in_does_not_reopen_action_and_cumulative_shorts_do() {
    let mgr = CustomTableManager::new(stub(), None, None, None, 841);
    let created = mgr.create_table(&json!({
        "step_mode": true,
        "rake_pct": 0.0,
        "seats": [
            {"player_id":"P0","controller":"human","stack_bb":100.0},
            {"player_id":"P1","controller":"human","stack_bb":3.5},
            {"player_id":"P2","controller":"human","stack_bb":100.0}
        ]
    })).unwrap();
    let id = created["session_id"].as_str().unwrap();
    assert_eq!(created["actor_seat"], 0);
    mgr.apply_action(id, "raise", 3.0, None, Some(0.0), Some(0)).unwrap();
    mgr.apply_action(id, "all_in", 0.0, None, Some(0.0), Some(1)).unwrap();
    mgr.apply_action(id, "call", 0.0, None, Some(0.0), Some(2)).unwrap();
    let (actor, legal) = mgr.actor_legal_actions(id).unwrap().unwrap();
    assert_eq!(actor, 0);
    assert!(legal.iter().any(|la| la.action == ActionType::Call));
    assert!(!legal.iter().any(|la| la.action == ActionType::Raise), "short all-in reopened action");
    let before = mgr.get_session(id).unwrap();
    let err = mgr.apply_action(id, "raise", 20.0, None, Some(0.0), Some(0)).unwrap_err();
    assert!(matches!(err, PoketextError::InvalidInput(_)));
    assert_eq!(mgr.get_session(id).unwrap(), before, "rejected raise changed state or undo history");

    // Cumulative short raises totaling the full previous raise amount do reopen action.
    let mgr = CustomTableManager::new(stub(), None, None, None, 842);
    let created = mgr.create_table(&json!({
        "step_mode": true,
        "rake_pct": 0.0,
        "button_seat": 0,
        "seats": [
            {"player_id":"P0","controller":"human","stack_bb":3.5},
            {"player_id":"P1","controller":"human","stack_bb":5.0},
            {"player_id":"P2","controller":"human","stack_bb":100.0},
            {"player_id":"P3","controller":"human","stack_bb":100.0}
        ]
    })).unwrap();
    let id = created["session_id"].as_str().unwrap();
    mgr.apply_action(id, "raise", 3.0, None, Some(0.0), Some(3)).unwrap();
    mgr.apply_action(id, "all_in", 0.0, None, Some(0.0), Some(0)).unwrap();
    mgr.apply_action(id, "all_in", 0.0, None, Some(0.0), Some(1)).unwrap();
    mgr.apply_action(id, "call", 0.0, None, Some(0.0), Some(2)).unwrap();
    let (actor, legal) = mgr.actor_legal_actions(id).unwrap().unwrap();
    assert_eq!(actor, 3);
    assert!(legal.iter().any(|la| la.action == ActionType::Raise), "cumulative full raise did not reopen action");
}

#[test]
fn checked_to_big_blind_is_offered_a_minimum_raise_not_a_new_bet() {
    let mgr = CustomTableManager::new(stub(), None, None, None, 843);
    let created = mgr.create_table(&json!({
        "step_mode": true,
        "rake_pct": 0.0,
        "seats": [
            {"player_id":"BTN","controller":"human","stack_bb":100.0},
            {"player_id":"SB","controller":"human","stack_bb":100.0},
            {"player_id":"BB","controller":"human","stack_bb":100.0}
        ]
    })).unwrap();
    let id = created["session_id"].as_str().unwrap();
    mgr.apply_action(id, "call", 0.0, None, Some(0.0), Some(0)).unwrap();
    mgr.apply_action(id, "call", 0.0, None, Some(0.0), Some(1)).unwrap();
    let (actor, legal) = mgr.actor_legal_actions(id).unwrap().unwrap();
    assert_eq!(actor, 2);
    assert!(legal.iter().any(|la| la.action == ActionType::Check));
    let raise = legal.iter().find(|la| la.action == ActionType::Raise).expect("BB raise missing");
    assert!((raise.min_amount - 2.0).abs() < 1e-9);
    assert!(!legal.iter().any(|la| la.action == ActionType::Bet));
    mgr.apply_action(id, "raise", 1.0, None, Some(0.0), Some(2)).unwrap();
    let state = mgr.get_session(id).unwrap();
    assert_eq!(state["actions"].as_array().unwrap().last().unwrap()["action"], "raise");
    assert!((state["actions"].as_array().unwrap().last().unwrap()["amount"].as_f64().unwrap() - 2.0).abs() < 1e-9);
}

#[test]
fn three_way_odd_split_uses_python_fractional_chip_shares() {
    let mgr = CustomTableManager::new(stub(), None, None, None, 844);
    let created = mgr.create_table(&json!({
        "deck_mode":"manual",
        "rake_pct":0.0,
        "initial_board":["Ah","Kh","Qh","Jh","Th"],
        "initial_pot_bb":1.0,
        "seats":[
            {"player_id":"Tie0","controller":"human","stack_bb":20.0,"hole_cards":["2c","3c"]},
            {"player_id":"Tie1","controller":"human","stack_bb":20.0,"hole_cards":["4d","5d"]},
            {"player_id":"Tie2","controller":"human","stack_bb":20.0,"hole_cards":["6c","7c"]}
        ]
    })).unwrap();
    let id = created["session_id"].as_str().unwrap();
    let ended = mgr.resolve_showdown(id, &json!({})).unwrap();
    assert_eq!(ended["finished"], true);
    let (payouts, final_stack_sum) = mgr.inspect_session(id, |s| {
        audit_settlement(s);
        (s.last_payouts.clone(), s.seats.iter().map(|seat| seat.stack).sum::<f64>())
    }).unwrap();
    assert_eq!(payouts.len(), 3);
    assert!(payouts.iter().all(|p| (*p - 1.0 / 3.0).abs() < 1e-10), "{payouts:?}");
    assert!((payouts.iter().sum::<f64>() - 1.0).abs() < 1e-10);
    assert!((final_stack_sum - 61.0).abs() < 1e-10, "settlement rounding changed chips: {final_stack_sum}");
}

#[test]
fn fold_settlement_uses_unrounded_pot_chips() {
    let mgr = CustomTableManager::new(stub(), None, None, None, 845);
    let created = mgr.create_table(&json!({
        "step_mode": true,
        "rake_pct": 0.0,
        "initial_pot_bb": 0.0000004,
        "seats": [
            {"player_id":"Fold0","controller":"human","stack_bb":100.0},
            {"player_id":"Fold1","controller":"human","stack_bb":100.0}
        ]
    })).unwrap();
    let id = created["session_id"].as_str().unwrap();
    let ended = mgr.apply_action(id, "fold", 0.0, None, Some(0.0), Some(0)).unwrap();
    assert_eq!(ended["finished"], true);
    mgr.inspect_session(id, |s| {
        assert!((s.last_payouts.iter().sum::<f64>() - (1.5 + 0.0000004)).abs() < 1e-10);
        assert!((s.seats.iter().map(|seat| seat.stack).sum::<f64>() - (200.0 + 0.0000004)).abs() < 1e-8);
    }).unwrap();
}

#[test]
fn fixed_seed_random_legal_actions_match_independent_pot_and_chip_oracles() {
    let seed = 0xA2_659918;
    let mut rng = TestRng(seed);
    let mgr = random_manager(seed);
    let mut hands = 0usize;
    let mut actions = 0usize;
    let mut showdowns = 0usize;
    for hand in 0..256 {
        let n = 2 + rng.index(8);
        let created = mgr.create_table(&table_payload(&mut rng, n, hand)).unwrap();
        let id = created["session_id"].as_str().unwrap().to_owned();
        let bankroll = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack + seat.committed_total).sum::<f64>()).unwrap();
        let mut hand_done = false;
        for _ in 0..300 {
            let Some((actor, legal)) = mgr.actor_legal_actions(&id).unwrap() else {
                hand_done = mgr.inspect_session(&id, |s| s.finished).unwrap();
                if hand_done { break; }
                let state = mgr.step_simulation(&id, false, true).unwrap();
                if state["finished"] == true { hand_done = true; break; }
                continue;
            };
            let before = mgr.inspect_session(&id, |s| {
                audit_legal(s, actor, &legal);
                frame(s, actor, legal)
            }).unwrap();
            let serialized_before = mgr.get_session(&id).unwrap();
            let next = mgr.step_simulation(&id, false, false).unwrap();
            let (finished, chips_rake) = mgr.inspect_session(&id, |s| {
                audit_action_transition(&before, s);
                audit_live_chips(s, bankroll, if s.finished { s.rake_bb * s.big_blind } else { 0.0 });
                let rake = if s.finished { audit_settlement(s).1 } else { 0.0 };
                (s.finished, rake)
            }).unwrap();
            assert!(chips_rake >= 0.0);
            actions += next["actions"].as_array().map_or(0, |v| v.len()).saturating_sub(serialized_before["actions"].as_array().map_or(0, |v| v.len()));
            if finished {
                showdowns += mgr.inspect_session(&id, |s| usize::from(s.seats.iter().filter(|seat| seat.in_hand).count() > 1)).unwrap();
                hand_done = true;
                break;
            }
        }
        assert!(hand_done, "fixed seed hand {hand} exceeded 300 actions, seed={seed}");
        mgr.remove_session(&id);
        hands += 1;
    }
    assert_eq!(hands, 256);
    assert!(actions > 2_000, "too few audited actions: {actions}");
    assert!(showdowns > 25, "too few showdowns: {showdowns}");
}

#[test]
fn exact_gameplay_undo_restores_betting_and_chip_state() {
    let mgr = CustomTableManager::new(stub(), None, None, None, 919);
    let created = mgr.create_table(&json!({
        "step_mode": true,
        "rake_pct": 0.0,
        "seats": [
            {"player_id":"Undo0","controller":"human","stack_bb":100.0},
            {"player_id":"Undo1","controller":"human","stack_bb":100.0},
            {"player_id":"Undo2","controller":"human","stack_bb":100.0}
        ]
    })).unwrap();
    let id = created["session_id"].as_str().unwrap();
    let signature = |v: &Value| {
        json!({
            "seats": v["seats"], "pot_bb": v["pot_bb"], "street": v["street"],
            "board": v["board"], "actions": v["actions"], "actor_seat": v["actor_seat"],
            "finished": v["finished"], "awaiting_cards": v["awaiting_cards"],
            "rake_bb": v["rake_bb"], "side_pots": v["side_pots"],
        })
    };
    let before = signature(&mgr.get_session(id).unwrap());
    let actor = mgr.actor_legal_actions(id).unwrap().unwrap().0;
    mgr.apply_action(id, "raise", 3.0, None, Some(0.0), Some(actor as i64)).unwrap();
    mgr.undo(id).unwrap();
    let after = signature(&mgr.get_session(id).unwrap());
    assert_eq!(after, before);
    let (actor, legal) = mgr.actor_legal_actions(id).unwrap().unwrap();
    mgr.inspect_session(id, |s| audit_legal(s, actor, &legal)).unwrap();
}

#[test]
fn fixed_seed_lifecycle_operations_conserve_buyins_and_cashouts() {
    let seed = 0xA2_CAFE;
    let mut rng = TestRng(seed);
    let mgr = CustomTableManager::new(stub(), None, None, None, seed);
    let created = mgr.create_table(&json!({
        "step_mode": true,
        "advisor_enabled": false,
        "ante": 0.1,
        "straddle": true,
        "rake_pct": 0.06,
        "rake_cap_bb": 2.0,
        "no_flop_no_drop": true,
        "seats": [
            {"player_id":"L0","controller":"human","stack_bb":44.0},
            {"player_id":"L1","controller":"human","stack_bb":83.0},
            {"player_id":"L2","controller":"human","stack_bb":61.0},
            {"player_id":"L3","controller":"human","stack_bb":105.0}
        ]
    })).unwrap();
    let id = created["session_id"].as_str().unwrap().to_owned();
    let initial = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack + seat.committed_total).sum::<f64>()).unwrap();
    let mut rake_total = 0.0;
    let mut injected = 0.0;
    let mut cashout = 0.0;
    for hand_no in 0..16 {
        let hand_bankroll = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack + seat.committed_total).sum::<f64>()).unwrap();
        let mut completed = false;
        for _ in 0..300 {
            let Some((actor, legal)) = mgr.actor_legal_actions(&id).unwrap() else {
                completed = mgr.inspect_session(&id, |s| s.finished).unwrap();
                break;
            };
            mgr.inspect_session(&id, |s| audit_legal(s, actor, &legal)).unwrap();
            let before = mgr.inspect_session(&id, |s| frame(s, actor, legal.clone())).unwrap();
            let choice = &legal[rng.index(legal.len())];
            let amount = if choice.action.is_aggressive() {
                match rng.index(4) {
                    0 => choice.min_amount,
                    1 => choice.max_amount,
                    2 => (choice.min_amount + choice.max_amount) / 2.0,
                    _ => choice.min_amount + rng.unit() * (choice.max_amount - choice.min_amount),
                }
            } else { choice.min_amount };
            mgr.apply_action(&id, choice.action.as_str(), amount, None, Some(0.0), Some(actor as i64)).unwrap();
            let (done, rake) = mgr.inspect_session(&id, |s| {
                audit_action_transition(&before, s);
                if s.finished { (true, audit_settlement(s).1) } else { audit_live_chips(s, hand_bankroll, 0.0); (false, 0.0) }
            }).unwrap();
            if done {
                completed = true;
                rake_total += rake;
                break;
            }
        }
        assert!(completed, "lifecycle hand {hand_no} did not finish");
        assert_external_bankroll(&mgr, &id, initial, rake_total, injected, cashout);

        let bb = mgr.inspect_session(&id, |s| s.big_blind).unwrap();
        let n = mgr.inspect_session(&id, |s| s.seats.len()).unwrap();
        let add_bb = 15.0 + rng.unit() * 25.0;
        let before_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        mgr.add_player(&id, &json!({"player_id":format!("L{hand_no}_join"), "controller":"human", "stack_bb":add_bb})).unwrap();
        let after_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        assert!((after_total - before_total - add_bb * bb).abs() < 1e-6);
        injected += after_total - before_total;
        assert_external_bankroll(&mgr, &id, initial, rake_total, injected, cashout);

        let remove_idx = rng.index(n + 1);
        let cash = mgr.inspect_session(&id, |s| s.seats[remove_idx].stack).unwrap();
        let before_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        mgr.remove_player(&id, remove_idx as i64, false, false).unwrap();
        let after_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        assert!((before_total - after_total - cash).abs() < 1e-6);
        cashout += cash;
        assert_external_bankroll(&mgr, &id, initial, rake_total, injected, cashout);

        let n = mgr.inspect_session(&id, |s| s.seats.len()).unwrap();
        let sit_idx = rng.index(n);
        mgr.set_sit_out(&id, sit_idx as i64, true, false).unwrap();
        let active = mgr.inspect_session(&id, |s| s.seats.iter().filter(|seat| !seat.sitting_out).count()).unwrap();
        if active < 2 {
            let another = mgr.inspect_session(&id, |s| s.seats.iter().position(|seat| seat.sitting_out).unwrap()).unwrap();
            mgr.set_sit_out(&id, another as i64, false, false).unwrap();
        }
        let rebuy_idx = rng.index(n);
        let add = 2.5 + rng.unit() * 3.0;
        let before_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        mgr.rebuy_player(&id, rebuy_idx as i64, Some(add), None, "immediate").unwrap();
        let after_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        injected += after_total - before_total;
        assert!((after_total - before_total - add * bb).abs() < 1e-4);

        let swap_idx = rng.index(n);
        let old_stack = mgr.inspect_session(&id, |s| s.seats[swap_idx].stack).unwrap();
        let target = 30.0 + rng.unit() * 70.0;
        let before_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        mgr.swap_player(&id, swap_idx as i64, &format!("L{hand_no}_swap"), Some("manual"), Some(target), "immediate").unwrap();
        let after_total = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        assert!((after_total - before_total - ((target * bb * 10000.0).round() / 10000.0 - old_stack)).abs() < 1e-4);
        if after_total > before_total { injected += after_total - before_total; } else { cashout += before_total - after_total; }

        let update_idx = rng.index(n);
        mgr.update_player(&id, update_idx as i64, &json!({"controller":"human", "player_id":format!("L{hand_no}_edit")})).unwrap();
        assert_external_bankroll(&mgr, &id, initial, rake_total, injected, cashout);
        mgr.update_options(&id, &json!({"apply_mode":"immediate", "ante":rng.unit() * 0.2, "straddle":rng.chance(0.5),
            "rake_pct":rng.unit() * 0.08, "rake_cap_bb":0.5 + rng.unit() * 2.0, "no_flop_no_drop":rng.chance(0.5)})).unwrap();
        let before_next = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack).sum::<f64>()).unwrap();
        mgr.next_hand(&id, Some(&json!({"step_mode":true}))).unwrap();
        let after_next = mgr.inspect_session(&id, |s| s.seats.iter().map(|seat| seat.stack + seat.committed_total).sum::<f64>()).unwrap();
        let auto_topup = after_next - before_next;
        assert!(auto_topup >= -0.001);
        if auto_topup > 1e-8 { injected += auto_topup; }
        assert_external_bankroll(&mgr, &id, initial, rake_total, injected, cashout);
    }
}

#[test]
fn fixed_seed_duplicate_hu_audits_zero_sum_showdowns_rake_and_pairing() {
    let seed = 0x00D0_0DA2;
    let mut hero = RandomLegalBaseline::new(seed ^ 0x1111);
    let mut villain = RandomLegalBaseline::new(seed ^ 0x2222);
    let cfg = MatchConfig {
        num_deals: 512,
        duplicate: true,
        starting_stack_bb: 37.0,
        rake_pct: 0.075,
        rake_cap_bb: 1.25,
        seed,
        aivat_mc_samples: 0,
        ..MatchConfig::default()
    };
    #[derive(Clone, PartialEq)]
    struct Pair {
        holes: [(u8, u8); 2],
        board: [u8; 5],
        first_assignment: i64,
        first_names: [String; 2],
    }
    let mut pairs = HashMap::<i64, Pair>::new();
    let mut hands = 0usize;
    let mut showdowns = 0usize;
    let mut folded_wins = 0usize;
    let mut audit = |h: &poketext_tables::HuHandAudit<'_>| {
        hands += 1;
        let rake = if h.final_street != poketext_core::schema::Street::Preflop {
            (2.0 * h.committed_total[0].min(h.committed_total[1]) * cfg.rake_pct)
                .min(cfg.rake_cap_bb * cfg.big_blind)
        } else { 0.0 };
        assert!((h.rake - rake).abs() < 1e-8);
        assert!((h.payouts.iter().sum::<f64>() + h.rake - h.committed_total.iter().sum::<f64>()).abs() < 1e-8);
        assert!((h.final_stacks.iter().sum::<f64>() + h.rake - 2.0 * h.starting_stack).abs() < 1e-8);
        let net_hero = (h.payouts[h.hero_seat] - h.committed_total[h.hero_seat]) / cfg.big_blind;
        let net_villain = (h.payouts[1 - h.hero_seat] - h.committed_total[1 - h.hero_seat]) / cfg.big_blind;
        assert!((net_hero + net_villain + h.rake / cfg.big_blind).abs() < 1e-8);
        if h.in_hand.iter().any(|live| !live) {
            let winner = usize::from(!h.in_hand[0]);
            let winner = if !h.in_hand[0] { 1 } else { winner };
            assert!(h.payouts[1 - winner].abs() < 1e-8, "folded seat received payout");
            assert!((h.payouts[winner] - (h.committed_total.iter().sum::<f64>() - h.rake)).abs() < 1e-8);
            folded_wins += 1;
        } else {
            showdowns += 1;
            assert_eq!(h.board.len(), 5);
            let score = |hole: (u8, u8)| {
                let mut cards = vec![hole.0, hole.1];
                cards.extend_from_slice(&h.board);
                poketext_core::cards::evaluate_hand(&cards)
            };
            let scores = [score(h.hole_by_seat[0]), score(h.hole_by_seat[1])];
            let total = h.committed_total.iter().sum::<f64>() - h.rake;
            if scores[0] > scores[1] {
                assert!((h.payouts[0] - total).abs() < 1e-8 && h.payouts[1].abs() < 1e-8);
            } else if scores[1] > scores[0] {
                assert!((h.payouts[1] - total).abs() < 1e-8 && h.payouts[0].abs() < 1e-8);
            } else {
                assert!((h.payouts[0] - total / 2.0).abs() < 1e-8);
                assert!((h.payouts[1] - total / 2.0).abs() < 1e-8);
            }
        }
        let pair = Pair { holes: h.hole_by_seat, board: h.board, first_assignment: h.seat_assignment, first_names: h.names.clone() };
        if let Some(prev) = pairs.remove(&h.deal_id) {
            assert_eq!(prev.holes, pair.holes, "duplicate cards differ for deal {}", h.deal_id);
            assert_eq!(prev.board, pair.board, "duplicate board differs for deal {}", h.deal_id);
            assert_ne!(prev.first_assignment, pair.first_assignment);
            assert_eq!(prev.first_names, [pair.first_names[1].clone(), pair.first_names[0].clone()]);
        } else {
            pairs.insert(h.deal_id, pair);
        }
    };
    let (_, outcomes) = run_duplicate_match_audited(&mut hero, &mut villain, &cfg, None, &mut audit).unwrap();
    assert_eq!(hands, 1024);
    assert_eq!(outcomes.len(), 1024);
    assert!(pairs.is_empty());
    assert!(showdowns > 50);
    assert!(folded_wins > 100);
}
