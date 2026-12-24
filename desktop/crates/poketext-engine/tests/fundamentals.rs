//! Track B: solver, preflop engine and router checked against poker fundamentals and
//! closed-form game-theory results. Fixed seeds; the long sweeps live in the
//! `fundamentals-sweep` binary (see desktop/reports/track_b_fundamentals.md).
use poketext_core::cards::{canonical_combo, card_from_str, Combo};
use poketext_core::schema::{ActionEvent, ActionType, GameState, LegalAction, SeatState, Street};
use poketext_core::{Decider, OpponentModel};
use poketext_engine::audit::{
    self, audit_preflop_grid, audit_router, audit_router_instance, audit_spot, clairvoyance_game,
    preflop_state, random_spot, unit_interval_game, unit_interval_thresholds, AuditReport,
    AuditSolverConfig, PreflopScenario,
};
use poketext_engine::native::river_matrices;
use poketext_engine::preflop::{OpponentRangeProfile, PreflopEngine};
use poketext_engine::ranges::HandRange;
use poketext_engine::subgame_cfr::{RiverDCFRSolver, RiverSolverConfig};
use rand::rngs::StdRng;
use rand::SeedableRng;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

fn combo(a: &str, b: &str) -> Combo {
    canonical_combo(card_from_str(a).unwrap(), card_from_str(b).unwrap())
}
fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

// ---------------------------------------------------------------------------------------------
// Closed-form toy games
// ---------------------------------------------------------------------------------------------

/// Clairvoyance game (polar bettor vs pure bluff-catchers): the caller defends exactly
/// MDF = p/(p+b) and the bettor bluffs b/(p+b) per value combo, i.e. bluffs make up
/// b/(p+2b) of the betting range.
#[test]
fn clairvoyance_game_matches_mdf_and_bluff_ratio() {
    for s in [0.33, 0.5, 0.75, 1.0, 1.5, 2.0] {
        let (pot, bet) = (10.0, 10.0 * s);
        let r = clairvoyance_game(3, 3, 3, pot, bet, 0.0, 3000).unwrap();
        let value_bet = mean(&r.bet_freq[..3]);
        let bluff_bet = mean(&r.bet_freq[3..]);
        let call = mean(&r.call_freq);
        let mdf = pot / (pot + bet);
        let bluffs_per_value = bet / (pot + bet);
        assert!(value_bet > 0.99, "s={s}: nuts must always bet, got {value_bet}");
        assert!((call - mdf).abs() < 0.03, "s={s}: call {call:.4} vs MDF {mdf:.4}");
        assert!(
            (bluff_bet - bluffs_per_value).abs() < 0.03,
            "s={s}: bluff {bluff_bet:.4} vs {bluffs_per_value:.4}"
        );
        let bluff_share = bluff_bet / (bluff_bet + value_bet);
        assert!((bluff_share - bet / (pot + 2.0 * bet)).abs() < 0.03);
        // Bettor EV = pot (value always wins it) + value * bet * call frequency, per 2 combos.
        let ev = (pot + bet * mdf) * 0.5;
        assert!(r.exploitability_pct_pot < 0.2, "s={s}: {}", r.exploitability_pct_pot);
        assert!(
            (r.bettor_ev - ev).abs() < 0.03 * pot,
            "s={s}: EV {} vs {ev}",
            r.bettor_ev
        );
    }
}

/// With rake r on the final pot (uncapped) the bluffer's indifference gives
/// call = p(1-r) / (p(1-r) + b) and the caller's gives bluffs/value = b / (p + b - r(p+2b)).
#[test]
fn clairvoyance_game_with_rake_matches_closed_form_and_calls_less() {
    let (pot, bet) = (10.0, 7.5);
    let mut prev_call = f64::INFINITY;
    for rake in [0.0, 0.03, 0.05, 0.10] {
        let r = clairvoyance_game(2, 2, 2, pot, bet, rake, 4000).unwrap();
        let call = mean(&r.call_freq);
        let bluff = mean(&r.bet_freq[2..]);
        let want_call = pot * (1.0 - rake) / (pot * (1.0 - rake) + bet);
        let want_bluff = bet / (pot + bet - rake * (pot + 2.0 * bet));
        assert!((call - want_call).abs() < 0.03, "rake {rake}: call {call} vs {want_call}");
        assert!((bluff - want_bluff).abs() < 0.03, "rake {rake}: bluff {bluff} vs {want_bluff}");
        assert!(call <= prev_call + 1e-9, "more rake must not mean more calls");
        prev_call = call;
    }
}

/// Discretised [0,1] half-street game: value-bet [0, y1/2], bluff [y1(1+s), 1], call [0, y1]
/// with y1 = 1 / ((1+s) + s/(2(1+s))).
#[test]
fn unit_interval_game_matches_closed_form_thresholds() {
    for s in [0.5, 1.0, 2.0] {
        let n = 120;
        let r = unit_interval_game(n, 1.0, s, 3000).unwrap();
        let (x1, x0, y1) = unit_interval_thresholds(s);
        let bet_total = mean(&r.bet_freq);
        let call_total = mean(&r.call_freq);
        assert!(
            (bet_total - (x1 + 1.0 - x0)).abs() < 0.03,
            "s={s}: bet {bet_total:.4} vs {:.4}",
            x1 + 1.0 - x0
        );
        assert!((call_total - y1).abs() < 0.03, "s={s}: call {call_total:.4} vs {y1:.4}");
        for (i, f) in r.bet_freq.iter().enumerate() {
            let x = (i as f64 + 0.25) / n as f64;
            if x < x1 - 0.04 || x > x0 + 0.04 {
                assert!(*f > 0.9, "s={s}: hand {x:.3} should bet, got {f:.3}");
            } else if x > x1 + 0.04 && x < x0 - 0.04 {
                assert!(*f < 0.1, "s={s}: hand {x:.3} should check, got {f:.3}");
            }
        }
        // Caller hands in (x1, x0) lose to every value bet and beat every bluff, so they are all
        // exactly indifferent: only their total calling mass is pinned down (= x1, which makes
        // the marginal value bet x1 indifferent). Hands better than x1 must call, hands worse
        // than x0 must fold.
        let mut mid_mass = 0.0;
        for (j, f) in r.call_freq.iter().enumerate() {
            let y = (j as f64 + 0.75) / n as f64;
            if y < x1 - 0.03 {
                assert!(*f > 0.9, "s={s}: caller {y:.3} should call, got {f:.3}");
            } else if y > x0 + 0.03 {
                assert!(*f < 0.1, "s={s}: caller {y:.3} should fold, got {f:.3}");
            }
            if y > x1 {
                mid_mass += f / n as f64;
            }
        }
        assert!((mid_mass - x1).abs() < 0.03, "s={s}: calls worse than x1 {mid_mass:.4} vs {x1:.4}");
    }
}

