//! Depth-limited flop and turn solves, including bounded suit-isomorphic flop and turn caches.
use crate::{
    isomorphism::{canonicalize_flop, canonicalize_turn, CanonicalFlop, CanonicalTurn},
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TurnCacheKey {
    board: [Card; 4],
    oop_hash: u64,
    ip_hash: u64,
    oop_len: usize,
    ip_len: usize,
    spr_q: i64,
    c0_q: i64,
    c1_q: i64,
    cap_q: i64,
    rake_q: i64,
    acting: u8,
    checks: u8,
    raises: u8,
    two_street: bool,
}

fn hash_canonical_range(hr: &HandRange, board: &[Card; 4]) -> (u64, usize) {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut count = 0usize;
    for (&c, &w) in &hr.weights {
        if !w.is_finite() || w <= 0.0 || board.contains(&c.0) || board.contains(&c.1) {
            continue;
        }
        count += 1;
        let pair = ((c.0 as u64) << 8) | (c.1 as u64);
        h ^= pair;
        h = h.wrapping_mul(0x100000001b3);
        // Normalize -0.0 to +0.0 before hashing bits.
        let bits = if w == 0.0 { 0u64 } else { w.to_bits() };
        h ^= bits;
        h = h.wrapping_mul(0x100000001b3);
    }
    (h, count)
}

#[derive(Debug)]
pub struct DepthLimitedPostflopSolver {
    pub config: PostflopDepthLimitedConfig,
    cache: Mutex<VecDeque<(String, RiverSolveResult)>>,
    pub cache_hits: Mutex<usize>,
    pub cache_misses: Mutex<usize>,
    turn_cache: Mutex<VecDeque<(TurnCacheKey, RiverSolveResult)>>,
    pub turn_cache_hits: Mutex<usize>,
    pub turn_cache_misses: Mutex<usize>,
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
            turn_cache: Mutex::new(VecDeque::new()),
            turn_cache_hits: Mutex::new(0),
            turn_cache_misses: Mutex::new(0),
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
        if !pot.is_finite() || pot <= 0.0 {
            anyhow::bail!("pot_before_turn must be positive")
        }
        if !stack.is_finite() || !c0.is_finite() || !c1.is_finite() {
            anyhow::bail!("stack and street contributions must be finite numbers")
        }
        let pure_gto = !rnr.is_finite() || rnr <= 1e-9;
        if pure_gto {
            let iso = canonicalize_turn(board)?;
            let co = transform_range_turn(oop, &iso);
            let ci = transform_range_turn(ip, &iso);
            let cm = must.map(|c| iso.map_combo(c));
            let spr = stack / pot;
            let c0n = c0 / pot;
            let c1n = c1 / pot;
            let capn = if cap.is_finite() && cap > 0.0 {
                cap / pot
            } else {
                0.0
            };
            let rake_norm = if rake.is_finite() && rake > 0.0 {
                rake
            } else {
                0.0
            };
            let (oop_hash, oop_len) = hash_canonical_range(&co, &iso.canonical_cards);
            let (ip_hash, ip_len) = hash_canonical_range(&ci, &iso.canonical_cards);
            let q6 = |x: f64| (x * 1_000_000.0).round() as i64;
            let key = TurnCacheKey {
                board: iso.canonical_cards,
                oop_hash,
                ip_hash,
                oop_len,
                ip_len,
                spr_q: q6(spr),
                c0_q: q6(c0n),
                c1_q: q6(c1n),
                cap_q: q6(capn),
                rake_q: q6(rake_norm),
                acting: acting as u8,
                checks: checks.min(u8::MAX as usize) as u8,
                raises: raises.min(u8::MAX as usize) as u8,
                two_street: self.config.enable_two_street_turn,
            };
            if self.config.cache_capacity > 0 {
                let mut cache = self.turn_cache.lock();
                if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
                    let (_, res) = cache.remove(pos).unwrap();
                    let target = if acting == 0 {
                        &res.oop_combos
                    } else {
                        &res.ip_combos
                    };
                    if cm.is_none_or(|c| target.contains(&c)) {
                        *self.turn_cache_hits.lock() += 1;
                        cache.push_back((key, res.clone()));
                        drop(cache);
                        return Ok(unmap_scale_turn(&res, &iso, pot, stack));
                    }
                    cache.push_back((key, res));
                }
            }
            *self.turn_cache_misses.lock() += 1;
            let res = self.solve_turn_uncached(
                &iso.canonical_cards,
                &co,
                &ci,
                1.0,
                spr,
                acting,
                c0n,
                c1n,
                checks,
                raises,
                cm,
                rake,
                capn,
                0.0,
                None,
                None,
                budget,
            )?;
            let should_cache = self.config.cache_capacity > 0
                && cm.is_none_or(|c| {
                    if acting == 0 {
                        co.weights.contains_key(&c)
                    } else {
                        ci.weights.contains_key(&c)
                    }
                });
            if should_cache {
                let mut cache = self.turn_cache.lock();
                cache.push_back((key, res.clone()));
                while cache.len() > self.config.cache_capacity {
                    cache.pop_front();
                }
            }
            return Ok(unmap_scale_turn(&res, &iso, pot, stack));
        }
        // RNR active (`rnr > 1e-9`): strictly bypass the canonical turn cache.
        self.solve_turn_uncached(
            board, oop, ip, pot, stack, acting, c0, c1, checks, raises, must, rake, cap, rnr, bias,
            unopened, budget,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_turn_uncached(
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
fn transform_range_turn(hr: &HandRange, iso: &CanonicalTurn) -> HandRange {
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
fn unmap_scale_turn(
    r: &RiverSolveResult,
    iso: &CanonicalTurn,
    scale: f64,
    stack: f64,
) -> RiverSolveResult {
    let mut x = r.clone();
    for a in &mut x.root_actions {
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

    #[test]
    fn turn_canonical_cache_exactness_and_rnr_bypass() {
        let cfg_cached = PostflopDepthLimitedConfig {
            turn_iterations: 40,
            target_exploitability_pct: 0.0,
            max_combos_per_side: 20,
            turn_two_street_max_combos: 20,
            time_budget_ms: 10_000,
            cache_capacity: 16,
            ..Default::default()
        };
        let cfg_uncached = PostflopDepthLimitedConfig {
            cache_capacity: 0,
            ..cfg_cached.clone()
        };
        let cached = DepthLimitedPostflopSolver::new(cfg_cached);
        let uncached = DepthLimitedPostflopSolver::new(cfg_uncached);

        let b1 = ["As", "Ks", "2d", "7c"].map(|c| card_from_str(c).unwrap());
        let b2 = ["Ah", "Kh", "2c", "7d"].map(|c| card_from_str(c).unwrap());
        let o1 = HandRange::from_notation("AA,KK,QQ,AQs,JTs", b1).unwrap();
        let i1 = HandRange::from_notation("JJ,TT,99,AJs,KQs", b1).unwrap();
        let o2 = HandRange::from_notation("AA,KK,QQ,AQs,JTs", b2).unwrap();
        let i2 = HandRange::from_notation("JJ,TT,99,AJs,KQs", b2).unwrap();

        let _r1 = cached
            .solve_turn(
                &b1, &o1, &i1, 10.0, 30.0, 0, 0.0, 0.0, 0, 0, None, 0.05, 2.0, 0.0, None, None,
                None,
            )
            .unwrap();
        assert_eq!(*cached.turn_cache_misses.lock(), 1);
        assert_eq!(*cached.turn_cache_hits.lock(), 0);

        // Suit-isomorphic board at 2x scaled pot/stack/cap -> exact cache hit!
        let r2_hit = cached
            .solve_turn(
                &b2, &o2, &i2, 20.0, 60.0, 0, 0.0, 0.0, 0, 0, None, 0.05, 4.0, 0.0, None, None,
                None,
            )
            .unwrap();
        assert_eq!(*cached.turn_cache_hits.lock(), 1);

        // Compare unmapped combo strategies against fresh uncached solve on b2 -> < 1e-12!
        let r2_fresh = uncached
            .solve_turn(
                &b2, &o2, &i2, 20.0, 60.0, 0, 0.0, 0.0, 0, 0, None, 0.05, 4.0, 0.0, None, None,
                None,
            )
            .unwrap();
        assert_eq!(r2_hit.root_actions.len(), r2_fresh.root_actions.len());
        for (a, b) in r2_hit.root_actions.iter().zip(&r2_fresh.root_actions) {
            assert_eq!(a.0, b.0);
            assert!((a.1 - b.1).abs() < 1e-12);
        }
        assert!((r2_hit.oop_ev - r2_fresh.oop_ev).abs() < 1e-12);
        assert!((r2_hit.ip_ev - r2_fresh.ip_ev).abs() < 1e-12);
        for &c in &r2_fresh.oop_combos {
            let (s_hit, e_hit) = r2_hit.combo_decision(c).unwrap();
            let (s_fresh, e_fresh) = r2_fresh.combo_decision(c).unwrap();
            for ((k1, v1), (k2, v2)) in s_hit.iter().zip(&s_fresh) {
                assert_eq!(k1, k2);
                assert!((v1 - v2).abs() < 1e-12, "strat diff {v1} vs {v2}");
            }
            for ((k1, v1), (k2, v2)) in e_hit.iter().zip(&e_fresh) {
                assert_eq!(k1, k2);
                assert!((v1 - v2).abs() < 1e-12, "ev diff {v1} vs {v2}");
            }
        }

        // RNR > 0 must strictly bypass the cache (no hit, no miss pollution, RNR modeled > 0).
        let mut bias = std::collections::BTreeMap::new();
        bias.insert("fold".into(), 0.80);
        bias.insert("call".into(), 0.15);
        bias.insert("raise".into(), 0.05);
        let hits_before = *cached.turn_cache_hits.lock();
        let misses_before = *cached.turn_cache_misses.lock();
        let r_rnr = cached
            .solve_turn(
                &b2,
                &o2,
                &i2,
                20.0,
                60.0,
                0,
                0.0,
                0.0,
                0,
                0,
                None,
                0.05,
                4.0,
                0.5,
                Some(&bias),
                None,
                None,
            )
            .unwrap();
        assert_eq!(*cached.turn_cache_hits.lock(), hits_before);
        assert_eq!(*cached.turn_cache_misses.lock(), misses_before);
        assert!(r_rnr.rnr_p > 0.0 && r_rnr.rnr_nodes_modeled > 0);
    }
}
