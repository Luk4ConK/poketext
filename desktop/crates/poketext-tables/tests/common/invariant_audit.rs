//! Independent, slow poker invariants shared by deterministic tests and the million-hand runner.
#![allow(dead_code)]

use std::collections::{BTreeSet, HashMap};

use poketext_core::cards::evaluate_hand;
use poketext_core::schema::{ActionType, LegalAction};
use poketext_tables::custom_table::{CustomTableSession, CustomSeatRuntime};

const EPS: f64 = 1e-8;

#[derive(Clone)]
pub struct ActionFrame {
    pub actor: usize,
    pub legal: Vec<LegalAction>,
    pub street_idx: usize,
    pub current_bet: f64,
    pub committed_street: f64,
    pub committed_total: f64,
    pub stack: f64,
    pub last_raise_delta: f64,
    pub acted_this_street: BTreeSet<usize>,
    pub acted_at_bet: HashMap<usize, f64>,
    pub actions_len: usize,
}

fn find(legal: &[LegalAction], action: ActionType) -> Option<&LegalAction> {
    legal.iter().find(|la| la.action == action)
}

pub fn frame(session: &CustomTableSession, actor: usize, legal: Vec<LegalAction>) -> ActionFrame {
    assert!(actor < session.seats.len());
    let s = &session.seats[actor];
    ActionFrame {
        actor,
        legal,
        street_idx: session.street_idx,
        current_bet: session.current_bet(),
        committed_street: s.committed_street,
        committed_total: s.committed_total,
        stack: s.stack,
        last_raise_delta: session.last_raise_delta,
        acted_this_street: session.acted_this_street.clone(),
        acted_at_bet: session.acted_at_bet.clone(),
        actions_len: session.actions.len(),
    }
}

/// Recompute legal action availability from the chip state and betting history.
pub fn audit_legal(session: &CustomTableSession, actor: usize, legal: &[LegalAction]) {
    let seat = &session.seats[actor];
    let to_call = (session.current_bet() - seat.committed_street).max(0.0);
    let max_commit = seat.committed_street + seat.stack;
    let other_able = session.seats.iter().any(|other| other.in_hand && !other.all_in && other.seat != actor);
    for la in legal {
        assert!(la.min_amount.is_finite() && la.max_amount.is_finite(), "non-finite legal bounds: {la:?}");
        assert!(la.min_amount >= -EPS && la.max_amount + EPS >= la.min_amount, "bad legal bounds: {la:?}");
        assert!(la.max_amount <= max_commit + EPS, "legal action exceeds stack: {la:?}, max={max_commit}");
    }
    if to_call > EPS {
        assert!(find(legal, ActionType::Fold).is_some());
        let call = find(legal, ActionType::Call).expect("call must be offered while facing a bet");
        let expected_call = seat.committed_street + to_call.min(seat.stack);
        assert!((call.min_amount - expected_call).abs() < EPS && (call.max_amount - expected_call).abs() < EPS);
        assert!(find(legal, ActionType::Check).is_none() && find(legal, ActionType::Bet).is_none());
        let reopened = match session.acted_at_bet.get(&actor) {
            None => true,
            Some(&last) => session.current_bet() - last + EPS >= session.last_raise_delta,
        };
        let should_raise = seat.stack > to_call + EPS && other_able && reopened;
        if let Some(raise) = find(legal, ActionType::Raise) {
            assert!(should_raise, "raise was offered though action was not reopened");
            let expected_min = max_commit.min(session.current_bet() + session.big_blind.max(session.last_raise_delta));
            assert!((raise.min_amount - expected_min).abs() < EPS, "min raise {raise:?}, expected {expected_min}");
            assert!((raise.max_amount - max_commit).abs() < EPS);
        } else {
            assert!(!should_raise, "raise omitted when action was reopened and stack/players allow it");
        }
    } else {
        assert!(find(legal, ActionType::Check).is_some());
        assert!(find(legal, ActionType::Fold).is_none() && find(legal, ActionType::Call).is_none());
        if session.current_bet() > EPS {
            let reopened = match session.acted_at_bet.get(&actor) {
                None => true,
                Some(&last) => session.current_bet() - last + EPS >= session.last_raise_delta,
            };
            let should_raise = seat.stack > EPS && other_able && reopened;
            if let Some(raise) = find(legal, ActionType::Raise) {
                assert!(should_raise);
                let expected_min = max_commit.min(session.current_bet() + session.big_blind.max(session.last_raise_delta));
                assert!((raise.min_amount - expected_min).abs() < EPS);
                assert!((raise.max_amount - max_commit).abs() < EPS);
            } else {
                assert!(!should_raise, "raise omitted when checked-to player can raise");
            }
            assert!(find(legal, ActionType::Bet).is_none());
        } else {
            let should_bet = seat.stack > EPS && other_able;
            if let Some(bet) = find(legal, ActionType::Bet) {
                assert!(should_bet);
                let expected_min = max_commit.min(session.big_blind);
                assert!((bet.min_amount - expected_min).abs() < EPS);
                assert!((bet.max_amount - max_commit).abs() < EPS);
            } else {
                assert!(!should_bet);
            }
            assert!(find(legal, ActionType::Raise).is_none());
        }
    }
}