/// Exploitability falls as iterations grow and the default target is met.
#[test]
fn exploitability_decreases_with_iterations_and_meets_target() {
    let board = ["As", "Kd", "7c", "2s", "9h"].map(|s| card_from_str(s).unwrap());
    let oop = HandRange::from_notation("AA,KK,77,AKs,AQs,KQs,QJs,JTs,T9s,65s,54s", board).unwrap();
    let ip = HandRange::from_notation("QQ,JJ,TT,99,AJs,ATs,KJs,AQo,KQo", board).unwrap();
    let mut seq = Vec::new();
    for it in [25, 50, 100, 200, 400, 800] {
        let solver = RiverDCFRSolver::new(RiverSolverConfig {
            iterations: it,
            target_exploitability_pct: 0.0,
            check_every: it,
            time_budget_ms: 600_000,
            ..Default::default()
        });
        let r = solver
            .solve(&board, &oop, &ip, 20.0, 60.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None)
            .unwrap();
        seq.push(r.exploitability_pct_pot);
    }
    for w in seq.windows(2) {
        assert!(w[1] <= w[0] * 1.10 + 0.01, "not decreasing: {seq:?}");
    }
    assert!(seq[5] < seq[0] / 5.0, "{seq:?}");
    assert!(seq[5] < RiverSolverConfig::default().target_exploitability_pct, "{seq:?}");
}

// ---------------------------------------------------------------------------------------------
// Random-spot invariants (small fixed-seed versions of the release sweep)
// ---------------------------------------------------------------------------------------------

fn sweep(street: Street, seed: u64, count: usize, max_combos: usize, extra_every: usize) -> AuditReport {
    let cfg = AuditSolverConfig::new(max_combos);
    let mut report = AuditReport::default();
    let mut rng = StdRng::seed_from_u64(seed);
    for i in 0..count {
        let spot = random_spot(&mut rng, street);
        audit_spot(&cfg, &spot, &mut rng, i % extra_every == 0, &mut report);
    }
    report
}

/// Hard invariants: must have zero violations on every street.
const HARD_CHECKS: [&str; 9] = [
    "solve_ok",
    "strategy_is_distribution",
    "no_nan_or_inf",
    "ev_sum_equals_pot_minus_rake",
    "exploitability_non_negative",
    "root_actions_legal",
    "nuts_never_fold",
    "dead_hand_never_calls",
    "rnr_p0_equals_gto",
];

fn assert_hard(report: &AuditReport) {
    for c in HARD_CHECKS {
        assert_eq!(report.violations(c), 0, "{c} failed:\n{}", report.failures());
    }
    assert_eq!(report.violations("rnr_outputs_valid"), 0, "{}", report.failures());
}

#[test]
fn river_random_spots_respect_fundamentals() {
    let r = sweep(Street::River, 20_261_220, 120, 60, 6);
    assert_hard(&r);
    assert!(r.evaluated("nuts_never_fold") > 100, "too few nut hands tested");
    assert!(r.evaluated("dead_hand_never_calls") > 100, "too few dead hands tested");
    for c in [
        "rake_never_more_calls_call_or_fold.river",
        "exploitability_trend_down_with_iterations.river",
        "exploitability_at_400_below_target.river",
    ] {
        assert!(r.evaluated(c) > 0, "{c} never evaluated");
        assert_eq!(r.violations(c), 0, "{}", r.failures());
    }
}

#[test]
fn turn_random_spots_respect_fundamentals() {
    let r = sweep(Street::Turn, 7, 40, 40, 8);
    assert_hard(&r);
}

#[test]
fn flop_random_spots_respect_fundamentals() {
    let r = sweep(Street::Flop, 11, 16, 30, 8);
    assert_hard(&r);
}

/// Regression (sweep run 1, spot river:354): 4h5h, drawing dead on Th2s8dAdTs facing a bet,
/// kept 0.26% calls because the solve stopped at the exploitability target after 50
/// iterations while the dominated call still carried regret from an early all-in-bluff phase.
#[test]
fn regression_dead_hand_call_residue_is_removed() {
    let i = 354u64;
    let mut rng = StdRng::seed_from_u64(20_261_220 ^ (3u64 << 40) ^ i);
    let spot = random_spot(&mut rng, Street::River);
    let cfg = AuditSolverConfig::new(80);
    let r = audit::solve_spot_with(&cfg, &spot, spot.rake, 0.0, None, None).unwrap();
    let ix = r.oop_combos.iter().position(|c| *c == (10, 14)).expect("4h5h solved");
    let call = r.root_actions.iter().position(|(k, _)| k == "call").unwrap();
    assert_eq!(r.root_strategy[ix][call], 0.0, "{:?}", r.root_strategy[ix]);
    let mut report = AuditReport::default();
    audit::check_solved_spot(&spot, &r, cfg.target_pct(Street::River), &mut report);
    assert!(report.evaluated("dead_hand_never_calls") >= 10);
    assert_eq!(report.total_violations(), 0, "{}", report.failures());
}

// ---------------------------------------------------------------------------------------------
// Preflop
// ---------------------------------------------------------------------------------------------

#[test]
fn preflop_grid_respects_fundamentals() {
    let (r, opens) = audit_preflop_grid(&[2, 3, 6, 9]);
    assert_eq!(r.total_violations(), 0, "{}", r.failures());
    for k in ["preflop_open_widens_utg_to_btn", "preflop_rake_never_more_call", "preflop_rake_never_more_raise"] {
        assert!(r.evaluated(k) > 0, "{k} never evaluated");
    }
    // Sanity on the widening table itself: BTN opens far more than UTG at 100bb.
    let utg = opens["6max|100bb|rake0|UTG"];
    let btn = opens["6max|100bb|rake0|BTN"];
    assert!(btn > utg * 2.0, "UTG {utg} BTN {btn}");
}

fn pf(n: usize, hero_ix: usize, scenario: PreflopScenario, stack: f64, rake: f64, hand: (&str, &str)) -> GameState {
    preflop_state(n, hero_ix, scenario, stack, rake, combo(hand.0, hand.1)).expect("scenario exists")
}
fn get(m: &BTreeMap<String, f64>, k: &str) -> f64 {
    m.get(k).copied().unwrap_or(0.0)
}

/// Regression: the bunching (-0.025/fold) and rake (-0.4*3*rake) penalties were subtracted from
/// every hand, so AA folded 7.5% on a 6-max button and 13.5% with 5% rake on top.
#[test]
fn regression_premiums_always_open_despite_bunching_and_rake() {
    let mut e = PreflopEngine::default();
    // 6-max, BTN is preflop-order index 3 (UTG, HJ, CO, BTN, SB, BB).
    let s = pf(6, 3, PreflopScenario::Rfi, 100.0, 0.05, ("As", "Ah"));
    assert_eq!(s.position_name(s.hero_seat), "BTN");
    let d = e.evaluate(&s, 0.0, None).unwrap();
    assert_eq!(get(&d.strategy, "raise"), 1.0, "{:?}", d.strategy);
    // HU button with rake.
    let s = pf(2, 0, PreflopScenario::Rfi, 100.0, 0.05, ("Ks", "Kh"));
    let d = e.evaluate(&s, 0.0, None).unwrap();
    assert_eq!(get(&d.strategy, "raise"), 1.0, "{:?}", d.strategy);
    // A marginal hand is still trimmed by the same penalties (the adjustment is not gone).
    let s = pf(6, 3, PreflopScenario::Rfi, 100.0, 0.05, ("7s", "5s"));
    let d = e.evaluate(&s, 0.0, None).unwrap();
    assert!(get(&d.strategy, "raise") < 1.0 && get(&d.strategy, "raise") > 0.0, "{:?}", d.strategy);
}

