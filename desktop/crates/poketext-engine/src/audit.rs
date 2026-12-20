//! Poker-fundamentals audit: random spot generators and invariant checks for the solver,
//! the preflop engine and the router. Shared by `tests/fundamentals.rs` (small, fixed-seed runs)
//! and the `fundamentals-sweep` release binary (thousands of spots per street).
//!
//! Every check is a property that must hold for *any* sound strategy in the abstraction the
//! engine solves (e.g. a hand that never loses at showdown must never fold to a bet), or a
//! documented design invariant of the lookup tables (premiums never fold preflop).
use crate::{
    native::{self, Matrix},
    postflop_solver::{DepthLimitedPostflopSolver, PostflopDepthLimitedConfig},
    preflop::{PreflopEngine, PREMIUM_HANDS},
    ranges::HandRange,
    router::HybridDecisionRouter,
    subgame_cfr::{RiverDCFRSolver, RiverSolveResult, RiverSolverConfig},
};
use poketext_core::cards::{canonical_hand_name, card_to_str, Card, Combo, ALL_COMBOS};
use poketext_core::schema::{
    ActionEvent, ActionType, DecisionResponse, GameState, LegalAction, SeatState, Street,
};
use poketext_core::Decider;
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Probability mass treated as "never" for the dominance checks. Exact: the solver removes the
/// CFR residue on dominated root actions (`purify_dominated_root`), so any mass is a bug.
pub const NEVER_TOL: f64 = 0.0;

// ---------------------------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct CheckStat {
    pub evaluated: u64,
    pub violations: u64,
    /// Largest violation magnitude seen (check-specific unit, e.g. probability mass).
    pub worst: f64,
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AuditReport {
    pub checks: BTreeMap<String, CheckStat>,
    /// Raw samples of interesting quantities (exploitability, latencies, frequencies).
    pub samples: BTreeMap<String, Vec<f64>>,
}