/// Check one completed decision against its pre-action legal bounds, chip deltas, and raise state.
pub fn audit_action_transition(before: &ActionFrame, after: &CustomTableSession) {
    if after.actions.len() == before.actions_len {
        // The only legal no-action step is an automatic runout or a hand already paused/finished.
        assert!(after.finished || after.awaiting_cards.is_some(), "step made no action while a player was acting");
        return;
    }
    assert_eq!(after.actions.len(), before.actions_len + 1, "one step must execute exactly one action");
    let event = &after.actions[before.actions_len];
    assert_eq!(event.seat as usize, before.actor);
    let target = event.amount;
    let mut expected_set = before.acted_this_street.clone();
    let mut expected_at = before.acted_at_bet.clone();
    let aggressive = matches!(event.action, ActionType::Bet | ActionType::Raise | ActionType::AllIn);
    match event.action {
        ActionType::Fold => {
            assert!(find(&before.legal, ActionType::Fold).is_some());
            assert!((after.seats[before.actor].stack - before.stack).abs() < 1e-4,
                "fold changed stack beyond settlement rounding: actor={} before={} after={} finished={} payout={:?}", before.actor,
                before.stack, after.seats[before.actor].stack, after.finished, after.last_payouts);
            assert!((after.seats[before.actor].committed_total - before.committed_total).abs() < EPS,
                "fold changed contribution: actor={} before={} after={}", before.actor,
                before.committed_total, after.seats[before.actor].committed_total);
        }
        ActionType::Check => {
            assert!(find(&before.legal, ActionType::Check).is_some());
            assert!((target).abs() < EPS);
            expected_set.insert(before.actor);
            expected_at.insert(before.actor, before.current_bet);
        }
        ActionType::Call => {
            let call = find(&before.legal, ActionType::Call).expect("call event without legal call");
            assert!((target - call.min_amount).abs() < EPS);
            expected_set.insert(before.actor);
            expected_at.insert(before.actor, target);
        }
        ActionType::Bet | ActionType::Raise | ActionType::AllIn => {
            let la_type = if before.current_bet > EPS { ActionType::Raise } else { ActionType::Bet };
            let la = find(&before.legal, la_type).expect("aggressive event without legal bet/raise");
            assert!(target + EPS >= la.min_amount && target <= la.max_amount + EPS,
                "aggressive target {target} outside [{}, {}]", la.min_amount, la.max_amount);
            let raise_inc = (target - before.current_bet).max(0.0);
            let full = before.current_bet <= EPS || raise_inc + EPS >= before.last_raise_delta;
            if full {
                expected_set.clear();
                expected_set.insert(before.actor);
                expected_at.clear();
            } else {
                expected_set.insert(before.actor);
            }
            expected_at.insert(before.actor, target);
        }
    }
    let seat = &after.seats[before.actor];
    assert!(seat.stack >= -EPS, "negative stack after action: {}", seat.stack);
    if !after.finished && aggressive || (!after.finished && event.action == ActionType::Call) {
        assert!((before.stack - seat.stack - (target - before.committed_street).max(0.0)).abs() < 1e-7,
            "stack/contribution delta mismatch after {:?}: before={} after={} target={} previous_commit={}",
            event.action, before.stack, seat.stack, target, before.committed_street);
    }
    if !after.finished && after.awaiting_cards.is_none() && after.street_idx == before.street_idx {
        assert_eq!(after.acted_this_street, expected_set, "acted-this-street state mismatch");
        assert_eq!(after.acted_at_bet, expected_at, "last-action bet levels mismatch");
    }
    if aggressive && event.action == ActionType::AllIn {
        assert!(seat.all_in && seat.stack.abs() < EPS);
    }
}