/// Regression: facing any preflop all-in (raise not legal) the raise mass was dropped, so AA
/// folded 97% to an open-shove and 100% to a 3-bet or 4-bet shove.
#[test]
fn regression_premiums_call_preflop_shoves() {
    let mut e = PreflopEngine::default();
    for (scenario, n, ix) in [
        (PreflopScenario::VsOpenShove, 6, 5),
        (PreflopScenario::VsOpenShove, 2, 1),
        (PreflopScenario::Vs3BetShove, 6, 0),
        (PreflopScenario::Vs3BetShove, 2, 0),
        (PreflopScenario::Vs4BetShove, 6, 5),
        (PreflopScenario::Vs4BetShove, 2, 1),
    ] {
        for stack in [10.0, 25.0, 100.0] {
            let s = pf(n, ix, scenario, stack, 0.0, ("Ac", "Ad"));
            assert!(!s.legal_actions.iter().any(|l| l.action == ActionType::Raise));
            let d = e.evaluate(&s, 0.0, None).unwrap();
            assert_eq!(get(&d.strategy, "call"), 1.0, "{} {stack}bb {:?}", scenario.name(), d.strategy);
            let s = pf(n, ix, scenario, stack, 0.0, ("Ah", "Kd"));
            let d = e.evaluate(&s, 0.0, None).unwrap();
            assert_eq!(get(&d.strategy, "call"), 1.0, "AKo {} {stack}bb {:?}", scenario.name(), d.strategy);
            // Bluff 3-bet hands do not turn into calls of an all-in.
            let s = pf(n, ix, scenario, stack, 0.0, ("7d", "2c"));
            let d = e.evaluate(&s, 0.0, None).unwrap();
            assert_eq!(get(&d.strategy, "fold"), 1.0, "72o {:?}", d.strategy);
        }
    }
}

/// Regression: the rake call penalty also hit premiums, so JJ folded 3.6-15% to a 3-bet with
/// 2-10% rake (HU button) instead of calling.
#[test]
fn regression_jj_never_folds_to_a_3bet_under_rake() {
    let mut e = PreflopEngine::default();
    for rake in [0.02, 0.05, 0.10] {
        for stack in [12.0, 40.0, 100.0] {
            let s = pf(2, 0, PreflopScenario::Vs3Bet, stack, rake, ("Js", "Jd"));
            let d = e.evaluate(&s, 0.0, None).unwrap();
            assert_eq!(get(&d.strategy, "fold"), 0.0, "rake {rake} {stack}bb {:?}", d.strategy);
        }
    }
    // Non-premium calls are still compressed by rake (the adjustment itself is kept).
    let s0 = pf(2, 0, PreflopScenario::Vs3Bet, 100.0, 0.0, ("8s", "8d"));
    let s1 = pf(2, 0, PreflopScenario::Vs3Bet, 100.0, 0.10, ("8s", "8d"));
    let c0 = get(&e.evaluate(&s0, 0.0, None).unwrap().strategy, "call");
    let c1 = get(&e.evaluate(&s1, 0.0, None).unwrap().strategy, "call");
    assert!(c1 < c0, "{c0} {c1}");
}

/// Regression: the short-stack +0.03 was added to every hand's call frequency, so 72o called
/// an open 3% of the time below 55bb (and "call" appeared even when calling was not legal).
#[test]
fn regression_short_stack_trash_never_calls_and_no_illegal_call() {
    let mut e = PreflopEngine::default();
    let s = pf(6, 5, PreflopScenario::VsOpen, 40.0, 0.0, ("7d", "2c"));
    let d = e.evaluate(&s, 0.0, None).unwrap();
    assert_eq!(get(&d.strategy, "fold"), 1.0, "{:?}", d.strategy);
    let mut s = pf(6, 5, PreflopScenario::VsOpen, 40.0, 0.0, ("Kd", "Qc"));
    s.legal_actions.retain(|l| l.action != ActionType::Call);
    let d = e.evaluate(&s, 0.0, None).unwrap();
    assert_eq!(get(&d.strategy, "call"), 0.0, "{:?}", d.strategy);
}

/// Regression: AKo folded to a 4-bet half of the time (5-bet 0.5, call 0).
#[test]
fn regression_ako_never_folds_to_a_4bet() {
    let mut e = PreflopEngine::default();
    for n in [2, 6] {
        let s = pf(n, 1, PreflopScenario::Vs4Bet, 100.0, 0.0, ("Ah", "Kc"));
        let d = e.evaluate(&s, 0.0, None).unwrap();
        assert_eq!(get(&d.strategy, "fold"), 0.0, "{n}max {:?}", d.strategy);
    }
}

/// Regression: a negative RNR 3-bet nudge (villain rarely folds) moved AA's 3-bet mass to fold.
#[test]
fn regression_rnr_nudge_never_folds_premiums() {
    let mut e = PreflopEngine::default();
    let bias: BTreeMap<String, f64> = [("fold".to_string(), 0.05)].into_iter().collect();
    for hand in [("As", "Ad"), ("Ks", "Kd"), ("Ah", "Kh")] {
        let s = pf(6, 5, PreflopScenario::VsOpen, 100.0, 0.0, hand);
        let d = e.evaluate(&s, 1.0, Some(&bias)).unwrap();
        assert_eq!(get(&d.strategy, "fold"), 0.0, "{hand:?} {:?}", d.strategy);
        let s = pf(6, 3, PreflopScenario::Rfi, 100.0, 0.0, hand);
        let d = e.evaluate(&s, 1.0, Some(&bias)).unwrap();
        assert_eq!(get(&d.strategy, "raise"), 1.0, "{hand:?} {:?}", d.strategy);
    }
}

#[test]
fn opening_frequency_widens_from_utg_to_button() {
    let (_, opens) = audit_preflop_grid(&[2, 6, 9]);
    for rake in ["rake0", "rake0.05"] {
        let order6 = ["UTG", "HJ", "CO", "BTN"];
        let f: Vec<f64> = order6.iter().map(|p| opens[&format!("6max|100bb|{rake}|{p}")]).collect();
        assert!(f.windows(2).all(|w| w[1] > w[0]), "6max {rake}: {f:?}");
        // Tighter with more players behind: HU BTN (1 behind) > 6-max BTN (2 behind).
        let hu_btn = opens[&format!("2max|100bb|{rake}|BTN")];
        assert!(hu_btn > f[3], "HU BTN {hu_btn} must open wider than 6max BTN {}", f[3]);
        let order9 = ["UTG", "UTG+1", "MP", "LJ", "HJ", "CO", "BTN"];
        let f: Vec<f64> = order9.iter().map(|p| opens[&format!("9max|100bb|{rake}|{p}")]).collect();
        assert!(f.windows(2).all(|w| w[1] >= w[0]), "9max {rake}: {f:?}");
    }
}