impl AuditReport {
    pub fn record(&mut self, name: &str, ok: bool, magnitude: f64, detail: impl FnOnce() -> String) {
        let e = self.checks.entry(name.to_string()).or_default();
        e.evaluated += 1;
        if !ok {
            e.violations += 1;
            e.worst = e.worst.max(magnitude);
            if e.examples.len() < 5 {
                e.examples.push(detail());
            }
        }
    }
    pub fn sample(&mut self, name: &str, value: f64) {
        self.samples.entry(name.to_string()).or_default().push(value);
    }
    pub fn merge(mut self, other: AuditReport) -> AuditReport {
        for (k, v) in other.checks {
            let e = self.checks.entry(k).or_default();
            e.evaluated += v.evaluated;
            e.violations += v.violations;
            e.worst = e.worst.max(v.worst);
            for ex in v.examples {
                if e.examples.len() < 5 {
                    e.examples.push(ex);
                }
            }
        }
        for (k, mut v) in other.samples {
            self.samples.entry(k).or_default().append(&mut v);
        }
        self
    }
    pub fn violations(&self, name: &str) -> u64 {
        self.checks.get(name).map_or(0, |c| c.violations)
    }
    pub fn evaluated(&self, name: &str) -> u64 {
        self.checks.get(name).map_or(0, |c| c.evaluated)
    }
    pub fn total_violations(&self) -> u64 {
        self.checks.values().map(|c| c.violations).sum()
    }
    /// One line per failing check, for assertion messages.
    pub fn failures(&self) -> String {
        self.checks
            .iter()
            .filter(|(_, c)| c.violations > 0)
            .map(|(k, c)| {
                format!(
                    "{k}: {}/{} (worst {:.4}) e.g. {:?}",
                    c.violations, c.evaluated, c.worst, c.examples
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn to_json(&self) -> Value {
        let checks: serde_json::Map<String, Value> = self
            .checks
            .iter()
            .map(|(k, c)| {
                (
                    k.clone(),
                    json!({"evaluated":c.evaluated,"violations":c.violations,"worst":c.worst,"examples":c.examples}),
                )
            })
            .collect();
        let samples: serde_json::Map<String, Value> = self
            .samples
            .iter()
            .map(|(k, v)| (k.clone(), summarize(v)))
            .collect();
        json!({"checks":checks,"samples":samples})
    }
}

pub fn summarize(v: &[f64]) -> Value {
    if v.is_empty() {
        return json!({"n":0});
    }
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    s.sort_by(f64::total_cmp);
    let n = s.len().max(1);
    let q = |p: f64| s.get(((n as f64 * p) as usize).min(n - 1)).copied().unwrap_or(f64::NAN);
    json!({
        "n": v.len(),
        "non_finite": v.len() - s.len(),
        "mean": s.iter().sum::<f64>() / n as f64,
        "p50": q(0.5),
        "p95": q(0.95),
        "max": s.last().copied().unwrap_or(f64::NAN),
        "min": s.first().copied().unwrap_or(f64::NAN),
    })
}

// ---------------------------------------------------------------------------------------------
// Toy games with closed-form equilibria
// ---------------------------------------------------------------------------------------------

/// Result of a half-street toy game solve: the bettor (player 0) may check (showdown) or bet
/// `bet` into `pot`; the caller (player 1) may fold or call. No raises.
#[derive(Debug, Clone)]
pub struct ToyGameResult {
    /// Per bettor hand: probability of betting.
    pub bet_freq: Vec<f64>,
    /// Per caller hand: probability of calling after a bet.
    pub call_freq: Vec<f64>,
    pub exploitability_pct_pot: f64,
    pub bettor_ev: f64,
}

/// Solve a half-street game defined by a win matrix (`+1` bettor wins, `-1` loses, `0` chop).
#[allow(clippy::too_many_arguments)]
pub fn solve_half_street(
    win: Vec<f64>,
    n0: usize,
    n1: usize,
    w0: Vec<f64>,
    w1: Vec<f64>,
    pot: f64,
    bet: f64,
    rake: f64,
    cap: f64,
    iterations: usize,
) -> anyhow::Result<ToyGameResult> {
    let combos: Vec<Combo> = ALL_COMBOS.iter().copied().take(n0.max(n1)).collect();
    let solver = RiverDCFRSolver::new(RiverSolverConfig {
        bet_sizes_pot: vec![bet / pot],
        raise_sizes_pot: vec![],
        include_all_in: false,
        max_raises: 1,
        iterations,
        target_exploitability_pct: 0.0,
        check_every: iterations.max(1),
        time_budget_ms: 600_000,
        max_combos_per_side: n0.max(n1),
        ..Default::default()
    });
    // `checks = 1` at the root: the bettor's check ends the street (showdown).
    let (res, tree) = solver.solve_from_matrices_with_tree(
        combos[..n0].to_vec(),
        combos[..n1].to_vec(),
        w0,
        w1,
        Matrix {
            rows: n0,
            cols: n1,
            data: vec![1.0; n0 * n1],
        },
        Matrix {
            rows: n0,
            cols: n1,
            data: win,
        },
        pot,
        bet * 100.0,
        0,
        0.0,
        0.0,
        1,
        0,
        rake,
        cap,
        0.0,
        None,
        None,
    )?;
    let bet_ix = res
        .root_actions
        .iter()
        .position(|(k, _)| k.starts_with("bet"))
        .ok_or_else(|| anyhow::anyhow!("toy tree has no bet action: {:?}", res.root_actions))?;
    let (player, actions) = tree
        .node_actions(&[bet_ix])
        .ok_or_else(|| anyhow::anyhow!("no caller node"))?;
    anyhow::ensure!(player == 1, "caller node must belong to player 1");
    let call_ix = actions
        .iter()
        .position(|(k, _)| k == "call")
        .ok_or_else(|| anyhow::anyhow!("caller node has no call"))?;
    let caller = tree.average_strategy(&[bet_ix]).unwrap();
    Ok(ToyGameResult {
        bet_freq: res.root_strategy.iter().map(|r| r[bet_ix]).collect(),
        call_freq: caller.iter().map(|r| r[call_ix]).collect(),
        exploitability_pct_pot: res.exploitability_pct_pot,
        bettor_ev: res.oop_ev,
    })
}

/// Clairvoyance game: bettor holds `n_value` nuts and `n_bluff` air combos, the caller holds
/// `n_catch` bluff-catchers (beat air, lose to nuts).
pub fn clairvoyance_game(
    n_value: usize,
    n_bluff: usize,
    n_catch: usize,
    pot: f64,
    bet: f64,
    rake: f64,
    iterations: usize,
) -> anyhow::Result<ToyGameResult> {
    let n0 = n_value + n_bluff;
    let mut win = Vec::with_capacity(n0 * n_catch);
    for i in 0..n0 {
        for _ in 0..n_catch {
            win.push(if i < n_value { 1.0 } else { -1.0 });
        }
    }
    solve_half_street(
        win,
        n0,
        n_catch,
        vec![1.0; n0],
        vec![1.0; n_catch],
        pot,
        bet,
        rake,
        0.0,
        iterations,
    )
}

/// Discretised [0,1] half-street game (Chen & Ankenman): `n` bettor hands with strength
/// `i/n` and `n` caller hands with strength `(j+0.5)/n` (no ties); lower is better.
pub fn unit_interval_game(n: usize, pot: f64, bet: f64, iterations: usize) -> anyhow::Result<ToyGameResult> {
    let mut win = Vec::with_capacity(n * n);
    for i in 0..n {
        let x = (i as f64 + 0.25) / n as f64;
        for j in 0..n {
            let y = (j as f64 + 0.75) / n as f64;
            win.push(if x < y { 1.0 } else { -1.0 });
        }
    }
    solve_half_street(win, n, n, vec![1.0; n], vec![1.0; n], pot, bet, 0.0, 0.0, iterations)
}

/// Closed-form thresholds of the [0,1] half-street game with pot 1 and bet `s` (pot fraction):
/// value-bet `[0, x1]`, bluff `[x0, 1]`, call `[0, y1]`.
pub fn unit_interval_thresholds(s: f64) -> (f64, f64, f64) {
    let alpha = s / (1.0 + s);
    let y1 = 1.0 / ((1.0 + s) + alpha / 2.0);
    (y1 / 2.0, y1 * (1.0 + s), y1)
}

// ---------------------------------------------------------------------------------------------
// Random postflop spots
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Spot {
    pub street: Street,
    pub board: Vec<Card>,
    pub oop: HandRange,
    pub ip: HandRange,
    pub pot: f64,
    pub stack: f64,
    pub acting: usize,
    pub c0: f64,
    pub c1: f64,
    pub checks: usize,
    pub raises: usize,
    pub rake: f64,
    pub cap: f64,
    pub scenario: &'static str,
}

impl Spot {
    pub fn describe(&self) -> String {
        let board: Vec<String> = self
            .board
            .iter()
            .map(|c| card_to_str(*c).unwrap_or_default())
            .collect();
        format!(
            "{} {} board={} pot={:.2} stack={:.2} acting={} c0={:.2} c1={:.2} rake={:.3} cap={:.2} oop={} ip={}",
            self.street.as_str(),
            self.scenario,
            board.join(""),
            self.pot,
            self.stack,
            self.acting,
            self.c0,
            self.c1,
            self.rake,
            self.cap,
            self.oop.weights.len(),
            self.ip.weights.len()
        )
    }
    pub fn facing_bet(&self) -> bool {
        let (my, other) = if self.acting == 0 {
            (self.c0, self.c1)
        } else {
            (self.c1, self.c0)
        };
        other > my + 1e-9
    }
}

const RANGE_TEMPLATES: [&str; 8] = [
    "22+,A2s+,K2s+,Q4s+,J6s+,T6s+,96s+,85s+,75s+,64s+,54s,A2o+,K7o+,Q8o+,J8o+,T8o+,98o",
    "22-TT,A2s-AJs,K6s-KJs,Q8s-QJs,J8s-JTs,T8s-T9s,97s-98s,86s-87s,75s-76s,65s,54s,A9o-AQo,KTo-KQo",
    "66+,ATs+,KJs+,QJs,JTs,T9s,AJo+,KQo",
    "JJ+,AQs+,AKo,A5s-A4s:0.6,KQs:0.5",
    "55-JJ,A8s-AQs,KTs-KQs,QTs-QJs,JTs,T9s,98s,87s,76s,AJo-AQo,KQo",
    "22+,A2s+,K4s+,Q6s+,J7s+,T7s+,97s+,86s+,75s+,65s,54s,A7o+,A5o,K9o+,Q9o+,J9o+,T9o",
    "TT+,AQs+,AKo,KQs:0.4,A5s:0.5,76s:0.3",
    "99+,ATs+,KJs+,QJs,A5s-A2s:0.6,K8s-K9s:0.4,76s-87s:0.5,AJo+,KQo",
];

fn random_range(rng: &mut StdRng, board: &[Card]) -> HandRange {
    let mut r = if rng.gen_bool(0.5) {
        let t = RANGE_TEMPLATES[rng.gen_range(0..RANGE_TEMPLATES.len())];
        HandRange::from_notation(t, board.iter().copied()).expect("template parses")
    } else {
        let density = rng.gen_range(0.01..0.25);
        HandRange::new(
            ALL_COMBOS
                .iter()
                .copied()
                .filter(|c| !board.contains(&c.0) && !board.contains(&c.1))
                .filter(|_| rng.gen_bool(density))
                .map(|c| (c, 1.0)),
        )
    };
    // Random per-combo weights on top (Bayesian narrowing makes real ranges non-uniform).
    if rng.gen_bool(0.6) {
        for w in r.weights.values_mut() {
            *w *= rng.gen_range(0.05..1.0);
        }
    }
    r
}

/// A random heads-up postflop spot on `street`. Bet sizes, stacks and the node type (first to
/// act, after a check, facing a bet, facing a raise, facing an all-in) are randomised.
pub fn random_spot(rng: &mut StdRng, street: Street) -> Spot {
    let n_board = street.expected_board_len();
    loop {
        let mut deck: Vec<Card> = (0..52).collect();
        deck.shuffle(rng);
        let board = deck[..n_board].to_vec();
        let oop = random_range(rng, &board);
        let ip = random_range(rng, &board);
        if oop.weights.is_empty() || ip.weights.is_empty() {
            continue;
        }
        let compatible = oop.weights.keys().any(|a| {
            ip.weights
                .keys()
                .any(|b| a.0 != b.0 && a.0 != b.1 && a.1 != b.0 && a.1 != b.1)
        });
        if !compatible {
            continue;
        }
        let pot = rng.gen_range(1.0..100.0_f64);
        let stack = pot * rng.gen_range(0.15..8.0);
        let fracs = [0.25, 0.33, 0.5, 0.66, 0.75, 1.0, 1.25, 1.5, 2.0];
        let bet = (pot * fracs[rng.gen_range(0..fracs.len())]).min(stack);
        let (acting, c0, c1, checks, raises, scenario) = match rng.gen_range(0..6) {
            0 => (0, 0.0, 0.0, 0, 0, "oop_first"),
            1 => (1, 0.0, 0.0, 1, 0, "ip_after_check"),
            2 => (1, bet, 0.0, 0, 1, "ip_vs_bet"),
            3 => (0, 0.0, bet, 0, 1, "oop_vs_bet"),
            4 => {
                let raise = (bet + (pot + 2.0 * bet) * rng.gen_range(0.5..1.2)).min(stack);
                if raise <= bet + 1e-6 {
                    (1, bet, 0.0, 0, 1, "ip_vs_bet")
                } else {
                    (1, raise, bet, 0, 2, "ip_vs_raise")
                }
            }
            _ => (0, 0.0, stack, 0, 1, "oop_vs_all_in"),
        };
        let (rake, cap) = if rng.gen_bool(0.5) {
            (0.0, 0.0)
        } else {
            (
                rng.gen_range(0.01..0.10),
                if rng.gen_bool(0.5) {
                    0.0
                } else {
                    pot * rng.gen_range(0.02..0.2)
                },
            )
        };
        return Spot {
            street,
            board,
            oop,
            ip,
            pot,
            stack,
            acting,
            c0,
            c1,
            checks,
            raises,
            rake,
            cap,
            scenario,
        };
    }
}

/// Solver configuration used by the audits.
#[derive(Debug, Clone)]
pub struct AuditSolverConfig {
    pub river: RiverSolverConfig,
    pub postflop: PostflopDepthLimitedConfig,
}

impl AuditSolverConfig {
    /// Default router configuration with a generous time budget (so results depend on the
    /// iteration count only, not on machine load) and a combo cap of `max_combos`.
    pub fn new(max_combos: usize) -> Self {
        let river = RiverSolverConfig {
            max_combos_per_side: max_combos,
            time_budget_ms: 600_000,
            ..Default::default()
        };
        let postflop = PostflopDepthLimitedConfig {
            max_combos_per_side: max_combos,
            time_budget_ms: 600_000,
            // Exact runout enumeration so the audit's own expected-equity matrices match the
            // solver's (the sampled mode draws from the canonical board's deck).
            flop_runouts: 0,
            cache_capacity: 0,
            ..Default::default()
        };
        Self { river, postflop }
    }
    pub fn target_pct(&self, street: Street) -> f64 {
        if street == Street::River {
            self.river.target_exploitability_pct
        } else {
            self.postflop.target_exploitability_pct
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn solve_spot_with(
    cfg: &AuditSolverConfig,
    spot: &Spot,
    rake: f64,
    rnr: f64,
    bias: Option<&BTreeMap<String, f64>>,
    iterations: Option<usize>,
) -> anyhow::Result<RiverSolveResult> {
    match spot.street {
        Street::River => {
            let mut c = cfg.river.clone();
            if let Some(it) = iterations {
                c.iterations = it;
                c.target_exploitability_pct = 0.0;
            }
            RiverDCFRSolver::new(c).solve(
                &spot.board, &spot.oop, &spot.ip, spot.pot, spot.stack, spot.acting, spot.c0,
                spot.c1, spot.checks, spot.raises, None, rake, spot.cap, rnr, bias, None,
            )
        }
        Street::Turn | Street::Flop => {
            let mut c = cfg.postflop.clone();
            if let Some(it) = iterations {
                c.turn_iterations = it;
                c.flop_iterations = it;
                c.target_exploitability_pct = 0.0;
            }
            let s = DepthLimitedPostflopSolver::new(c);
            if spot.street == Street::Turn {
                s.solve_turn(
                    &spot.board, &spot.oop, &spot.ip, spot.pot, spot.stack, spot.acting, spot.c0,
                    spot.c1, spot.checks, spot.raises, None, rake, spot.cap, rnr, bias, None,
                    None,
                )
            } else {
                s.solve_flop(
                    &spot.board, &spot.oop, &spot.ip, spot.pot, spot.stack, spot.acting, spot.c0,
                    spot.c1, spot.checks, spot.raises, None, rake, spot.cap, rnr, bias, None,
                    None, "audit",
                )
                .map(|x| x.0)
            }
        }
        Street::Preflop => anyhow::bail!("preflop spots are audited by audit_preflop_grid"),
    }
}

/// Expected showdown matrix (acting player's perspective) the solver uses on this street.
fn win_matrix(spot: &Spot, acting: &[Combo], opp: &[Combo]) -> anyhow::Result<(Matrix, Matrix)> {
    match spot.street {
        Street::River => native::river_matrices(&spot.board, acting, opp),
        Street::Turn => native::turn_expected_matrices(&spot.board, acting, opp),
        _ => native::flop_expected_matrices(&spot.board, acting, opp, 0, 2026),
    }
}

fn freq(r: &RiverSolveResult, i: usize, name: &str) -> f64 {
    r.root_actions
        .iter()
        .position(|(k, _)| k == name)
        .map_or(0.0, |a| r.root_strategy[i][a])
}

/// Range-weighted frequency of `name` at the root.
pub fn aggregate_freq(r: &RiverSolveResult, name: &str) -> f64 {
    r.aggregate_strategy().get(name).copied().unwrap_or(0.0)
}

/// All structural and fundamentals checks on one solved spot.
pub fn check_solved_spot(spot: &Spot, r: &RiverSolveResult, target_pct: f64, report: &mut AuditReport) {
    let street = spot.street.as_str();
    let d = || spot.describe();
    // 1. Strategy rows are probability distributions.
    let mut worst_row = 0.0_f64;
    let mut bad_row = false;
    for row in &r.root_strategy {
        let sum: f64 = row.iter().sum();
        let ok = row.iter().all(|p| p.is_finite() && *p >= -1e-12 && *p <= 1.0 + 1e-9)
            && (sum - 1.0).abs() <= 1e-6;
        if !ok {
            bad_row = true;
            worst_row = worst_row.max((sum - 1.0).abs());
        }
    }
    report.record("strategy_is_distribution", !bad_row, worst_row, d);
    // 2. Everything finite.
    let finite = r.root_action_evs.iter().flatten().all(|x| x.is_finite())
        && r.oop_ev.is_finite()
        && r.ip_ev.is_finite()
        && r.exploitability_chips.is_finite()
        && r.exploitability_pct_pot.is_finite()
        && r.root_actions.iter().all(|(_, a)| a.is_finite());
    report.record("no_nan_or_inf", finite, 1.0, d);
    // 3. Chip conservation: the two EVs share the pot minus the expected rake.
    let sum = r.oop_ev + r.ip_ev;
    let max_rake = if spot.rake > 0.0 {
        let full = spot.rake * (spot.pot + 2.0 * spot.stack);
        if spot.cap > 0.0 {
            full.min(spot.cap)
        } else {
            full
        }
    } else {
        0.0
    };
    let tol = 1e-6 * spot.pot.max(1.0);
    let conserved = sum <= spot.pot + tol && sum >= spot.pot - max_rake - tol;
    report.record(
        "ev_sum_equals_pot_minus_rake",
        conserved,
        (sum - spot.pot).abs() / spot.pot,
        || format!("{} sum={sum:.6}", d()),
    );
    // 4. Exploitability: non-negative and under the configured target.
    report.sample(&format!("exploitability_pct_pot.{street}"), r.exploitability_pct_pot);
    report.sample(&format!("iterations.{street}"), r.iterations_run as f64);
    report.record(
        "exploitability_non_negative",
        r.exploitability_pct_pot >= 0.0,
        -r.exploitability_pct_pot,
        d,
    );
    report.record(
        &format!("exploitability_below_target.{street}"),
        r.exploitability_pct_pot <= target_pct + 1e-9,
        r.exploitability_pct_pot,
        || format!("{} expl={:.4}% iters={}", d(), r.exploitability_pct_pot, r.iterations_run),
    );
    // 5. Root action targets are legal commitments.
    let (my, other) = if spot.acting == 0 {
        (spot.c0, spot.c1)
    } else {
        (spot.c1, spot.c0)
    };
    let to_call = (other - my).max(0.0);
    let eps = 1e-6 * spot.pot.max(1.0);
    let mut illegal = Vec::new();
    for (name, amt) in &r.root_actions {
        let ok = match name.as_str() {
            "fold" => to_call > 0.0 && (amt - my).abs() <= eps,
            "check" => to_call == 0.0 && (amt - my).abs() <= eps,
            "call" => to_call > 0.0 && (amt - other.min(spot.stack)).abs() <= eps,
            "all_in" => (amt - spot.stack).abs() <= eps && spot.stack > other + 1e-9,
            n if n.starts_with("bet") => to_call == 0.0 && *amt > my + eps && *amt <= spot.stack + eps,
            n if n.starts_with("raise") => {
                to_call > 0.0
                    && *amt > other + eps
                    && *amt >= (other + to_call).min(spot.stack) - eps
                    && *amt <= spot.stack + eps
            }
            _ => false,
        };
        if !ok {
            illegal.push(format!("{name}={amt:.4}"));
        }
    }
    let has = |k: &str| r.root_actions.iter().any(|(n, _)| n == k);
    let shape_ok = if to_call > 0.0 {
        has("fold") && has("call") && !has("check")
    } else {
        has("check") && !has("fold") && !has("call")
    };
    report.record(
        "root_actions_legal",
        illegal.is_empty() && shape_ok,
        illegal.len() as f64,
        || format!("{} illegal={illegal:?} actions={:?}", d(), r.root_actions),
    );
    // 6. Nuts never fold / dead hands never call (only meaningful when facing a bet).
    if to_call > 0.0 {
        let (acting, opp) = if spot.acting == 0 {
            (&r.oop_combos, &r.ip_combos)
        } else {
            (&r.ip_combos, &r.oop_combos)
        };
        // A never-behind hand gets back at least half of (pot - rake) by calling; folding is
        // only better if the rake exceeds the pot (absurd uncapped spots).
        let call_to = other.min(spot.stack);
        let called = spot.pot + 2.0 * call_to;
        let r_call = if spot.rake > 0.0 {
            (called * spot.rake).min(if spot.cap > 0.0 { spot.cap } else { called })
        } else {
            0.0
        };
        let never_behind_dominates = 0.5 * (spot.pot - r_call) > -my;
        let Ok((compat, win)) = win_matrix(spot, acting, opp) else {
            report.record("audit_matrix_error", false, 1.0, d);
            return;
        };
        for (i, hand) in acting.iter().enumerate() {
            let (mut any, mut never_behind, mut drawing_dead) = (false, true, true);
            for j in 0..opp.len() {
                if compat.get(i, j) == 0.0 {
                    continue;
                }
                any = true;
                let w = win.get(i, j);
                if w < -1e-12 {
                    never_behind = false;
                }
                if w > -1.0 + 1e-12 {
                    drawing_dead = false;
                }
            }
            if !any {
                continue;
            }
            if never_behind && never_behind_dominates {
                let f = freq(r, i, "fold");
                report.record("nuts_never_fold", f <= NEVER_TOL, f, || {
                    format!("{} combo={hand:?} fold={f:.6}", d())
                });
            }
            if drawing_dead {
                let c = freq(r, i, "call");
                report.record("dead_hand_never_calls", c <= NEVER_TOL, c, || {
                    format!("{} combo={hand:?} call={c:.6}", d())
                });
            }
        }
    }
}

/// Solve a spot, run every per-spot check, and (by flags) the more expensive comparisons:
/// rake monotonicity, RNR p=0 equivalence, and exploitability-vs-iterations.
pub fn audit_spot(
    cfg: &AuditSolverConfig,
    spot: &Spot,
    rng: &mut StdRng,
    extra: bool,
    report: &mut AuditReport,
) {
    let street = spot.street.as_str();
    let base = match solve_spot_with(cfg, spot, spot.rake, 0.0, None, None) {
        Ok(r) => r,
        Err(e) => {
            report.record("solve_ok", false, 1.0, || format!("{} err={e}", spot.describe()));
            return;
        }
    };
    report.record("solve_ok", true, 0.0, String::new);
    report.sample(&format!("latency_ms.{street}"), base.latency_ms);
    check_solved_spot(spot, &base, cfg.target_pct(spot.street), report);
    if !extra {
        return;
    }
    // Rake. Theorem: when the defender can only fold or call, each hand's call-minus-fold EV
    // falls as rake grows (the pot it wins shrinks, what it risks does not), so the range never
    // calls more. With a raise option available this is not a theorem (rake also makes raising
    // worse, which can move raises into calls); there we only track the defend frequency.
    if spot.facing_bet() {
        let mut flat = cfg.clone();
        flat.river.max_raises = spot.raises;
        flat.postflop.max_raises = spot.raises;
        let flat_base = solve_spot_with(&flat, spot, spot.rake, 0.0, None, None);
        if let Ok(fb) = flat_base {
            let mut prev = (aggregate_freq(&fb, "call"), 1.0 - aggregate_freq(&base, "fold"));
            let mut prev_rake = spot.rake;
            for add in [0.03, 0.08] {
                let rake = spot.rake + add;
                let (Ok(rf), Ok(rr)) = (
                    solve_spot_with(&flat, spot, rake, 0.0, None, None),
                    solve_spot_with(cfg, spot, rake, 0.0, None, None),
                ) else {
                    continue;
                };
                let call = aggregate_freq(&rf, "call");
                let defend = 1.0 - aggregate_freq(&rr, "fold");
                report.sample(&format!("rake_call_delta_call_or_fold.{street}"), call - prev.0);
                report.sample(&format!("rake_defend_delta_with_raises.{street}"), defend - prev.1);
                report.record(
                    &format!("rake_never_more_calls_call_or_fold.{street}"),
                    call <= prev.0 + 0.01,
                    call - prev.0,
                    || {
                        format!(
                            "{} rake {prev_rake:.3}->{rake:.3} call {:.4}->{call:.4}",
                            spot.describe(),
                            prev.0
                        )
                    },
                );
                report.record(
                    &format!("info_rake_defend_not_higher_with_raises.{street}"),
                    defend <= prev.1 + 0.02,
                    defend - prev.1,
                    || {
                        format!(
                            "{} rake {prev_rake:.3}->{rake:.3} defend {:.4}->{defend:.4}",
                            spot.describe(),
                            prev.1
                        )
                    },
                );
                prev = (call, defend);
                prev_rake = rake;
            }
        }
    }
    // RNR with p = 0 must reproduce the GTO solve bit for bit.
    let mut bias = BTreeMap::new();
    let f = rng.gen_range(0.0..1.0);
    bias.insert("fold".to_string(), f);
    bias.insert("call".to_string(), 1.0 - f);
    bias.insert("bet".to_string(), rng.gen_range(0.0..1.0));
    if let Ok(r) = solve_spot_with(cfg, spot, spot.rake, 0.0, Some(&bias), None) {
        let diff = r
            .root_strategy
            .iter()
            .flatten()
            .zip(base.root_strategy.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        report.record("rnr_p0_equals_gto", diff <= 1e-12, diff, || {
            format!("{} max|diff|={diff:e}", spot.describe())
        });
    }
    // RNR with p > 0: safety metric is reported and finite, strategies remain distributions.
    let p = rng.gen_range(0.05..0.9);
    if let Ok(r) = solve_spot_with(cfg, spot, spot.rake, p, Some(&bias), None) {
        let ok = r.gto_safety_exploitability_pct.is_none_or(|x| x.is_finite() && x >= 0.0)
            && r
                .root_strategy
                .iter()
                .all(|row| (row.iter().sum::<f64>() - 1.0).abs() <= 1e-6 && row.iter().all(|x| x.is_finite()));
        report.record("rnr_outputs_valid", ok, 1.0, || {
            format!("{} p={p:.3} safety={:?}", spot.describe(), r.gto_safety_exploitability_pct)
        });
    }
    // Exploitability shrinks as iterations grow.
    let mut seq = Vec::new();
    for it in [25, 50, 100, 200, 400] {
        if let Ok(r) = solve_spot_with(cfg, spot, spot.rake, 0.0, None, Some(it)) {
            seq.push(r.exploitability_pct_pot);
        }
    }
    if seq.len() == 5 {
        // Hard: the trend is down (400 iterations beat 25) and ends under the target. DCFR's
        // recency-weighted average is not monotone step by step (a regret flip can spike it
        // transiently, e.g. 0.003% -> 0.106% -> 0.002% over iterations 300/400/1600), so step
        // bumps and the 50-vs-400 comparison are tracked as information only.
        report.record(
            &format!("exploitability_trend_down_with_iterations.{street}"),
            seq[4] <= seq[0] + 1e-9,
            seq[4] - seq[0],
            || format!("{} seq={seq:?}", spot.describe()),
        );
        report.record(
            &format!("info_exploitability_400_below_50.{street}"),
            seq[4] <= seq[1] + 1e-9,
            seq[4] - seq[1],
            || format!("{} seq={seq:?}", spot.describe()),
        );
        report.record(
            &format!("exploitability_at_400_below_target.{street}"),
            seq[4] <= cfg.target_pct(spot.street) + 1e-9,
            seq[4],
            || format!("{} seq={seq:?}", spot.describe()),
        );
        report.record(
            &format!("info_exploitability_step_monotone.{street}"),
            seq.windows(2).all(|w| w[1] <= w[0] * 1.10 + 0.02),
            seq.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max),
            || format!("{} seq={seq:?}", spot.describe()),
        );
        report.sample(&format!("exploitability_at_400.{street}"), seq[4]);
    }
}

// ---------------------------------------------------------------------------------------------
// Preflop grid
// ---------------------------------------------------------------------------------------------

/// Offsuit/suited junk that no table plays.
pub const TRASH_HANDS: [&str; 10] = ["72o", "82o", "32o", "42o", "62o", "63o", "73o", "83o", "92o", "93o"];

/// One representative combo per canonical hand plus its combo count.
pub fn hand_classes() -> Vec<(String, Combo, f64)> {
    let mut seen = BTreeMap::new();
    for c in ALL_COMBOS.iter() {
        let name = canonical_hand_name(c.0, c.1);
        let e = seen.entry(name).or_insert((*c, 0.0));
        e.1 += 1.0;
    }
    seen.into_iter().map(|(k, (c, n))| (k, c, n)).collect()
}

/// Preflop acting order of seat ids (button = seat 0, seats 0..n).
fn preflop_order(n: usize) -> Vec<i64> {
    if n == 2 {
        return vec![0, 1];
    }
    // UTG = button + 3, ..., BTN, SB, BB
    (0..n).map(|k| ((3 + k) % n) as i64).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflopScenario {
    Rfi,
    VsOpen,
    Vs3Bet,
    Vs4Bet,
    VsOpenShove,
    Vs3BetShove,
    Vs4BetShove,
    VsLimp,
}

impl PreflopScenario {
    pub const ALL: [PreflopScenario; 8] = [
        PreflopScenario::Rfi,
        PreflopScenario::VsOpen,
        PreflopScenario::Vs3Bet,
        PreflopScenario::Vs4Bet,
        PreflopScenario::VsOpenShove,
        PreflopScenario::Vs3BetShove,
        PreflopScenario::Vs4BetShove,
        PreflopScenario::VsLimp,
    ];
    pub fn name(self) -> &'static str {
        match self {
            PreflopScenario::Rfi => "rfi",
            PreflopScenario::VsOpen => "vs_open",
            PreflopScenario::Vs3Bet => "vs_3bet",
            PreflopScenario::Vs4Bet => "vs_4bet",
            PreflopScenario::VsOpenShove => "vs_open_shove",
            PreflopScenario::Vs3BetShove => "vs_3bet_shove",
            PreflopScenario::Vs4BetShove => "vs_4bet_shove",
            PreflopScenario::VsLimp => "vs_limp",
        }
    }
    fn shove(self) -> bool {
        matches!(
            self,
            PreflopScenario::VsOpenShove | PreflopScenario::Vs3BetShove | PreflopScenario::Vs4BetShove
        )
    }
}

/// Build a preflop decision state for `n` players, hero at preflop-order index `hero_ix`,
/// effective stack `stack_bb` (bb = 1). Returns `None` when the scenario does not exist for
/// that seat (e.g. the big blind cannot open, the first player cannot face an open).
pub fn preflop_state(
    n: usize,
    hero_ix: usize,
    scenario: PreflopScenario,
    stack_bb: f64,
    rake: f64,
    hole: Combo,
) -> Option<GameState> {
    let order = preflop_order(n);
    let hero = order[hero_ix];
    let (sb, bb) = if n == 2 { (0, 1) } else { (1, 2) };
    let mut seats: Vec<SeatState> = (0..n as i64)
        .map(|i| SeatState::new(i, format!("p{i}"), stack_bb))
        .collect();
    let mut actions = Vec::new();
    let post = |seats: &mut Vec<SeatState>, id: i64, to: f64| {
        let s = &mut seats[id as usize];
        let add = (to - s.committed_street).min(s.stack);
        s.stack -= add;
        s.committed_street += add;
        s.committed_total += add;
        if s.stack <= 1e-9 {
            s.all_in = true;
        }
    };
    post(&mut seats, sb, 0.5);
    post(&mut seats, bb, 1.0);
    let act = |seats: &mut Vec<SeatState>, actions: &mut Vec<ActionEvent>, id: i64, a: ActionType, to: f64| {
        if a == ActionType::Fold {
            seats[id as usize].in_hand = false;
        } else {
            post(seats, id, to);
        }
        actions.push(ActionEvent {
            street: Street::Preflop,
            seat: id,
            action: a,
            amount: if a == ActionType::Fold { 0.0 } else { to },
        });
    };
    let fold_range = |seats: &mut Vec<SeatState>, actions: &mut Vec<ActionEvent>, from: usize, to: usize| {
        for &id in &order[from..to] {
            act(seats, actions, id, ActionType::Fold, 0.0);
        }
    };
    let last = n - 1;
    match scenario {
        PreflopScenario::Rfi => {
            if order[hero_ix] == bb {
                return None;
            }
            fold_range(&mut seats, &mut actions, 0, hero_ix);
        }
        PreflopScenario::VsLimp => {
            // Small blind completes, big blind (hero) has the option.
            if hero != bb {
                return None;
            }
            fold_range(&mut seats, &mut actions, 0, hero_ix - 1);
            act(&mut seats, &mut actions, sb, ActionType::Call, 1.0);
        }
        PreflopScenario::VsOpen | PreflopScenario::VsOpenShove => {
            if hero_ix == 0 {
                return None;
            }
            let opener = order[0];
            let to = if scenario.shove() { stack_bb } else { 2.5 };
            act(&mut seats, &mut actions, opener, ActionType::Raise, to);
            fold_range(&mut seats, &mut actions, 1, hero_ix);
        }
        PreflopScenario::Vs3Bet | PreflopScenario::Vs3BetShove => {
            // Hero opens first in; the last player 3-bets; everyone else folded.
            if hero_ix == last || stack_bb < 12.0 && !scenario.shove() {
                return None;
            }
            fold_range(&mut seats, &mut actions, 0, hero_ix);
            act(&mut seats, &mut actions, hero, ActionType::Raise, 2.5);
            fold_range(&mut seats, &mut actions, hero_ix + 1, last);
            let to = if scenario.shove() { stack_bb } else { 9.0 };
            act(&mut seats, &mut actions, order[last], ActionType::Raise, to);
        }
        PreflopScenario::Vs4Bet | PreflopScenario::Vs4BetShove => {
            // First player opens, hero (later) 3-bets, the opener 4-bets.
            if hero_ix == 0 || stack_bb < 25.0 && !scenario.shove() || stack_bb < 10.0 {
                return None;
            }
            let opener = order[0];
            act(&mut seats, &mut actions, opener, ActionType::Raise, 2.5);
            fold_range(&mut seats, &mut actions, 1, hero_ix);
            act(&mut seats, &mut actions, hero, ActionType::Raise, 9.0);
            fold_range(&mut seats, &mut actions, hero_ix + 1, n);
            let to = if scenario.shove() { stack_bb } else { 22.0 };
            act(&mut seats, &mut actions, opener, ActionType::Raise, to);
        }
    }
    let cur = seats.iter().map(|s| s.committed_street).fold(0.0, f64::max);
    let h = &seats[hero as usize];
    if h.all_in || !h.in_hand {
        return None;
    }
    let to_call = (cur - h.committed_street).max(0.0);
    let max_commit = h.committed_street + h.stack;
    let other_able = seats
        .iter()
        .any(|s| s.seat != hero && s.in_hand && !s.all_in);
    let mut legal = Vec::new();
    if to_call > 1e-9 {
        legal.push(LegalAction::new(ActionType::Fold, 0.0, 0.0));
        let call_to = h.committed_street + to_call.min(h.stack);
        legal.push(LegalAction::new(ActionType::Call, call_to, call_to));
        if h.stack > to_call + 1e-9 && other_able {
            let min_raise = max_commit.min(cur + 1.0_f64.max(last_raise_delta(&actions)));
            legal.push(LegalAction::new(ActionType::Raise, min_raise, max_commit));
        }
    } else {
        legal.push(LegalAction::new(ActionType::Check, 0.0, 0.0));
        if h.stack > 1e-9 && other_able {
            legal.push(LegalAction::new(ActionType::Bet, 1.0_f64.min(max_commit), max_commit));
        }
    }
    let mut s = GameState::new(
        format!("pf-{n}-{hero_ix}-{}", scenario.name()),
        Street::Preflop,
        hero,
        0,
        [card_to_str(hole.0).ok()?, card_to_str(hole.1).ok()?],
        vec![],
        seats,
    );
    s.actions = actions;
    s.legal_actions = legal;
    s.rake_pct = rake;
    s.game_type = if n == 2 { "nlhe_hu".into() } else { "nlhe_6max".into() };
    Some(s)
}

fn last_raise_delta(actions: &[ActionEvent]) -> f64 {
    let mut prev = 1.0;
    let mut delta = 1.0;
    for a in actions {
        if a.action.is_aggressive() {
            delta = (a.amount - prev).max(delta);
            prev = a.amount;
        }
    }
    delta
}

fn legal_has(s: &GameState, a: ActionType) -> bool {
    s.legal_actions.iter().any(|x| x.action == a)
}

/// Does a strategy key correspond to an action that is legal in `s`?
pub fn key_is_legal(s: &GameState, key: &str) -> bool {
    match key {
        "fold" => legal_has(s, ActionType::Fold),
        "check" => legal_has(s, ActionType::Check),
        "call" => legal_has(s, ActionType::Call),
        k if k == "raise" || k == "all_in" || k.starts_with("bet") || k.starts_with("raise") => {
            s.legal_actions.iter().any(|x| x.action.is_aggressive())
        }
        _ => false,
    }
}

fn strat_get(m: &BTreeMap<String, f64>, k: &str) -> f64 {
    m.get(k).copied().unwrap_or(0.0)
}

pub const STACKS_BB: [f64; 7] = [8.0, 12.0, 20.0, 40.0, 60.0, 100.0, 200.0];
pub const RAKES: [f64; 4] = [0.0, 0.02, 0.05, 0.10];

/// Exhaustive preflop audit over table sizes 2..=9, every seat, every scenario, the stack and
/// rake grids and all 169 hand classes. Returns the report plus a table of combo-weighted
/// open frequencies keyed by `(players, stack, rake, position)`.
pub fn audit_preflop_grid(players: &[usize]) -> (AuditReport, BTreeMap<String, f64>) {
    let mut report = AuditReport::default();
    let mut opens = BTreeMap::new();
    let mut engine = PreflopEngine::default();
    let classes = hand_classes();
    let mut bias = BTreeMap::new();
    bias.insert("fold".to_string(), 0.2);
    bias.insert("call".to_string(), 0.8);
    for &n in players {
        for &stack in &STACKS_BB {
            // (position label, open frequency) for the widening check, per rake level.
            let mut by_rake: Vec<Vec<(String, f64)>> = vec![Vec::new(); RAKES.len()];
            for hero_ix in 0..n {
                for scenario in PreflopScenario::ALL {
                    // per hand: frequencies at each rake level (for monotonicity)
                    let mut per_rake: Vec<Vec<BTreeMap<String, f64>>> = Vec::new();
                    let mut label = String::new();
                    for (ri, &rake) in RAKES.iter().enumerate() {
                        let mut row = Vec::with_capacity(classes.len());
                        let mut open_mass = 0.0;
                        let mut total = 0.0;
                        for (name, combo, count) in &classes {
                            let Some(s) = preflop_state(n, hero_ix, scenario, stack, rake, *combo) else {
                                break;
                            };
                            label = s.position_name(s.hero_seat);
                            let d = match engine.evaluate(&s, 0.0, None) {
                                Ok(d) => d,
                                Err(e) => {
                                    report.record("preflop_evaluate_ok", false, 1.0, || format!("{e}"));
                                    continue;
                                }
                            };
                            check_preflop_decision(&s, name, scenario, stack, &d.strategy, &mut report);
                            if ri == 0 && rake == 0.0 {
                                // RNR p = 0 with a bias must be identical to no RNR.
                                let r0 = engine.evaluate(&s, 0.0, Some(&bias)).unwrap();
                                report.record(
                                    "preflop_rnr_p0_equals_gto",
                                    r0.strategy == d.strategy,
                                    1.0,
                                    || format!("{} {name}", s.hand_id),
                                );
                            }
                            if scenario == PreflopScenario::Rfi {
                                open_mass += count * strat_get(&d.strategy, "raise");
                                total += count;
                            }
                            row.push(d.strategy);
                        }
                        if scenario == PreflopScenario::Rfi && total > 0.0 {
                            let f = open_mass / total;
                            by_rake[ri].push((label.clone(), f));
                            opens.insert(format!("{n}max|{stack}bb|rake{rake}|{label}"), f);
                        }
                        if !row.is_empty() {
                            per_rake.push(row);
                        }
                    }
                    // Rake monotonicity per hand: opens and calls never increase with rake.
                    for w in per_rake.windows(2) {
                        for (i, (name, _, _)) in classes.iter().enumerate() {
                            let (Some(a), Some(b)) = (w[0].get(i), w[1].get(i)) else {
                                continue;
                            };
                            for key in ["call", "raise"] {
                                if key == "raise" && scenario != PreflopScenario::Rfi {
                                    continue; // 3-bets may grow with rake (deliberate)
                                }
                                let (x, y) = (strat_get(a, key), strat_get(b, key));
                                report.record(
                                    &format!("preflop_rake_never_more_{key}"),
                                    y <= x + 1e-9,
                                    y - x,
                                    || format!("{n}max {label} {} {stack}bb {name}: {x:.4}->{y:.4}", scenario.name()),
                                );
                            }
                        }
                    }
                }
            }
            // Opening frequency widens with position (fewer players behind).
            let rank = |p: &str| ["UTG", "UTG+1", "MP", "LJ", "HJ", "CO", "BTN"].iter().position(|x| *x == p);
            for (ri, list) in by_rake.iter().enumerate() {
                let mut ordered: Vec<(usize, &String, f64)> = list
                    .iter()
                    .filter_map(|(p, f)| rank(p).map(|r| (r, p, *f)))
                    .collect();
                ordered.sort_by_key(|x| x.0);
                for w in ordered.windows(2) {
                    report.record(
                        "preflop_open_widens_utg_to_btn",
                        w[1].2 >= w[0].2 - 1e-9,
                        w[0].2 - w[1].2,
                        || format!("{n}max {stack}bb rake{} {}={:.4} > {}={:.4}", RAKES[ri], w[0].1, w[0].2, w[1].1, w[1].2),
                    );
                }
            }
        }
    }
    (report, opens)
}

fn check_preflop_decision(
    s: &GameState,
    hand: &str,
    scenario: PreflopScenario,
    stack: f64,
    strat: &BTreeMap<String, f64>,
    report: &mut AuditReport,
) {
    let sum: f64 = strat.values().sum();
    let valid = strat.values().all(|v| v.is_finite() && *v >= 0.0) && (sum - 1.0).abs() <= 1e-9;
    report.record("preflop_strategy_is_distribution", valid, (sum - 1.0).abs(), || {
        format!("{} {hand} {strat:?}", s.hand_id)
    });
    let illegal: Vec<_> = strat
        .iter()
        .filter(|(k, v)| **v > 1e-12 && !key_is_legal(s, k))
        .map(|(k, _)| k.clone())
        .collect();
    report.record("preflop_actions_legal", illegal.is_empty(), illegal.len() as f64, || {
        format!("{} {hand} illegal={illegal:?} legal={:?}", s.hand_id, s.legal_actions)
    });
    let fold = strat_get(strat, "fold");
    let label = || format!("{} {}bb {hand} rake={} {strat:?}", s.hand_id, stack, s.rake_pct);
    if PREMIUM_HANDS.contains(&hand) && legal_has(s, ActionType::Fold) {
        report.record(
            &format!("preflop_premium_never_folds.{}", scenario.name()),
            fold <= 1e-12,
            fold,
            label,
        );
    }
    if PREMIUM_HANDS.contains(&hand) && scenario == PreflopScenario::Rfi {
        report.record("preflop_premium_always_opens", fold <= 1e-12, fold, label);
    }
    if scenario == PreflopScenario::VsOpen && PREMIUM_HANDS.contains(&hand) && legal_has(s, ActionType::Raise) {
        let r = strat_get(strat, "raise");
        report.record("preflop_3bet_range_contains_premiums", r >= 1.0 - 1e-9, 1.0 - r, label);
    }
    if TRASH_HANDS.contains(&hand) && scenario != PreflopScenario::Rfi && scenario != PreflopScenario::VsLimp {
        let cont = strat_get(strat, "call") + strat_get(strat, "raise");
        report.record(
            &format!("preflop_trash_never_continues.{}", scenario.name()),
            cont <= 1e-12,
            cont,
            label,
        );
    }
    if TRASH_HANDS.contains(&hand) && scenario == PreflopScenario::Rfi {
        let open = strat_get(strat, "raise") + strat_get(strat, "call");
        report.record("preflop_trash_never_opens", open <= 1e-12, open, label);
    }
    if scenario.shove() && stack <= 20.0 {
        // push/fold sanity at short stacks: premiums call, trash folds.
        if PREMIUM_HANDS.contains(&hand) {
            let c = strat_get(strat, "call");
            report.record("preflop_short_stack_premium_calls_shove", c >= 1.0 - 1e-9, 1.0 - c, label);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Router sweep
// ---------------------------------------------------------------------------------------------

/// A random heads-up (or multiway-turned-heads-up) state on `street` with table-consistent
/// legal actions. Hero is either player; the node is first-to-act, after a check, facing a bet
/// or facing a raise.
pub fn random_router_state(rng: &mut StdRng, street: Street, id: usize) -> GameState {
    let n_players = if rng.gen_bool(0.6) { 2 } else { rng.gen_range(3..=6) };
    let mut deck: Vec<Card> = (0..52).collect();
    deck.shuffle(rng);
    let stack0 = *[15.0, 40.0, 100.0, 100.0, 150.0, 250.0].choose(rng).unwrap();
    // Two players in the hand: for HU seats 0 (BTN/SB) and 1 (BB); multiway: the button (0)
    // and the big blind (2) after everyone else folds.
    let (ip_seat, oop_seat) = if n_players == 2 { (0i64, 1i64) } else { (0, 2) };
    let mut seats: Vec<SeatState> = (0..n_players as i64)
        .map(|i| SeatState::new(i, format!("p{i}"), stack0))
        .collect();
    let mut actions = Vec::new();
    let put = |seats: &mut Vec<SeatState>, id: i64, total_street: f64| {
        let s = &mut seats[id as usize];
        let add = (total_street - s.committed_street).max(0.0).min(s.stack);
        s.stack -= add;
        s.committed_street += add;
        s.committed_total += add;
    };
    // Preflop line.
    let pf_kind = rng.gen_range(0..4); // 0 limp, 1 srp, 2 3bp, 3 4bp
    let pf_to = [1.0_f64, 2.5, 9.0, 22.0][pf_kind].min(stack0);
    if n_players > 2 {
        put(&mut seats, 1, 0.5); // the small blind posts, then folds
    }
    for s in seats.iter_mut() {
        if s.seat != ip_seat && s.seat != oop_seat {
            s.in_hand = false;
            actions.push(ActionEvent { street: Street::Preflop, seat: s.seat, action: ActionType::Fold, amount: 0.0 });
        }
    }
    let raisers = [(ip_seat, 2.5_f64), (oop_seat, 9.0), (ip_seat, 22.0)];
    for (seat, to) in raisers.iter().take(pf_kind) {
        let to = to.min(stack0);
        actions.push(ActionEvent { street: Street::Preflop, seat: *seat, action: ActionType::Raise, amount: to });
    }
    put(&mut seats, ip_seat, pf_to);
    put(&mut seats, oop_seat, pf_to);
    if pf_kind == 0 {
        actions.push(ActionEvent { street: Street::Preflop, seat: ip_seat, action: ActionType::Call, amount: 1.0 });
    } else {
        let caller = if pf_kind % 2 == 1 { oop_seat } else { ip_seat };
        actions.push(ActionEvent { street: Street::Preflop, seat: caller, action: ActionType::Call, amount: pf_to });
    }
    // Earlier postflop streets: check-check or bet-call.
    let streets = [Street::Flop, Street::Turn, Street::River];
    let target_ix = streets.iter().position(|s| *s == street).unwrap();
    for st in &streets[..target_ix] {
        for s in seats.iter_mut() {
            s.committed_street = 0.0;
        }
        let pot: f64 = seats.iter().map(|s| s.committed_total).sum();
        let eff = seats[oop_seat as usize].stack.min(seats[ip_seat as usize].stack);
        if rng.gen_bool(0.5) || eff <= 1e-9 {
            actions.push(ActionEvent { street: *st, seat: oop_seat, action: ActionType::Check, amount: 0.0 });
            actions.push(ActionEvent { street: *st, seat: ip_seat, action: ActionType::Check, amount: 0.0 });
        } else {
            let bet = (pot * rng.gen_range(0.3..1.0)).min(eff);
            let (b, c) = if rng.gen_bool(0.5) { (oop_seat, ip_seat) } else { (ip_seat, oop_seat) };
            if b == ip_seat {
                actions.push(ActionEvent { street: *st, seat: oop_seat, action: ActionType::Check, amount: 0.0 });
            }
            actions.push(ActionEvent { street: *st, seat: b, action: ActionType::Bet, amount: bet });
            actions.push(ActionEvent { street: *st, seat: c, action: ActionType::Call, amount: bet });
            put(&mut seats, b, bet);
            put(&mut seats, c, bet);
        }
    }
    for s in seats.iter_mut() {
        s.committed_street = 0.0;
    }
    let hero_is_ip = rng.gen_bool(0.5);
    let hero = if hero_is_ip { ip_seat } else { oop_seat };
    let villain = if hero_is_ip { oop_seat } else { ip_seat };
    let pot: f64 = seats.iter().map(|s| s.committed_total).sum();
    let eff = seats[oop_seat as usize].stack.min(seats[ip_seat as usize].stack);
    // Current street node.
    let node = rng.gen_range(0..4);
    let mut last_delta = 1.0_f64;
    if eff > 1e-9 {
        match (node, hero_is_ip) {
            (0, false) => {} // hero OOP first to act
            (0, true) | (1, true) => {
                actions.push(ActionEvent { street, seat: oop_seat, action: ActionType::Check, amount: 0.0 });
            }
            (1, false) | (2, _) => {
                if hero_is_ip {
                    // villain (OOP) leads
                } else {
                    actions.push(ActionEvent { street, seat: oop_seat, action: ActionType::Check, amount: 0.0 });
                }
                let bet = (pot * rng.gen_range(0.2..1.5)).min(eff);
                put(&mut seats, villain, bet);
                last_delta = bet;
                actions.push(ActionEvent { street, seat: villain, action: ActionType::Bet, amount: bet });
            }
            _ => {
                // hero bet, villain raised
                if hero_is_ip {
                    actions.push(ActionEvent { street, seat: oop_seat, action: ActionType::Check, amount: 0.0 });
                }
                let bet = (pot * rng.gen_range(0.25..0.8)).min(eff);
                put(&mut seats, hero, bet);
                actions.push(ActionEvent { street, seat: hero, action: ActionType::Bet, amount: bet });
                let raise = (bet * rng.gen_range(2.0..4.0)).min(eff);
                if raise > bet + 1e-9 {
                    put(&mut seats, villain, raise);
                    last_delta = raise - bet;
                    actions.push(ActionEvent { street, seat: villain, action: ActionType::Raise, amount: raise });
                }
            }
        }
    }
    let cur = seats.iter().map(|s| s.committed_street).fold(0.0, f64::max);
    let h = seats[hero as usize].clone();
    let other_able = seats
        .iter()
        .any(|s| s.seat != hero && s.in_hand && s.stack > 1e-9);
    let to_call = (cur - h.committed_street).max(0.0);
    let max_commit = h.committed_street + h.stack;
    let mut legal = Vec::new();
    if to_call > 1e-9 {
        legal.push(LegalAction::new(ActionType::Fold, 0.0, 0.0));
        let call_to = h.committed_street + to_call.min(h.stack);
        legal.push(LegalAction::new(ActionType::Call, call_to, call_to));
        if h.stack > to_call + 1e-9 && other_able {
            let min_raise = max_commit.min(cur + 1.0_f64.max(last_delta));
            legal.push(LegalAction::new(ActionType::Raise, min_raise, max_commit));
        }
    } else {
        legal.push(LegalAction::new(ActionType::Check, 0.0, 0.0));
        if h.stack > 1e-9 && other_able {
            legal.push(LegalAction::new(ActionType::Bet, 1.0_f64.min(max_commit), max_commit));
        }
    }
    let n_board = street.expected_board_len();
    let mut s = GameState::new(
        format!("router-{}-{id}", street.as_str()),
        street,
        hero,
        0,
        [card_to_str(deck[0]).unwrap(), card_to_str(deck[1]).unwrap()],
        deck[2..2 + n_board].iter().map(|c| card_to_str(*c).unwrap()).collect(),
        seats,
    );
    s.actions = actions;
    s.legal_actions = legal;
    s.time_budget_ms = 600_000;
    if rng.gen_bool(0.4) {
        s.rake_pct = rng.gen_range(0.01..0.08);
        s.rake_cap = if rng.gen_bool(0.5) { 0.0 } else { rng.gen_range(1.0..6.0) };
    }
    s.game_type = if n_players == 2 { "nlhe_hu".into() } else { "nlhe_6max".into() };
    s
}

/// Legality and sanity checks on one router decision.
pub fn check_router_decision(s: &GameState, d: &DecisionResponse, report: &mut AuditReport) {
    let st = s.street.as_str();
    let desc = || format!("{} tier={} action={:?} amount={} legal={:?}", s.hand_id, d.engine_tier, d.recommended_action, d.amount, s.legal_actions);
    let la = s.legal_actions.iter().find(|x| x.action == d.recommended_action);
    report.record(&format!("router_action_legal.{st}"), la.is_some(), 1.0, desc);
    if let Some(la) = la {
        let eps = 1e-9 * la.max_amount.abs().max(1.0);
        let ok = match d.recommended_action {
            ActionType::Bet | ActionType::Raise | ActionType::AllIn => {
                d.amount >= la.min_amount - eps && d.amount <= la.max_amount + eps
            }
            ActionType::Call => (d.amount - la.max_amount).abs() <= eps,
            _ => d.amount == 0.0,
        };
        report.record(&format!("router_amount_legal.{st}"), ok && d.amount.is_finite(), 1.0, desc);
    }
    let sum: f64 = d.strategy.iter().map(|x| x.1).sum();
    let valid = !d.strategy.is_empty()
        && d.strategy.iter().all(|(_, p)| p.is_finite() && *p >= -1e-12)
        && (sum - 1.0).abs() <= 1e-6;
    report.record(&format!("router_strategy_is_distribution.{st}"), valid, (sum - 1.0).abs(), || {
        format!("{} {:?}", s.hand_id, d.strategy)
    });
    let illegal: Vec<_> = d
        .strategy
        .iter()
        .filter(|(k, p)| *p > 1e-9 && !key_is_legal(s, k))
        .map(|(k, _)| k.clone())
        .collect();
    report.record(&format!("router_strategy_actions_legal.{st}"), illegal.is_empty(), 1.0, || {
        format!("{} illegal={illegal:?} legal={:?}", s.hand_id, s.legal_actions)
    });
    let finite = d.action_evs.iter().all(|(_, v)| v.is_finite())
        && d.exploitability_pct_pot.is_none_or(f64::is_finite)
        && d.latency_ms.is_finite();
    report.record(&format!("router_values_finite.{st}"), finite, 1.0, || {
        format!("{} evs={:?} expl={:?}", s.hand_id, d.action_evs, d.exploitability_pct_pot)
    });
    if let Some(x) = d.exploitability_pct_pot {
        report.sample(&format!("router_exploitability_pct_pot.{st}"), x);
    }
    report.sample(&format!("router_latency_ms.{st}"), d.latency_ms);
}

/// Run `count` random router decisions on `street` with one router instance.
pub fn audit_router(router: &HybridDecisionRouter, street: Street, seed: u64, count: usize, report: &mut AuditReport) {
    let mut rng = StdRng::seed_from_u64(seed);
    for i in 0..count {
        let s = random_router_state(&mut rng, street, i);
        match router.decide(&s) {
            Ok(d) => {
                report.record(&format!("router_ok.{}", street.as_str()), true, 0.0, String::new);
                check_router_decision(&s, &d, report);
            }
            Err(e) => report.record(&format!("router_ok.{}", street.as_str()), false, 1.0, || {
                format!("{} err={e}", s.hand_id)
            }),
        }
    }
}

/// Router configuration for sweeps: default sizes, smaller combo caps so thousands of spots fit.
pub fn audit_router_instance(max_combos: usize, seed: u64, sampling: &str) -> HybridDecisionRouter {
    let river = RiverSolverConfig {
        max_combos_per_side: max_combos,
        ..Default::default()
    };
    let postflop = PostflopDepthLimitedConfig {
        max_combos_per_side: max_combos.min(80),
        flop_runouts: 60,
        cache_capacity: 64,
        ..Default::default()
    };
    HybridDecisionRouter::with_config(river, postflop, sampling, seed, 60)
}
