//! Depth-limited flop and turn solves, including a bounded suit-isomorphic flop cache.
use crate::{
    isomorphism::{canonicalize_flop, CanonicalFlop},
    native,
    ranges::HandRange,
    subgame_cfr::{prepare_range_items, RiverDCFRSolver, RiverSolveResult, RiverSolverConfig},
    turn_two_street::{TurnTwoStreetConfig, TurnTwoStreetSolver},
};
use parking_lot::Mutex;
use poketext_core::cards::{Card, Combo};
use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct PostflopDepthLimitedConfig {
    pub flop_bet_sizes_pot: Vec<f64>,
    pub turn_bet_sizes_pot: Vec<f64>,
    pub raise_sizes_pot: Vec<f64>,
    pub max_raises: usize,
    pub flop_iterations: usize,
    pub turn_iterations: usize,
    pub target_exploitability_pct: f64,
    pub flop_runouts: usize,
    pub max_combos_per_side: usize,
    pub time_budget_ms: u64,
    pub cache_capacity: usize,
    /// Enable the coupled 2-street Turn -> River DCFR+ subgame solver in `solve_turn`.
    pub enable_two_street_turn: bool,
    /// River runouts per turn chance node (`12` default stratified; `0` or `>= 44` = exact 44).
    pub turn_river_runouts: usize,
    /// Per-side combo cap for 2-street turn solves (clamped to `max_combos_per_side`).
    pub turn_two_street_max_combos: usize,
    /// River bet sizings (fraction of river pot) used on river branches of 2-street turn solves.
    pub turn_river_bet_sizes_pot: Vec<f64>,
    /// Max raises per river branch inside 2-street turn solves.
    pub turn_river_max_raises: usize,
}
impl Default for PostflopDepthLimitedConfig {
    fn default() -> Self {
        Self {
            flop_bet_sizes_pot: vec![0.33, 0.75],
            turn_bet_sizes_pot: vec![0.5, 1.0],
            raise_sizes_pot: vec![1.0],
            max_raises: 2,
            flop_iterations: 200,
            turn_iterations: 160,
            target_exploitability_pct: 0.35,
            flop_runouts: 240,
            max_combos_per_side: 100,
            time_budget_ms: 1200,
            cache_capacity: 256,
            enable_two_street_turn: true,
            turn_river_runouts: 12,
            turn_two_street_max_combos: 50,
            turn_river_bet_sizes_pot: vec![0.66],
            turn_river_max_raises: 1,
        }
    }
}
#[derive(Debug)]
pub struct DepthLimitedPostflopSolver {
    pub config: PostflopDepthLimitedConfig,
    cache: Mutex<VecDeque<(String, RiverSolveResult)>>,
    pub cache_hits: Mutex<usize>,
    pub cache_misses: Mutex<usize>,
}
impl Default for DepthLimitedPostflopSolver {
    fn default() -> Self {
        Self::new(PostflopDepthLimitedConfig::default())
    }
}
fn solver_config(
    config: &PostflopDepthLimitedConfig,
    turn: bool,
    budget: Option<u64>,
) -> RiverSolverConfig {
    RiverSolverConfig {
        bet_sizes_pot: if turn {
            config.turn_bet_sizes_pot.clone()
        } else {
            config.flop_bet_sizes_pot.clone()
        },
        raise_sizes_pot: config.raise_sizes_pot.clone(),
        max_raises: config.max_raises,
        iterations: if turn {
            config.turn_iterations
        } else {
            config.flop_iterations
        },
        target_exploitability_pct: config.target_exploitability_pct,
        check_every: 40,
        time_budget_ms: budget.unwrap_or(config.time_budget_ms),
        max_combos_per_side: config.max_combos_per_side,
        ..Default::default()
    }
}
impl DepthLimitedPostflopSolver {
    pub fn new(config: PostflopDepthLimitedConfig) -> Self {
        Self {
            config,
            cache: Mutex::new(VecDeque::new()),
            cache_hits: Mutex::new(0),
            cache_misses: Mutex::new(0),
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn solve_turn(
        &self,
        board: &[Card],
        oop: &HandRange,
        ip: &HandRange,
        pot: f64,
        stack: f64,
        acting: usize,
        c0: f64,
        c1: f64,
        checks: usize,
        raises: usize,
        must: Option<Combo>,
        rake: f64,
        cap: f64,
        rnr: f64,
        bias: Option<&std::collections::BTreeMap<String, f64>>,
        unopened: Option<&std::collections::BTreeMap<String, f64>>,
        budget: Option<u64>,
    ) -> anyhow::Result<RiverSolveResult> {
        if board.len() != 4 {
            anyhow::bail!("solve_turn expects 4 board cards, got {}", board.len())
        }
        if self.config.enable_two_street_turn {
            let max_combos = self
                .config
                .turn_two_street_max_combos
                .min(self.config.max_combos_per_side)
                .max(1);
            let cfg = TurnTwoStreetConfig {
                turn_bet_sizes_pot: self.config.turn_bet_sizes_pot.clone(),
                turn_raise_sizes_pot: self.config.raise_sizes_pot.clone(),
                turn_max_raises: self.config.max_raises,
                river_bet_sizes_pot: self.config.turn_river_bet_sizes_pot.clone(),
                river_raise_sizes_pot: self.config.raise_sizes_pot.clone(),
                river_max_raises: self.config.turn_river_max_raises,
                river_runouts: self.config.turn_river_runouts,
                max_combos_per_side: max_combos,
                iterations: self.config.turn_iterations,
                target_exploitability_pct: self.config.target_exploitability_pct,
                check_every: 40,
                time_budget_ms: budget.unwrap_or(self.config.time_budget_ms),
                ..Default::default()
            };
            return TurnTwoStreetSolver::new(cfg).solve(
                board, oop, ip, pot, stack, acting, c0, c1, checks, raises, must, rake, cap, rnr,
                bias, unopened,
            );
        }
        let dead: std::collections::HashSet<_> = board.iter().copied().collect();
        let o = prepare_range_items(
            oop,
            &dead,
            self.config.max_combos_per_side,
            if acting == 0 { must } else { None },
            Some(board),
        );
        let i = prepare_range_items(
            ip,
            &dead,
            self.config.max_combos_per_side,
            if acting == 1 { must } else { None },
            Some(board),
        );
        if o.is_empty() || i.is_empty() {
            anyhow::bail!("Both OOP and IP ranges must have at least one valid combo")
        }
        let oc: Vec<_> = o.iter().map(|x| x.0).collect();
        let ic: Vec<_> = i.iter().map(|x| x.0).collect();
        let w0: Vec<_> = o.iter().map(|x| x.1).collect();
        let w1: Vec<_> = i.iter().map(|x| x.1).collect();
        let (co, w) = native::turn_expected_matrices(board, &oc, &ic)?;
        RiverDCFRSolver::new(solver_config(&self.config, true, budget)).solve_from_matrices(
            oc, ic, w0, w1, co, w, pot, stack, acting, c0, c1, checks, raises, rake, cap, rnr,
            bias, unopened,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn solve_flop(
        &self,
        board: &[Card],
        oop: &HandRange,
        ip: &HandRange,
        pot: f64,
        stack: f64,
        acting: usize,
        c0: f64,
        c1: f64,
        checks: usize,
        raises: usize,
        must: Option<Combo>,
        rake: f64,
        cap: f64,
        rnr: f64,
        bias: Option<&std::collections::BTreeMap<String, f64>>,
        unopened: Option<&std::collections::BTreeMap<String, f64>>,
        budget: Option<u64>,
        range_tag: &str,
    ) -> anyhow::Result<(RiverSolveResult, String, bool)> {
        if board.len() != 3 {
            anyhow::bail!("solve_flop expects 3 board cards, got {}", board.len())
        }
        if !pot.is_finite() || pot <= 0.0 {
            anyhow::bail!("pot_before_flop must be positive")
        }
        let iso = canonicalize_flop(board)?;
        let spr = stack / pot;
        let c0n = c0 / pot;
        let c1n = c1 / pot;
        let key = format!(
            "{}|{}|{:.1}|{}|{:.2}|{:.2}|{}|{}|{:.3}|{:.2}",
            iso.key(),
            range_tag,
            spr,
            acting,
            c0n,
            c1n,
            checks,
            raises,
            rake,
            if cap > 0.0 { cap / pot } else { 0.0 }
        );
        let co = transform_range(oop, &iso);
        let ci = transform_range(ip, &iso);
        let cm = must.map(|c| iso.map_combo(c));
        let cache_ok = rnr <= 1e-9;
        if cache_ok {
            let mut cache = self.cache.lock();
            if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
                let (_, res) = cache.remove(pos).unwrap();
                let target = if acting == 0 {
                    &res.oop_combos
                } else {
                    &res.ip_combos
                };
                if cm.is_none_or(|c| target.contains(&c)) {
                    *self.cache_hits.lock() += 1;
                    cache.push_back((key.clone(), res.clone()));
                    drop(cache);
                    return Ok((unmap_scale(&res, &iso, pot, stack), iso.key(), true));
                }
                cache.push_back((key.clone(), res));
            }
        }
        *self.cache_misses.lock() += 1;
        let dead: std::collections::HashSet<_> = iso.canonical_cards.into_iter().collect();
        let o = prepare_range_items(
            &co,
            &dead,
            self.config.max_combos_per_side,
            if acting == 0 { cm } else { None },
            Some(&iso.canonical_cards),
        );
        let i = prepare_range_items(
            &ci,
            &dead,
            self.config.max_combos_per_side,
            if acting == 1 { cm } else { None },
            Some(&iso.canonical_cards),
        );
        if o.is_empty() || i.is_empty() {
            anyhow::bail!("Both OOP and IP ranges must have at least one valid combo")
        }
        let oc: Vec<_> = o.iter().map(|x| x.0).collect();
        let ic: Vec<_> = i.iter().map(|x| x.0).collect();
        let w0: Vec<_> = o.iter().map(|x| x.1).collect();
        let w1: Vec<_> = i.iter().map(|x| x.1).collect();
        let (co_m, w) = native::flop_expected_matrices(
            &iso.canonical_cards,
            &oc,
            &ic,
            self.config.flop_runouts,
            2026,
        )?;
        let res = RiverDCFRSolver::new(solver_config(&self.config, false, budget))
            .solve_from_matrices(
                oc,
                ic,
                w0,
                w1,
                co_m,
                w,
                1.0,
                spr,
                acting,
                c0n,
                c1n,
                checks,
                raises,
                rake,
                if cap > 0.0 { cap / pot } else { 0.0 },
                rnr,
                bias,
                unopened,
            )?;
        let should_cache = cache_ok
            && cm.is_none_or(|c| {
                if acting == 0 {
                    co.weights.contains_key(&c)
                } else {
                    ci.weights.contains_key(&c)
                }
            });
        if should_cache {
            let mut cache = self.cache.lock();
            cache.push_back((key, res.clone()));
            while cache.len() > self.config.cache_capacity {
                cache.pop_front();
            }
        }
        Ok((unmap_scale(&res, &iso, pot, stack), iso.key(), false))
    }
}
fn transform_range(hr: &HandRange, iso: &CanonicalFlop) -> HandRange {
    HandRange::new(hr.weights.iter().map(|(c, w)| (iso.map_combo(*c), *w)))
}
fn unmap_scale(
    r: &RiverSolveResult,
    iso: &CanonicalFlop,
    scale: f64,
    stack: f64,
) -> RiverSolveResult {
    let mut x = r.clone();
    for a in &mut x.root_actions {
        // The cache key buckets SPR to 0.1, so a cached tree may have been built for a slightly
        // deeper stack: never report a target commitment above the real effective stack.
        a.1 = (a.1 * scale).min(stack)
    }
    for row in &mut x.root_action_evs {
        for v in row {
            *v *= scale
        }
    }
    x.oop_combos = x.oop_combos.iter().map(|c| iso.unmap_combo(*c)).collect();
    x.ip_combos = x.ip_combos.iter().map(|c| iso.unmap_combo(*c)).collect();
    x.oop_ev *= scale;
    x.ip_ev *= scale;
    x.exploitability_chips *= scale;
    x.rake_cap *= scale;
    x
}
#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::cards::card_from_str;
    #[test]
    fn flop_cache_and_turn() {
        let def = PostflopDepthLimitedConfig::default();
        assert_eq!(def.flop_iterations, 200);
        assert_eq!(def.flop_runouts, 240);
        assert!(def.enable_two_street_turn);
        assert_eq!(def.turn_river_runouts, 12);
        assert_eq!(def.turn_two_street_max_combos, 50);

        let cfg = PostflopDepthLimitedConfig {
            flop_iterations: 20,
            turn_iterations: 20,
            flop_runouts: 20,
            max_combos_per_side: 12,
            time_budget_ms: 2000,
            cache_capacity: 2,
            ..Default::default()
        };
        let solver = DepthLimitedPostflopSolver::new(cfg);
        let b1 = ["As", "Ks", "2d"].map(|c| card_from_str(c).unwrap());
        let b2 = ["Ah", "Kh", "2c"].map(|c| card_from_str(c).unwrap());
        let o1 = HandRange::from_notation("AA,KK,QQ", b1).unwrap();
        let i1 = HandRange::from_notation("JJ,TT,AJs", b1).unwrap();
        let o2 = HandRange::from_notation("AA,KK,QQ", b2).unwrap();
        let i2 = HandRange::from_notation("JJ,TT,AJs", b2).unwrap();
        let (_, k1, h1) = solver
            .solve_flop(
                &b1,
                &o1,
                &i1,
                10.0,
                30.0,
                0,
                0.0,
                0.0,
                0,
                0,
                None,
                0.0,
                0.0,
                0.0,
                None,
                None,
                None,
                "cache-test",
            )
            .unwrap();
        let (r2, k2, h2) = solver
            .solve_flop(
                &b2,
                &o2,
                &i2,
                10.0,
                30.0,
                0,
                0.0,
                0.0,
                0,
                0,
                None,
                0.0,
                0.0,
                0.0,
                None,
                None,
                None,
                "cache-test",
            )
            .unwrap();
        assert_eq!(k1, k2);
        assert!(!h1 && h2);
        assert!(r2.exploitability_pct_pot.is_finite());
        let bt = ["As", "Ks", "2d", "7c"].map(|c| card_from_str(c).unwrap());
        let o = HandRange::from_notation("AA,KK", bt).unwrap();
        let i = HandRange::from_notation("JJ,TT", bt).unwrap();
        let turn = solver
            .solve_turn(
                &bt, &o, &i, 15.0, 40.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None, None,
            )
            .unwrap();
        let grid = crate::grid::build_strategy_grid_13x13(&turn);
        assert_eq!(grid.len(), 13);
        assert_eq!(grid[0].len(), 13);
        assert_eq!(grid[0][0]["in_range"], true);
    }
}