/// Solver-calibrated 100bb HU preflop frequencies (deliberate improvement over the over-tight
/// Python baseline where BTN opened ~57.5%, BB defended ~46.6%, and BTN continued only ~23%
/// of its opening range vs a 3-bet).
#[test]
fn hu_preflop_frequencies_match_solver_calibration() {
    let mut e = PreflopEngine::default();
    let classes = audit::hand_classes();
    let measure = |e: &mut PreflopEngine, rake: f64| {
        let mut tot = 0.0;
        let (mut btn_open, mut bb_call, mut bb_3bet) = (0.0, 0.0, 0.0);
        let (mut btn_def_v3_cond, mut btn_4bet_cond) = (0.0, 0.0);
        let mut bb_def_v4_cond = 0.0;
        for (name, c, cnt) in &classes {
            let s_rfi = preflop_state(2, 0, PreflopScenario::Rfi, 100.0, rake, *c).unwrap();
            let p_open = get(&e.evaluate(&s_rfi, 0.0, None).unwrap().strategy, "raise");
            let s_vo = preflop_state(2, 1, PreflopScenario::VsOpen, 100.0, rake, *c).unwrap();
            let d_vo = e.evaluate(&s_vo, 0.0, None).unwrap().strategy;
            let p_bb_call = get(&d_vo, "call");
            let p_bb_3b = get(&d_vo, "raise");
            let s_v3 = preflop_state(2, 0, PreflopScenario::Vs3Bet, 100.0, rake, *c).unwrap();
            let d_v3 = e.evaluate(&s_v3, 0.0, None).unwrap().strategy;
            let p_c3 = get(&d_v3, "call");
            let p_4b = get(&d_v3, "raise");
            if p_c3 + p_4b > 0.0 && rake == 0.0 {
                assert!(
                    p_open >= 0.99,
                    "HU range coherence: {name} defends vs 3-bet ({:.2}) without opening 100% ({:.2})",
                    p_c3 + p_4b,
                    p_open
                );
            }
            let s_v4 = preflop_state(2, 1, PreflopScenario::Vs4Bet, 100.0, rake, *c).unwrap();
            let d_v4 = e.evaluate(&s_v4, 0.0, None).unwrap().strategy;
            let p_def4 = get(&d_v4, "call") + get(&d_v4, "raise");
            tot += cnt;
            btn_open += cnt * p_open;
            bb_call += cnt * p_bb_call;
            bb_3bet += cnt * p_bb_3b;
            btn_def_v3_cond += cnt * p_open * (p_c3 + p_4b);
            btn_4bet_cond += cnt * p_open * p_4b;
            bb_def_v4_cond += cnt * p_bb_3b * p_def4;
        }
        (
            btn_open / tot,
            (bb_call + bb_3bet) / tot,
            bb_call / tot,
            bb_3bet / tot,
            btn_def_v3_cond / btn_open,
            btn_4bet_cond / btn_open,
            bb_def_v4_cond / bb_3bet,
        )
    };
    let (open0, bb_def0, bb_call0, bb_3b0, btn_v3_0, btn_4b0, bb_v4_0) = measure(&mut e, 0.0);
    assert!(
        (0.78..=0.85).contains(&open0),
        "HU BTN RFI at 0% rake should be 78-85%, got {:.1}%",
        open0 * 100.0
    );
    assert!(
        (0.65..=0.75).contains(&bb_def0),
        "HU BB defense vs 2.5x at 0% rake should be 65-75%, got {:.1}%",
        bb_def0 * 100.0
    );
    assert!(
        (0.12..=0.18).contains(&bb_3b0),
        "HU BB 3-bet at 0% rake should be 12-18%, got {:.1}%",
        bb_3b0 * 100.0
    );
    assert!(
        (0.50..=0.60).contains(&btn_v3_0),
        "HU BTN defense vs 3-bet (conditional on open) should be 50-60%, got {:.1}%",
        btn_v3_0 * 100.0
    );
    assert!(
        (0.06..=0.12).contains(&btn_4b0),
        "HU BTN 4-bet (conditional on open) should be 6-12%, got {:.1}%",
        btn_4b0 * 100.0
    );
    assert!(
        (0.42..=0.60).contains(&bb_v4_0),
        "HU BB defense vs 4-bet (conditional on 3-bet) should be 42-60%, got {:.1}%",
        bb_v4_0 * 100.0
    );
    let (open5, bb_def5, bb_call5, _, btn_v3_5, _, _) = measure(&mut e, 0.05);
    assert!(open5 < open0, "5% rake must tighten HU BTN RFI ({open0:.3} -> {open5:.3})");
    assert!(bb_def5 < bb_def0, "5% rake must tighten HU BB defense ({bb_def0:.3} -> {bb_def5:.3})");
    assert!(bb_call5 < bb_call0, "5% rake must compress HU BB calls ({bb_call0:.3} -> {bb_call5:.3})");
    assert!(btn_v3_5 < btn_v3_0, "5% rake must tighten HU BTN vs 3-bet ({btn_v3_0:.3} -> {btn_v3_5:.3})");
}

#[test]
fn preflop_cap_aware_rake_tightens_monotonically_across_169_hands() {
    let mut e = PreflopEngine::default();
    let classes = audit::hand_classes();
    let measure = |e: &mut PreflopEngine, rake_pct: f64, rake_cap_bb: f64| {
        let mut tot = 0.0;
        let (mut btn_open, mut bb_call, mut btn_c3) = (0.0, 0.0, 0.0);
        for (_, c, cnt) in &classes {
            let mut s_rfi = preflop_state(2, 0, PreflopScenario::Rfi, 100.0, rake_pct, *c).unwrap();
            s_rfi.rake_cap = rake_cap_bb * s_rfi.big_blind;
            let p_open = get(&e.evaluate(&s_rfi, 0.0, None).unwrap().strategy, "raise");

            let mut s_vo = preflop_state(2, 1, PreflopScenario::VsOpen, 100.0, rake_pct, *c).unwrap();
            s_vo.rake_cap = rake_cap_bb * s_vo.big_blind;
            let p_bb_call = get(&e.evaluate(&s_vo, 0.0, None).unwrap().strategy, "call");

            let mut s_v3 = preflop_state(2, 0, PreflopScenario::Vs3Bet, 100.0, rake_pct, *c).unwrap();
            s_v3.rake_cap = rake_cap_bb * s_v3.big_blind;
            let p_c3 = get(&e.evaluate(&s_v3, 0.0, None).unwrap().strategy, "call");

            tot += cnt;
            btn_open += cnt * p_open;
            bb_call += cnt * p_bb_call;
            btn_c3 += cnt * p_c3;
        }
        (btn_open / tot, bb_call / tot, btn_c3 / tot)
    };

    // 0% rake is bit-identical across all cap values.
    let z0 = measure(&mut e, 0.0, 0.0);
    let z2 = measure(&mut e, 0.0, 2.0);
    assert_eq!(z0, z2, "0% rake must be bit-identical across caps");

    // 5% rake strictly tightens: 0% > 5%/1bb > 5%/2bb > 5%/3bb > 5%/uncapped.
    let r1 = measure(&mut e, 0.05, 1.0);
    let r2 = measure(&mut e, 0.05, 2.0);
    let r3 = measure(&mut e, 0.05, 3.0);
    let ru = measure(&mut e, 0.05, 0.0);

    assert!(
        z0.0 > r1.0 && r1.0 > r2.0 && r2.0 > r3.0 && r3.0 > ru.0,
        "HU BTN RFI must tighten monotonically with cap: 0%={:.4} 1bb={:.4} 2bb={:.4} 3bb={:.4} uncap={:.4}",
        z0.0, r1.0, r2.0, r3.0, ru.0
    );
    assert!(
        z0.1 > r1.1 && r1.1 > r2.1 && r2.1 > r3.1 && r3.1 > ru.1,
        "HU BB call vs open must tighten monotonically with cap: 0%={:.4} 1bb={:.4} 2bb={:.4} 3bb={:.4} uncap={:.4}",
        z0.1, r1.1, r2.1, r3.1, ru.1
    );
    assert!(
        z0.2 > r1.2 && r1.2 > r2.2 && r2.2 > r3.2 && r3.2 > ru.2,
        "HU BTN call vs 3-bet must tighten monotonically with cap: 0%={:.4} 1bb={:.4} 2bb={:.4} 3bb={:.4} uncap={:.4}",
        z0.2, r1.2, r2.2, r3.2, ru.2
    );
}

