//! True 2-street Turn -> River DCFR+ subgame solver.
//!
//! Models the full coupled Turn + River extensive-form game:
//! - Turn decision tree (`fold`, `call`, `check`, `bet`, `raise`, `all_in`).
//! - Turn fold terminals with exact rake/cap.
//! - Turn all-in call terminals (`stack - c_turn <= 1e-6`) evaluated directly via exact 44-card
//!   turn expected equity (no river betting subtree needed).
//! - Non-all-in turn continuations (check-check or bet-call with remaining stack > 1e-6) branch
//!   through a blocker-aware Chance Node over `K` river cards (all 48 remaining deck cards for
//!   exact mode—44 valid rivers per compatible hand pair—or `K < 44` deterministically stratified
//!   representative rivers), playing a coupled River street starting with OOP acting first (`p = 0`)
//!   and reusing `subgame_cfr`'s zero-allocation DCFR+ kernels and `O(n0 + n1)` `RiverSweep` /
//!   `CardBlocker` payoff engines.
//!
//! # Exact Conservation & Exploitability Mathematics
//! Nature samples `(oop_i, ip_j, r)` from the finite valid deck
//! `{(i, j, r) : compat(i, j) && r in R && r not in {oc[i], ic[j]}}` with unnormalized measure
//! `w0[i] * w1[j] / K`.
//! - Every river branch `r in R` zeroes reach and payoffs for combos containing `r` and carries
//!   branch weight `1 / K`.
//! - Every turn-only leaf (fold or all-in showdown) integrates over all unblocked `r in R` for
//!   each compatible pair `(i, j)`, carrying exact pair factor
//!   `eff_compat[i, j] = compat[i, j] * (K - b_oop[i] - b_ip[j]) / K`
//!   (where `b_oop[i], b_ip[j] in {0, 1, 2}` count how many of a combo's hole cards belong to `R`).
//! - When `R` is the full 48-card remaining deck (`K == 48`), `K - b_oop[i] - b_ip[j] == 44`
//!   identically for every compatible pair `(i, j)`, recovering the 100% exact Hold'em Turn->River
//!   game (`p_r = 1/44` per unblocked river).
//! - For every `K` (`5 <= K <= 48`), the resulting game is an exact finite extensive-form game
//!   with perfect recall, guaranteeing exact chip conservation `oop_ev + ip_ev == pot - E[rake]`
//!   and exact non-negative Nash exploitability.

use crate::{
    native::Matrix,
    ranges::HandRange,
    subgame_cfr::{
        model_strategy, prepare_range_items, saxpy_mat_into, DepthFrame, Node, PayoffEngine,
        RiverDCFRSolver, RiverSolveResult, TermScratch,
    },
};
use poketext_core::cards::{evaluate_hand, Card, Combo};
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct TurnTwoStreetConfig {
    pub turn_bet_sizes_pot: Vec<f64>,
    pub turn_raise_sizes_pot: Vec<f64>,
    pub turn_max_raises: usize,
    pub river_bet_sizes_pot: Vec<f64>,
    pub river_raise_sizes_pot: Vec<f64>,
    pub river_max_raises: usize,
    pub include_all_in: bool,
    pub turn_all_in_spr_threshold: f64,
    pub river_all_in_spr_threshold: f64,
    /// Number of river runouts per chance node (`0` or `>= 44` = exact all 44 rivers; otherwise
    /// deterministically stratified representative cards, clamped to `>= 5`).
    pub river_runouts: usize,
    pub max_combos_per_side: usize,
    pub iterations: usize,
    pub target_exploitability_pct: f64,
    pub check_every: usize,
    pub time_budget_ms: u64,
    pub dcfr_alpha: f64,
    pub dcfr_beta: f64,
    pub dcfr_gamma: f64,
}

impl Default for TurnTwoStreetConfig {
    fn default() -> Self {
        Self {
            turn_bet_sizes_pot: vec![0.5, 1.0],
            turn_raise_sizes_pot: vec![1.0],
            turn_max_raises: 2,
            river_bet_sizes_pot: vec![0.66],
            river_raise_sizes_pot: vec![1.0],
            river_max_raises: 1,
            include_all_in: true,
            turn_all_in_spr_threshold: 2.0,
            river_all_in_spr_threshold: 1.5,
            river_runouts: 12,
            max_combos_per_side: 50,
            iterations: 160,
            target_exploitability_pct: 0.35,
            check_every: 40,
            time_budget_ms: 1200,
            dcfr_alpha: 1.5,
            dcfr_beta: -100.0,
            dcfr_gamma: 2.0,
        }
    }
}

/// Deterministically select `runouts` representative river cards from the 48 cards not on
/// `board4` (or all 48 remaining cards when `runouts == 0 || runouts >= 44`, giving every
/// compatible `(oop, ip)` pair all 44 valid river cards).
///
/// Buckets cover flush-completing cards, board-pairing cards, straight-completing cards, high
/// bricks, and low bricks proportionally via Hamilton largest-remainder allocation.
pub fn select_stratified_rivers(board4: &[Card], runouts: usize) -> Vec<Card> {
    let board_mask = board4.iter().fold(0u64, |m, &c| m | (1u64 << c));
    let rem: Vec<Card> = (0..52u8)
        .filter(|&c| board_mask & (1u64 << c) == 0)
        .collect();
    if runouts == 0 || runouts >= 44 || runouts >= rem.len() {
        return rem;
    }
    let k = runouts.clamp(5, rem.len());

    let mut suit_counts = [0u8; 4];
    let mut board_rank_mask = 0u16;
    for &c in board4 {
        suit_counts[(c & 3) as usize] += 1;
        board_rank_mask |= 1u16 << (c >> 2);
    }

    // 10 five-rank straight windows (A-2-3-4-5 through T-J-Q-K-A).
    const STRAIGHT_WINDOWS: [u16; 10] = [
        (1 << 12) | 1 | (1 << 1) | (1 << 2) | (1 << 3),
        0b11111,
        0b11111 << 1,
        0b11111 << 2,
        0b11111 << 3,
        0b11111 << 4,
        0b11111 << 5,
        0b11111 << 6,
        0b11111 << 7,
        0b11111 << 8,
    ];
    let mut straight_rank_mask = 0u16;
    for &win in &STRAIGHT_WINDOWS {
        if (board_rank_mask & win).count_ones() >= 2 {
            straight_rank_mask |= win & !board_rank_mask;
        }
    }

    let mut buckets: [Vec<Card>; 5] = Default::default();
    for &c in &rem {
        let rank = c >> 2;
        let suit = (c & 3) as usize;
        if suit_counts[suit] >= 2 {
            buckets[0].push(c); // flush-completing
        } else if (board_rank_mask & (1u16 << rank)) != 0 {
            buckets[1].push(c); // board-pairing
        } else if (straight_rank_mask & (1u16 << rank)) != 0 {
            buckets[2].push(c); // straight-completing
        } else if rank >= 9 {
            buckets[3].push(c); // high bricks (J/Q/K/A)
        } else {
            buckets[4].push(c); // low/medium bricks
        }
    }

    // Proportional Hamilton (largest-remainder) allocation across non-empty buckets.
    let total = rem.len() as f64;
    let mut alloc = [0usize; 5];
    let mut rems = [(0.0f64, 0usize); 5];
    let mut assigned = 0usize;
    for (b, cards) in buckets.iter().enumerate() {
        let exact = (k as f64) * (cards.len() as f64) / total;
        let floor = exact.floor() as usize;
        alloc[b] = floor;
        rems[b] = (exact - floor as f64, b);
        assigned += floor;
    }
    // Guarantee every non-empty bucket receives at least 1 card when budget permits.
    for (b, cards) in buckets.iter().enumerate() {
        if !cards.is_empty() && alloc[b] == 0 && assigned < k {
            alloc[b] = 1;
            rems[b].0 = -1.0;
            assigned += 1;
        }
    }
    rems.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut idx = 0;
    while assigned < k && idx < 5 {
        let b = rems[idx].1;
        if alloc[b] < buckets[b].len() {
            alloc[b] += 1;
            assigned += 1;
        }
        idx += 1;
    }
    // Fill any remaining slot if rounding left a shortfall.
    if assigned < k {
        for (b, cards) in buckets.iter().enumerate() {
            while assigned < k && alloc[b] < cards.len() {
                alloc[b] += 1;
                assigned += 1;
            }
        }
    }

    let mut chosen = Vec::with_capacity(k);
    for (b, cards) in buckets.iter().enumerate() {
        let q = alloc[b];
        if q == 0 {
            continue;
        }
        let m = cards.len();
        for i in 0..q {
            let pos = (((i as f64 + 0.5) * m as f64 / q as f64) as usize).min(m - 1);
            chosen.push(cards[pos]);
        }
    }
    chosen.sort_unstable();
    chosen.dedup();
    chosen
}

#[inline]
fn rake_amount(pot_total: f64, rake: f64, cap: f64) -> f64 {
    if rake > 0.0 {
        let r = pot_total * rake;
        if cap > 0.0 {
            r.min(cap)
        } else {
            r
        }
    } else {
        0.0
    }
}

#[derive(Clone)]
struct FlatRiverNode {
    /// 0 = decision, 1 = fold, 2 = showdown
    kind: u8,
    /// acting player (decision) or folder (fold)
    player: u8,
    /// number of children/actions (decision)
    num_actions: u8,
    /// true iff `kind == 0 && num_actions == 2`, child 0 is Fold, and child 1 is Showdown
    is_fold_call_leaf: bool,
    hands: u16,
    first_child: u16,
    /// index into `RiverTemplate::models`, or `u16::MAX` if no RNR model
    model_idx: u16,
    /// offset into a branch's flat `regret` / `strategy_sum` slab
    slab_off: u32,
    /// Precomputed terminal constants:
    /// - Fold (`kind == 1`): `k0` = multiplier when `target == 0`, `k1` = multiplier when `target == 1`
    /// - Showdown (`kind == 2`): `k0 = half = 0.5 * (pot - r)`, `k1 = half_plus_c = half + c`
    k0: f64,
    k1: f64,
}

#[derive(Clone)]
struct RiverTemplate {
    nodes: Vec<FlatRiverNode>,
    children: Vec<u16>,
    models: Vec<Vec<f64>>,
    root_actions: Vec<(String, f64)>,
    slab_len: usize,
    max_depth: usize,
    max_actions: usize,
}

impl RiverTemplate {
    #[allow(clippy::too_many_arguments)]
    fn build(
        cfg: &TurnTwoStreetConfig,
        c_turn: f64,
        pot: f64,
        stack: f64,
        n0: usize,
        n1: usize,
        rake: f64,
        cap: f64,
        vp: usize,
        bias: Option<&BTreeMap<String, f64>>,
        unopened: Option<&BTreeMap<String, f64>>,
        modeled_per_river: &mut usize,
    ) -> Self {
        let mut tmpl = Self {
            nodes: Vec::with_capacity(16),
            children: Vec::with_capacity(24),
            models: Vec::new(),
            root_actions: Vec::new(),
            slab_len: 0,
            max_depth: 0,
            max_actions: 0,
        };
        let (d, a) = tmpl.push_decision(
            cfg,
            0,
            c_turn,
            c_turn,
            pot,
            stack,
            0,
            0,
            n0,
            n1,
            rake,
            cap,
            vp,
            bias,
            unopened,
            modeled_per_river,
            true,
        );
        tmpl.max_depth = d;
        tmpl.max_actions = a;
        tmpl
    }

    #[allow(clippy::too_many_arguments)]
    fn push_fold(&mut self, folder: usize, c0: f64, c1: f64, pot: f64, rake: f64, cap: f64) -> u16 {
        let called = pot + 2.0 * c0.min(c1);
        let r = rake_amount(called, rake, cap);
        let k0 = if folder == 0 { -c0 } else { pot + c1 - r };
        let k1 = if folder == 1 { -c1 } else { pot + c0 - r };
        let idx = self.nodes.len() as u16;
        self.nodes.push(FlatRiverNode {
            kind: 1,
            player: folder as u8,
            num_actions: 0,
            is_fold_call_leaf: false,
            hands: 0,
            first_child: 0,
            model_idx: u16::MAX,
            slab_off: 0,
            k0,
            k1,
        });
        idx
    }

    fn push_showdown(&mut self, c0: f64, c1: f64, pot: f64, rake: f64, cap: f64) -> u16 {
        let c = c0.min(c1);
        let total = pot + 2.0 * c;
        let r = rake_amount(total, rake, cap);
        let half = 0.5 * (pot - r);
        let idx = self.nodes.len() as u16;
        self.nodes.push(FlatRiverNode {
            kind: 2,
            player: 0,
            num_actions: 0,
            is_fold_call_leaf: false,
            hands: 0,
            first_child: 0,
            model_idx: u16::MAX,
            slab_off: 0,
            k0: half,
            k1: half + c,
        });
        idx
    }

    #[allow(clippy::too_many_arguments)]
    fn push_decision(
        &mut self,
        cfg: &TurnTwoStreetConfig,
        p: usize,
        c0: f64,
        c1: f64,
        pot: f64,
        stack: f64,
        checks: usize,
        raises: usize,
        n0: usize,
        n1: usize,
        rake: f64,
        cap: f64,
        vp: usize,
        bias: Option<&BTreeMap<String, f64>>,
        unopened: Option<&BTreeMap<String, f64>>,
        modeled: &mut usize,
        is_root: bool,
    ) -> (usize, usize) {
        let node_idx = self.nodes.len();
        let hands = if p == 0 { n0 } else { n1 };
        self.nodes.push(FlatRiverNode {
            kind: 0,
            player: p as u8,
            num_actions: 0,
            is_fold_call_leaf: false,
            hands: hands as u16,
            first_child: 0,
            model_idx: u16::MAX,
            slab_off: 0,
            k0: 0.0,
            k1: 0.0,
        });

        let opp = 1 - p;
        let my = if p == 0 { c0 } else { c1 };
        let other = if p == 0 { c1 } else { c0 };
        let to_call = (other - my).max(0.0);
        let rem = (stack - my).max(0.0);
        let current = pot + c0 + c1;
        let need_actions = is_root || (p == vp && (bias.is_some() || unopened.is_some()));
        let mut actions: Vec<(String, f64)> = if need_actions {
            Vec::with_capacity(4)
        } else {
            Vec::new()
        };
        let mut child_ids: Vec<u16> = Vec::with_capacity(4);
        let mut max_child_d = 0usize;
        let mut max_child_a = 0usize;

        if to_call > 1e-9 {
            if need_actions {
                actions.push(("fold".into(), my));
            }
            child_ids.push(self.push_fold(p, c0, c1, pot, rake, cap));
            let target = stack.min(other);
            let (x, y) = if p == 0 { (target, c1) } else { (c0, target) };
            if need_actions {
                actions.push(("call".into(), target));
            }
            child_ids.push(self.push_showdown(x, y, pot, rake, cap));
            if rem > to_call + 1e-6 && raises < cfg.river_max_raises {
                let mut seen = Vec::<i64>::new();
                let min = stack.min(other + to_call);
                let will = cfg.include_all_in && stack > other + 1e-6;
                for f in &cfg.river_raise_sizes_pot {
                    let mut t = (other + f * (current + to_call)).min(stack);
                    if t < min {
                        t = min;
                    }
                    if t <= other + 1e-6 || (will && t >= stack * 0.92) {
                        continue;
                    }
                    let k = (t * 100.0).round() as i64;
                    if seen.contains(&k) {
                        continue;
                    }
                    seen.push(k);
                    let (x, y) = if p == 0 { (t, c1) } else { (c0, t) };
                    if need_actions {
                        actions.push((format!("raise_{}p", (f * 100.0).round() as i64), t));
                    }
                    let cid = self.nodes.len() as u16;
                    let (cd, ca) = self.push_decision(
                        cfg,
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        raises + 1,
                        n0,
                        n1,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                        false,
                    );
                    child_ids.push(cid);
                    max_child_d = max_child_d.max(cd);
                    max_child_a = max_child_a.max(ca);
                }
                if will {
                    let (x, y) = if p == 0 { (stack, c1) } else { (c0, stack) };
                    if need_actions {
                        actions.push(("all_in".into(), stack));
                    }
                    let cid = self.nodes.len() as u16;
                    let (cd, ca) = self.push_decision(
                        cfg,
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        cfg.river_max_raises,
                        n0,
                        n1,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                        false,
                    );
                    child_ids.push(cid);
                    max_child_d = max_child_d.max(cd);
                    max_child_a = max_child_a.max(ca);
                }
            }
        } else {
            if need_actions {
                actions.push(("check".into(), my));
            }
            if checks >= 1 {
                child_ids.push(self.push_showdown(c0, c1, pot, rake, cap));
            } else {
                let cid = self.nodes.len() as u16;
                let (cd, ca) = self.push_decision(
                    cfg,
                    opp,
                    c0,
                    c1,
                    pot,
                    stack,
                    checks + 1,
                    raises,
                    n0,
                    n1,
                    rake,
                    cap,
                    vp,
                    bias,
                    unopened,
                    modeled,
                    false,
                );
                child_ids.push(cid);
                max_child_d = max_child_d.max(cd);
                max_child_a = max_child_a.max(ca);
            }
            if rem > 1e-6 && raises < cfg.river_max_raises {
                let spr = if current > 0.0 { rem / current } else { 99.0 };
                let will = cfg.include_all_in && spr <= cfg.river_all_in_spr_threshold;
                let mut seen = Vec::<i64>::new();
                for f in &cfg.river_bet_sizes_pot {
                    let t = (my + f * current).min(stack);
                    if t <= my + 1e-6 || (will && t >= stack * 0.92) {
                        continue;
                    }
                    let k = (t * 100.0).round() as i64;
                    if seen.contains(&k) {
                        continue;
                    }
                    seen.push(k);
                    let (x, y) = if p == 0 { (t, c1) } else { (c0, t) };
                    if need_actions {
                        actions.push((format!("bet_{}p", (f * 100.0).round() as i64), t));
                    }
                    let cid = self.nodes.len() as u16;
                    let (cd, ca) = self.push_decision(
                        cfg,
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        raises + 1,
                        n0,
                        n1,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                        false,
                    );
                    child_ids.push(cid);
                    max_child_d = max_child_d.max(cd);
                    max_child_a = max_child_a.max(ca);
                }
                if cfg.include_all_in && (will || seen.is_empty()) {
                    let (x, y) = if p == 0 { (stack, c1) } else { (c0, stack) };
                    if need_actions {
                        actions.push(("all_in".into(), stack));
                    }
                    let cid = self.nodes.len() as u16;
                    let (cd, ca) = self.push_decision(
                        cfg,
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        cfg.river_max_raises,
                        n0,
                        n1,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                        false,
                    );
                    child_ids.push(cid);
                    max_child_d = max_child_d.max(cd);
                    max_child_a = max_child_a.max(ca);
                }
            }
        }

        let a = child_ids.len();
        let first_child = self.children.len() as u16;
        self.children.extend_from_slice(&child_ids);
        let is_fold_call_leaf = a == 2
            && self.nodes[child_ids[0] as usize].kind == 1
            && self.nodes[child_ids[1] as usize].kind == 2;
        let slab_off = self.slab_len as u32;
        self.slab_len += hands * a;
        let mut model_idx = u16::MAX;
        if p == vp && (bias.is_some() || unopened.is_some()) {
            if let Some(m) = model_strategy(&actions, bias, unopened) {
                model_idx = self.models.len() as u16;
                self.models.push(m);
                *modeled += 1;
            }
        }
        if is_root {
            self.root_actions = actions;
        }
        let n = &mut self.nodes[node_idx];
        n.num_actions = a as u8;
        n.is_fold_call_leaf = is_fold_call_leaf;
        n.first_child = first_child;
        n.model_idx = model_idx;
        n.slab_off = slab_off;
        (max_child_d + 1, max_child_a.max(a))
    }
}