pub fn audit_live_chips(session: &CustomTableSession, hand_bankroll: f64, cumulative_rake: f64) {
    for s in &session.seats {
        assert!(s.stack >= -EPS, "negative stack for {}: {}", s.player_id, s.stack);
        assert!(s.committed_total >= -EPS && s.committed_street >= -EPS);
    }
    let stacks: f64 = session.seats.iter().map(|s| s.stack).sum();
    if session.finished {
        let rake = session.rake_bb * session.big_blind;
        assert!((stacks + rake - hand_bankroll - session.dead_pot_bonus).abs() < 1e-8,
            "settled chip conservation: stacks={stacks} rake={rake} bankroll={hand_bankroll} dead={}", session.dead_pot_bonus);
        assert!(cumulative_rake.is_finite());
    } else {
        let held: f64 = session.seats.iter().map(|s| s.stack + s.committed_total).sum::<f64>() + session.dead_pot_bonus;
        assert!((held - hand_bankroll - session.dead_pot_bonus).abs() < 1e-5,
            "live chip conservation: held={held} bankroll={hand_bankroll}");
        assert!(cumulative_rake.is_finite());
    }
}

fn rake_for(session: &CustomTableSession, called_pot: f64) -> f64 {
    if session.rake_pct <= 0.0 || (session.street_idx == 0 && session.no_flop_no_drop) {
        return 0.0;
    }
    let cap = if session.rake_cap_bb > 0.0 { session.rake_cap_bb * session.big_blind } else { called_pot };
    (called_pot * session.rake_pct).min(cap)
}

/// Settlement computed from contribution tiers and eligible players, independent of engine payouts.
#[derive(Debug)]
struct ExpectedPot {
    net_amount: f64,
    winners: Vec<usize>,
}

fn expected_settlement(session: &CustomTableSession) -> (Vec<f64>, f64, Vec<ExpectedPot>) {
    let mut payouts = vec![0.0; session.seats.len()];
    let alive: Vec<usize> = session.seats.iter().filter(|s| s.in_hand).map(|s| s.seat).collect();
    assert!(!alive.is_empty());
    let total_pot = session.dead_pot_bonus
        + session.seats.iter().map(|s| s.committed_total).sum::<f64>();
    if alive.len() == 1 {
        let winner = alive[0];
        let mut contribs: Vec<f64> = session.seats.iter().map(|s| s.committed_total).collect();
        contribs.sort_by(|a, b| b.total_cmp(a));
        let uncalled = (session.seats[winner].committed_total - contribs.get(1).copied().unwrap_or(0.0)).max(0.0);
        let rake = rake_for(session, (total_pot - uncalled).max(0.0));
        payouts[winner] = total_pot - rake;
        return (payouts, rake, Vec::new());
    }

    let mut levels: Vec<f64> = alive.iter().map(|&i| session.seats[i].committed_total).filter(|x| *x > EPS).collect();
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|a, b| (*a - *b).abs() <= EPS);
    let mut contested: Vec<(f64, Vec<usize>)> = Vec::new();
    let mut previous = 0.0;
    for level in levels.iter().copied() {
        let amount: f64 = session.seats.iter().map(|s| (s.committed_total.min(level) - previous).max(0.0)).sum();
        let eligible: Vec<usize> = alive.iter().copied().filter(|&i| session.seats[i].committed_total + EPS >= level).collect();
        match eligible.len() {
            0 => unreachable!("a live commitment level has no eligible live player"),
            1 => payouts[eligible[0]] += amount,
            _ if amount > EPS => contested.push((amount, eligible)),
            _ => {}
        }
        previous = level;
    }
    let max_live = levels.last().copied().unwrap_or(0.0);
    let folded_excess: f64 = session.seats.iter().filter(|s| !s.in_hand)
        .map(|s| (s.committed_total - max_live).max(0.0)).sum();
    let dead = session.dead_pot_bonus + folded_excess;
    if dead > EPS {
        if let Some((amount, _)) = contested.first_mut() {
            *amount += dead;
        } else {
            contested.push((dead, alive.clone()));
        }
    }

    let called_pot: f64 = contested.iter().map(|(amount, _)| amount).sum();
    let rake = rake_for(session, called_pot);
    let scores: HashMap<usize, u32> = if session.board.len() == 5 {
        alive.iter().filter_map(|&i| session.seats[i].hole_cards.map(|(a, b)| {
            let mut cards = vec![a, b];
            cards.extend_from_slice(&session.board);
            (i, evaluate_hand(&cards))
        })).collect()
    } else {
        HashMap::new()
    };
    let mut expected_pots = Vec::with_capacity(contested.len());
    for (amount, eligible) in contested {
        let best = eligible.iter().filter_map(|i| scores.get(i)).max().copied();
        let winners: Vec<usize> = if let Some(best) = best {
            eligible.iter().copied().filter(|i| scores.get(i) == Some(&best)).collect()
        } else {
            eligible
        };
        let net = amount - rake * (amount / called_pot);
        let share = net / winners.len() as f64;
        for &winner in &winners {
            payouts[winner] += share;
        }
        expected_pots.push(ExpectedPot { net_amount: net, winners });
    }
    (payouts, rake, expected_pots)
}