// ---------------------------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------------------------

#[test]
fn router_recommendations_are_always_legal() {
    let mut report = AuditReport::default();
    for (street, count, seed) in [
        (Street::Flop, 12, 1u64),
        (Street::Turn, 30, 2),
        (Street::River, 60, 3),
    ] {
        for sampling in ["mixed", "argmax"] {
            let router = audit_router_instance(50, seed, sampling);
            audit_router(&router, street, seed * 97, count, &mut report);
        }
    }
    assert_eq!(report.total_violations(), 0, "{}", report.failures());
}

#[test]
fn router_preflop_recommendations_are_legal_on_the_grid() {
    let router = audit_router_instance(40, 5, "mixed");
    let mut report = AuditReport::default();
    for n in [2, 6, 9] {
        for hero_ix in 0..n {
            for scenario in PreflopScenario::ALL {
                for stack in [8.0, 40.0, 100.0] {
                    for hand in [("As", "Ah"), ("7d", "2c"), ("Js", "Ts"), ("5h", "5d"), ("Ad", "Kc")] {
                        if let Some(s) = preflop_state(n, hero_ix, scenario, stack, 0.02, combo(hand.0, hand.1)) {
                            let d = router.decide(&s).unwrap();
                            audit::check_router_decision(&s, &d, &mut report);
                        }
                    }
                }
            }
        }
    }
    assert!(report.evaluated("router_action_legal.preflop") > 500);
    assert_eq!(report.total_violations(), 0, "{}", report.failures());
}

struct ZeroRnrModel;
impl OpponentModel for ZeroRnrModel {
    fn get_rnr_guidance(&self, _player_id: &str, node_key: &str) -> Value {
        json!({"node_key":node_key,"rnr_p":0.0,"villain_posterior":{"fold":0.9,"call":0.1},"dominant_archetype":"nit","confidence_gap":0.0,"drift_alert":false,"reason":"insufficient sample"})
    }
    fn get_profile(&self, player_id: &str) -> Value {
        json!({"player_id":player_id})
    }
}

/// A modeler that answers rnr_p = 0 must leave every decision exactly equal to plain GTO.
#[test]
fn router_rnr_with_p_zero_equals_gto() {
    let mut rng = StdRng::seed_from_u64(99);
    for street in [Street::Preflop, Street::Flop, Street::Turn, Street::River] {
        for i in 0..6 {
            let s = if street == Street::Preflop {
                pf(6, i % 5, PreflopScenario::Rfi, 100.0, 0.0, ("Ts", "9s"))
            } else {
                audit::random_router_state(&mut rng, street, i)
            };
            let gto = audit_router_instance(40, 13, "argmax");
            let mut rnr = audit_router_instance(40, 13, "argmax");
            rnr.enable_rnr = true;
            rnr.opponent_modeler = Some(Arc::new(ZeroRnrModel));
            let a = gto.decide(&s).unwrap();
            let b = rnr.decide(&s).unwrap();
            assert_eq!(a.strategy, b.strategy, "{}", s.hand_id);
            assert_eq!(a.recommended_action, b.recommended_action);
            assert_eq!(a.amount, b.amount);
            assert_eq!(b.metadata.get("rnr_active"), Some(&json!(false)));
        }
    }
}

/// Regression: `f64::clamp` panics when a client sends min_amount > max_amount (or NaN).
#[test]
fn regression_router_survives_inverted_and_nan_legal_bounds() {
    let router = audit_router_instance(30, 1, "argmax");
    let mut s = pf(6, 3, PreflopScenario::Rfi, 100.0, 0.0, ("As", "Ah"));
    for bounds in [(50.0, 10.0), (f64::NAN, 10.0), (2.0, f64::NAN)] {
        s.legal_actions = vec![
            LegalAction::new(ActionType::Fold, 0.0, 0.0),
            LegalAction::new(ActionType::Call, 1.0, 1.0),
            LegalAction::new(ActionType::Raise, bounds.0, bounds.1),
        ];
        let d = router.decide(&s).unwrap();
        assert_eq!(d.recommended_action, ActionType::Raise);
        assert!(d.amount.is_finite(), "{bounds:?} -> {}", d.amount);
    }
}

/// Regression: NaN/inf inputs used to flow into the solver and come back as NaN strategies.
#[test]
fn regression_solver_rejects_or_sanitises_non_finite_inputs() {
    let board = ["2c", "3d", "7h", "9s", "Js"].map(|x| card_from_str(x).unwrap());
    let oop = HandRange::new([(combo("Ah", "Ad"), 1.0), (combo("4h", "5h"), f64::INFINITY)]);
    let ip = HandRange::new([(combo("Kc", "Kd"), 1.0)]);
    let s = RiverDCFRSolver::new(RiverSolverConfig {
        iterations: 50,
        ..Default::default()
    });
    assert!(s
        .solve(&board, &oop, &ip, f64::NAN, 10.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None)
        .is_err());
    assert!(s
        .solve(&board, &oop, &ip, 10.0, f64::NAN, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None)
        .is_err());
    // The infinite-weight combo is dropped instead of poisoning the solve; NaN rnr_p means 0.
    let r = s
        .solve(&board, &oop, &ip, 10.0, 10.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, f64::NAN, None, None)
        .unwrap();
    assert_eq!(r.oop_combos.len(), 1);
    assert_eq!(r.rnr_p, 0.0);
    assert!(r.root_strategy.iter().flatten().all(|x| x.is_finite()));
    // A zero combo cap is treated as one combo per side instead of panicking.
    let tiny = RiverDCFRSolver::new(RiverSolverConfig {
        iterations: 10,
        max_combos_per_side: 0,
        ..Default::default()
    });
    let wide = HandRange::from_notation("AA,KK,QQ", board).unwrap();
    let other = HandRange::from_notation("88,66,55", board).unwrap();
    assert!(tiny
        .solve(&board, &wide, &other, 10.0, 10.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None)
        .is_ok());
}