#[derive(Clone)]
enum TurnNode {
    Decision {
        node: Node,
        children: Vec<TurnNode>,
    },
    Fold {
        folder: usize,
        c0: f64,
        c1: f64,
    },
    AllInShowdown {
        c_turn: f64,
    },
    RiverChance {
        template: RiverTemplate,
        k_rivers: usize,
        /// Contiguous `[k * template.slab_len .. (k + 1) * template.slab_len]` per river branch.
        regret: Vec<f32>,
        /// Contiguous `[k * template.slab_len .. (k + 1) * template.slab_len]` per river branch.
        strategy_sum: Vec<f32>,
    },
}

impl TurnNode {
    fn stats(&self) -> (usize, usize, bool) {
        match self {
            TurnNode::Decision { node, children } => {
                let mut max_d = 0usize;
                let mut max_a = node.actions.len();
                let mut has_all_in = false;
                for ch in children {
                    let (d, a, ai) = ch.stats();
                    max_d = max_d.max(d);
                    max_a = max_a.max(a);
                    has_all_in |= ai;
                }
                (max_d + 1, max_a, has_all_in)
            }
            TurnNode::Fold { .. } => (0, 0, false),
            TurnNode::AllInShowdown { .. } => (0, 0, true),
            TurnNode::RiverChance { template, .. } => {
                (template.max_depth, template.max_actions, false)
            }
        }
    }
}

/// Solved 2-street Turn->River game tree allowing inspection of both turn and river strategies.
#[derive(Clone)]
pub struct TurnTwoStreetSolvedTree {
    root: TurnNode,
    rivers: Vec<Card>,
    vp: usize,
    rp: f64,
}

pub type RiverRootStrategy = (Vec<(String, f64)>, Vec<Vec<f64>>);

impl TurnTwoStreetSolvedTree {
    pub fn river_cards(&self) -> &[Card] {
        &self.rivers
    }

    fn turn_node(&self, path: &[usize]) -> Option<&TurnNode> {
        let mut cur = &self.root;
        for &ix in path {
            match cur {
                TurnNode::Decision { children, .. } => cur = children.get(ix)?,
                _ => return None,
            }
        }
        Some(cur)
    }

    pub fn turn_actions(&self, path: &[usize]) -> Option<(usize, Vec<(String, f64)>)> {
        match self.turn_node(path)? {
            TurnNode::Decision { node, .. } => Some((node.player, node.actions.clone())),
            _ => None,
        }
    }

    pub fn turn_average_strategy(&self, path: &[usize]) -> Option<Vec<Vec<f64>>> {
        match self.turn_node(path)? {
            TurnNode::Decision { node, .. } => Some(node_avg_strategy(node, self.vp, self.rp)),
            _ => None,
        }
    }