pub fn expected_payouts(session: &CustomTableSession) -> (Vec<f64>, f64) {
    let (payouts, rake, _) = expected_settlement(session);
    (payouts, rake)
}

pub fn audit_settlement(session: &CustomTableSession) -> (usize, f64) {
    assert!(session.finished);
    let (expected, rake, expected_pots) = expected_settlement(session);
    assert_eq!(session.last_payouts.len(), session.seats.len());
    for (i, (actual, expected)) in session.last_payouts.iter().zip(&expected).enumerate() {
        assert!((actual - expected).abs() < 1e-6, "payout mismatch seat {i}: actual={actual}, expected={expected}");
        if !session.seats[i].in_hand {
            assert!(actual.abs() < EPS, "folded player {} won {actual}", session.seats[i].player_id);
        }
    }
    assert!((session.rake_bb * session.big_blind - rake).abs() < 1e-6);
    assert!(rake >= -EPS && rake <= session.rake_cap_bb * session.big_blind + 1e-6);
    if session.no_flop_no_drop && session.board.len() < 3 {
        assert!(rake.abs() < EPS, "rake taken without a flop");
    }
    let exact_pot = session.dead_pot_bonus
        + session.seats.iter().map(|s| s.committed_total).sum::<f64>();
    assert!((expected.iter().sum::<f64>() + rake - exact_pot).abs() < 1e-8,
        "payout + rake != pot");

    let alive_count = session.seats.iter().filter(|s| s.in_hand).count();
    let showdown_count = if alive_count >= 2 { 1 } else { 0 };
    assert_eq!(session.side_pots_summary.len(), expected_pots.len(), "side pot count mismatch");
    for (actual, expected_pot) in session.side_pots_summary.iter().zip(expected_pots) {
        let actual_amount = actual["amount_bb"].as_f64().expect("side pot has amount");
        assert!((actual_amount - expected_pot.net_amount / session.big_blind).abs() <= 0.0051,
            "side pot amount mismatch: actual={actual_amount}, expected={}", expected_pot.net_amount / session.big_blind);
        let actual_winners: Vec<&str> = actual["winners"].as_array().expect("side pot has winners")
            .iter().map(|v| v.as_str().expect("winner id is string")).collect();
        let expected_winners: Vec<&str> = expected_pot.winners.iter()
            .map(|&i| session.seats[i].player_id.as_str()).collect();
        assert_eq!(actual_winners, expected_winners, "side pot winner mismatch");
    }
    (showdown_count, rake)
}

pub fn seat_bankroll(seats: &[CustomSeatRuntime]) -> f64 {
    seats.iter().map(|s| s.stack).sum()
}