/// Regression: `avg_river_exploitability_pct_pot` used to mix flop, turn and river solves
/// into a single list. River, turn and flop exploitabilities must be reported separately while
/// preserving `avg_river_exploitability_pct_pot` as river-only and exposing `avg_postflop_exploitability_pct_pot`.
#[test]
fn regression_router_metrics_separate_exploitability_by_street() {
    let router = audit_router_instance(35, 17, "argmax");
    let mut rng = StdRng::seed_from_u64(42);
    let round4 = |x: f64| (x * 10000.0).round() / 10000.0;

    let flop_s = audit::random_router_state(&mut rng, Street::Flop, 0);
    let flop_d = router.decide(&flop_s).unwrap();
    let fe = flop_d.exploitability_pct_pot.expect("flop exploitability");
    let m1 = router.metrics();
    assert_eq!(m1["avg_flop_exploitability_pct_pot"], json!(round4(fe)));
    assert_eq!(m1["avg_turn_exploitability_pct_pot"], Value::Null);
    assert_eq!(m1["avg_river_exploitability_pct_pot"], Value::Null);
    assert_eq!(m1["avg_postflop_exploitability_pct_pot"], json!(round4(fe)));

    let turn_s = audit::random_router_state(&mut rng, Street::Turn, 1);
    let turn_d = router.decide(&turn_s).unwrap();
    let te = turn_d.exploitability_pct_pot.expect("turn exploitability");
    let m2 = router.metrics();
    assert_eq!(m2["avg_turn_exploitability_pct_pot"], json!(round4(te)));
    assert_eq!(m2["avg_river_exploitability_pct_pot"], Value::Null);

    let river_s = audit::random_router_state(&mut rng, Street::River, 2);
    let river_d = router.decide(&river_s).unwrap();
    let re = river_d.exploitability_pct_pot.expect("river exploitability");
    let m3 = router.metrics();
    assert_eq!(m3["avg_river_exploitability_pct_pot"], json!(round4(re)));
    assert_eq!(m3["avg_turn_exploitability_pct_pot"], json!(round4(te)));
    assert_eq!(m3["avg_flop_exploitability_pct_pot"], json!(round4(fe)));
    assert_eq!(
        m3["avg_postflop_exploitability_pct_pot"],
        json!(round4((fe + te + re) / 3.0))
    );
}