    /// Returns `(actions, average_strategy_rows)` at the OOP root of the river subtree reached
    /// via `turn_path` when `river_card` is dealt.
    pub fn river_root_strategy(
        &self,
        turn_path: &[usize],
        river_card: Card,
    ) -> Option<RiverRootStrategy> {
        let branch_ix = self.rivers.iter().position(|&c| c == river_card)?;
        match self.turn_node(turn_path)? {
            TurnNode::RiverChance {
                template,
                k_rivers,
                strategy_sum,
                ..
            } => {
                if branch_ix >= *k_rivers {
                    return None;
                }
                let rnode = template.nodes.first()?;
                if rnode.kind != 0 {
                    return None;
                }
                let a = rnode.num_actions as usize;
                let h = rnode.hands as usize;
                let off = branch_ix * template.slab_len + rnode.slab_off as usize;
                let ssum = &strategy_sum[off..off + h * a];
                let model = (rnode.model_idx != u16::MAX)
                    .then(|| template.models[rnode.model_idx as usize].as_slice());
                let mut avg = vec![0.0; h * a];
                let mut sums = vec![0.0; h];
                flat_average_into(
                    ssum,
                    a,
                    h,
                    rnode.player as usize,
                    model,
                    self.rp,
                    self.vp,
                    &mut avg,
                    &mut sums,
                );
                let mut rows = vec![vec![0.0; a]; h];
                for j in 0..a {
                    let col = &avg[j * h..(j + 1) * h];
                    for (i, &v) in col.iter().enumerate() {
                        rows[i][j] = v;
                    }
                }
                Some((template.root_actions.clone(), rows))
            }
            _ => None,
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn flat_average_into(
    ssum: &[f32],
    a: usize,
    h: usize,
    player: usize,
    model: Option<&[f64]>,
    rnr_p: f64,
    vp: usize,
    out: &mut [f64],
    sums: &mut [f64],
) {
    let sums = &mut sums[..h];
    sums.fill(0.0);
    for j in 0..a {
        let ss = &ssum[j * h..(j + 1) * h];
        for (s, &v) in sums.iter_mut().zip(ss) {
            *s += f64::from(v);
        }
    }
    for s in sums.iter_mut() {
        *s = if *s > 1e-15 { 1.0 / *s } else { 0.0 };
    }
    let inv_a = 1.0 / a as f64;
    for j in 0..a {
        let ss = &ssum[j * h..(j + 1) * h];
        let dst_j = &mut out[j * h..(j + 1) * h];
        for ((dst, &v), &inv_s) in dst_j.iter_mut().zip(ss).zip(sums.iter()) {
            *dst = if inv_s > 0.0 {
                f64::from(v) * inv_s
            } else {
                inv_a
            };
        }
    }
    if rnr_p > 0.0 && player == vp {
        if let Some(m) = model {
            let one_m = 1.0 - rnr_p;
            for j in 0..a {
                let mj = rnr_p * m[j];
                let dst_j = &mut out[j * h..(j + 1) * h];
                for dst in dst_j.iter_mut() {
                    *dst = one_m * *dst + mj;
                }
            }
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn flat_current_into_f32(
    reg: &[f32],
    a: usize,
    h: usize,
    player: usize,
    model: Option<&[f64]>,
    rnr_p: f32,
    vp: usize,
    nonneg_regret: bool,
    c_out: &mut [f32],
    eff_out: &mut [f32],
    sums: &mut [f32],
) -> bool {
    if nonneg_regret && a == 2 {
        let r0 = &reg[..h];
        let r1 = &reg[h..2 * h];
        let (c0, rest_c) = c_out.split_at_mut(h);
        let c1 = &mut rest_c[..h];
        for i in 0..h {
            let v0 = r0[i];
            let v1 = r1[i];
            let s = v0 + v1;
            if s > 1e-15 {
                let inv = 1.0 / s;
                c0[i] = v0 * inv;
                c1[i] = v1 * inv;
            } else {
                c0[i] = 0.5;
                c1[i] = 0.5;
            }
        }
    } else if nonneg_regret && a == 3 {
        let r0 = &reg[..h];
        let r1 = &reg[h..2 * h];
        let r2 = &reg[2 * h..3 * h];
        let (c0, rest_c) = c_out.split_at_mut(h);
        let (c1, rest_c2) = rest_c.split_at_mut(h);
        let c2 = &mut rest_c2[..h];
        const THIRD: f32 = 1.0 / 3.0;
        for i in 0..h {
            let v0 = r0[i];
            let v1 = r1[i];
            let v2 = r2[i];
            let s = v0 + v1 + v2;
            if s > 1e-15 {
                let inv = 1.0 / s;
                c0[i] = v0 * inv;
                c1[i] = v1 * inv;
                c2[i] = v2 * inv;
            } else {
                c0[i] = THIRD;
                c1[i] = THIRD;
                c2[i] = THIRD;
            }
        }
    } else if nonneg_regret {
        let sums = &mut sums[..h];
        sums.fill(0.0);
        for j in 0..a {
            let rj = &reg[j * h..(j + 1) * h];
            for (s, &r) in sums.iter_mut().zip(rj) {
                *s += r;
            }
        }
        for s in sums.iter_mut() {
            *s = if *s > 1e-15 { 1.0 / *s } else { 0.0 };
        }
        let inv_a = 1.0 / a as f32;
        for j in 0..a {
            let rj = &reg[j * h..(j + 1) * h];
            let cj = &mut c_out[j * h..(j + 1) * h];
            for ((dst, &r), &inv_s) in cj.iter_mut().zip(rj).zip(sums.iter()) {
                *dst = if inv_s > 0.0 { r * inv_s } else { inv_a };
            }
        }
    } else {
        let sums = &mut sums[..h];
        sums.fill(0.0);
        for j in 0..a {
            let rj = &reg[j * h..(j + 1) * h];
            for (s, &r) in sums.iter_mut().zip(rj) {
                *s += r.max(0.0);
            }
        }
        for s in sums.iter_mut() {
            *s = if *s > 1e-15 { 1.0 / *s } else { 0.0 };
        }
        let inv_a = 1.0 / a as f32;
        for j in 0..a {
            let rj = &reg[j * h..(j + 1) * h];
            let cj = &mut c_out[j * h..(j + 1) * h];
            for ((dst, &r), &inv_s) in cj.iter_mut().zip(rj).zip(sums.iter()) {
                *dst = if inv_s > 0.0 {
                    r.max(0.0) * inv_s
                } else {
                    inv_a
                };
            }
        }
    }
    if rnr_p > 0.0 && player == vp {
        if let Some(m) = model {
            let one_m = 1.0 - rnr_p;
            for j in 0..a {
                let mj = rnr_p * m[j] as f32;
                let cj = &c_out[j * h..(j + 1) * h];
                let ej = &mut eff_out[j * h..(j + 1) * h];
                for (dst, &cv) in ej.iter_mut().zip(cj) {
                    *dst = one_m * cv + mj;
                }
            }
            return true;
        }
    }
    false
}

fn node_avg_strategy(n: &Node, vp: usize, rp: f64) -> Vec<Vec<f64>> {
    let a = n.actions.len().max(1);
    let h = n.hands;
    let mut avg = vec![0.0; h * a];
    let mut sums = vec![0.0; h];
    RiverDCFRSolver::average_into(n, rp, vp, &mut avg, &mut sums);
    let mut rows = vec![vec![0.0; a]; h];
    for j in 0..a {
        let col = &avg[j * h..(j + 1) * h];
        for (i, &v) in col.iter().enumerate() {
            rows[i][j] = v;
        }
    }
    rows
}

/// Compact SIMD-aligned `f32` river showdown/compat tables for `n0, n1 <= 64`.
/// Replaces random-access 52-card blocker sweeps during hot DCFR+ traversals with
/// branch-free streaming AVX2+FMA / SSE2 SAXPY over non-zero opponent reaches.
struct DenseF32RiverPayoffs {
    n0: usize,
    n1: usize,
    stride0: usize,
    stride1: usize,
    /// `n1` rows × `stride0` cols (`1.0` iff `oc[i]` and `ic[j]` share no cards).
    compat_01: Vec<f32>,
    /// `n0` rows × `stride1` cols (`1.0` iff `oc[i]` and `ic[j]` share no cards).
    compat_10: Vec<f32>,
    /// `k_rivers` flat matrices (`n1 * stride0` each): `+1/-1/0` for OOP `i` vs IP `j` on river `k`.
    win_01: Vec<f32>,
    /// `k_rivers` flat matrices (`n0 * stride1` each): `+1/-1/0` for IP `j` vs OOP `i` on river `k`.
    win_10: Vec<f32>,
    use_avx2: bool,
}

impl DenseF32RiverPayoffs {
    fn build(
        o_masks: &[u64],
        i_masks: &[u64],
        s0_all: &[[u32; 52]],
        s1_all: &[[u32; 52]],
        card_to_slot: &[u8; 52],
        rivers: &[Card],
    ) -> Self {
        let n0 = o_masks.len();
        let n1 = i_masks.len();
        let stride0 = (n0 + 7) & !7;
        let stride1 = (n1 + 7) & !7;
        let k_rivers = rivers.len();
        let mut compat_01 = vec![0.0f32; n1 * stride0];
        let mut compat_10 = vec![0.0f32; n0 * stride1];
        for i in 0..n0 {
            let om = o_masks[i];
            for j in 0..n1 {
                if om & i_masks[j] == 0 {
                    compat_01[j * stride0 + i] = 1.0;
                    compat_10[i * stride1 + j] = 1.0;
                }
            }
        }
        let mat01_len = n1 * stride0;
        let mat10_len = n0 * stride1;
        let mut win_01 = vec![0.0f32; k_rivers * mat01_len];
        let mut win_10 = vec![0.0f32; k_rivers * mat10_len];
        for (k, &r) in rivers.iter().enumerate() {
            let slot = card_to_slot[r as usize] as usize;
            let r_bit = 1u64 << r;
            let w01_k = &mut win_01[k * mat01_len..(k + 1) * mat01_len];
            let w10_k = &mut win_10[k * mat10_len..(k + 1) * mat10_len];
            for i in 0..n0 {
                let om = o_masks[i];
                if om & r_bit != 0 {
                    continue;
                }
                let si = s0_all[i][slot];
                let row10 = &mut w10_k[i * stride1..i * stride1 + n1];
                for j in 0..n1 {
                    let im = i_masks[j];
                    if (om | r_bit) & im != 0 {
                        continue;
                    }
                    let sj = s1_all[j][slot];
                    let w = (i32::from(si > sj) - i32::from(si < sj)) as f32;
                    w01_k[j * stride0 + i] = w;
                    row10[j] = -w;
                }
            }
        }
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        let use_avx2 =
            std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma");
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        let use_avx2 = false;
        Self {
            n0,
            n1,
            stride0,
            stride1,
            compat_01,
            compat_10,
            win_01,
            win_10,
            use_avx2,
        }
    }
}

struct TwoStreetPayoffs {
    rivers: Vec<Card>,
    inv_k: f64,
    is_exact_full: bool,
    turn_compat: PayoffEngine,
    oop_b: Vec<f64>,
    ip_b: Vec<f64>,
    river_payoffs: Vec<PayoffEngine>,
    dense_f32: Option<DenseF32RiverPayoffs>,
    /// Weighted exact-44-card win matrix `win_eff[i,j] = eff_compat[i,j] * win_44[i,j]` and its
    /// transpose, built only when the turn tree contains an `AllInShowdown` leaf.
    all_in_win: Option<(Matrix, Matrix)>,
    /// Per-combo root dominance flags for `acting` when facing a turn bet:
    /// bit 0 (`1`) = never behind any compatible opponent combo (exact 44 rivers),
    /// bit 1 (`2`) = drawing dead against every compatible opponent combo (exact 44 rivers).
    purify_flags: Option<Vec<u8>>,
}

impl TwoStreetPayoffs {
    #[allow(clippy::too_many_arguments)]
    fn build(
        board4: &[Card],
        oc: &[Combo],
        ic: &[Combo],
        rivers: Vec<Card>,
        acting: usize,
        need_all_in: bool,
        need_purify: bool,
    ) -> anyhow::Result<Self> {
        let n0 = oc.len();
        let n1 = ic.len();
        let k = rivers.len();
        let inv_k = 1.0 / k as f64;
        let is_exact_full = k == 48;

        let rivers_mask = rivers.iter().fold(0u64, |m, &c| m | (1u64 << c));
        let oop_b: Vec<f64> = oc
            .iter()
            .map(|c| {
                f64::from(
                    u8::from(rivers_mask & (1u64 << c.0) != 0)
                        + u8::from(rivers_mask & (1u64 << c.1) != 0),
                )
            })
            .collect();
        let ip_b: Vec<f64> = ic
            .iter()
            .map(|c| {
                f64::from(
                    u8::from(rivers_mask & (1u64 << c.0) != 0)
                        + u8::from(rivers_mask & (1u64 << c.1) != 0),
                )
            })
            .collect();

        let dummy0 = vec![1u32; n0];
        let dummy1 = vec![1u32; n1];
        let turn_compat = PayoffEngine::from_river_ranks(oc, ic, &dummy0, &dummy1)
            .ok_or_else(|| anyhow::anyhow!("Invalid combo list for 2-street turn solver"))?;

        let need_full = is_exact_full || need_all_in || need_purify;
        let eval_cards: Vec<Card> = if need_full {
            let board_mask = board4.iter().fold(0u64, |m, &c| m | (1u64 << c));
            (0..52u8)
                .filter(|&c| board_mask & (1u64 << c) == 0)
                .collect()
        } else {
            rivers.clone()
        };
        let nr = eval_cards.len();
        let mut card_to_slot = [u8::MAX; 52];
        for (slot, &r) in eval_cards.iter().enumerate() {
            card_to_slot[r as usize] = slot as u8;
        }

        // Evaluate each combo on every required river card ONCE.
        let eval_combo = |c: Combo| -> [u32; 52] {
            let mut scores = [0u32; 52];
            for (slot, &r) in eval_cards.iter().enumerate() {
                if c.0 != r && c.1 != r {
                    scores[slot] =
                        evaluate_hand(&[c.0, c.1, board4[0], board4[1], board4[2], board4[3], r]);
                }
            }
            scores
        };
        let s0_all: Vec<[u32; 52]> = oc.iter().map(|&c| eval_combo(c)).collect();
        let s1_all: Vec<[u32; 52]> = ic.iter().map(|&c| eval_combo(c)).collect();

        // Build per-river `RiverSweep` payoff engines reusing the pre-evaluated scores.
        let mut s0_r = vec![0u32; n0];
        let mut s1_r = vec![0u32; n1];
        let mut river_payoffs = Vec::with_capacity(k);
        for &r in &rivers {
            let slot = card_to_slot[r as usize] as usize;
            for i in 0..n0 {
                s0_r[i] = s0_all[i][slot];
            }
            for j in 0..n1 {
                s1_r[j] = s1_all[j][slot];
            }
            let eng = PayoffEngine::from_river_ranks_masked(oc, ic, &s0_r, &s1_r, Some(r))
                .ok_or_else(|| anyhow::anyhow!("Failed to build river sweep engine"))?;
            river_payoffs.push(eng);
        }

        // Build compact SIMD-aligned `f32` river matrices for small/medium ranges (`n0, n1 <= 64`).
        let o_masks: Vec<u64> = oc.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
        let i_masks: Vec<u64> = ic.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
        let dense_f32 = if n0 <= 64 && n1 <= 64 {
            Some(DenseF32RiverPayoffs::build(
                &o_masks,
                &i_masks,
                &s0_all,
                &s1_all,
                &card_to_slot,
                &rivers,
            ))
        } else {
            None
        };

        // Build exact 44-card expected win matrix (for turn all-ins) and/or compact dominance flags
        // (for root purification when facing a bet), without allocating dense compat/win matrices.
        let (all_in_win, purify_flags) = if need_all_in || need_purify {
            let o_cnts: Vec<u32> = oc
                .iter()
                .map(|c| {
                    let o0 = card_to_slot[c.0 as usize];
                    let o1 = card_to_slot[c.1 as usize];
                    u32::from(o0 != u8::MAX) + u32::from(o1 != u8::MAX && o1 != o0)
                })
                .collect();
            let i_cnts: Vec<u32> = ic
                .iter()
                .map(|c| {
                    let i0 = card_to_slot[c.0 as usize];
                    let i1 = card_to_slot[c.1 as usize];
                    u32::from(i0 != u8::MAX) + u32::from(i1 != u8::MAX && i1 != i0)
                })
                .collect();

            if need_all_in {
                let mut eff_win = vec![0.0; n0 * n1];
                let mut p_any = if need_purify {
                    vec![false; if acting == 0 { n0 } else { n1 }]
                } else {
                    Vec::new()
                };
                let mut p_nb = if need_purify {
                    vec![true; if acting == 0 { n0 } else { n1 }]
                } else {
                    Vec::new()
                };
                let mut p_dead = if need_purify {
                    vec![true; if acting == 0 { n0 } else { n1 }]
                } else {
                    Vec::new()
                };
                let k_f = k as f64;
                for i in 0..n0 {
                    let om = o_masks[i];
                    let a_scores = &s0_all[i][..nr];
                    let o_cnt = o_cnts[i];
                    let bi = oop_b[i];
                    for j in 0..n1 {
                        if om & i_masks[j] != 0 {
                            continue;
                        }
                        let b_scores = &s1_all[j][..nr];
                        let mut diff: i32 = 0;
                        for (&x, &y) in a_scores.iter().zip(b_scores) {
                            diff += i32::from(x > y) - i32::from(x < y);
                        }
                        let i_cnt = i_cnts[j];
                        diff += o_cnt as i32 - i_cnt as i32;
                        let cnt = (nr as u32).saturating_sub(o_cnt + i_cnt);
                        let w44 = if cnt > 0 {
                            diff as f64 / cnt as f64
                        } else {
                            0.0
                        };
                        if need_purify {
                            let (pi, s_diff) = if acting == 0 { (i, diff) } else { (j, -diff) };
                            p_any[pi] = true;
                            if cnt > 0 {
                                p_nb[pi] &= s_diff >= 0;
                                p_dead[pi] &= s_diff <= -(cnt as i32);
                            } else {
                                p_dead[pi] = false;
                            }
                        }
                        let eff_c = if is_exact_full {
                            44.0 / 48.0
                        } else {
                            (k_f - bi - ip_b[j]).max(0.0) * inv_k
                        };
                        eff_win[i * n1 + j] = eff_c * w44;
                    }
                }
                let m = Matrix {
                    rows: n0,
                    cols: n1,
                    data: eff_win,
                };
                let mt = m.transpose();
                let flags = if need_purify {
                    Some(
                        p_any
                            .iter()
                            .zip(&p_nb)
                            .zip(&p_dead)
                            .map(|((&any, &nb), &dead)| {
                                if !any {
                                    0
                                } else {
                                    u8::from(nb) | (u8::from(dead) << 1)
                                }
                            })
                            .collect(),
                    )
                } else {
                    None
                };
                (Some((m, mt)), flags)
            } else {
                // Only `need_purify` is true: compute flags with immediate early exit per combo.
                let (my_masks, th_masks, my_scores, th_scores, my_cnts, th_cnts) = if acting == 0 {
                    (&o_masks, &i_masks, &s0_all, &s1_all, &o_cnts, &i_cnts)
                } else {
                    (&i_masks, &o_masks, &s1_all, &s0_all, &i_cnts, &o_cnts)
                };
                let mut flags = vec![0u8; my_masks.len()];
                for i in 0..my_masks.len() {
                    let mm = my_masks[i];
                    let a_scores = &my_scores[i][..nr];
                    let m_cnt = my_cnts[i];
                    let mut any = false;
                    let mut nb = true;
                    let mut dead = true;
                    for j in 0..th_masks.len() {
                        if mm & th_masks[j] != 0 {
                            continue;
                        }
                        let b_scores = &th_scores[j][..nr];
                        let mut diff: i32 = 0;
                        for (&x, &y) in a_scores.iter().zip(b_scores) {
                            diff += i32::from(x > y) - i32::from(x < y);
                        }
                        let t_cnt = th_cnts[j];
                        diff += m_cnt as i32 - t_cnt as i32;
                        let cnt = (nr as u32).saturating_sub(m_cnt + t_cnt);
                        any = true;
                        if cnt > 0 {
                            nb &= diff >= 0;
                            dead &= diff <= -(cnt as i32);
                        } else {
                            dead = false;
                        }
                        if !nb && !dead {
                            break;
                        }
                    }
                    if any {
                        flags[i] = u8::from(nb) | (u8::from(dead) << 1);
                    }
                }
                (None, Some(flags))
            }
        } else {
            (None, None)
        };

        Ok(Self {
            rivers,
            inv_k,
            is_exact_full,
            turn_compat,
            oop_b,
            ip_b,
            river_payoffs,
            dense_f32,
            all_in_win,
            purify_flags,
        })
    }

    /// Computes `out[i] = sum_j eff_compat[i, j] * opp[j]` in exact `O(n0 + n1)` time.
    #[inline]
    fn eff_compat_mul_into(
        &self,
        target: usize,
        opp: &[f64],
        out: &mut [f64],
        term: &mut TermScratch,
    ) {
        self.turn_compat
            .compat_mul_into(target, opp, out, &mut term.card_sum, &mut term.nz);
        if self.is_exact_full {
            const SCALE_FULL: f64 = 44.0 / 48.0;
            for x in out.iter_mut() {
                *x *= SCALE_FULL;
            }
            return;
        }
        let k_f = self.rivers.len() as f64;
        let inv_k = self.inv_k;
        let (my_b, their_b) = if target == 0 {
            (self.oop_b.as_slice(), self.ip_b.as_slice())
        } else {
            (self.ip_b.as_slice(), self.oop_b.as_slice())
        };
        let weighted_opp = &mut term.cm[..opp.len()];
        for ((dst, &w), &b) in weighted_opp.iter_mut().zip(opp).zip(their_b) {
            *dst = w * b;
        }
        let b_cm = &mut term.win[..out.len()];
        self.turn_compat.compat_mul_into(
            target,
            weighted_opp,
            b_cm,
            &mut term.card_sum,
            &mut term.nz,
        );
        for ((dst, &mb), &bc) in out.iter_mut().zip(my_b).zip(b_cm.iter()) {
            *dst = (*dst * (k_f - mb) - bc).max(0.0) * inv_k;
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn turn_fold_into(
        &self,
        folder: usize,
        c0: f64,
        c1: f64,
        target: usize,
        opp: &[f64],
        pot: f64,
        rake: f64,
        cap: f64,
        term: &mut TermScratch,
        out: &mut [f64],
    ) {
        let mult = if folder == target {
            -if target == 0 { c0 } else { c1 }
        } else {
            let called = pot + 2.0 * c0.min(c1);
            let r = rake_amount(called, rake, cap);
            let lost = if target == 0 { c1 } else { c0 };
            pot + lost - r
        };
        if mult == 0.0 {
            out.fill(0.0);
            return;
        }
        self.eff_compat_mul_into(target, opp, out, term);
        for dst in out.iter_mut() {
            *dst *= mult;
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn turn_all_in_into(
        &self,
        c_turn: f64,
        target: usize,
        opp: &[f64],
        pot: f64,
        rake: f64,
        cap: f64,
        term: &mut TermScratch,
        out: &mut [f64],
    ) {
        let total = pot + 2.0 * c_turn;
        let r = rake_amount(total, rake, cap);
        let half = 0.5 * (pot - r);
        let half_plus_c = half + c_turn;
        self.eff_compat_mul_into(target, opp, out, term);
        let (win_eff, win_eff_t) = self
            .all_in_win
            .as_ref()
            .expect("all_in_win built whenever AllInShowdown exists");
        let winv = &mut term.win[..out.len()];
        if target == 0 {
            saxpy_mat_into(win_eff_t, opp, winv, &mut term.nz);
            for (dst, &w) in out.iter_mut().zip(winv.iter()) {
                *dst = half * *dst + half_plus_c * w;
            }
        } else {
            saxpy_mat_into(win_eff, opp, winv, &mut term.nz);
            for (dst, &w) in out.iter_mut().zip(winv.iter()) {
                *dst = half * *dst - half_plus_c * w;
            }
        }
    }
}

struct RiverFrameF32 {
    c: Vec<f32>,
    eff: Vec<f32>,
    sums: Vec<f32>,
    child_reach: Vec<f32>,
    action_vals: Vec<f32>,
    child_out: Vec<f32>,
}

impl RiverFrameF32 {
    fn new(max_stride: usize, max_actions: usize) -> Self {
        Self {
            c: vec![0.0; max_stride * max_actions],
            eff: vec![0.0; max_stride * max_actions],
            sums: vec![0.0; max_stride],
            child_reach: vec![0.0; max_stride],
            action_vals: vec![0.0; max_stride * max_actions],
            child_out: vec![0.0; max_stride],
        }
    }
}

struct RiverTraverseScratch {
    frames_f32: Vec<RiverFrameF32>,
    masked_r0_f32: Vec<f32>,
    masked_r1_f32: Vec<f32>,
    branch_out_f32: Vec<f32>,
}

struct TwoStreetScratch {
    frames: Vec<DepthFrame>,
    river_f32: RiverTraverseScratch,
    term: TermScratch,
    masked_r0: Vec<f64>,
    masked_r1: Vec<f64>,
    branch_out: Vec<f64>,
    root_out0: Vec<f64>,
    root_out1: Vec<f64>,
}

impl TwoStreetScratch {
    fn new(n0: usize, n1: usize, max_depth: usize, max_actions: usize) -> Self {
        let max_hands = n0.max(n1);
        let max_stride = ((max_hands + 7) & !7).max(8);
        let frames = (0..max_depth.max(1))
            .map(|_| DepthFrame::new(max_hands, max_actions.max(1)))
            .collect();
        let frames_f32 = (0..max_depth.max(1))
            .map(|_| RiverFrameF32::new(max_stride, max_actions.max(1)))
            .collect();
        Self {
            frames,
            river_f32: RiverTraverseScratch {
                frames_f32,
                masked_r0_f32: vec![0.0; max_stride],
                masked_r1_f32: vec![0.0; max_stride],
                branch_out_f32: vec![0.0; max_stride],
            },
            term: TermScratch::new(max_hands),
            masked_r0: vec![0.0; n0],
            masked_r1: vec![0.0; n1],
            branch_out: vec![0.0; max_hands],
            root_out0: vec![0.0; n0],
            root_out1: vec![0.0; n1],
        }
    }
}

#[derive(Debug, Clone)]
pub struct TurnTwoStreetSolver {
    pub config: TurnTwoStreetConfig,
}

impl Default for TurnTwoStreetSolver {
    fn default() -> Self {
        Self::new(TurnTwoStreetConfig::default())
    }
}

#[allow(clippy::too_many_arguments)]
fn purify_root_with_flags(
    avg: &mut [Vec<f64>],
    actions: &[(String, f64)],
    acting: usize,
    flags: &[u8],
    pot: f64,
    c0: f64,
    c1: f64,
    rake: f64,
    cap: f64,
) {
    let (Some(fold), Some(call)) = (
        actions.iter().position(|(k, _)| k == "fold"),
        actions.iter().position(|(k, _)| k == "call"),
    ) else {
        return;
    };
    let my = if acting == 0 { c0 } else { c1 };
    let call_to = actions[call].1;
    let called = pot + 2.0 * call_to;
    let r = rake_amount(called, rake, cap);
    let never_behind_dominates = 0.5 * (pot - r) > -my;
    for (row, &f) in avg.iter_mut().zip(flags) {
        if (f & 1) != 0 && never_behind_dominates && row[fold] > 0.0 {
            row[call] += row[fold];
            row[fold] = 0.0;
        } else if (f & 2) != 0 && row[call] > 0.0 {
            row[fold] += row[call];
            row[call] = 0.0;
        }
    }
}

#[inline]
fn flat_terminal_into(
    node: &FlatRiverNode,
    target: usize,
    opp: &[f64],
    eng: &PayoffEngine,
    term: &mut TermScratch,
    out: &mut [f64],
) {
    if node.kind == 1 {
        let mult = if target == 0 { node.k0 } else { node.k1 };
        if mult == 0.0 {
            out.fill(0.0);
            return;
        }
        eng.compat_mul_into(target, opp, out, &mut term.card_sum, &mut term.nz);
        for dst in out.iter_mut() {
            *dst *= mult;
        }
    } else {
        eng.showdown_into(target, opp, node.k0, node.k1, out, term);
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn dense_showdown_f32_avx2<const WRITE_FOLD: bool>(
    compat: &[f32],
    win: &[f32],
    stride: usize,
    nz: &[(usize, f32)],
    fold_mult: f32,
    half: f32,
    half_plus_c: f32,
    fold_out: &mut [f32],
    sd_out: &mut [f32],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let c_ptr = compat.as_ptr();
    let w_ptr = win.as_ptr();
    let s_ptr = sd_out.as_mut_ptr();
    let f_ptr = fold_out.as_mut_ptr();

    macro_rules! sd_block {
        ($base:expr; $(($ac:ident, $aw:ident, $off:expr)),+ $(,)?) => {{
            $(let mut $ac = _mm256_setzero_ps(); let mut $aw = _mm256_setzero_ps();)+
            for &(row_off, v) in nz {
                let vv = _mm256_set1_ps(v);
                let cp = c_ptr.add(row_off + $base);
                let wp = w_ptr.add(row_off + $base);
                $(
                    $ac = _mm256_fmadd_ps(_mm256_loadu_ps(cp.add($off)), vv, $ac);
                    $aw = _mm256_fmadd_ps(_mm256_loadu_ps(wp.add($off)), vv, $aw);
                )+
            }
            let v_half = _mm256_set1_ps(half);
            let v_hpc = _mm256_set1_ps(half_plus_c);
            let sp = s_ptr.add($base);
            $(
                _mm256_storeu_ps(
                    sp.add($off),
                    _mm256_fmadd_ps(v_hpc, $aw, _mm256_mul_ps(v_half, $ac)),
                );
            )+
            if WRITE_FOLD {
                let v_fm = _mm256_set1_ps(fold_mult);
                let fp = f_ptr.add($base);
                $(
                    _mm256_storeu_ps(fp.add($off), _mm256_mul_ps(v_fm, $ac));
                )+
            }
        }};
    }

    match stride {
        8 => sd_block!(0; (c0, w0, 0)),
        16 => sd_block!(0; (c0, w0, 0), (c1, w1, 8)),
        24 => sd_block!(0; (c0, w0, 0), (c1, w1, 8), (c2, w2, 16)),
        32 => sd_block!(0; (c0, w0, 0), (c1, w1, 8), (c2, w2, 16), (c3, w3, 24)),
        40 => sd_block!(0; (c0, w0, 0), (c1, w1, 8), (c2, w2, 16), (c3, w3, 24), (c4, w4, 32)),
        48 => sd_block!(
            0;
            (c0, w0, 0), (c1, w1, 8), (c2, w2, 16), (c3, w3, 24), (c4, w4, 32), (c5, w5, 40)
        ),
        56 => sd_block!(
            0;
            (c0, w0, 0), (c1, w1, 8), (c2, w2, 16), (c3, w3, 24),
            (c4, w4, 32), (c5, w5, 40), (c6, w6, 48)
        ),
        64 => {
            sd_block!(0; (c0, w0, 0), (c1, w1, 8), (c2, w2, 16), (c3, w3, 24));
            sd_block!(32; (c0, w0, 0), (c1, w1, 8), (c2, w2, 16), (c3, w3, 24));
        }
        _ => {
            let mut j = 0usize;
            while j < stride {
                sd_block!(j; (c0, w0, 0));
                j += 8;
            }
        }
    }
}

/// Fused single-pass `out = compat * cf + win * cw` for opponent `(Fold, Showdown)` leaves:
/// combines fold (`fold_mult * cr0`) and showdown (`half * cr1 + half_plus_c * win * cr1`)
/// into ONE pass using only `stride / 8` accumulators (no separate `compat` pass or add).
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn dense_dual_f32_avx2(
    compat: &[f32],
    win: &[f32],
    stride: usize,
    nz: &[(usize, f32, f32)],
    out: &mut [f32],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let c_ptr = compat.as_ptr();
    let w_ptr = win.as_ptr();
    let o_ptr = out.as_mut_ptr();

    macro_rules! dual_block {
        ($(($a:ident, $off:expr)),+ $(,)?) => {{
            $(let mut $a = _mm256_setzero_ps();)+
            for &(row_off, vf, vw) in nz {
                let vvf = _mm256_set1_ps(vf);
                let vvw = _mm256_set1_ps(vw);
                let cp = c_ptr.add(row_off);
                let wp = w_ptr.add(row_off);
                $(
                    $a = _mm256_fmadd_ps(_mm256_loadu_ps(cp.add($off)), vvf, $a);
                    $a = _mm256_fmadd_ps(_mm256_loadu_ps(wp.add($off)), vvw, $a);
                )+
            }
            $(
                _mm256_storeu_ps(o_ptr.add($off), $a);
            )+
        }};
    }

    match stride {
        8 => dual_block!((a0, 0)),
        16 => dual_block!((a0, 0), (a1, 8)),
        24 => dual_block!((a0, 0), (a1, 8), (a2, 16)),
        32 => dual_block!((a0, 0), (a1, 8), (a2, 16), (a3, 24)),
        40 => dual_block!((a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32)),
        48 => dual_block!((a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32), (a5, 40)),
        56 => dual_block!(
            (a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32), (a5, 40), (a6, 48)
        ),
        64 => dual_block!(
            (a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32), (a5, 40), (a6, 48), (a7, 56)
        ),
        _ => {
            let mut j = 0usize;
            while j < stride {
                let mut a0 = _mm256_setzero_ps();
                for &(row_off, vf, vw) in nz {
                    let vvf = _mm256_set1_ps(vf);
                    let vvw = _mm256_set1_ps(vw);
                    a0 = _mm256_fmadd_ps(_mm256_loadu_ps(c_ptr.add(row_off + j)), vvf, a0);
                    a0 = _mm256_fmadd_ps(_mm256_loadu_ps(w_ptr.add(row_off + j)), vvw, a0);
                }
                _mm256_storeu_ps(o_ptr.add(j), a0);
                j += 8;
            }
        }
    }
}

#[inline(always)]
fn dense_dual_f32_scalar(
    compat: &[f32],
    win: &[f32],
    stride: usize,
    nz: &[(usize, f32, f32)],
    out: &mut [f32],
) {
    out[..stride].fill(0.0);
    for &(off, vf, vw) in nz {
        let cr = &compat[off..off + stride];
        let wr = &win[off..off + stride];
        for j in 0..stride {
            out[j] += cr[j] * vf + wr[j] * vw;
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn dense_compat_f32_avx2(
    compat: &[f32],
    stride: usize,
    nz: &[(usize, f32)],
    mult: f32,
    out: &mut [f32],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let c_ptr = compat.as_ptr();
    let o_ptr = out.as_mut_ptr();

    macro_rules! cm_block {
        ($(($a:ident, $off:expr)),+ $(,)?) => {{
            $(let mut $a = _mm256_setzero_ps();)+
            for &(row_off, v) in nz {
                let vv = _mm256_set1_ps(v);
                let cp = c_ptr.add(row_off);
                $(
                    $a = _mm256_fmadd_ps(_mm256_loadu_ps(cp.add($off)), vv, $a);
                )+
            }
            let vm = _mm256_set1_ps(mult);
            $(
                _mm256_storeu_ps(o_ptr.add($off), _mm256_mul_ps(vm, $a));
            )+
        }};
    }

    match stride {
        8 => cm_block!((a0, 0)),
        16 => cm_block!((a0, 0), (a1, 8)),
        24 => cm_block!((a0, 0), (a1, 8), (a2, 16)),
        32 => cm_block!((a0, 0), (a1, 8), (a2, 16), (a3, 24)),
        40 => cm_block!((a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32)),
        48 => cm_block!((a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32), (a5, 40)),
        56 => cm_block!(
            (a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32), (a5, 40), (a6, 48)
        ),
        64 => cm_block!(
            (a0, 0), (a1, 8), (a2, 16), (a3, 24), (a4, 32), (a5, 40), (a6, 48), (a7, 56)
        ),
        _ => {
            let mut j = 0usize;
            while j < stride {
                let mut a0 = _mm256_setzero_ps();
                for &(row_off, v) in nz {
                    let vv = _mm256_set1_ps(v);
                    a0 = _mm256_fmadd_ps(_mm256_loadu_ps(c_ptr.add(row_off + j)), vv, a0);
                }
                let vm = _mm256_set1_ps(mult);
                _mm256_storeu_ps(o_ptr.add(j), _mm256_mul_ps(vm, a0));
                j += 8;
            }
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn dense_showdown_f32_scalar<const WRITE_FOLD: bool>(
    compat: &[f32],
    win: &[f32],
    stride: usize,
    nz: &[(usize, f32)],
    fold_mult: f32,
    half: f32,
    half_plus_c: f32,
    fold_out: &mut [f32],
    sd_out: &mut [f32],
) {
    let mut cm = [0.0f32; 64];
    let mut wv = [0.0f32; 64];
    for &(off, v) in nz {
        let cr = &compat[off..off + stride];
        let wr = &win[off..off + stride];
        for j in 0..stride {
            cm[j] += cr[j] * v;
            wv[j] += wr[j] * v;
        }
    }
    for j in 0..stride {
        sd_out[j] = half * cm[j] + half_plus_c * wv[j];
        if WRITE_FOLD {
            fold_out[j] = fold_mult * cm[j];
        }
    }
}

#[inline(always)]
fn dense_compat_f32_scalar(
    compat: &[f32],
    stride: usize,
    nz: &[(usize, f32)],
    mult: f32,
    out: &mut [f32],
) {
    out[..stride].fill(0.0);
    for &(off, v) in nz {
        let vm = v * mult;
        let cr = &compat[off..off + stride];
        for j in 0..stride {
            out[j] += cr[j] * vm;
        }
    }
}

#[inline(always)]
fn collect_nz_branchless(
    opp: &[f32],
    opp_n: usize,
    stride: usize,
    buf: &mut [(usize, f32); 64],
) -> usize {
    debug_assert!(opp_n <= 64 && opp.len() >= opp_n);
    let mut len = 0usize;
    let mut row_off = 0usize;
    for &w in &opp[..opp_n] {
        // SAFETY: `len < opp_n <= 64`.
        unsafe { *buf.get_unchecked_mut(len) = (row_off, w) };
        len += usize::from(w != 0.0);
        row_off += stride;
    }
    len
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn dense_fold_f32<const AVX2: bool>(
    compat: &[f32],
    blocked: &[u16],
    my_n: usize,
    opp_n: usize,
    stride: usize,
    opp: &[f32],
    mult: f32,
    out: &mut [f32],
) {
    if mult == 0.0 {
        out[..my_n].fill(0.0);
        return;
    }
    let mut nz_buf = [(0usize, 0.0f32); 64];
    let nz_len = collect_nz_branchless(opp, opp_n, stride, &mut nz_buf);
    if nz_len == 0 {
        out[..my_n].fill(0.0);
        return;
    }
    let nz = &nz_buf[..nz_len];
    debug_assert!(compat.len() >= opp_n * stride && out.len() >= stride);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if AVX2 {
        // SAFETY: `AVX2` is only true when `avx2` + `fma` are detected; bounds verified above.
        unsafe { dense_compat_f32_avx2(compat, stride, nz, mult, out) };
    } else {
        dense_compat_f32_scalar(compat, stride, nz, mult, out);
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        let _ = AVX2;
        dense_compat_f32_scalar(compat, stride, nz, mult, out);
    }
    for &idx in blocked {
        out[idx as usize] = 0.0;
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn dense_sd_f32<const AVX2: bool, const WRITE_FOLD: bool>(
    compat: &[f32],
    win: &[f32],
    blocked: &[u16],
    my_n: usize,
    opp_n: usize,
    stride: usize,
    opp: &[f32],
    fold_mult: f32,
    half: f32,
    half_plus_c: f32,
    fold_out: &mut [f32],
    sd_out: &mut [f32],
) {
    let mut nz_buf = [(0usize, 0.0f32); 64];
    let nz_len = collect_nz_branchless(opp, opp_n, stride, &mut nz_buf);
    if nz_len == 0 {
        sd_out[..my_n].fill(0.0);
        if WRITE_FOLD {
            fold_out[..my_n].fill(0.0);
        }
        return;
    }
    let nz = &nz_buf[..nz_len];
    debug_assert!(
        compat.len() >= opp_n * stride
            && win.len() >= opp_n * stride
            && sd_out.len() >= stride
            && (!WRITE_FOLD || fold_out.len() >= stride)
    );
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if AVX2 {
        // SAFETY: `AVX2` is only true when `avx2` + `fma` are detected; bounds verified above.
        unsafe {
            dense_showdown_f32_avx2::<WRITE_FOLD>(
                compat,
                win,
                stride,
                nz,
                fold_mult,
                half,
                half_plus_c,
                fold_out,
                sd_out,
            );
        }
    } else {
        dense_showdown_f32_scalar::<WRITE_FOLD>(
            compat,
            win,
            stride,
            nz,
            fold_mult,
            half,
            half_plus_c,
            fold_out,
            sd_out,
        );
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        let _ = AVX2;
        dense_showdown_f32_scalar::<WRITE_FOLD>(
            compat,
            win,
            stride,
            nz,
            fold_mult,
            half,
            half_plus_c,
            fold_out,
            sd_out,
        );
    }
    for &idx in blocked {
        sd_out[idx as usize] = 0.0;
        if WRITE_FOLD {
            fold_out[idx as usize] = 0.0;
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn dense_terminal_f32<const AVX2: bool>(
    node: &FlatRiverNode,
    upd: usize,
    opp: &[f32],
    compat: &[f32],
    win: &[f32],
    blocked: &[u16],
    my_n: usize,
    opp_n: usize,
    stride: usize,
    out: &mut [f32],
) {
    if node.kind == 1 {
        let mult = (if upd == 0 { node.k0 } else { node.k1 }) as f32;
        dense_fold_f32::<AVX2>(compat, blocked, my_n, opp_n, stride, opp, mult, out);
    } else {
        let mut dummy: [f32; 0] = [];
        dense_sd_f32::<AVX2, false>(
            compat,
            win,
            blocked,
            my_n,
            opp_n,
            stride,
            opp,
            0.0,
            node.k0 as f32,
            node.k1 as f32,
            &mut dummy,
            out,
        );
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn traverse_river_dense_f32<const AVX2: bool>(
    tmpl: &RiverTemplate,
    node_idx: usize,
    reg_slab: &mut [f32],
    ssum_slab: &mut [f32],
    upd: usize,
    r0: &[f32],
    r1: &[f32],
    compat: &[f32],
    win: &[f32],
    blocked: &[u16],
    my_n: usize,
    opp_n: usize,
    stride: usize,
    pos: f32,
    neg: f32,
    sd: f32,
    vp: usize,
    rp: f32,
    allow_prune: bool,
    frames: &mut [RiverFrameF32],
    out: &mut [f32],
) {
    let node = &tmpl.nodes[node_idx];
    if node.kind != 0 {
        let opp = if upd == 0 { r1 } else { r0 };
        dense_terminal_f32::<AVX2>(node, upd, opp, compat, win, blocked, my_n, opp_n, stride, out);
        return;
    }
    let a = node.num_actions as usize;
    let h = node.hands as usize;
    let off = node.slab_off as usize;
    let fc = node.first_child as usize;
    let player = node.player as usize;
    let has_rnr = rp > 0.0 && player == vp && node.model_idx != u16::MAX;

    // Ultra-fast fused kernel for 2-action (Fold, Showdown) leaf decision nodes.
    if node.is_fold_call_leaf && !has_rnr && neg == 0.0 {
        let c_fold = &tmpl.nodes[tmpl.children[fc] as usize];
        let c_sd = &tmpl.nodes[tmpl.children[fc + 1] as usize];
        let fold_mult = (if upd == 0 { c_fold.k0 } else { c_fold.k1 }) as f32;
        let frame = &mut frames[0];
        if player == upd {
            let reach = if upd == 0 { r0 } else { r1 };
            let opp = if upd == 0 { r1 } else { r0 };
            let (v0, rest_v) = frame.action_vals.split_at_mut(stride);
            let v1 = &mut rest_v[..stride];
            if fold_mult == 0.0 {
                v0[..h].fill(0.0);
                let mut dummy: [f32; 0] = [];
                dense_sd_f32::<AVX2, false>(
                    compat,
                    win,
                    blocked,
                    my_n,
                    opp_n,
                    stride,
                    opp,
                    0.0,
                    c_sd.k0 as f32,
                    c_sd.k1 as f32,
                    &mut dummy,
                    v1,
                );
            } else {
                dense_sd_f32::<AVX2, true>(
                    compat,
                    win,
                    blocked,
                    my_n,
                    opp_n,
                    stride,
                    opp,
                    fold_mult,
                    c_sd.k0 as f32,
                    c_sd.k1 as f32,
                    v0,
                    v1,
                );
            }
            let (reg0, reg1) = reg_slab[off..off + 2 * h].split_at_mut(h);
            let (ss0, ss1) = ssum_slab[off..off + 2 * h].split_at_mut(h);
            let reach_h = &reach[..h];
            let v0_h = &v0[..h];
            let v1_h = &v1[..h];
            let out_h = &mut out[..h];
            for i in 0..h {
                let r0v = reg0[i];
                let r1v = reg1[i];
                let s = r0v + r1v;
                let (c0v, c1v) = if s > 1e-15 {
                    let inv = 1.0 / s;
                    (r0v * inv, r1v * inv)
                } else {
                    (0.5, 0.5)
                };
                let vf = v0_h[i];
                let vc = v1_h[i];
                let cv = c0v * vf + c1v * vc;
                out_h[i] = cv;
                reg0[i] = (r0v * pos + (vf - cv)).max(0.0);
                reg1[i] = (r1v * pos + (vc - cv)).max(0.0);
                let ri = reach_h[i];
                ss0[i] = ss0[i] * sd + ri * c0v;
                ss1[i] = ss1[i] * sd + ri * c1v;
            }
            return;
        } else {
            // Fused single-pass fold+showdown for opponent (Fold, Showdown) leaf:
            // out = compat * (fold_mult * cr0 + half * cr1) + win * (half_plus_c * cr1).
            let opp_reach = &if player == 0 { r0 } else { r1 }[..h];
            let reg0 = &reg_slab[off..off + h];
            let reg1 = &reg_slab[off + h..off + 2 * h];
            let half = c_sd.k0 as f32;
            let hpc = c_sd.k1 as f32;
            let mut nz_buf = [(0usize, 0.0f32, 0.0f32); 64];
            let mut nz_len = 0usize;
            let mut row_off = 0usize;
            for i in 0..h {
                let ri = opp_reach[i];
                let r0v = reg0[i];
                let r1v = reg1[i];
                let s = r0v + r1v;
                let (c0v, c1v) = if s > 1e-15 {
                    let inv = 1.0 / s;
                    (r0v * inv, r1v * inv)
                } else {
                    (0.5, 0.5)
                };
                let vf = ri * (fold_mult * c0v + half * c1v);
                let vw = ri * (hpc * c1v);
                // SAFETY: `nz_len < h <= 64`.
                unsafe { *nz_buf.get_unchecked_mut(nz_len) = (row_off, vf, vw) };
                nz_len += usize::from(ri != 0.0);
                row_off += stride;
            }
            if nz_len == 0 {
                out[..my_n].fill(0.0);
                return;
            }
            let nz = &nz_buf[..nz_len];
            debug_assert!(
                compat.len() >= opp_n * stride
                    && win.len() >= opp_n * stride
                    && out.len() >= stride
            );
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            if AVX2 {
                // SAFETY: `AVX2` is only true when `avx2` + `fma` are detected; bounds verified above.
                unsafe { dense_dual_f32_avx2(compat, win, stride, nz, out) };
            } else {
                dense_dual_f32_scalar(compat, win, stride, nz, out);
            }
            #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
            {
                dense_dual_f32_scalar(compat, win, stride, nz, out);
            }
            for &idx in blocked {
                out[idx as usize] = 0.0;
            }
            return;
        }
    }

    let (frame, rest) = frames.split_first_mut().unwrap();
    let model =
        (node.model_idx != u16::MAX).then(|| tmpl.models[node.model_idx as usize].as_slice());
    let nonneg_reg = neg == 0.0;
    let used_rnr = flat_current_into_f32(
        &reg_slab[off..off + h * a],
        a,
        h,
        player,
        model,
        rp,
        vp,
        nonneg_reg,
        &mut frame.c,
        &mut frame.eff,
        &mut frame.sums,
    );
    let eff = if used_rnr {
        &frame.eff[..h * a]
    } else {
        &frame.c[..h * a]
    };

    if player == upd {
        let reach = if upd == 0 { r0 } else { r1 };
        let opp = if upd == 0 { r1 } else { r0 };
        let mut start_j = 0usize;
        if a >= 2
            && tmpl.nodes[tmpl.children[fc] as usize].kind == 1
            && tmpl.nodes[tmpl.children[fc + 1] as usize].kind == 2
        {
            let c_fold = &tmpl.nodes[tmpl.children[fc] as usize];
            let c_sd = &tmpl.nodes[tmpl.children[fc + 1] as usize];
            let fold_mult = (if upd == 0 { c_fold.k0 } else { c_fold.k1 }) as f32;
            let (v0, rest_v) = frame.action_vals.split_at_mut(stride);
            let v1 = &mut rest_v[..stride];
            if fold_mult == 0.0 {
                v0[..h].fill(0.0);
                let mut dummy: [f32; 0] = [];
                dense_sd_f32::<AVX2, false>(
                    compat,
                    win,
                    blocked,
                    my_n,
                    opp_n,
                    stride,
                    opp,
                    0.0,
                    c_sd.k0 as f32,
                    c_sd.k1 as f32,
                    &mut dummy,
                    v1,
                );
            } else {
                dense_sd_f32::<AVX2, true>(
                    compat,
                    win,
                    blocked,
                    my_n,
                    opp_n,
                    stride,
                    opp,
                    fold_mult,
                    c_sd.k0 as f32,
                    c_sd.k1 as f32,
                    v0,
                    v1,
                );
            }
            start_j = 2;
        }
        for j in start_j..a {
            let cid = tmpl.children[fc + j] as usize;
            let cnode = &tmpl.nodes[cid];
            let val_j = &mut frame.action_vals[j * stride..(j + 1) * stride];
            if cnode.kind != 0 {
                dense_terminal_f32::<AVX2>(
                    cnode, upd, opp, compat, win, blocked, my_n, opp_n, stride, val_j,
                );
            } else {
                let ej = &eff[j * h..(j + 1) * h];
                let cr = &mut frame.child_reach[..h];
                for ((dst, &ri), &eji) in cr.iter_mut().zip(&reach[..h]).zip(ej) {
                    *dst = ri * eji;
                }
                if upd == 0 {
                    traverse_river_dense_f32::<AVX2>(
                        tmpl, cid, reg_slab, ssum_slab, upd, cr, r1, compat, win, blocked, my_n,
                        opp_n, stride, pos, neg, sd, vp, rp, allow_prune, rest, val_j,
                    );
                } else {
                    traverse_river_dense_f32::<AVX2>(
                        tmpl, cid, reg_slab, ssum_slab, upd, r0, cr, compat, win, blocked, my_n,
                        opp_n, stride, pos, neg, sd, vp, rp, allow_prune, rest, val_j,
                    );
                }
            }
        }
        let cv = &mut frame.sums[..h];
        cv.fill(0.0);
        for j in 0..a {
            let cj = &frame.c[j * h..(j + 1) * h];
            let vj = &frame.action_vals[j * stride..j * stride + h];
            for ((dst, &cji), &vji) in cv.iter_mut().zip(cj).zip(vj) {
                *dst += cji * vji;
            }
        }
        if used_rnr {
            out[..h].fill(0.0);
            for j in 0..a {
                let ej = &frame.eff[j * h..(j + 1) * h];
                let vj = &frame.action_vals[j * stride..j * stride + h];
                for ((dst, &eji), &vji) in out[..h].iter_mut().zip(ej).zip(vj) {
                    *dst += eji * vji;
                }
            }
        } else {
            out[..h].copy_from_slice(cv);
        }
        let reach = &reach[..h];
        if neg == 0.0 {
            for j in 0..a {
                let reg = &mut reg_slab[off + j * h..off + (j + 1) * h];
                let ssum = &mut ssum_slab[off + j * h..off + (j + 1) * h];
                let vj = &frame.action_vals[j * stride..j * stride + h];
                let cj = &frame.c[j * h..(j + 1) * h];
                for i in 0..h {
                    reg[i] = (reg[i] * pos + (vj[i] - cv[i])).max(0.0);
                    ssum[i] = ssum[i] * sd + reach[i] * cj[i];
                }
            }
        } else {
            for j in 0..a {
                let reg = &mut reg_slab[off + j * h..off + (j + 1) * h];
                let ssum = &mut ssum_slab[off + j * h..off + (j + 1) * h];
                let vj = &frame.action_vals[j * stride..j * stride + h];
                let cj = &frame.c[j * h..(j + 1) * h];
                for i in 0..h {
                    let r = reg[i];
                    reg[i] = r * (if r > 0.0 { pos } else { neg }) + (vj[i] - cv[i]);
                    ssum[i] = ssum[i] * sd + reach[i] * cj[i];
                }
            }
        }
    } else {
        let opp_reach = if player == 0 { r0 } else { r1 };
        let mut out_initialized = false;
        for j in 0..a {
            let cid = tmpl.children[fc + j] as usize;
            let cnode = &tmpl.nodes[cid];
            let ej = &eff[j * h..(j + 1) * h];
            let cr = &mut frame.child_reach[..h];
            let mut any_nz = false;
            for ((dst, &ri), &eji) in cr.iter_mut().zip(&opp_reach[..h]).zip(ej) {
                let v = ri * eji;
                *dst = v;
                if v != 0.0 {
                    any_nz = true;
                }
            }
            if !any_nz && (cnode.kind != 0 || allow_prune) {
                continue;
            }
            let first = !out_initialized;
            let dst = if first {
                out_initialized = true;
                &mut *out
            } else {
                &mut frame.child_out[..stride]
            };
            if cnode.kind != 0 {
                dense_terminal_f32::<AVX2>(
                    cnode, upd, cr, compat, win, blocked, my_n, opp_n, stride, dst,
                );
            } else if player == 0 {
                traverse_river_dense_f32::<AVX2>(
                    tmpl, cid, reg_slab, ssum_slab, upd, cr, r1, compat, win, blocked, my_n, opp_n,
                    stride, pos, neg, sd, vp, rp, allow_prune, rest, dst,
                );
            } else {
                traverse_river_dense_f32::<AVX2>(
                    tmpl, cid, reg_slab, ssum_slab, upd, r0, cr, compat, win, blocked, my_n, opp_n,
                    stride, pos, neg, sd, vp, rp, allow_prune, rest, dst,
                );
            }
            if !first {
                for i in 0..my_n {
                    out[i] += frame.child_out[i];
                }
            }
        }
        if !out_initialized {
            out[..my_n].fill(0.0);
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn traverse_river_chance_dense_impl<const AVX2: bool>(
    template: &RiverTemplate,
    k_rivers: usize,
    regret: &mut [f32],
    strategy_sum: &mut [f32],
    upd: usize,
    r0: &[f64],
    r1: &[f64],
    payoffs: &TwoStreetPayoffs,
    dense: &DenseF32RiverPayoffs,
    pos: f32,
    neg: f32,
    sd: f32,
    vp: usize,
    rp: f32,
    allow_prune: bool,
    rs: &mut RiverTraverseScratch,
    out: &mut [f64],
) {
    let n0 = dense.n0;
    let n1 = dense.n1;
    let (compat, win_all, my_n, opp_n, stride, mat_len) = if upd == 0 {
        (
            dense.compat_01.as_slice(),
            dense.win_01.as_slice(),
            n0,
            n1,
            dense.stride0,
            n1 * dense.stride0,
        )
    } else {
        (
            dense.compat_10.as_slice(),
            dense.win_10.as_slice(),
            n1,
            n0,
            dense.stride1,
            n0 * dense.stride1,
        )
    };
    let slab_len = template.slab_len;
    let mut r0_base = [0.0f32; 64];
    let mut r1_base = [0.0f32; 64];
    for (dst, &src) in r0_base[..n0].iter_mut().zip(r0) {
        *dst = src as f32;
    }
    for (dst, &src) in r1_base[..n1].iter_mut().zip(r1) {
        *dst = src as f32;
    }
    let bo = &mut rs.branch_out_f32[..stride];
    for k in 0..k_rivers {
        let eng = &payoffs.river_payoffs[k];
        rs.masked_r0_f32[..n0].copy_from_slice(&r0_base[..n0]);
        for &idx in eng.blocked(0) {
            rs.masked_r0_f32[idx as usize] = 0.0;
        }
        rs.masked_r1_f32[..n1].copy_from_slice(&r1_base[..n1]);
        for &idx in eng.blocked(1) {
            rs.masked_r1_f32[idx as usize] = 0.0;
        }
        if allow_prune {
            let m_opp = if upd == 0 {
                &rs.masked_r1_f32[..n1]
            } else {
                &rs.masked_r0_f32[..n0]
            };
            if !m_opp.iter().any(|&v| v != 0.0) {
                continue;
            }
        }
        let start = k * slab_len;
        let win_k = &win_all[k * mat_len..(k + 1) * mat_len];
        traverse_river_dense_f32::<AVX2>(
            template,
            0,
            &mut regret[start..start + slab_len],
            &mut strategy_sum[start..start + slab_len],
            upd,
            &rs.masked_r0_f32[..n0],
            &rs.masked_r1_f32[..n1],
            compat,
            win_k,
            eng.blocked(upd),
            my_n,
            opp_n,
            stride,
            pos,
            neg,
            sd,
            vp,
            rp,
            allow_prune,
            &mut rs.frames_f32,
            bo,
        );
        for (dst, &v) in out.iter_mut().zip(&bo[..my_n]) {
            *dst += f64::from(v);
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn traverse_river_chance_dense_avx2(
    template: &RiverTemplate,
    k_rivers: usize,
    regret: &mut [f32],
    strategy_sum: &mut [f32],
    upd: usize,
    r0: &[f64],
    r1: &[f64],
    payoffs: &TwoStreetPayoffs,
    dense: &DenseF32RiverPayoffs,
    pos: f32,
    neg: f32,
    sd: f32,
    vp: usize,
    rp: f32,
    allow_prune: bool,
    rs: &mut RiverTraverseScratch,
    out: &mut [f64],
) {
    traverse_river_chance_dense_impl::<true>(
        template,
        k_rivers,
        regret,
        strategy_sum,
        upd,
        r0,
        r1,
        payoffs,
        dense,
        pos,
        neg,
        sd,
        vp,
        rp,
        allow_prune,
        rs,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn traverse_river_sweep(
    tmpl: &RiverTemplate,
    node_idx: usize,
    reg_slab: &mut [f32],
    ssum_slab: &mut [f32],
    upd: usize,
    r0: &[f64],
    r1: &[f64],
    eng: &PayoffEngine,
    pos: f64,
    neg: f64,
    sd: f64,
    vp: usize,
    rp: f64,
    allow_prune: bool,
    frames: &mut [DepthFrame],
    term: &mut TermScratch,
    out: &mut [f64],
) {
    let node = &tmpl.nodes[node_idx];
    if node.kind != 0 {
        flat_terminal_into(node, upd, if upd == 0 { r1 } else { r0 }, eng, term, out);
        return;
    }
    let (frame, rest) = frames.split_first_mut().unwrap();
    let a = node.num_actions as usize;
    let h = node.hands as usize;
    let off = node.slab_off as usize;
    let fc = node.first_child as usize;
    let player = node.player as usize;
    let model =
        (node.model_idx != u16::MAX).then(|| tmpl.models[node.model_idx as usize].as_slice());
    let sums = &mut frame.sums[..h];
    sums.fill(0.0);
    for j in 0..a {
        let rj = &reg_slab[off + j * h..off + (j + 1) * h];
        for (s, &r) in sums.iter_mut().zip(rj) {
            *s += f64::from(r).max(0.0);
        }
    }
    for s in sums.iter_mut() {
        *s = if *s > 1e-15 { 1.0 / *s } else { 0.0 };
    }
    let inv_a = 1.0 / a as f64;
    for j in 0..a {
        let rj = &reg_slab[off + j * h..off + (j + 1) * h];
        let cj = &mut frame.c[j * h..(j + 1) * h];
        for ((dst, &r), &inv_s) in cj.iter_mut().zip(rj).zip(sums.iter()) {
            *dst = if inv_s > 0.0 {
                f64::from(r).max(0.0) * inv_s
            } else {
                inv_a
            };
        }
    }
    let used_rnr = if rp > 0.0 && player == vp {
        if let Some(m) = model {
            let one_m = 1.0 - rp;
            for j in 0..a {
                let mj = rp * m[j];
                let cj = &frame.c[j * h..(j + 1) * h];
                let ej = &mut frame.eff[j * h..(j + 1) * h];
                for (dst, &cv) in ej.iter_mut().zip(cj) {
                    *dst = one_m * cv + mj;
                }
            }
            true
        } else {
            false
        }
    } else {
        false
    };
    let eff = if used_rnr {
        &frame.eff[..h * a]
    } else {
        &frame.c[..h * a]
    };

    if player == upd {
        let reach = if upd == 0 { r0 } else { r1 };
        let opp = if upd == 0 { r1 } else { r0 };
        for j in 0..a {
            let cid = tmpl.children[fc + j] as usize;
            let cnode = &tmpl.nodes[cid];
            let val_j = &mut frame.action_vals[j * h..(j + 1) * h];
            if cnode.kind != 0 {
                flat_terminal_into(cnode, upd, opp, eng, term, val_j);
            } else {
                let ej = &eff[j * h..(j + 1) * h];
                let cr = &mut frame.child_reach[..h];
                for ((dst, &ri), &eji) in cr.iter_mut().zip(reach).zip(ej) {
                    *dst = ri * eji;
                }
                if upd == 0 {
                    traverse_river_sweep(
                        tmpl, cid, reg_slab, ssum_slab, upd, cr, r1, eng, pos, neg, sd, vp, rp,
                        allow_prune, rest, term, val_j,
                    );
                } else {
                    traverse_river_sweep(
                        tmpl, cid, reg_slab, ssum_slab, upd, r0, cr, eng, pos, neg, sd, vp, rp,
                        allow_prune, rest, term, val_j,
                    );
                }
            }
        }
        let cv = &mut frame.sums[..h];
        cv.fill(0.0);
        for j in 0..a {
            let cj = &frame.c[j * h..(j + 1) * h];
            let vj = &frame.action_vals[j * h..(j + 1) * h];
            for ((dst, &cji), &vji) in cv.iter_mut().zip(cj).zip(vj) {
                *dst += cji * vji;
            }
        }
        if used_rnr {
            out.fill(0.0);
            for j in 0..a {
                let ej = &frame.eff[j * h..(j + 1) * h];
                let vj = &frame.action_vals[j * h..(j + 1) * h];
                for ((dst, &eji), &vji) in out.iter_mut().zip(ej).zip(vj) {
                    *dst += eji * vji;
                }
            }
        } else {
            out.copy_from_slice(cv);
        }
        let reach = &reach[..h];
        for j in 0..a {
            let reg = &mut reg_slab[off + j * h..off + (j + 1) * h];
            let ssum = &mut ssum_slab[off + j * h..off + (j + 1) * h];
            let vj = &frame.action_vals[j * h..(j + 1) * h];
            let cj = &frame.c[j * h..(j + 1) * h];
            if neg == 0.0 {
                for i in 0..h {
                    reg[i] = (f64::from(reg[i]) * pos + (vj[i] - cv[i])).max(0.0) as f32;
                    ssum[i] = (f64::from(ssum[i]) * sd + reach[i] * cj[i]) as f32;
                }
            } else {
                for i in 0..h {
                    let r = f64::from(reg[i]);
                    reg[i] = (r * (if r > 0.0 { pos } else { neg }) + (vj[i] - cv[i])) as f32;
                    ssum[i] = (f64::from(ssum[i]) * sd + reach[i] * cj[i]) as f32;
                }
            }
        }
    } else {
        let opp_reach = if player == 0 { r0 } else { r1 };
        let out_len = out.len();
        let mut out_initialized = false;
        for j in 0..a {
            let cid = tmpl.children[fc + j] as usize;
            let cnode = &tmpl.nodes[cid];
            let ej = &eff[j * h..(j + 1) * h];
            let cr = &mut frame.child_reach[..h];
            let mut any_nz = false;
            for ((dst, &ri), &eji) in cr.iter_mut().zip(opp_reach).zip(ej) {
                let v = ri * eji;
                *dst = v;
                if v != 0.0 {
                    any_nz = true;
                }
            }
            if !any_nz && (cnode.kind != 0 || allow_prune) {
                continue;
            }
            let first = !out_initialized;
            let dst = if first {
                out_initialized = true;
                &mut *out
            } else {
                &mut frame.child_out[..out_len]
            };
            if cnode.kind != 0 {
                flat_terminal_into(cnode, upd, cr, eng, term, dst);
            } else if player == 0 {
                traverse_river_sweep(
                    tmpl, cid, reg_slab, ssum_slab, upd, cr, r1, eng, pos, neg, sd, vp, rp,
                    allow_prune, rest, term, dst,
                );
            } else {
                traverse_river_sweep(
                    tmpl, cid, reg_slab, ssum_slab, upd, r0, cr, eng, pos, neg, sd, vp, rp,
                    allow_prune, rest, term, dst,
                );
            }
            if !first {
                for (o, &v) in out.iter_mut().zip(&frame.child_out[..out_len]) {
                    *o += v;
                }
            }
        }
        if !out_initialized {
            out.fill(0.0);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_river(
    tmpl: &RiverTemplate,
    node_idx: usize,
    ssum_slab: &[f32],
    target: usize,
    opp: &[f64],
    eng: &PayoffEngine,
    vp: usize,
    rp: f64,
    frames: &mut [DepthFrame],
    term: &mut TermScratch,
    out: &mut [f64],
) {
    let node = &tmpl.nodes[node_idx];
    if node.kind != 0 {
        flat_terminal_into(node, target, opp, eng, term, out);
        return;
    }
    let (frame, rest) = frames.split_first_mut().unwrap();
    let a = node.num_actions as usize;
    let h = node.hands as usize;
    let off = node.slab_off as usize;
    let fc = node.first_child as usize;
    let player = node.player as usize;
    let model = (node.model_idx != u16::MAX).then(|| tmpl.models[node.model_idx as usize].as_slice());
    flat_average_into(
        &ssum_slab[off..off + h * a],
        a,
        h,
        player,
        model,
        rp,
        vp,
        &mut frame.c,
        &mut frame.sums,
    );
    let out_len = out.len();
    out.fill(0.0);
    if player == target {
        let mut start_j = 0usize;
        if a >= 2
            && tmpl.nodes[tmpl.children[fc] as usize].kind == 1
            && tmpl.nodes[tmpl.children[fc + 1] as usize].kind == 2
        {
            let c_fold = &tmpl.nodes[tmpl.children[fc] as usize];
            let c_sd = &tmpl.nodes[tmpl.children[fc + 1] as usize];
            let fold_mult = if target == 0 { c_fold.k0 } else { c_fold.k1 };
            let (v0, rest_v) = frame.action_vals.split_at_mut(h);
            let v1 = &mut rest_v[..h];
            eng.fold_and_showdown_into(target, opp, fold_mult, c_sd.k0, c_sd.k1, v0, v1, term);
            let avg0 = &frame.c[..h];
            let avg1 = &frame.c[h..2 * h];
            for i in 0..h {
                out[i] = avg0[i] * v0[i] + avg1[i] * v1[i];
            }
            start_j = 2;
        }
        for j in start_j..a {
            let cid = tmpl.children[fc + j] as usize;
            let child_out = &mut frame.child_out[..out_len];
            eval_river(tmpl, cid, ssum_slab, target, opp, eng, vp, rp, rest, term, child_out);
            let avg_j = &frame.c[j * h..(j + 1) * h];
            for ((dst, &aj), &v) in out.iter_mut().zip(avg_j).zip(child_out.iter()) {
                *dst += aj * v;
            }
        }
    } else {
        for j in 0..a {
            let cid = tmpl.children[fc + j] as usize;
            let avg_j = &frame.c[j * h..(j + 1) * h];
            let cr = &mut frame.child_reach[..h];
            let mut any_nz = false;
            for ((dst, &ri), &aji) in cr.iter_mut().zip(opp).zip(avg_j) {
                let v = ri * aji;
                *dst = v;
                if v != 0.0 {
                    any_nz = true;
                }
            }
            if !any_nz {
                continue;
            }
            let child_out = &mut frame.child_out[..out_len];
            eval_river(tmpl, cid, ssum_slab, target, cr, eng, vp, rp, rest, term, child_out);
            for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                *dst += v;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn best_response_river(
    tmpl: &RiverTemplate,
    node_idx: usize,
    ssum_slab: &[f32],
    br: usize,
    opp: &[f64],
    eng: &PayoffEngine,
    vp: usize,
    rp: f64,
    frames: &mut [DepthFrame],
    term: &mut TermScratch,
    out: &mut [f64],
) {
    let node = &tmpl.nodes[node_idx];
    if node.kind != 0 {
        flat_terminal_into(node, br, opp, eng, term, out);
        return;
    }
    let (frame, rest) = frames.split_first_mut().unwrap();
    let a = node.num_actions as usize;
    let h = node.hands as usize;
    let off = node.slab_off as usize;
    let fc = node.first_child as usize;
    let player = node.player as usize;
    let out_len = out.len();
    let model = (node.model_idx != u16::MAX).then(|| tmpl.models[node.model_idx as usize].as_slice());

    if player == br {
        let model_opt = if rp > 0.0 && br == vp { model } else { None };
        if let Some(m) = model_opt {
            for j in 0..a {
                let cid = tmpl.children[fc + j] as usize;
                let val_j = &mut frame.action_vals[j * out_len..(j + 1) * out_len];
                best_response_river(tmpl, cid, ssum_slab, br, opp, eng, vp, rp, rest, term, val_j);
            }
            let one_m = 1.0 - rp;
            for i in 0..out_len {
                let mut best = f64::NEG_INFINITY;
                let mut model_ev = 0.0;
                for j in 0..a {
                    let v = frame.action_vals[j * out_len + i];
                    if v > best {
                        best = v;
                    }
                    model_ev += m[j] * v;
                }
                out[i] = one_m * best + rp * model_ev;
            }
        } else if a >= 2
            && tmpl.nodes[tmpl.children[fc] as usize].kind == 1
            && tmpl.nodes[tmpl.children[fc + 1] as usize].kind == 2
        {
            let c_fold = &tmpl.nodes[tmpl.children[fc] as usize];
            let c_sd = &tmpl.nodes[tmpl.children[fc + 1] as usize];
            let fold_mult = if br == 0 { c_fold.k0 } else { c_fold.k1 };
            let child_out = &mut frame.child_out[..out_len];
            eng.fold_and_showdown_into(br, opp, fold_mult, c_sd.k0, c_sd.k1, out, child_out, term);
            for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                if v > *dst {
                    *dst = v;
                }
            }
            for j in 2..a {
                let cid = tmpl.children[fc + j] as usize;
                let child_out = &mut frame.child_out[..out_len];
                best_response_river(tmpl, cid, ssum_slab, br, opp, eng, vp, rp, rest, term, child_out);
                for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                    if v > *dst {
                        *dst = v;
                    }
                }
            }
        } else {
            best_response_river(
                tmpl,
                tmpl.children[fc] as usize,
                ssum_slab,
                br,
                opp,
                eng,
                vp,
                rp,
                rest,
                term,
                out,
            );
            for j in 1..a {
                let cid = tmpl.children[fc + j] as usize;
                let child_out = &mut frame.child_out[..out_len];
                best_response_river(tmpl, cid, ssum_slab, br, opp, eng, vp, rp, rest, term, child_out);
                for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                    if v > *dst {
                        *dst = v;
                    }
                }
            }
        }
    } else {
        flat_average_into(
            &ssum_slab[off..off + h * a],
            a,
            h,
            player,
            model,
            rp,
            vp,
            &mut frame.c,
            &mut frame.sums,
        );
        out.fill(0.0);
        for j in 0..a {
            let cid = tmpl.children[fc + j] as usize;
            let avg_j = &frame.c[j * h..(j + 1) * h];
            let cr = &mut frame.child_reach[..h];
            let mut any_nz = false;
            for ((dst, &ri), &aji) in cr.iter_mut().zip(opp).zip(avg_j) {
                let v = ri * aji;
                *dst = v;
                if v != 0.0 {
                    any_nz = true;
                }
            }
            if !any_nz {
                continue;
            }
            let child_out = &mut frame.child_out[..out_len];
            best_response_river(tmpl, cid, ssum_slab, br, cr, eng, vp, rp, rest, term, child_out);
            for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                *dst += v;
            }
        }
    }
}

impl TurnTwoStreetSolver {
    pub fn new(config: TurnTwoStreetConfig) -> Self {
        Self { config }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn solve(
        &self,
        board4: &[Card],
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
        bias: Option<&BTreeMap<String, f64>>,
        unopened: Option<&BTreeMap<String, f64>>,
    ) -> anyhow::Result<RiverSolveResult> {
        self.solve_with_tree(
            board4, oop, ip, pot, stack, acting, c0, c1, checks, raises, must, rake, cap, rnr,
            bias, unopened,
        )
        .map(|(res, _)| res)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn solve_with_tree(
        &self,
        board4: &[Card],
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
        bias: Option<&BTreeMap<String, f64>>,
        unopened: Option<&BTreeMap<String, f64>>,
    ) -> anyhow::Result<(RiverSolveResult, TurnTwoStreetSolvedTree)> {
        let start = Instant::now();
        if board4.len() != 4 {
            anyhow::bail!(
                "2-street turn solver requires exactly 4 board cards, got {}",
                board4.len()
            );
        }
        if !pot.is_finite() || pot <= 0.0 {
            anyhow::bail!("pot_before_turn must be positive");
        }
        if !stack.is_finite() || !c0.is_finite() || !c1.is_finite() {
            anyhow::bail!("stack and street contributions must be finite numbers");
        }
        if acting > 1 {
            anyhow::bail!("acting_player must be 0 (OOP) or 1 (IP)");
        }
        let dead: std::collections::HashSet<_> = board4.iter().copied().collect();
        let o = prepare_range_items(
            oop,
            &dead,
            self.config.max_combos_per_side,
            if acting == 0 { must } else { None },
            Some(board4),
        );
        let p = prepare_range_items(
            ip,
            &dead,
            self.config.max_combos_per_side,
            if acting == 1 { must } else { None },
            Some(board4),
        );
        if o.is_empty() || p.is_empty() {
            anyhow::bail!("Both OOP and IP ranges must have at least one valid combo");
        }
        let oc: Vec<Combo> = o.iter().map(|x| x.0).collect();
        let ic: Vec<Combo> = p.iter().map(|x| x.0).collect();
        let w0: Vec<f64> = o.iter().map(|x| x.1).collect();
        let w1: Vec<f64> = p.iter().map(|x| x.1).collect();
        if w0.iter().chain(&w1).any(|w| !w.is_finite() || *w < 0.0) {
            anyhow::bail!("range weights must be finite and non-negative");
        }

        let rivers = select_stratified_rivers(board4, self.config.river_runouts);
        let vp = 1 - acting;
        let mut modeled = 0usize;
        let mut root = self.build_turn(
            acting,
            c0,
            c1,
            pot,
            stack,
            checks,
            raises,
            oc.len(),
            ic.len(),
            rivers.len(),
            rake,
            cap,
            vp,
            bias,
            unopened,
            &mut modeled,
        );

        let (max_depth, max_actions, has_all_in) = root.stats();
        let facing_bet = {
            let (my, other) = if acting == 0 { (c0, c1) } else { (c1, c0) };
            other > my + 1e-9
        };
        let payoffs = TwoStreetPayoffs::build(
            board4,
            &oc,
            &ic,
            rivers.clone(),
            acting,
            has_all_in,
            facing_bet,
        )?;
        let mut scratch = TwoStreetScratch::new(oc.len(), ic.len(), max_depth, max_actions);

        // Exact game probability norm: sum_{i,j} w0[i] * w1[j] * eff_compat[i, j].
        payoffs.eff_compat_mul_into(0, &w1, &mut scratch.root_out0, &mut scratch.term);
        let norm: f64 = w0
            .iter()
            .zip(&scratch.root_out0)
            .map(|(a, b)| a * b)
            .sum();
        if norm <= 0.0 {
            anyhow::bail!("No non-overlapping combo pairs exist between OOP and IP ranges");
        }

        let mut rp = if rnr.is_finite() {
            rnr.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if (bias.is_none() && unopened.is_none()) || modeled == 0 {
            rp = 0.0;
        }

        let mut ev0 = pot * 0.5;
        let mut ev1 = pot * 0.5;
        let mut exploit = f64::INFINITY;
        let mut pct = f64::INFINITY;
        let mut iters = 0usize;
        for t in 1..=self.config.iterations {
            iters = t;
            let ta = (t as f64).powf(self.config.dcfr_alpha);
            let pos = ta / (ta + 1.0);
            let neg = if self.config.dcfr_beta <= -50.0 {
                0.0
            } else {
                let tb = (t as f64).powf(self.config.dcfr_beta);
                tb / (tb + 1.0)
            };
            let sd = (t as f64 / (t as f64 + 1.0)).powf(self.config.dcfr_gamma);
            // Only terminal children are pruned on zero opponent reach (decision nodes stay
            // unpruned so DCFR+ regret/strategy_sum discounting stays 100% exact across every
            // subgame branch even if opponent reach returns to a line on later iterations).
            let allow_prune = false;
            Self::traverse(
                &mut root,
                0,
                &w0,
                &w1,
                pot,
                &payoffs,
                pos,
                neg,
                sd,
                rake,
                cap,
                vp,
                rp,
                allow_prune,
                &mut scratch.frames,
                &mut scratch.river_f32,
                &mut scratch.term,
                &mut scratch.masked_r0,
                &mut scratch.masked_r1,
                &mut scratch.branch_out,
                &mut scratch.root_out0,
            );
            Self::traverse(
                &mut root,
                1,
                &w0,
                &w1,
                pot,
                &payoffs,
                pos,
                neg,
                sd,
                rake,
                cap,
                vp,
                rp,
                allow_prune,
                &mut scratch.frames,
                &mut scratch.river_f32,
                &mut scratch.term,
                &mut scratch.masked_r0,
                &mut scratch.masked_r1,
                &mut scratch.branch_out,
                &mut scratch.root_out1,
            );
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            let hit_budget = elapsed >= self.config.time_budget_ms as f64;
            let should_check = t == self.config.iterations
                || hit_budget
                || (self.config.target_exploitability_pct > 0.0
                    && t % self.config.check_every.max(1) == 0);
            if should_check {
                let (b0, b1, e0, e1) = Self::exploitability(
                    &root,
                    &w0,
                    &w1,
                    pot,
                    &payoffs,
                    norm,
                    rake,
                    cap,
                    vp,
                    rp,
                    &mut scratch,
                );
                ev0 = e0;
                ev1 = e1;
                exploit = (0.5 * ((b0 - ev0) + (b1 - ev1))).max(0.0);
                pct = 100.0 * exploit / pot;
                if pct <= self.config.target_exploitability_pct || hit_budget {
                    break;
                }
            }
        }

        let safety = if rp > 0.0 {
            let (opp, ow, masked_opp, out_buf) = if vp == 1 {
                (
                    w0.as_slice(),
                    w1.as_slice(),
                    &mut scratch.masked_r0,
                    &mut scratch.root_out1,
                )
            } else {
                (
                    w1.as_slice(),
                    w0.as_slice(),
                    &mut scratch.masked_r1,
                    &mut scratch.root_out0,
                )
            };
            Self::best_response(
                &root,
                vp,
                opp,
                pot,
                &payoffs,
                rake,
                cap,
                vp,
                0.0,
                &mut scratch.frames,
                &mut scratch.term,
                masked_opp,
                &mut scratch.branch_out,
                out_buf,
            );
            let val = ow
                .iter()
                .zip(out_buf.iter())
                .map(|(w, v)| w * v)
                .sum::<f64>()
                / norm;
            let cur = if vp == 1 { ev1 } else { ev0 };
            Some((100.0 * (val - cur) / pot).max(0.0))
        } else {
            None
        };

        let (root_actions, mut avg) = match &root {
            TurnNode::Decision { node, .. } => {
                (node.actions.clone(), node_avg_strategy(node, vp, rp))
            }
            _ => unreachable!("turn root is always a Decision node"),
        };
        if let Some(flags) = &payoffs.purify_flags {
            purify_root_with_flags(
                &mut avg,
                &root_actions,
                acting,
                flags,
                pot,
                c0,
                c1,
                rake,
                cap,
            );
        }
        let evs = Self::root_evs(
            &root,
            &w0,
            &w1,
            pot,
            &payoffs,
            rake,
            cap,
            vp,
            rp,
            &mut scratch,
        );
        let acting_weights = if acting == 0 { w0 } else { w1 };
        let result = RiverSolveResult {
            acting_player: acting,
            root_actions,
            root_strategy: avg,
            root_action_evs: evs,
            oop_combos: oc,
            ip_combos: ic,
            oop_ev: ev0,
            ip_ev: ev1,
            exploitability_chips: exploit,
            exploitability_pct_pot: pct,
            iterations_run: iters,
            latency_ms: start.elapsed().as_secs_f64() * 1000.0,
            rnr_p: rp,
            rnr_nodes_modeled: modeled,
            gto_safety_exploitability_pct: safety,
            rake_pct: rake,
            rake_cap: cap,
            acting_weights,
        };
        let tree = TurnTwoStreetSolvedTree {
            root,
            rivers,
            vp,
            rp,
        };
        Ok((result, tree))
    }

    #[allow(clippy::too_many_arguments)]
    fn build_continuation(
        &self,
        c_turn: f64,
        pot: f64,
        stack: f64,
        n0: usize,
        n1: usize,
        k_rivers: usize,
        rake: f64,
        cap: f64,
        vp: usize,
        bias: Option<&BTreeMap<String, f64>>,
        unopened: Option<&BTreeMap<String, f64>>,
        modeled: &mut usize,
    ) -> TurnNode {
        if stack - c_turn <= 1e-6 {
            return TurnNode::AllInShowdown { c_turn };
        }
        // Build one flat river template shared by all K rivers and allocate contiguous
        // regret / strategy_sum slabs across all K river branches.
        let mut river_modeled = 0usize;
        let template = RiverTemplate::build(
            &self.config,
            c_turn,
            pot,
            stack,
            n0,
            n1,
            rake,
            cap,
            vp,
            bias,
            unopened,
            &mut river_modeled,
        );
        *modeled += river_modeled * k_rivers;
        let total_slots = template.slab_len * k_rivers;
        TurnNode::RiverChance {
            template,
            k_rivers,
            regret: vec![0.0f32; total_slots],
            strategy_sum: vec![0.0f32; total_slots],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_turn(
        &self,
        p: usize,
        c0: f64,
        c1: f64,
        pot: f64,
        stack: f64,
        checks: usize,
        raises: usize,
        n0: usize,
        n1: usize,
        k_rivers: usize,
        rake: f64,
        cap: f64,
        vp: usize,
        bias: Option<&BTreeMap<String, f64>>,
        unopened: Option<&BTreeMap<String, f64>>,
        modeled: &mut usize,
    ) -> TurnNode {
        let opp = 1 - p;
        let my = if p == 0 { c0 } else { c1 };
        let other = if p == 0 { c1 } else { c0 };
        let to_call = (other - my).max(0.0);
        let rem = (stack - my).max(0.0);
        let current = pot + c0 + c1;
        let mut node = Node::decision(p, c0, c1, if p == 0 { n0 } else { n1 });
        let mut children = Vec::new();
        if to_call > 1e-9 {
            node.actions.push(("fold".into(), my));
            children.push(TurnNode::Fold { folder: p, c0, c1 });
            let target = stack.min(other);
            node.actions.push(("call".into(), target));
            children.push(self.build_continuation(
                target,
                pot,
                stack,
                n0,
                n1,
                k_rivers,
                rake,
                cap,
                vp,
                bias,
                unopened,
                modeled,
            ));
            if rem > to_call + 1e-6 && raises < self.config.turn_max_raises {
                let mut seen = Vec::<i64>::new();
                let min = stack.min(other + to_call);
                let will = self.config.include_all_in && stack > other + 1e-6;
                for f in &self.config.turn_raise_sizes_pot {
                    let mut t = (other + f * (current + to_call)).min(stack);
                    if t < min {
                        t = min;
                    }
                    if t <= other + 1e-6 || (will && t >= stack * 0.92) {
                        continue;
                    }
                    let k = (t * 100.0).round() as i64;
                    if seen.contains(&k) {
                        continue;
                    }
                    seen.push(k);
                    let (x, y) = if p == 0 { (t, c1) } else { (c0, t) };
                    node.actions
                        .push((format!("raise_{}p", (f * 100.0).round() as i64), t));
                    children.push(self.build_turn(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        raises + 1,
                        n0,
                        n1,
                        k_rivers,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                    ));
                }
                if will {
                    let (x, y) = if p == 0 { (stack, c1) } else { (c0, stack) };
                    node.actions.push(("all_in".into(), stack));
                    children.push(self.build_turn(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        self.config.turn_max_raises,
                        n0,
                        n1,
                        k_rivers,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                    ));
                }
            }
        } else {
            node.actions.push(("check".into(), my));
            if checks >= 1 {
                children.push(self.build_continuation(
                    c0.min(c1),
                    pot,
                    stack,
                    n0,
                    n1,
                    k_rivers,
                    rake,
                    cap,
                    vp,
                    bias,
                    unopened,
                    modeled,
                ));
            } else {
                children.push(self.build_turn(
                    opp,
                    c0,
                    c1,
                    pot,
                    stack,
                    checks + 1,
                    raises,
                    n0,
                    n1,
                    k_rivers,
                    rake,
                    cap,
                    vp,
                    bias,
                    unopened,
                    modeled,
                ));
            }
            if rem > 1e-6 && raises < self.config.turn_max_raises {
                let spr = if current > 0.0 { rem / current } else { 99.0 };
                let will =
                    self.config.include_all_in && spr <= self.config.turn_all_in_spr_threshold;
                let mut seen = Vec::<i64>::new();
                for f in &self.config.turn_bet_sizes_pot {
                    let t = (my + f * current).min(stack);
                    if t <= my + 1e-6 || (will && t >= stack * 0.92) {
                        continue;
                    }
                    let k = (t * 100.0).round() as i64;
                    if seen.contains(&k) {
                        continue;
                    }
                    seen.push(k);
                    let (x, y) = if p == 0 { (t, c1) } else { (c0, t) };
                    node.actions
                        .push((format!("bet_{}p", (f * 100.0).round() as i64), t));
                    children.push(self.build_turn(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        raises + 1,
                        n0,
                        n1,
                        k_rivers,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                    ));
                }
                if self.config.include_all_in && (will || seen.is_empty()) {
                    let (x, y) = if p == 0 { (stack, c1) } else { (c0, stack) };
                    node.actions.push(("all_in".into(), stack));
                    children.push(self.build_turn(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        self.config.turn_max_raises,
                        n0,
                        n1,
                        k_rivers,
                        rake,
                        cap,
                        vp,
                        bias,
                        unopened,
                        modeled,
                    ));
                }
            }
        }
        let a = node.actions.len();
        node.regret = vec![0.0; node.hands * a];
        node.strategy_sum = vec![0.0; node.hands * a];
        if p == vp {
            node.model = model_strategy(&node.actions, bias, unopened);
            if node.model.is_some() {
                *modeled += 1;
            }
        }
        TurnNode::Decision { node, children }
    }

    #[allow(clippy::too_many_arguments)]
    fn traverse(
        tn: &mut TurnNode,
        upd: usize,
        r0: &[f64],
        r1: &[f64],
        pot: f64,
        payoffs: &TwoStreetPayoffs,
        pos: f64,
        neg: f64,
        sd: f64,
        rake: f64,
        cap: f64,
        vp: usize,
        rp: f64,
        allow_prune: bool,
        frames: &mut [DepthFrame],
        river_f32: &mut RiverTraverseScratch,
        term: &mut TermScratch,
        masked_r0: &mut [f64],
        masked_r1: &mut [f64],
        branch_out: &mut [f64],
        out: &mut [f64],
    ) {
        match tn {
            TurnNode::Fold { folder, c0, c1 } => {
                payoffs.turn_fold_into(
                    *folder,
                    *c0,
                    *c1,
                    upd,
                    if upd == 0 { r1 } else { r0 },
                    pot,
                    rake,
                    cap,
                    term,
                    out,
                );
            }
            TurnNode::AllInShowdown { c_turn } => {
                payoffs.turn_all_in_into(
                    *c_turn,
                    upd,
                    if upd == 0 { r1 } else { r0 },
                    pot,
                    rake,
                    cap,
                    term,
                    out,
                );
            }
            TurnNode::RiverChance {
                template,
                k_rivers,
                regret,
                strategy_sum,
            } => {
                let out_len = out.len();
                out.fill(0.0);
                if allow_prune {
                    let opp_in = if upd == 0 { r1 } else { r0 };
                    if !opp_in.iter().any(|&v| v != 0.0) {
                        return;
                    }
                }
                if let Some(dense) = &payoffs.dense_f32 {
                    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
                    if dense.use_avx2 {
                        // SAFETY: `dense.use_avx2` verified AVX2+FMA support at runtime.
                        unsafe {
                            traverse_river_chance_dense_avx2(
                                template,
                                *k_rivers,
                                regret,
                                strategy_sum,
                                upd,
                                r0,
                                r1,
                                payoffs,
                                dense,
                                pos as f32,
                                neg as f32,
                                sd as f32,
                                vp,
                                rp as f32,
                                allow_prune,
                                river_f32,
                                out,
                            );
                        }
                    } else {
                        traverse_river_chance_dense_impl::<false>(
                            template,
                            *k_rivers,
                            regret,
                            strategy_sum,
                            upd,
                            r0,
                            r1,
                            payoffs,
                            dense,
                            pos as f32,
                            neg as f32,
                            sd as f32,
                            vp,
                            rp as f32,
                            allow_prune,
                            river_f32,
                            out,
                        );
                    }
                    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
                    {
                        traverse_river_chance_dense_impl::<false>(
                            template,
                            *k_rivers,
                            regret,
                            strategy_sum,
                            upd,
                            r0,
                            r1,
                            payoffs,
                            dense,
                            pos as f32,
                            neg as f32,
                            sd as f32,
                            vp,
                            rp as f32,
                            allow_prune,
                            river_f32,
                            out,
                        );
                    }
                } else {
                    let bo = &mut branch_out[..out_len];
                    let slab_len = template.slab_len;
                    for (k, eng) in payoffs.river_payoffs.iter().enumerate().take(*k_rivers) {
                        masked_r0.copy_from_slice(r0);
                        for &idx in eng.blocked(0) {
                            masked_r0[idx as usize] = 0.0;
                        }
                        masked_r1.copy_from_slice(r1);
                        for &idx in eng.blocked(1) {
                            masked_r1[idx as usize] = 0.0;
                        }
                        if allow_prune {
                            let m_opp: &[f64] = if upd == 0 { masked_r1 } else { masked_r0 };
                            if !m_opp.iter().any(|&v| v != 0.0) {
                                continue;
                            }
                        }
                        let start = k * slab_len;
                        let end = start + slab_len;
                        traverse_river_sweep(
                            template,
                            0,
                            &mut regret[start..end],
                            &mut strategy_sum[start..end],
                            upd,
                            masked_r0,
                            masked_r1,
                            eng,
                            pos,
                            neg,
                            sd,
                            vp,
                            rp,
                            allow_prune,
                            frames,
                            term,
                            bo,
                        );
                        for (dst, &v) in out.iter_mut().zip(bo.iter()) {
                            *dst += v;
                        }
                    }
                }
                let inv_k = payoffs.inv_k;
                for dst in out.iter_mut() {
                    *dst *= inv_k;
                }
            }
            TurnNode::Decision { node, children } => {
                let (frame, rest) = frames.split_first_mut().unwrap();
                let a = children.len();
                let h = node.hands;
                let has_rnr = RiverDCFRSolver::current_into(
                    node,
                    rp,
                    vp,
                    &mut frame.c,
                    &mut frame.eff,
                    &mut frame.sums,
                );
                let eff = if has_rnr {
                    &frame.eff[..h * a]
                } else {
                    &frame.c[..h * a]
                };
                if node.player == upd {
                    let reach = if upd == 0 { r0 } else { r1 };
                    for (j, child) in children.iter_mut().enumerate() {
                        let val_j = &mut frame.action_vals[j * h..(j + 1) * h];
                        let ej = &eff[j * h..(j + 1) * h];
                        let cr = &mut frame.child_reach[..h];
                        for ((dst, &ri), &eji) in cr.iter_mut().zip(reach).zip(ej) {
                            *dst = ri * eji;
                        }
                        if upd == 0 {
                            Self::traverse(
                                child, upd, cr, r1, pot, payoffs, pos, neg, sd, rake, cap, vp, rp,
                                allow_prune, rest, river_f32, term, masked_r0, masked_r1,
                                branch_out, val_j,
                            );
                        } else {
                            Self::traverse(
                                child, upd, r0, cr, pot, payoffs, pos, neg, sd, rake, cap, vp, rp,
                                allow_prune, rest, river_f32, term, masked_r0, masked_r1,
                                branch_out, val_j,
                            );
                        }
                    }
                    let cv = &mut frame.sums[..h];
                    cv.fill(0.0);
                    for j in 0..a {
                        let cj = &frame.c[j * h..(j + 1) * h];
                        let vj = &frame.action_vals[j * h..(j + 1) * h];
                        for ((dst, &cji), &vji) in cv.iter_mut().zip(cj).zip(vj) {
                            *dst += cji * vji;
                        }
                    }
                    if has_rnr {
                        out.fill(0.0);
                        for j in 0..a {
                            let ej = &frame.eff[j * h..(j + 1) * h];
                            let vj = &frame.action_vals[j * h..(j + 1) * h];
                            for ((dst, &eji), &vji) in out.iter_mut().zip(ej).zip(vj) {
                                *dst += eji * vji;
                            }
                        }
                    } else {
                        out.copy_from_slice(cv);
                    }
                    let reach = &reach[..h];
                    if neg == 0.0 {
                        for j in 0..a {
                            let reg = &mut node.regret[j * h..(j + 1) * h];
                            let ssum = &mut node.strategy_sum[j * h..(j + 1) * h];
                            let vj = &frame.action_vals[j * h..(j + 1) * h];
                            let cj = &frame.c[j * h..(j + 1) * h];
                            for i in 0..h {
                                reg[i] = (reg[i] * pos + (vj[i] - cv[i])).max(0.0);
                                ssum[i] = ssum[i] * sd + reach[i] * cj[i];
                            }
                        }
                    } else {
                        for j in 0..a {
                            let reg = &mut node.regret[j * h..(j + 1) * h];
                            let ssum = &mut node.strategy_sum[j * h..(j + 1) * h];
                            let vj = &frame.action_vals[j * h..(j + 1) * h];
                            let cj = &frame.c[j * h..(j + 1) * h];
                            for i in 0..h {
                                let r = reg[i];
                                reg[i] =
                                    r * (if r > 0.0 { pos } else { neg }) + (vj[i] - cv[i]);
                                ssum[i] = ssum[i] * sd + reach[i] * cj[i];
                            }
                        }
                    }
                } else {
                    let opp_reach = if node.player == 0 { r0 } else { r1 };
                    let out_len = out.len();
                    let mut out_initialized = false;
                    for (j, child) in children.iter_mut().enumerate() {
                        let ej = &eff[j * h..(j + 1) * h];
                        let cr = &mut frame.child_reach[..h];
                        let mut any_nz = false;
                        for ((dst, &ri), &eji) in cr.iter_mut().zip(opp_reach).zip(ej) {
                            let v = ri * eji;
                            *dst = v;
                            if v != 0.0 {
                                any_nz = true;
                            }
                        }
                        if !any_nz
                            && (allow_prune
                                || matches!(
                                    child,
                                    TurnNode::Fold { .. } | TurnNode::AllInShowdown { .. }
                                ))
                        {
                            continue;
                        }
                        let first = !out_initialized;
                        let dst = if first {
                            out_initialized = true;
                            &mut *out
                        } else {
                            &mut frame.child_out[..out_len]
                        };
                        if node.player == 0 {
                            Self::traverse(
                                child, upd, cr, r1, pot, payoffs, pos, neg, sd, rake, cap, vp, rp,
                                allow_prune, rest, river_f32, term, masked_r0, masked_r1,
                                branch_out, dst,
                            );
                        } else {
                            Self::traverse(
                                child, upd, r0, cr, pot, payoffs, pos, neg, sd, rake, cap, vp, rp,
                                allow_prune, rest, river_f32, term, masked_r0, masked_r1,
                                branch_out, dst,
                            );
                        }
                        if !first {
                            for (o, &v) in out.iter_mut().zip(&frame.child_out[..out_len]) {
                                *o += v;
                            }
                        }
                    }
                    if !out_initialized {
                        out.fill(0.0);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval(
        tn: &TurnNode,
        target: usize,
        opp: &[f64],
        pot: f64,
        payoffs: &TwoStreetPayoffs,
        rake: f64,
        cap: f64,
        vp: usize,
        rp: f64,
        frames: &mut [DepthFrame],
        term: &mut TermScratch,
        masked_opp: &mut [f64],
        branch_out: &mut [f64],
        out: &mut [f64],
    ) {
        match tn {
            TurnNode::Fold { folder, c0, c1 } => {
                payoffs.turn_fold_into(*folder, *c0, *c1, target, opp, pot, rake, cap, term, out);
            }
            TurnNode::AllInShowdown { c_turn } => {
                payoffs.turn_all_in_into(*c_turn, target, opp, pot, rake, cap, term, out);
            }
            TurnNode::RiverChance {
                template,
                k_rivers,
                strategy_sum,
                ..
            } => {
                let out_len = out.len();
                out.fill(0.0);
                if !opp.iter().any(|&v| v != 0.0) {
                    return;
                }
                let opp_player = 1 - target;
                let mo = &mut masked_opp[..opp.len()];
                let bo = &mut branch_out[..out_len];
                let slab_len = template.slab_len;
                for (k, eng) in payoffs.river_payoffs.iter().enumerate().take(*k_rivers) {
                    mo.copy_from_slice(opp);
                    for &idx in eng.blocked(opp_player) {
                        mo[idx as usize] = 0.0;
                    }
                    if !mo.iter().any(|&v| v != 0.0) {
                        continue;
                    }
                    let start = k * slab_len;
                    eval_river(
                        template,
                        0,
                        &strategy_sum[start..start + slab_len],
                        target,
                        mo,
                        eng,
                        vp,
                        rp,
                        frames,
                        term,
                        bo,
                    );
                    for (dst, &v) in out.iter_mut().zip(bo.iter()) {
                        *dst += v;
                    }
                }
                let inv_k = payoffs.inv_k;
                for dst in out.iter_mut() {
                    *dst *= inv_k;
                }
            }
            TurnNode::Decision { node, children } => {
                let (frame, rest) = frames.split_first_mut().unwrap();
                let h = node.hands;
                RiverDCFRSolver::average_into(node, rp, vp, &mut frame.c, &mut frame.sums);
                let out_len = out.len();
                out.fill(0.0);
                if node.player == target {
                    for (j, child) in children.iter().enumerate() {
                        let child_out = &mut frame.child_out[..out_len];
                        Self::eval(
                            child, target, opp, pot, payoffs, rake, cap, vp, rp, rest, term,
                            masked_opp, branch_out, child_out,
                        );
                        let avg_j = &frame.c[j * h..(j + 1) * h];
                        for ((dst, &aj), &v) in out.iter_mut().zip(avg_j).zip(child_out.iter()) {
                            *dst += aj * v;
                        }
                    }
                } else {
                    for (j, child) in children.iter().enumerate() {
                        let avg_j = &frame.c[j * h..(j + 1) * h];
                        let cr = &mut frame.child_reach[..h];
                        let mut any_nz = false;
                        for ((dst, &ri), &aji) in cr.iter_mut().zip(opp).zip(avg_j) {
                            let v = ri * aji;
                            *dst = v;
                            if v != 0.0 {
                                any_nz = true;
                            }
                        }
                        if !any_nz {
                            continue;
                        }
                        let child_out = &mut frame.child_out[..out_len];
                        Self::eval(
                            child, target, cr, pot, payoffs, rake, cap, vp, rp, rest, term,
                            masked_opp, branch_out, child_out,
                        );
                        for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                            *dst += v;
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn best_response(
        tn: &TurnNode,
        br: usize,
        opp: &[f64],
        pot: f64,
        payoffs: &TwoStreetPayoffs,
        rake: f64,
        cap: f64,
        vp: usize,
        rp: f64,
        frames: &mut [DepthFrame],
        term: &mut TermScratch,
        masked_opp: &mut [f64],
        branch_out: &mut [f64],
        out: &mut [f64],
    ) {
        match tn {
            TurnNode::Fold { folder, c0, c1 } => {
                payoffs.turn_fold_into(*folder, *c0, *c1, br, opp, pot, rake, cap, term, out);
            }
            TurnNode::AllInShowdown { c_turn } => {
                payoffs.turn_all_in_into(*c_turn, br, opp, pot, rake, cap, term, out);
            }
            TurnNode::RiverChance {
                template,
                k_rivers,
                strategy_sum,
                ..
            } => {
                let out_len = out.len();
                out.fill(0.0);
                if !opp.iter().any(|&v| v != 0.0) {
                    return;
                }
                let opp_player = 1 - br;
                let mo = &mut masked_opp[..opp.len()];
                let bo = &mut branch_out[..out_len];
                let slab_len = template.slab_len;
                for (k, eng) in payoffs.river_payoffs.iter().enumerate().take(*k_rivers) {
                    mo.copy_from_slice(opp);
                    for &idx in eng.blocked(opp_player) {
                        mo[idx as usize] = 0.0;
                    }
                    if !mo.iter().any(|&v| v != 0.0) {
                        continue;
                    }
                    let start = k * slab_len;
                    best_response_river(
                        template,
                        0,
                        &strategy_sum[start..start + slab_len],
                        br,
                        mo,
                        eng,
                        vp,
                        rp,
                        frames,
                        term,
                        bo,
                    );
                    for (dst, &v) in out.iter_mut().zip(bo.iter()) {
                        *dst += v;
                    }
                }
                let inv_k = payoffs.inv_k;
                for dst in out.iter_mut() {
                    *dst *= inv_k;
                }
            }
            TurnNode::Decision { node, children } => {
                let (frame, rest) = frames.split_first_mut().unwrap();
                let a = children.len();
                let h = node.hands;
                let out_len = out.len();
                if node.player == br {
                    let model_opt = if rp > 0.0 && br == vp {
                        node.model.as_deref()
                    } else {
                        None
                    };
                    if let Some(m) = model_opt {
                        for (j, child) in children.iter().enumerate() {
                            let val_j = &mut frame.action_vals[j * out_len..(j + 1) * out_len];
                            Self::best_response(
                                child, br, opp, pot, payoffs, rake, cap, vp, rp, rest, term,
                                masked_opp, branch_out, val_j,
                            );
                        }
                        let one_m = 1.0 - rp;
                        for i in 0..out_len {
                            let mut best = f64::NEG_INFINITY;
                            let mut model_ev = 0.0;
                            for j in 0..a {
                                let v = frame.action_vals[j * out_len + i];
                                if v > best {
                                    best = v;
                                }
                                model_ev += m[j] * v;
                            }
                            out[i] = one_m * best + rp * model_ev;
                        }
                    } else {
                        Self::best_response(
                            &children[0],
                            br,
                            opp,
                            pot,
                            payoffs,
                            rake,
                            cap,
                            vp,
                            rp,
                            rest,
                            term,
                            masked_opp,
                            branch_out,
                            out,
                        );
                        for child in &children[1..a] {
                            let child_out = &mut frame.child_out[..out_len];
                            Self::best_response(
                                child, br, opp, pot, payoffs, rake, cap, vp, rp, rest, term,
                                masked_opp, branch_out, child_out,
                            );
                            for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                                if v > *dst {
                                    *dst = v;
                                }
                            }
                        }
                    }
                } else {
                    RiverDCFRSolver::average_into(node, rp, vp, &mut frame.c, &mut frame.sums);
                    out.fill(0.0);
                    for (j, child) in children.iter().enumerate() {
                        let avg_j = &frame.c[j * h..(j + 1) * h];
                        let cr = &mut frame.child_reach[..h];
                        let mut any_nz = false;
                        for ((dst, &ri), &aji) in cr.iter_mut().zip(opp).zip(avg_j) {
                            let v = ri * aji;
                            *dst = v;
                            if v != 0.0 {
                                any_nz = true;
                            }
                        }
                        if !any_nz {
                            continue;
                        }
                        let child_out = &mut frame.child_out[..out_len];
                        Self::best_response(
                            child, br, cr, pot, payoffs, rake, cap, vp, rp, rest, term,
                            masked_opp, branch_out, child_out,
                        );
                        for (dst, &v) in out.iter_mut().zip(child_out.iter()) {
                            *dst += v;
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn exploitability(
        root: &TurnNode,
        w0: &[f64],
        w1: &[f64],
        pot: f64,
        payoffs: &TwoStreetPayoffs,
        norm: f64,
        rake: f64,
        cap: f64,
        vp: usize,
        rp: f64,
        scratch: &mut TwoStreetScratch,
    ) -> (f64, f64, f64, f64) {
        Self::best_response(
            root,
            0,
            w1,
            pot,
            payoffs,
            rake,
            cap,
            vp,
            rp,
            &mut scratch.frames,
            &mut scratch.term,
            &mut scratch.masked_r1,
            &mut scratch.branch_out,
            &mut scratch.root_out0,
        );
        let br0 = w0
            .iter()
            .zip(&scratch.root_out0)
            .map(|(a, b)| a * b)
            .sum::<f64>()
            / norm;
        Self::best_response(
            root,
            1,
            w0,
            pot,
            payoffs,
            rake,
            cap,
            vp,
            rp,
            &mut scratch.frames,
            &mut scratch.term,
            &mut scratch.masked_r0,
            &mut scratch.branch_out,
            &mut scratch.root_out1,
        );
        let br1 = w1
            .iter()
            .zip(&scratch.root_out1)
            .map(|(a, b)| a * b)
            .sum::<f64>()
            / norm;
        Self::eval(
            root,
            0,
            w1,
            pot,
            payoffs,
            rake,
            cap,
            vp,
            rp,
            &mut scratch.frames,
            &mut scratch.term,
            &mut scratch.masked_r1,
            &mut scratch.branch_out,
            &mut scratch.root_out0,
        );
        let e0 = w0
            .iter()
            .zip(&scratch.root_out0)
            .map(|(a, b)| a * b)
            .sum::<f64>()
            / norm;
        Self::eval(
            root,
            1,
            w0,
            pot,
            payoffs,
            rake,
            cap,
            vp,
            rp,
            &mut scratch.frames,
            &mut scratch.term,
            &mut scratch.masked_r0,
            &mut scratch.branch_out,
            &mut scratch.root_out1,
        );
        let e1 = w1
            .iter()
            .zip(&scratch.root_out1)
            .map(|(a, b)| a * b)
            .sum::<f64>()
            / norm;
        (br0, br1, e0, e1)
    }

    #[allow(clippy::too_many_arguments)]
    fn root_evs(
        root: &TurnNode,
        w0: &[f64],
        w1: &[f64],
        pot: f64,
        payoffs: &TwoStreetPayoffs,
        rake: f64,
        cap: f64,
        vp: usize,
        rp: f64,
        scratch: &mut TwoStreetScratch,
    ) -> Vec<Vec<f64>> {
        let TurnNode::Decision { node, children } = root else {
            return Vec::new();
        };
        let acting = node.player;
        let opp_w = if acting == 0 { w1 } else { w0 };
        let mut opp_cm = vec![0.0; node.hands];
        payoffs.eff_compat_mul_into(acting, opp_w, &mut opp_cm, &mut scratch.term);
        let mut out = vec![vec![0.0; children.len()]; node.hands];
        let (masked_opp, buf) = if acting == 0 {
            (&mut scratch.masked_r1, &mut scratch.root_out0)
        } else {
            (&mut scratch.masked_r0, &mut scratch.root_out1)
        };
        for (j, child) in children.iter().enumerate() {
            Self::eval(
                child,
                acting,
                opp_w,
                pot,
                payoffs,
                rake,
                cap,
                vp,
                rp,
                &mut scratch.frames,
                &mut scratch.term,
                masked_opp,
                &mut scratch.branch_out,
                buf,
            );
            for i in 0..node.hands {
                out[i][j] = if opp_cm[i] > 1e-15 {
                    buf[i] / opp_cm[i]
                } else {
                    0.0
                };
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::cards::{canonical_combo, card_from_str};

    fn card(s: &str) -> Card {
        card_from_str(s).unwrap()
    }
    fn combo(a: &str, b: &str) -> Combo {
        canonical_combo(card(a), card(b))
    }

    #[test]
    fn stratified_river_selection_covers_textures_deterministically() {
        let board = [card("As"), card("9s"), card("4d"), card("2c")];
        let r12_a = select_stratified_rivers(&board, 12);
        let r12_b = select_stratified_rivers(&board, 12);
        assert_eq!(r12_a, r12_b);
        assert_eq!(r12_a.len(), 12);
        assert!(r12_a.iter().all(|c| !board.contains(c)));

        let spade_suit = card("As") & 3;
        let board_ranks: Vec<u8> = board.iter().map(|c| c >> 2).collect();
        let has_flush = r12_a.iter().any(|c| (c & 3) == spade_suit);
        let has_pair = r12_a.iter().any(|c| board_ranks.contains(&(c >> 2)));
        let has_brick = r12_a
            .iter()
            .any(|c| (c & 3) != spade_suit && !board_ranks.contains(&(c >> 2)));
        assert!(has_flush, "stratified 12 rivers must include flush-completing spades");
        assert!(has_pair, "stratified 12 rivers must include board-pairing cards");
        assert!(has_brick, "stratified 12 rivers must include offsuit bricks");

        let exact0 = select_stratified_rivers(&board, 0);
        let exact44 = select_stratified_rivers(&board, 44);
        assert_eq!(exact0.len(), 48);
        assert_eq!(exact0, exact44);
    }

    #[test]
    fn two_street_exact_44_and_sampled_12_core_invariants() {
        let board = [card("As"), card("9s"), card("4d"), card("2c")];
        let oop =
            HandRange::from_notation("AA,99,AQs,AJs,KQs,QJs,76s,KK,QQ,JTs", board).unwrap();
        let ip = HandRange::from_notation("AKs,ATs,44,22,JJ,TT,88,KTs,QJs", board).unwrap();
        let pot = 20.0;
        let stack = 60.0;

        for runouts in [12usize, 44usize] {
            // 1. Exploitability decreases with iterations and exact chip conservation holds.
            let mut expls = Vec::new();
            for iters in [20usize, 80, 200] {
                let solver = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
                    river_runouts: runouts,
                    iterations: iters,
                    target_exploitability_pct: 0.0,
                    check_every: iters,
                    time_budget_ms: 60_000,
                    ..Default::default()
                });
                let res = solver
                    .solve(
                        &board, &oop, &ip, pot, stack, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0,
                        None, None,
                    )
                    .unwrap();
                assert!(res.oop_ev.is_finite() && res.ip_ev.is_finite());
                assert!(
                    (res.oop_ev + res.ip_ev - pot).abs() < 1e-8,
                    "runouts={runouts} iters={iters}: chip conservation failed: {} + {} != {pot}",
                    res.oop_ev,
                    res.ip_ev
                );
                assert!(res.exploitability_pct_pot >= 0.0);
                for row in &res.root_strategy {
                    assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-6);
                    assert!(row.iter().all(|p| p.is_finite() && *p >= 0.0));
                }
                expls.push(res.exploitability_pct_pot);
            }
            assert!(
                expls[2] < expls[0],
                "runouts={runouts}: exploitability did not decrease: {expls:?}"
            );
            assert!(
                expls[2] < 0.35,
                "runouts={runouts}: exploitability at 200it too high: {expls:?}"
            );

            // 2. Raked conservation + RNR p=0 bit-identical to GTO + RNR p>0 valid.
            let solver = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
                river_runouts: runouts,
                iterations: 80,
                target_exploitability_pct: 0.0,
                check_every: 80,
                time_budget_ms: 60_000,
                ..Default::default()
            });
            let gto = solver
                .solve(
                    &board, &oop, &ip, pot, stack, 0, 0.0, 0.0, 0, 0, None, 0.05, 3.0, 0.0, None,
                    None,
                )
                .unwrap();
            let ev_sum = gto.oop_ev + gto.ip_ev;
            assert!(
                ev_sum <= pot + 1e-6 && ev_sum >= pot - 3.0 - 1e-6,
                "raked conservation failed: {ev_sum}"
            );

            let mut bias = BTreeMap::new();
            bias.insert("fold".into(), 0.70);
            bias.insert("call".into(), 0.25);
            bias.insert("raise".into(), 0.05);
            let mut unopened = BTreeMap::new();
            unopened.insert("check".into(), 0.80);
            unopened.insert("bet".into(), 0.20);

            let rnr0 = solver
                .solve(
                    &board,
                    &oop,
                    &ip,
                    pot,
                    stack,
                    0,
                    0.0,
                    0.0,
                    0,
                    0,
                    None,
                    0.05,
                    3.0,
                    0.0,
                    Some(&bias),
                    Some(&unopened),
                )
                .unwrap();
            let max_diff = gto
                .root_strategy
                .iter()
                .flatten()
                .zip(rnr0.root_strategy.iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f64::max);
            assert_eq!(max_diff, 0.0, "rnr_p=0 must be bit-identical to GTO");

            let rnr_pos = solver
                .solve(
                    &board,
                    &oop,
                    &ip,
                    pot,
                    stack,
                    0,
                    0.0,
                    0.0,
                    0,
                    0,
                    None,
                    0.05,
                    3.0,
                    0.4,
                    Some(&bias),
                    Some(&unopened),
                )
                .unwrap();
            assert!(rnr_pos.rnr_nodes_modeled > 0);
            assert!(rnr_pos
                .gto_safety_exploitability_pct
                .is_some_and(|v| v.is_finite() && v >= 0.0));
        }
    }

    #[test]
    fn two_street_nuts_never_fold_and_dead_hands_never_call_facing_turn_bet() {
        let board = [card("Ks"), card("Kd"), card("7c"), card("2h")];
        // OOP faces a pot-sized turn bet from IP.
        // KhKc (quads) is strictly nuts; 3s4d is drawing dead against KK/AA/77 (actually vs AA/KK/77,
        // 3s4d cannot beat KK or AA or 77 on any river!).
        let oop = HandRange::new([
            (combo("Kh", "Kc"), 1.0), // quads — nuts
            (combo("3s", "4d"), 1.0), // drawing dead vs AA/77
            (combo("Qh", "Qd"), 1.0), // medium bluff-catcher
        ]);
        let ip = HandRange::new([
            (combo("Ah", "Ad"), 1.0),
            (combo("7h", "7d"), 1.0),
            (combo("As", "Ac"), 1.0),
        ]);
        for runouts in [12usize, 44usize] {
            let solver = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
                river_runouts: runouts,
                iterations: 120,
                target_exploitability_pct: 0.25,
                check_every: 40,
                time_budget_ms: 60_000,
                ..Default::default()
            });
            let res = solver
                .solve(
                    &board, &oop, &ip, 20.0, 60.0, 0, 0.0, 15.0, 0, 1, None, 0.0, 0.0, 0.0, None,
                    None,
                )
                .unwrap();
            let (nuts_s, _) = res.combo_decision(combo("Kh", "Kc")).unwrap();
            let nuts_fold = nuts_s
                .iter()
                .find(|(k, _)| k == "fold")
                .map_or(0.0, |x| x.1);
            assert_eq!(nuts_fold, 0.0, "runouts={runouts}: quads folded {nuts_fold}");

            let (dead_s, _) = res.combo_decision(combo("3s", "4d")).unwrap();
            let dead_call = dead_s
                .iter()
                .find(|(k, _)| k == "call")
                .map_or(0.0, |x| x.1);
            assert_eq!(dead_call, 0.0, "runouts={runouts}: dead hand called {dead_call}");
        }
    }

    #[test]
    fn two_street_canonical_flush_draw_differentiates_rivers_and_respects_rake() {
        let board = [card("As"), card("9s"), card("4d"), card("2c")];
        let flush_draws = [
            combo("Ks", "Qs"),
            combo("Ks", "Js"),
            combo("Qs", "Js"),
            combo("Js", "Ts"),
            combo("8s", "7s"),
            combo("7s", "6s"),
        ];
        let oop = HandRange::new([
            (combo("Ah", "Ad"), 1.0),
            (combo("9h", "9d"), 1.0),
            (combo("Ah", "Kh"), 1.0),
            (combo("Ks", "Qs"), 1.0),
            (combo("Ks", "Js"), 1.0),
            (combo("Qs", "Js"), 1.0),
            (combo("Js", "Ts"), 1.0),
            (combo("8s", "7s"), 1.0),
            (combo("7s", "6s"), 1.0),
            (combo("Kh", "Qh"), 1.0),
            (combo("Jh", "Th"), 1.0),
        ]);
        let ip = HandRange::new([
            (combo("Ah", "Qd"), 1.0),
            (combo("Ah", "Jd"), 1.0),
            (combo("Ah", "Td"), 1.0),
            (combo("Kh", "Kd"), 1.0),
            (combo("Qh", "Qd"), 1.0),
            (combo("Jh", "Jd"), 1.0),
            (combo("Th", "Td"), 1.0),
        ]);

        // Solve exact 44-river 2-street game from turn check-check branch inspection.
        let solver = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
            river_runouts: 44,
            river_bet_sizes_pot: vec![0.75],
            river_max_raises: 1,
            iterations: 160,
            target_exploitability_pct: 0.0,
            check_every: 40,
            time_budget_ms: 60_000,
            ..Default::default()
        });
        let (res, tree) = solver
            .solve_with_tree(
                &board, &oop, &ip, 20.0, 60.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None,
            )
            .unwrap();
        assert!((res.oop_ev + res.ip_ev - 20.0).abs() < 1e-8);

        // Turn check (0) -> IP check (0) reaches the turn check-check RiverChance node.
        let spade_river = card("5s");
        let brick_river = card("5h");
        let (spade_acts, spade_strat) = tree.river_root_strategy(&[0, 0], spade_river).unwrap();
        let (brick_acts, brick_strat) = tree.river_root_strategy(&[0, 0], brick_river).unwrap();
        let bet_prob = |acts: &[(String, f64)], row: &[f64]| -> f64 {
            acts.iter()
                .zip(row)
                .filter(|((k, _), _)| k.starts_with("bet") || k == "all_in")
                .map(|(_, p)| *p)
                .sum()
        };
        let mut spade_bet_sum = 0.0;
        let mut brick_bet_sum = 0.0;
        for &fd in &flush_draws {
            let ix = res.oop_combos.iter().position(|&c| c == fd).unwrap();
            spade_bet_sum += bet_prob(&spade_acts, &spade_strat[ix]);
            brick_bet_sum += bet_prob(&brick_acts, &brick_strat[ix]);
        }
        let spade_bet_avg = spade_bet_sum / flush_draws.len() as f64;
        let brick_bet_avg = brick_bet_sum / flush_draws.len() as f64;
        assert!(
            spade_bet_avg > brick_bet_avg + 0.25,
            "Flush draws must value-bet far more on flush-completing river ({spade_bet_avg:.3}) than brick river ({brick_bet_avg:.3})"
        );

        // Facing a half-pot turn bet (call-or-fold tree): draws realize equity and continue,
        // and higher rake reduces marginal calls.
        let flat_solver = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
            river_runouts: 12,
            turn_max_raises: 1,
            river_max_raises: 1,
            iterations: 160,
            target_exploitability_pct: 0.0,
            check_every: 40,
            time_budget_ms: 60_000,
            ..Default::default()
        });
        let no_rake = flat_solver
            .solve(
                &board, &oop, &ip, 20.0, 60.0, 0, 0.0, 10.0, 0, 1, None, 0.0, 0.0, 0.0, None, None,
            )
            .unwrap();
        let high_rake = flat_solver
            .solve(
                &board, &oop, &ip, 20.0, 60.0, 0, 0.0, 10.0, 0, 1, None, 0.08, 0.0, 0.0, None, None,
            )
            .unwrap();
        let draw_call_avg: f64 = flush_draws
            .iter()
            .map(|&fd| {
                no_rake
                    .combo_decision(fd)
                    .unwrap()
                    .0
                    .iter()
                    .find(|(k, _)| k == "call")
                    .map_or(0.0, |x| x.1)
            })
            .sum::<f64>()
            / flush_draws.len() as f64;
        // Compare against 1-street expected-equity solve on the exact same spot: against a pure
        // made-hand IP range facing a 50% pot bet (25% pot odds), 9-out flush draws (~20.5% raw
        // equity) get extra implied odds + river bluff realization in the 2-street game.
        let one_street = crate::postflop_solver::DepthLimitedPostflopSolver::new(
            crate::postflop_solver::PostflopDepthLimitedConfig {
                enable_two_street_turn: false,
                max_raises: 1,
                turn_iterations: 160,
                target_exploitability_pct: 0.0,
                time_budget_ms: 60_000,
                ..Default::default()
            },
        )
        .solve_turn(
            &board, &oop, &ip, 20.0, 60.0, 0, 0.0, 10.0, 0, 1, None, 0.0, 0.0, 0.0, None, None,
            None,
        )
        .unwrap();
        let one_street_draw_call: f64 = flush_draws
            .iter()
            .map(|&fd| {
                one_street
                    .combo_decision(fd)
                    .unwrap()
                    .0
                    .iter()
                    .find(|(k, _)| k == "call")
                    .map_or(0.0, |x| x.1)
            })
            .sum::<f64>()
            / flush_draws.len() as f64;
        assert!(
            draw_call_avg > 0.20 && draw_call_avg > one_street_draw_call + 0.05,
            "2-street draws should realize implied odds/river equity ({draw_call_avg:.3}) beyond 1-street ({one_street_draw_call:.3})"
        );
        let agg0 = no_rake.aggregate_strategy().get("call").copied().unwrap_or(0.0);
        let agg8 = high_rake.aggregate_strategy().get("call").copied().unwrap_or(0.0);
        assert!(
            agg8 <= agg0 + 0.005,
            "Higher rake must not increase turn calls: 0%={agg0:.4}, 8%={agg8:.4}"
        );
    }

    #[test]
    fn two_street_sampled_12_approximates_exact_44_closely() {
        let board = [card("As"), card("9s"), card("4d"), card("2c")];
        let oop =
            HandRange::from_notation("AA,99,AQs,AJs,KQs,QJs,87s,KK,QQ,JTs", board).unwrap();
        let ip = HandRange::from_notation("AKs,ATs,44,JJ,TT,88,KTs,QJs", board).unwrap();
        let pot = 20.0;
        let stack = 60.0;

        let s12 = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
            river_runouts: 12,
            iterations: 160,
            target_exploitability_pct: 0.0,
            check_every: 40,
            time_budget_ms: 60_000,
            ..Default::default()
        })
        .solve(
            &board, &oop, &ip, pot, stack, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None,
        )
        .unwrap();
        let s44 = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
            river_runouts: 44,
            iterations: 160,
            target_exploitability_pct: 0.0,
            check_every: 40,
            time_budget_ms: 60_000,
            ..Default::default()
        })
        .solve(
            &board, &oop, &ip, pot, stack, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None,
        )
        .unwrap();

        assert!((s12.oop_ev + s12.ip_ev - pot).abs() < 1e-8);
        assert!((s44.oop_ev + s44.ip_ev - pot).abs() < 1e-8);
        let ev_diff_pct = (s12.oop_ev - s44.oop_ev).abs() / pot;
        assert!(
            ev_diff_pct < 0.05,
            "12-runout OOP EV {:.3} diverged from exact 44-runout {:.3} ({:.2}% pot)",
            s12.oop_ev,
            s44.oop_ev,
            ev_diff_pct * 100.0
        );
    }

    #[test]
    fn two_street_all_in_terminal_conserves_chips_and_dominance() {
        let board = [card("Js"), card("9s"), card("5d"), card("2c")];
        let oop = HandRange::new([
            (combo("Jh", "Jd"), 1.0), // top set
            (combo("3h", "4c"), 1.0), // weak gutshot
            (combo("As", "Ks"), 1.0), // nut flush draw
        ]);
        let ip = HandRange::new([(combo("9h", "9d"), 1.0), (combo("Kh", "Kd"), 1.0)]);
        let solver = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
            river_runouts: 12,
            iterations: 120,
            target_exploitability_pct: 0.1,
            check_every: 40,
            time_budget_ms: 60_000,
            ..Default::default()
        });
        let res = solver
            .solve(
                &board, &oop, &ip, 20.0, 40.0, 0, 0.0, 40.0, 0, 1, None, 0.0, 0.0, 0.0, None, None,
            )
            .unwrap();
        assert!((res.oop_ev + res.ip_ev - 20.0).abs() < 1e-8);
        let (set_s, _) = res.combo_decision(combo("Jh", "Jd")).unwrap();
        let set_call = set_s
            .iter()
            .find(|(k, _)| k == "call")
            .map_or(0.0, |x| x.1);
        assert!(set_call > 0.99, "Top set must call turn all-in, got {set_call}");
    }

    #[test]
    fn two_street_dense_f32_parity_pruning_and_oop_ip_symmetry() {
        let board = [card("Qs"), card("8d"), card("4c"), card("2h")];
        let sym_range =
            HandRange::from_notation("AA,KK,QQ,JJ,TT,88,AQs,KQs,QJs,JTs,98s,76s", board).unwrap();
        let pot = 20.0;
        let stack = 60.0;

        // 1. Parity between DenseF32 (f32 slabs + AVX2/scalar + exact terminal zero-reach pruning)
        //    and RiverSweep (f64 fallback).
        let cfg = TurnTwoStreetConfig {
            river_runouts: 12,
            iterations: 160,
            target_exploitability_pct: 0.0,
            check_every: 160,
            time_budget_ms: 60_000,
            ..Default::default()
        };
        let solver = TurnTwoStreetSolver::new(cfg.clone());
        let fast = solver
            .solve(
                &board, &sym_range, &sym_range, pot, stack, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0,
                None, None,
            )
            .unwrap();
        assert!((fast.oop_ev + fast.ip_ev - pot).abs() < 1e-8);
        assert!(
            fast.exploitability_pct_pot < 0.35,
            "160it exploitability too high: {:.4}%",
            fast.exploitability_pct_pot
        );
        // On symmetric ranges, IP enjoys positional advantage (ip_ev >= oop_ev).
        assert!(
            fast.ip_ev >= fast.oop_ev - 0.05,
            "Symmetric ranges should give IP positional edge: oop={:.4} ip={:.4}",
            fast.oop_ev,
            fast.ip_ev
        );

        // Manually run the exact same solve forcing RiverSweep (dense_f32 = None) and no pruning.
        let dead: std::collections::HashSet<_> = board.iter().copied().collect();
        let o = prepare_range_items(&sym_range, &dead, 50, None, Some(&board));
        let p = prepare_range_items(&sym_range, &dead, 50, None, Some(&board));
        let oc: Vec<Combo> = o.iter().map(|x| x.0).collect();
        let ic: Vec<Combo> = p.iter().map(|x| x.0).collect();
        let w0: Vec<f64> = o.iter().map(|x| x.1).collect();
        let w1: Vec<f64> = p.iter().map(|x| x.1).collect();
        let rivers = select_stratified_rivers(&board, 12);
        let mut modeled = 0usize;
        let mut root_ref = solver.build_turn(
            0, 0.0, 0.0, pot, stack, 0, 0, oc.len(), ic.len(), rivers.len(), 0.0, 0.0, 1, None,
            None, &mut modeled,
        );
        let (max_depth, max_actions, has_all_in) = root_ref.stats();
        let mut payoffs_ref =
            TwoStreetPayoffs::build(&board, &oc, &ic, rivers, 0, has_all_in, false).unwrap();
        payoffs_ref.dense_f32 = None; // force RiverSweep path
        let mut scratch = TwoStreetScratch::new(oc.len(), ic.len(), max_depth, max_actions);
        payoffs_ref.eff_compat_mul_into(0, &w1, &mut scratch.root_out0, &mut scratch.term);
        let norm: f64 = w0.iter().zip(&scratch.root_out0).map(|(a, b)| a * b).sum();
        for t in 1..=160 {
            let ta = (t as f64).powf(cfg.dcfr_alpha);
            let pos = ta / (ta + 1.0);
            let sd = (t as f64 / (t as f64 + 1.0)).powf(cfg.dcfr_gamma);
            TurnTwoStreetSolver::traverse(
                &mut root_ref, 0, &w0, &w1, pot, &payoffs_ref, pos, 0.0, sd, 0.0, 0.0, 1, 0.0,
                false, &mut scratch.frames, &mut scratch.river_f32, &mut scratch.term,
                &mut scratch.masked_r0, &mut scratch.masked_r1, &mut scratch.branch_out,
                &mut scratch.root_out0,
            );
            TurnTwoStreetSolver::traverse(
                &mut root_ref, 1, &w0, &w1, pot, &payoffs_ref, pos, 0.0, sd, 0.0, 0.0, 1, 0.0,
                false, &mut scratch.frames, &mut scratch.river_f32, &mut scratch.term,
                &mut scratch.masked_r0, &mut scratch.masked_r1, &mut scratch.branch_out,
                &mut scratch.root_out1,
            );
        }
        let (b0, b1, e0, e1) = TurnTwoStreetSolver::exploitability(
            &root_ref, &w0, &w1, pot, &payoffs_ref, norm, 0.0, 0.0, 1, 0.0, &mut scratch,
        );
        let expl_ref = 100.0 * (0.5 * ((b0 - e0) + (b1 - e1))).max(0.0) / pot;
        assert!(
            (fast.oop_ev - e0).abs() < 5e-3,
            "DenseF32+prune oop_ev {:.6} vs unpruned RiverSweep {:.6}",
            fast.oop_ev,
            e0
        );
        assert!(
            (fast.ip_ev - e1).abs() < 5e-3,
            "DenseF32+prune ip_ev {:.6} vs unpruned RiverSweep {:.6}",
            fast.ip_ev,
            e1
        );
        assert!(
            (fast.exploitability_pct_pot - expl_ref).abs() < 0.05,
            "Exploitability drift too large: fast={:.4}% vs ref={:.4}%",
            fast.exploitability_pct_pot,
            expl_ref
        );

        // 2. Acting player = 1 (IP after OOP check, and IP facing OOP bet): exact conservation & low exploitability.
        let ip_after_chk = solver
            .solve(
                &board, &sym_range, &sym_range, pot, stack, 1, 0.0, 0.0, 1, 0, None, 0.0, 0.0, 0.0,
                None, None,
            )
            .unwrap();
        assert!((ip_after_chk.oop_ev + ip_after_chk.ip_ev - pot).abs() < 1e-8);
        assert!(ip_after_chk.exploitability_pct_pot < 0.50);

        let ip_facing = solver
            .solve(
                &board, &sym_range, &sym_range, pot, stack, 1, 10.0, 0.0, 0, 1, None, 0.0, 0.0,
                0.0, None, None,
            )
            .unwrap();
        assert!((ip_facing.oop_ev + ip_facing.ip_ev - pot).abs() < 1e-8);
        assert!(ip_facing.exploitability_pct_pot < 0.50);
    }
}