#[test]
fn seat_state_sanity_for_generated_states() {
    // The generators must produce valid states (otherwise every router check is vacuous).
    let mut rng = StdRng::seed_from_u64(3);
    for street in [Street::Flop, Street::Turn, Street::River] {
        for i in 0..50 {
            let s = audit::random_router_state(&mut rng, street, i);
            s.validate().unwrap();
            assert!(s.is_heads_up_postflop());
            assert!(!s.legal_actions.is_empty());
            let total: f64 = s.seats.iter().map(|x: &SeatState| x.stack + x.committed_total).sum();
            assert!(total > 0.0);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Track E: RNR swapped-bias bugfix & opponent-conditioned postflop ranges
// ---------------------------------------------------------------------------------------------

struct RealisticArchetypeModel {
    archetype: &'static str,
    rnr_p: f64,
    hands_played: i64,
    vpip: f64,
    pfr: f64,
    three_bet: f64,
    facing_fold: f64,
    facing_call: f64,
    facing_raise: f64,
    unopened_check: f64,
    unopened_bet: f64,
    queried_nodes: Mutex<Vec<String>>,
}

impl RealisticArchetypeModel {
    fn calling_station(rnr_p: f64, hands_played: i64) -> Self {
        Self {
            archetype: "Loose_Passive",
            rnr_p,
            hands_played,
            vpip: 0.97,
            pfr: 0.09,
            three_bet: 0.08,
            facing_fold: 0.08,
            facing_call: 0.88,
            facing_raise: 0.04,
            unopened_check: 0.82,
            unopened_bet: 0.18,
            queried_nodes: Mutex::new(Vec::new()),
        }
    }
    fn nit(rnr_p: f64, hands_played: i64) -> Self {
        Self {
            archetype: "Nit",
            rnr_p,
            hands_played,
            vpip: 0.20,
            pfr: 0.09,
            three_bet: 0.09,
            facing_fold: 0.84,
            facing_call: 0.12,
            facing_raise: 0.04,
            unopened_check: 0.66,
            unopened_bet: 0.34,
            queried_nodes: Mutex::new(Vec::new()),
        }
    }
    fn gto_hu(rnr_p: f64, hands_played: i64) -> Self {
        Self {
            archetype: "GTO_Reg",
            rnr_p,
            hands_played,
            vpip: 0.77,
            pfr: 0.52,
            three_bet: 0.15,
            facing_fold: 0.45,
            facing_call: 0.43,
            facing_raise: 0.12,
            unopened_check: 0.75,
            unopened_bet: 0.25,
            queried_nodes: Mutex::new(Vec::new()),
        }
    }
}

impl OpponentModel for RealisticArchetypeModel {
    fn get_rnr_guidance(&self, _player_id: &str, node_key: &str) -> Value {
        self.queried_nodes.lock().unwrap().push(node_key.to_string());
        let is_unopened = matches!(node_key, "flop_cbet" | "turn_barrel" | "river_bet");
        let posterior = if is_unopened {
            json!({"check": self.unopened_check, "bet": self.unopened_bet})
        } else {
            json!({"fold": self.facing_fold, "call": self.facing_call, "raise": self.facing_raise})
        };
        json!({
            "node_key": node_key,
            "rnr_p": self.rnr_p,
            "villain_posterior": posterior,
            "dominant_archetype": self.archetype,
            "confidence_gap": if self.rnr_p > 0.0 { 0.25 } else { -0.1 },
            "drift_alert": Value::Null,
            "reason": if self.rnr_p > 0.0 { "certified_deviation" } else { "within_ci95_gto_anchor" }
        })
    }
    fn get_profile(&self, player_id: &str) -> Value {
        json!({
            "player_id": player_id,
            "hands_played": self.hands_played,
            "dominant_archetype": self.archetype,
            "table_format": "heads_up",
            "hud_stats": {
                "vpip": self.vpip,
                "pfr": self.pfr,
                "three_bet": self.three_bet
            }
        })
    }
}

fn facing_bet_state(street: Street, hero_hole: [&str; 2]) -> GameState {
    let board: Vec<String> = match street {
        Street::Flop => vec!["As".into(), "Kd".into(), "7c".into()],
        Street::Turn => vec!["As".into(), "Kd".into(), "7c".into(), "2s".into()],
        Street::River => vec!["As".into(), "Kd".into(), "7c".into(), "2s".into(), "9h".into()],
        Street::Preflop => vec![],
    };
    // HU SRP: Hero is IP (seat 0 = BTN), Villain is OOP (seat 1 = BB) and bets 5bb into 5bb pot.
    let mut seats = vec![
        SeatState::new(0, "hero", 97.5),
        SeatState::new(1, "villain", 92.5),
    ];
    seats[0].committed_street = 0.0;
    seats[0].committed_total = 2.5;
    seats[1].committed_street = 5.0;
    seats[1].committed_total = 7.5;
    let mut s = GameState::new(
        format!("facing-bet-{}", street.as_str()),
        street,
        0,
        0,
        [hero_hole[0].into(), hero_hole[1].into()],
        board,
        seats,
    );
    s.actions = vec![
        ActionEvent {
            street: Street::Preflop,
            seat: 0,
            action: ActionType::Raise,
            amount: 2.5,
        },
        ActionEvent {
            street: Street::Preflop,
            seat: 1,
            action: ActionType::Call,
            amount: 2.5,
        },
        ActionEvent {
            street,
            seat: 1,
            action: ActionType::Bet,
            amount: 5.0,
        },
    ];
    s.legal_actions = vec![
        LegalAction::new(ActionType::Fold, 0.0, 0.0),
        LegalAction::new(ActionType::Call, 5.0, 5.0),
        LegalAction::new(ActionType::Raise, 10.0, 97.5),
    ];
    s
}

/// Regression for the swapped RNR bias bug in `router.rs::query_rnr`:
/// When Hero faced a bet (`to_call > 0`) on Flop/Turn/River, `query_rnr` used to pass
/// `flop_cbet`/`turn_barrel`/`river_bet` (`check/bet`) into `rnr.facing` (expecting `fold/call/raise`)
/// and `*_vs_bet` into `rnr.unopened` (expecting `check/bet`), causing `rnr_nodes_modeled == 0`.
#[test]
fn regression_rnr_facing_bet_models_villain_nodes_and_applies_correct_biases() {
    for street in [Street::Flop, Street::Turn, Street::River] {
        let state = facing_bet_state(street, ["Qh", "Qd"]);
        assert!(state.to_call() > 1e-9);
        for model in [
            Arc::new(RealisticArchetypeModel::calling_station(0.60, 150)),
            Arc::new(RealisticArchetypeModel::nit(0.60, 150)),
        ] {
            let mut router = audit_router_instance(40, 19, "argmax");
            router.enable_rnr = true;
            router.opponent_modeler = Some(model.clone());
            let d = router.decide(&state).unwrap();
            assert_eq!(d.metadata.get("rnr_active"), Some(&json!(true)), "{street:?}");
            let modeled = d
                .metadata
                .get("rnr_nodes_modeled")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            assert!(
                modeled > 0,
                "Hero facing bet on {street:?} vs {} must model villain RNR nodes (got 0)",
                model.archetype
            );
            let queried = model.queried_nodes.lock().unwrap().clone();
            let (expected_facing, expected_unopened) = match street {
                Street::Flop => ("flop_vs_cbet", "flop_cbet"),
                Street::Turn => ("turn_vs_bet", "turn_barrel"),
                Street::River => ("river_vs_bet", "river_bet"),
                Street::Preflop => unreachable!(),
            };
            assert_eq!(
                queried,
                vec![expected_facing.to_string(), expected_unopened.to_string()],
                "query_rnr must query facing node first and unopened node second on {street:?}"
            );
        }
    }

    // Verify directly on a solved game tree that `facing` (fold/call/raise) biases villain
    // facing-bet nodes while `unopened` (check/bet) biases villain unopened nodes.
    let board = ["As", "Kd", "7c", "2s", "9h"].map(|s| card_from_str(s).unwrap());
    let oop = HandRange::from_notation("AA,KK,QQ,76s,65s", board).unwrap();
    let ip = HandRange::from_notation("JJ,TT,99,AJs,KQs", board).unwrap();
    let oc: Vec<_> = oop.weights.keys().copied().collect();
    let ic: Vec<_> = ip.weights.keys().copied().collect();
    let w0 = vec![1.0; oc.len()];
    let w1 = vec![1.0; ic.len()];
    let (compat, win) = river_matrices(&board, &oc, &ic).unwrap();
    let solver = RiverDCFRSolver::new(RiverSolverConfig {
        iterations: 150,
        target_exploitability_pct: 0.0,
        check_every: 150,
        ..Default::default()
    });
    let facing: BTreeMap<String, f64> = [
        ("fold".into(), 0.90),
        ("call".into(), 0.08),
        ("raise".into(), 0.02),
    ]
    .into_iter()
    .collect();
    let unopened: BTreeMap<String, f64> = [("check".into(), 0.92), ("bet".into(), 0.08)]
        .into_iter()
        .collect();
    // Hero = OOP (0), unopened root: child 0 = Hero check -> Villain unopened node;
    // child 1 = Hero bet -> Villain facing-bet node.
    let (res, tree) = solver
        .solve_from_matrices_with_tree(
            oc.clone(),
            ic.clone(),
            w0.clone(),
            w1.clone(),
            compat.clone(),
            win.clone(),
            20.0,
            60.0,
            0,
            0.0,
            0.0,
            0,
            0,
            0.0,
            0.0,
            0.80,
            Some(&facing),
            Some(&unopened),
        )
        .unwrap();
    assert!(res.rnr_nodes_modeled >= 2);
    // Villain unopened node after Hero checks (path [0]): check probability is pulled toward 0.92.
    let (p_unop, acts_unop) = tree.node_actions(&[0]).unwrap();
    assert_eq!(p_unop, 1);
    let chk_ix = acts_unop.iter().position(|(k, _)| k == "check").unwrap();
    let avg_unop = tree.average_strategy(&[0]).unwrap();
    let mean_chk = avg_unop.iter().map(|r| r[chk_ix]).sum::<f64>() / avg_unop.len() as f64;
    assert!(
        mean_chk >= 0.80 * 0.92 - 1e-6,
        "Villain unopened node must apply check/bet bias (mean check={mean_chk:.3})"
    );
    // Villain facing-bet node after Hero bets (path [1]): fold probability is pulled toward 0.90.
    let (p_fac, acts_fac) = tree.node_actions(&[1]).unwrap();
    assert_eq!(p_fac, 1);
    let fold_ix = acts_fac.iter().position(|(k, _)| k == "fold").unwrap();
    let avg_fac = tree.average_strategy(&[1]).unwrap();
    let mean_fold = avg_fac.iter().map(|r| r[fold_ix]).sum::<f64>() / avg_fac.len() as f64;
    assert!(
        mean_fold >= 0.80 * 0.90 - 1e-6,
        "Villain facing-bet node must apply fold/call/raise bias (mean fold={mean_fold:.3})"
    );
    // Swapping facing and unopened breaks matching completely (0 nodes modeled), proving why the bug broke RNR.
    let swapped = solver
        .solve_from_matrices(
            oc,
            ic,
            w0,
            w1,
            compat,
            win,
            20.0,
            60.0,
            1,
            10.0,
            0.0,
            0,
            1,
            0.0,
            0.0,
            0.80,
            Some(&unopened),
            Some(&facing),
        )
        .unwrap();
    assert_eq!(swapped.rnr_nodes_modeled, 0);

    // Double-check preflop query_rnr: RFI queries `preflop_vs_open`; facing open queries `preflop_vs_3bet`.
    let pf_nit = Arc::new(RealisticArchetypeModel::nit(0.60, 150));
    let mut pf_router = audit_router_instance(30, 5, "argmax");
    pf_router.enable_rnr = true;
    pf_router.opponent_modeler = Some(pf_nit.clone());
    let s_rfi = pf(2, 0, PreflopScenario::Rfi, 100.0, 0.0, ("6s", "2s"));
    let d_rfi = pf_router.decide(&s_rfi).unwrap();
    assert_eq!(d_rfi.metadata["villain_node"], json!("preflop_vs_open"));
    let s_vo = pf(2, 1, PreflopScenario::VsOpen, 100.0, 0.0, ("9s", "8s"));
    let d_vo = pf_router.decide(&s_vo).unwrap();
    assert_eq!(d_vo.metadata["villain_node"], json!("preflop_vs_3bet"));
    // High fold-to-3bet Nit increases Hero's 3-bet raise frequency relative to GTO.
    let gto_router = audit_router_instance(30, 5, "argmax");
    let d_vo_gto = gto_router.decide(&s_vo).unwrap();
    let r_nit = d_vo.strategy.iter().find(|(k, _)| k == "raise").map(|x| x.1).unwrap_or(0.0);
    let r_gto = d_vo_gto.strategy.iter().find(|(k, _)| k == "raise").map(|x| x.1).unwrap_or(0.0);
    assert!(r_nit > r_gto, "Facing a Nit who over-folds to 3-bets should 3-bet more ({r_nit} vs {r_gto})");
}

/// Regression: when `rnr_p == 0`, output on facing-bet and unopened postflop/preflop spots
/// must remain bit-for-bit identical to plain GTO even when the opponent profile has extreme HUD stats.
#[test]
fn regression_rnr_p0_with_extreme_profile_equals_gto_bit_for_bit() {
    for street in [Street::Flop, Street::Turn, Street::River] {
        let state = facing_bet_state(street, ["Qh", "Qd"]);
        let gto = audit_router_instance(40, 23, "argmax");
        let mut rnr_nit = audit_router_instance(40, 23, "argmax");
        rnr_nit.enable_rnr = true;
        rnr_nit.opponent_modeler = Some(Arc::new(RealisticArchetypeModel::nit(0.0, 500)));
        let mut rnr_station = audit_router_instance(40, 23, "argmax");
        rnr_station.enable_rnr = true;
        rnr_station.opponent_modeler =
            Some(Arc::new(RealisticArchetypeModel::calling_station(0.0, 500)));

        let base = gto.decide(&state).unwrap();
        for other in [rnr_nit.decide(&state).unwrap(), rnr_station.decide(&state).unwrap()] {
            assert_eq!(base.strategy, other.strategy, "{street:?}");
            assert_eq!(base.action_evs, other.action_evs, "{street:?}");
            assert_eq!(base.recommended_action, other.recommended_action, "{street:?}");
            assert_eq!(base.amount, other.amount, "{street:?}");
            assert_eq!(other.metadata.get("rnr_active"), Some(&json!(false)));
            assert_eq!(other.metadata.get("rnr_nodes_modeled"), Some(&json!(0)));
            assert_eq!(other.metadata.get("range_conditioned"), Some(&json!(false)));
        }
    }
}

/// Fundamentals test for Objective 2: confidence-shrunk opponent-conditioned postflop ranges
/// tighten Villain's range against a 20% VPIP Nit, widen it against a 97% VPIP Calling Station,
/// leave balanced HU GTO (77% VPIP / 52% PFR) and `rnr_p == 0` untouched, and always preserve
/// Hero's combo and finite positive weights through both `PreflopEngine` and `HybridDecisionRouter`.
#[test]
fn regression_opponent_conditioned_postflop_ranges_and_router_integration() {
    let pf_engine = PreflopEngine::default();
    let state = facing_bet_state(Street::River, ["7d", "2c"]);
    let dead: std::collections::HashSet<u8> = state
        .board
        .iter()
        .map(|c| card_from_str(c).unwrap())
        .collect();
    let hero_c = combo("7d", "2c");
    let (gto_oop, gto_ip, _) = pf_engine.estimate_postflop_hu_ranges(&state, &dead).unwrap();

    // 20% VPIP Nit -> Villain (OOP) strictly tighter, Hero (IP) unchanged.
    let nit_prof = OpponentRangeProfile {
        hands_played: 180,
        vpip: 0.20,
        pfr: Some(0.09),
        three_bet: Some(0.09),
        rnr_p: 0.60,
    };
    let (nit_oop, nit_ip, _, nit_changed) = pf_engine
        .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&nit_prof))
        .unwrap();
    assert!(nit_changed);
    assert_eq!(nit_ip, gto_ip);
    assert!(nit_oop.total_combos() < gto_oop.total_combos());
    assert!(nit_ip.weights.get(&hero_c).copied().unwrap_or(0.0) >= 0.25);
    assert!(nit_oop.weights.values().all(|w| w.is_finite() && *w > 0.0));

    // 97% VPIP Calling Station -> Villain (OOP) strictly wider, Hero (IP) unchanged.
    let st_prof = OpponentRangeProfile {
        hands_played: 180,
        vpip: 0.97,
        pfr: Some(0.09),
        three_bet: Some(0.08),
        rnr_p: 0.60,
    };
    let (st_oop, st_ip, _, st_changed) = pf_engine
        .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&st_prof))
        .unwrap();
    assert!(st_changed);
    assert_eq!(st_ip, gto_ip);
    assert!(st_oop.total_combos() > gto_oop.total_combos());
    assert!(st_oop.weights.len() > gto_oop.weights.len());
    assert!(st_ip.weights.get(&hero_c).copied().unwrap_or(0.0) >= 0.25);
    assert!(st_oop.weights.values().all(|w| w.is_finite() && *w > 0.0));

    // Balanced HU GTO (77% VPIP / 52% PFR) -> untouched.
    let gto_prof = OpponentRangeProfile {
        hands_played: 250,
        vpip: 0.77,
        pfr: Some(0.52),
        three_bet: Some(0.15),
        rnr_p: 0.60,
    };
    let (g_oop, g_ip, _, g_changed) = pf_engine
        .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&gto_prof))
        .unwrap();
    assert!(!g_changed);
    assert_eq!(g_oop, gto_oop);
    assert_eq!(g_ip, gto_ip);

    // End-to-end router integration: Nit & Station condition ranges; balanced GTO does not.
    let mut report = AuditReport::default();
    for (model, expect_cond) in [
        (Arc::new(RealisticArchetypeModel::nit(0.60, 200)), true),
        (Arc::new(RealisticArchetypeModel::calling_station(0.60, 200)), true),
        (Arc::new(RealisticArchetypeModel::gto_hu(0.50, 200)), false),
    ] {
        let mut router = audit_router_instance(45, 31, "argmax");
        router.enable_rnr = true;
        router.opponent_modeler = Some(model.clone());
        let d = router.decide(&state).unwrap();
        assert_eq!(
            d.metadata.get("range_conditioned"),
            Some(&json!(expect_cond)),
            "archetype={}",
            model.archetype
        );
        audit::check_router_decision(&state, &d, &mut report);
    }
    assert_eq!(report.total_violations(), 0, "{}", report.failures());
}
