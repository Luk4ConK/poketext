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
//!   and evaluated with `subgame_cfr`'s `O(n0 + n1)` `RiverSweep` / `CardBlocker` payoff engines.
//!
//! Iterations of both streets run on the flat `f32` engine in `subgame_cfr::flat`; one interactive
//! solve spreads the river cards over a small [`Team`] of threads. Exploitability and values are
//! always computed in exact `f64` from the resulting average strategies.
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
        add_into, build_blocker_maps, child_reach,
        flat::{Discount, Forest, Kernels, Kid, Schedule, State, Topology, Work},
        model_strategy, prepare_range_items, root_action_evs, saxpy_mat_into, EvalFrame, Node,
        OwnNode, PayoffEngine, RiverDCFRSolver, RiverSolveResult, TermScratch,
    },
    team::Team,
};
use poketext_core::cards::{card_key, evaluate_key, Card, Combo};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, Mutex};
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

    /// Append this river tree to `f`, recording `(flat node, strategy offset, actions, hands)` of
    /// its decision nodes, whose strategies start at `slab`.
    fn flatten(
        &self,
        slab: usize,
        f: &mut Forest,
        decisions: &mut Vec<(usize, usize, usize, usize)>,
    ) {
        // `nodes` is in preorder, so flat ids are the running count of decision nodes.
        let mut ids = vec![usize::MAX; self.nodes.len()];
        for (id, n) in ids.iter_mut().zip(&self.nodes).filter(|(_, n)| n.kind == 0) {
            let model =
                (n.model_idx != u16::MAX).then(|| self.models[n.model_idx as usize].as_slice());
            let (a, h) = (n.num_actions as usize, n.hands as usize);
            *id = f.add(n.player as usize, a, model);
            decisions.push((*id, slab + n.slab_off as usize, a, h));
        }
        for (&id, n) in ids.iter().zip(&self.nodes).filter(|(_, n)| n.kind == 0) {
            let first = n.first_child as usize;
            for (j, &c) in self.children[first..first + n.num_actions as usize]
                .iter()
                .enumerate()
            {
                let child = &self.nodes[c as usize];
                let kid = match child.kind {
                    0 => Kid::Decision(ids[c as usize]),
                    1 => Kid::Fold([child.k0 as f32, child.k1 as f32]),
                    _ => Kid::Showdown(child.k0 as f32, child.k1 as f32),
                };
                f.set_kid(id, j, kid);
            }
        }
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
    /// River subtrees of one runout set; their strategies live in [`RiverStreet::strategy`].
    RiverChance {
        template: RiverTemplate,
        /// Offset of this node's `template.slab_len` values in each river's strategy.
        slab: usize,
    },
}

impl TurnNode {
    /// River chance nodes in this subtree; preorder position identifies them in a [`ChanceBatch`].
    fn chance_count(&self) -> usize {
        match self {
            TurnNode::Decision { children, .. } => children.iter().map(Self::chance_count).sum(),
            TurnNode::RiverChance { .. } => 1,
            _ => 0,
        }
    }
    /// Lay the river chance nodes out one after another, in preorder.
    fn assign_slabs(&mut self, len: &mut usize) {
        match self {
            TurnNode::Decision { children, .. } => {
                for c in children {
                    c.assign_slabs(len);
                }
            }
            TurnNode::RiverChance { template, slab } => {
                *slab = *len;
                *len += template.slab_len;
            }
            _ => {}
        }
    }
    /// `(template, slab)` of all river chance nodes in preorder.
    fn chances<'a>(&'a self, out: &mut Vec<(&'a RiverTemplate, usize)>) {
        match self {
            TurnNode::Decision { children, .. } => {
                for c in children {
                    c.chances(out);
                }
            }
            TurnNode::RiverChance { template, slab } => out.push((template, *slab)),
            _ => {}
        }
    }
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
    /// Strategy sums per river, addressed by `RiverChance::slab`.
    river_strategy: Vec<Vec<f32>>,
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
            TurnNode::RiverChance { template, slab } => {
                let rnode = template.nodes.first()?;
                if rnode.kind != 0 {
                    return None;
                }
                let a = rnode.num_actions as usize;
                let h = rnode.hands as usize;
                let off = slab + rnode.slab_off as usize;
                let ssum = &self.river_strategy[branch_ix][off..off + h * a];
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

/// `target`'s net result when `folder` folds with `c0` / `c1` invested on this street.
fn turn_fold_payoff(
    folder: usize,
    c0: f64,
    c1: f64,
    target: usize,
    pot: f64,
    rake: f64,
    cap: f64,
) -> f64 {
    if folder == target {
        return -if target == 0 { c0 } else { c1 };
    }
    let r = rake_amount(pot + 2.0 * c0.min(c1), rake, cap);
    let lost = if target == 0 { c1 } else { c0 };
    pot + lost - r
}

struct TwoStreetPayoffs {
    rivers: Vec<Card>,
    inv_k: f64,
    is_exact_full: bool,
    turn_compat: PayoffEngine,
    oop_masks: Vec<u64>,
    ip_masks: Vec<u64>,
    oop_b: Vec<f64>,
    ip_b: Vec<f64>,
    river_payoffs: Vec<PayoffEngine>,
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
        team: &Team,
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

        let maps = build_blocker_maps(oc, ic)
            .ok_or_else(|| anyhow::anyhow!("Invalid combo list for 2-street turn solver"))?;
        let maps = Arc::new(maps);
        let turn_compat = PayoffEngine::from_river_ranks_masked(
            Arc::clone(&maps),
            &vec![1; n0],
            &vec![1; n1],
            None,
        );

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
        let turn_key: u64 = board4.iter().map(|&c| card_key(c)).sum();
        let river_keys: Vec<u64> = eval_cards.iter().map(|&r| turn_key + card_key(r)).collect();
        let eval_combo = |c: Combo| -> [u32; 52] {
            let mut scores = [0u32; 52];
            let hole = card_key(c.0) + card_key(c.1);
            for ((score, &key), &r) in scores.iter_mut().zip(&river_keys).zip(&eval_cards) {
                if c.0 != r && c.1 != r {
                    *score = evaluate_key(key + hole);
                }
            }
            scores
        };
        let s0_all: Vec<[u32; 52]> = oc.iter().map(|&c| eval_combo(c)).collect();
        let s1_all: Vec<[u32; 52]> = ic.iter().map(|&c| eval_combo(c)).collect();

        // Build per-river `RiverSweep` payoff engines reusing the pre-evaluated scores.
        let river_payoffs = team.collect(k, |i| {
            let r = rivers[i];
            let slot = card_to_slot[r as usize] as usize;
            let on_river = |all: &[[u32; 52]]| all.iter().map(|s| s[slot]).collect::<Vec<_>>();
            let (s0, s1) = (on_river(&s0_all), on_river(&s1_all));
            PayoffEngine::from_river_ranks_masked(Arc::clone(&maps), &s0, &s1, Some(r))
        });

        // Build exact 44-card expected win matrix (for turn all-ins) and/or compact dominance flags
        // (for root purification when facing a bet), without allocating dense compat/win matrices.
        let mask = |c: &Combo| (1u64 << c.0) | (1u64 << c.1);
        let o_masks: Vec<u64> = oc.iter().map(mask).collect();
        let i_masks: Vec<u64> = ic.iter().map(mask).collect();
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
            oop_masks: o_masks,
            ip_masks: i_masks,
            oop_b,
            ip_b,
            river_payoffs,
            all_in_win,
            purify_flags,
        })
    }

    /// Fraction of the rivers on which OOP hand `i` and IP hand `j` can both be held.
    fn eff_compat(&self, i: usize, j: usize) -> f64 {
        if self.oop_masks[i] & self.ip_masks[j] != 0 {
            0.0
        } else {
            (self.rivers.len() as f64 - self.oop_b[i] - self.ip_b[j]).max(0.0) * self.inv_k
        }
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
        let mult = turn_fold_payoff(folder, c0, c1, target, pot, rake, cap);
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

/// All river chance nodes of one turn-tree pass, evaluated together.
///
/// A pass first walks the turn tree top-down and records the reaches entering every chance node,
/// then plays all river streets (see [`RiverStreets`]), and finally walks the turn tree again
/// consuming the river averages.
#[derive(Default)]
struct ChanceBatch {
    /// Next chance node (preorder) a walk will meet.
    cursor: usize,
    /// `[chance * n_p]` reaches per player.
    reach: [Vec<f64>; 2],
    /// `[chance * hands]` averages over the rivers (second one: average-strategy values).
    value: [Vec<f64>; 2],
}

impl ChanceBatch {
    /// Prepare for `chances` nodes with `[n0, n1]` hands; unvisited nodes keep zero reach.
    fn reset(&mut self, chances: usize, hands: [usize; 2]) {
        self.cursor = 0;
        for (r, h) in self.reach.iter_mut().zip(hands) {
            r.clear();
            r.resize(chances * h, 0.0);
        }
    }
    fn record(&mut self, player: usize, reach: &[f64]) {
        let at = self.cursor * reach.len();
        self.reach[player][at..at + reach.len()].copy_from_slice(reach);
    }
    /// Value range of the next chance node in preorder.
    fn take(&mut self, h: usize) -> Range<usize> {
        let at = self.cursor * h;
        self.cursor += 1;
        at..at + h
    }
}

const PANICKED: &str = "a river worker panicked";

/// Every river subtree of the game behind one river card.
struct RiverStreet {
    kernels: Kernels,
    state: State,
    /// Exported strategy sums in template layout, addressed by [`TurnNode::RiverChance`]'s `slab`.
    strategy: Vec<f32>,
    /// `[chance * padded hands]` counterfactual values of the last update.
    cfv: Vec<f32>,
    /// `[chance * hands]` best-response and average-strategy values of the last evaluation.
    value: [Vec<f64>; 2],
}

struct RiverWorker {
    flat: Work,
    eval: Vec<EvalFrame>,
    term: TermScratch,
    /// Opponent reach without the hands blocked by the river card.
    opp: Vec<f64>,
}

/// The river streets of all runouts, one independent job per river card.
///
/// All subtrees behind one card share its hand ranks, so their terminals fill the SIMD lanes of the
/// flat kernels together. Values are always averaged in river order: the result is bit-identical
/// for any number of workers.
struct RiverStreets<'t> {
    team: &'t Team,
    topology: Topology,
    /// `(flat node, strategy offset, actions, hands)` of every river decision node.
    decisions: Vec<(usize, usize, usize, usize)>,
    chances: usize,
    hands: [usize; 2],
    /// These locks are never contended: a team claims each card once and each member is one thread.
    boards: Vec<Mutex<RiverStreet>>,
    workers: Vec<Mutex<RiverWorker>>,
    /// Each member's share of the values averaged over the rivers.
    averages: Vec<Mutex<Vec<f32>>>,
}

impl<'t> RiverStreets<'t> {
    fn new(
        root: &TurnNode,
        payoffs: &TwoStreetPayoffs,
        slab_len: usize,
        team: &'t Team,
        vp: usize,
        rp: f64,
    ) -> anyhow::Result<Self> {
        let hands = [payoffs.oop_b.len(), payoffs.ip_b.len()];
        let mut chances = Vec::new();
        root.chances(&mut chances);
        let mut forest = Forest::new(hands);
        let mut decisions = Vec::new();
        for (template, slab) in &chances {
            forest.begin_tree();
            template.flatten(*slab, &mut forest, &mut decisions);
        }
        let topology = Topology::new(forest, true, vp, rp)?;
        let stride = topology.stride();
        let live = if chances.is_empty() {
            &[]
        } else {
            payoffs.river_payoffs.as_slice()
        };
        let boards = team.collect(live.len(), |k| {
            Mutex::new(RiverStreet {
                kernels: Kernels::new(&live[k], stride, false),
                state: State::new(&topology),
                strategy: vec![0.0; slab_len],
                cfv: vec![0.0; chances.len() * stride[0].max(stride[1])],
                value: Default::default(),
            })
        });
        let max_hands = hands[0].max(hands[1]);
        let (depth, actions) = chances.iter().fold((0, 0), |(d, a), (t, _)| {
            (d.max(t.max_depth), a.max(t.max_actions))
        });
        let workers = (0..team.members())
            .map(|_| RiverWorker {
                flat: Work::new(&topology),
                eval: EvalFrame::stack(depth, max_hands, actions),
                term: TermScratch::new(max_hands),
                opp: vec![0.0; max_hands],
            })
            .map(Mutex::new)
            .collect();
        Ok(Self {
            team,
            topology,
            decisions,
            chances: chances.len(),
            hands,
            boards,
            workers,
            averages: (0..team.members()).map(|_| Mutex::default()).collect(),
        })
    }

    /// Run `f(worker, river, street)` once per river card, spread over the team.
    fn for_each(&self, f: impl Fn(&mut RiverWorker, usize, &mut RiverStreet) + Sync) {
        self.team.run(self.boards.len(), &|m, k| {
            f(
                &mut self.workers[m].lock().expect(PANICKED),
                k,
                &mut self.boards[k].lock().expect(PANICKED),
            );
        });
    }

    /// One DCFR+ half-iteration of `upd` on every river, between the two phases of the turn's.
    fn update(&mut self, upd: usize, d: Discount, turn: &mut Turn) {
        let (t, n) = (&self.topology, self.chances);
        let (stride, reach) = (t.stride()[upd], &*turn);
        self.for_each(|w, _, s| {
            for c in 0..n {
                for p in 0..2 {
                    let reach = reach.work.external_reach(&reach.topology, upd, c, p);
                    w.flat.set_root_reach(t, &s.kernels, upd, c, p, reach);
                }
            }
            w.flat.traverse(t, &s.kernels, &mut s.state, upd, d);
            for (c, v) in s.cfv.chunks_exact_mut(stride).take(n).enumerate() {
                w.flat.root_values(t, &s.kernels, upd, c, v);
            }
        });
        // Average over the rivers. The members share the chance nodes, not the rivers, so every
        // sum runs in river order whatever the team size.
        let inv_k = 1.0 / self.boards.len() as f32;
        let boards: Vec<&[f32]> = self
            .boards
            .iter_mut()
            .map(|b| b.get_mut().expect(PANICKED).cfv.as_slice())
            .collect();
        let shares = &mut self.averages;
        let per_share = n.div_ceil(shares.len()).max(1);
        self.team.run(shares.len(), &|_, m| {
            let mut out = shares[m].lock().expect(PANICKED);
            out.clear();
            out.resize(per_share.min(n.saturating_sub(m * per_share)) * stride, 0.0);
            for (i, dst) in out.chunks_exact_mut(stride).enumerate() {
                let at = (m * per_share + i) * stride;
                for cfv in &boards {
                    for (x, v) in dst.iter_mut().zip(&cfv[at..at + stride]) {
                        *x += v * inv_k;
                    }
                }
            }
        });
        for (m, share) in shares.iter_mut().enumerate() {
            let share = share.get_mut().expect(PANICKED);
            for (i, v) in share.chunks_exact(stride).enumerate() {
                let c = m * per_share + i;
                turn.work.external_value(&turn.topology, upd, c).copy_from_slice(v);
            }
        }
    }

    /// Average the evaluations of all rivers into `batch`.
    fn average(&mut self, batch: &mut ChanceBatch) {
        let inv_k = 1.0 / self.boards.len() as f64;
        for (i, dst) in batch.value.iter_mut().enumerate() {
            dst.clear();
            for b in &mut self.boards {
                let v = &b.get_mut().expect(PANICKED).value[i];
                dst.resize(v.len(), 0.0);
                add_into(dst, v);
            }
            for v in dst.iter_mut() {
                *v *= inv_k;
            }
        }
    }

    /// Refresh [`RiverStreet::strategy`] from the traversal state.
    fn export(&mut self) {
        let (t, decisions) = (&self.topology, &self.decisions);
        self.for_each(|_, _, s| {
            for &(node, at, a, h) in decisions {
                let dst = &mut s.strategy[at..at + a * h];
                s.state.export(t, &s.kernels, node, h, dst);
            }
        });
    }

    /// Best response and average-strategy value of `target` for the exported strategies.
    fn evaluate(
        &mut self,
        chances: &[(&RiverTemplate, usize)],
        target: usize,
        payoffs: &TwoStreetPayoffs,
        vp: usize,
        rp: f64,
        batch: &mut ChanceBatch,
    ) {
        let o = 1 - target;
        let (h, ho, reach) = (self.hands[target], self.hands[o], &batch.reach[o]);
        self.for_each(|w, k, s| {
            let eng = &payoffs.river_payoffs[k];
            for v in &mut s.value {
                v.resize(chances.len() * h, 0.0);
            }
            let [br, ev] = &mut s.value;
            let outputs = br.chunks_exact_mut(h).zip(ev.chunks_exact_mut(h));
            for ((&(template, slab), src), (br, ev)) in
                chances.iter().zip(reach.chunks_exact(ho)).zip(outputs)
            {
                let opp = &mut w.opp[..ho];
                opp.copy_from_slice(src);
                for &i in eng.blocked(o) {
                    opp[i as usize] = 0.0;
                }
                if opp.iter().all(|&x| x == 0.0) {
                    br.fill(0.0);
                    ev.fill(0.0);
                    continue;
                }
                let ssum = &s.strategy[slab..slab + template.slab_len];
                br_and_ev_river(
                    template,
                    0,
                    ssum,
                    target,
                    opp,
                    eng,
                    vp,
                    rp,
                    &mut w.eval,
                    &mut w.term,
                    br,
                    ev,
                );
            }
        });
        self.average(batch);
    }

    fn into_strategies(self) -> Vec<Vec<f32>> {
        self.boards
            .into_iter()
            .map(|b| b.into_inner().expect(PANICKED).strategy)
            .collect()
    }
}

/// The turn street's iteration engine; its chance nodes are external leaves of the flat tree.
struct Turn {
    topology: Topology,
    kernels: Kernels,
    state: State,
    work: Work,
}

impl Turn {
    fn new(
        root: &TurnNode,
        g: &TurnGame,
        w: [&[f64]; 2],
        vp: usize,
        rp: f64,
    ) -> anyhow::Result<Self> {
        let p = g.payoffs;
        let hands = w.map(<[f64]>::len);
        let kernels = Kernels::from_matrices(
            hands,
            |i, j| p.eff_compat(i, j),
            p.all_in_win.as_ref().map(|(win, _)| win),
        );
        let mut forest = Forest::new(hands);
        forest.begin_tree();
        Self::flatten(root, g, &mut forest, &mut 0);
        let topology = Topology::new(forest, kernels.is_sweep(), vp, rp)?;
        let mut work = Work::new(&topology);
        for (player, w) in w.into_iter().enumerate() {
            let w: Vec<f32> = w.iter().map(|&x| x as f32).collect();
            for u in 0..2 {
                work.set_root_reach(&topology, &kernels, u, 0, player, &w);
            }
        }
        Ok(Self {
            state: State::new(&topology),
            topology,
            kernels,
            work,
        })
    }

    fn flatten(tn: &TurnNode, g: &TurnGame, f: &mut Forest, chances: &mut usize) -> Kid {
        let TurnGame { pot, rake, cap, .. } = *g;
        match tn {
            TurnNode::Fold { folder, c0, c1 } => Kid::Fold(
                [0, 1].map(|t| turn_fold_payoff(*folder, *c0, *c1, t, pot, rake, cap) as f32),
            ),
            TurnNode::AllInShowdown { c_turn } => {
                let half = 0.5 * (pot - rake_amount(pot + 2.0 * c_turn, rake, cap));
                Kid::Showdown(half as f32, (half + c_turn) as f32)
            }
            TurnNode::RiverChance { .. } => {
                *chances += 1;
                Kid::External(*chances - 1)
            }
            TurnNode::Decision { node, children } => {
                let id = f.add(node.player, children.len(), node.model.as_deref());
                for (j, c) in children.iter().enumerate() {
                    let kid = Self::flatten(c, g, f, chances);
                    f.set_kid(id, j, kid);
                }
                Kid::Decision(id)
            }
        }
    }

    /// Copy the strategy sums back into the turn tree.
    fn export(&self, tn: &mut TurnNode, next: &mut usize) {
        if let TurnNode::Decision { node, children } = tn {
            let h = node.hands;
            self.state.export(
                &self.topology,
                &self.kernels,
                *next,
                h,
                &mut node.strategy_sum,
            );
            *next += 1;
            for c in children {
                self.export(c, next);
            }
        }
    }
}

struct TwoStreetScratch {
    eval: Vec<EvalFrame>,
    term: TermScratch,
    batch: ChanceBatch,
    /// Per-player root buffers (counterfactual values / best response, average value).
    out: [Vec<f64>; 2],
    ev: [Vec<f64>; 2],
}

impl TwoStreetScratch {
    fn new(n0: usize, n1: usize, max_depth: usize, max_actions: usize) -> Self {
        let max_hands = n0.max(n1);
        let per_player = || [vec![0.0; n0], vec![0.0; n1]];
        Self {
            eval: EvalFrame::stack(max_depth, max_hands, max_actions),
            term: TermScratch::new(max_hands),
            batch: ChanceBatch::default(),
            out: per_player(),
            ev: per_player(),
        }
    }
}

/// Fixed quantities of the turn game being solved.
#[derive(Clone, Copy)]
struct TurnGame<'a> {
    pot: f64,
    rake: f64,
    cap: f64,
    payoffs: &'a TwoStreetPayoffs,
}
impl TurnGame<'_> {
    /// Write a fold / turn all-in leaf value; returns `false` for non-leaf nodes.
    fn leaf_into(
        &self,
        tn: &TurnNode,
        target: usize,
        opp: &[f64],
        term: &mut TermScratch,
        out: &mut [f64],
    ) -> bool {
        let Self {
            pot,
            rake,
            cap,
            payoffs,
        } = *self;
        match *tn {
            TurnNode::Fold { folder, c0, c1 } => {
                payoffs.turn_fold_into(folder, c0, c1, target, opp, pot, rake, cap, term, out);
            }
            TurnNode::AllInShowdown { c_turn } => {
                payoffs.turn_all_in_into(c_turn, target, opp, pot, rake, cap, term, out);
            }
            _ => return false,
        }
        true
    }
}

/// Threads for one interactive solve. Inside an outer Rayon loop (benchmarks, batch reviews), which
/// already uses every core, that is just the calling one.
fn river_team_size(k_rivers: usize) -> usize {
    if k_rivers < 8 || rayon::current_thread_index().is_some() {
        return 1;
    }
    // Measured: a member needs about three rivers per step to pay for itself, and the second
    // hardware thread of a core adds nothing to these arithmetic-bound kernels.
    let threads = rayon::current_num_threads();
    let cores = (threads / 2).max(threads.min(4));
    cores.min(k_rivers / 3)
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

/// Best response (`br`) and average-strategy value (`ev`) of `target` on one river branch.
#[allow(clippy::too_many_arguments)]
fn br_and_ev_river(
    tmpl: &RiverTemplate,
    node_idx: usize,
    ssum_slab: &[f32],
    target: usize,
    opp: &[f64],
    eng: &PayoffEngine,
    vp: usize,
    rp: f64,
    frames: &mut [EvalFrame],
    term: &mut TermScratch,
    br: &mut [f64],
    ev: &mut [f64],
) {
    let node = &tmpl.nodes[node_idx];
    if node.kind != 0 {
        flat_terminal_into(node, target, opp, eng, term, br);
        ev.copy_from_slice(br);
        return;
    }
    let (frame, rest) = frames.split_first_mut().unwrap();
    let EvalFrame {
        avg,
        sums,
        reach,
        br: cbr,
        ev: cev,
        best,
    } = frame;
    let a = node.num_actions as usize;
    let h = node.hands as usize;
    let off = node.slab_off as usize;
    let player = node.player as usize;
    let fc = node.first_child as usize;
    let children = &tmpl.children[fc..fc + a];
    let model =
        (node.model_idx != u16::MAX).then(|| tmpl.models[node.model_idx as usize].as_slice());
    let ssum = &ssum_slab[off..off + h * a];
    flat_average_into(ssum, a, h, player, model, rp, vp, avg, sums);
    let len = br.len();
    let (cbr, cev) = (&mut cbr[..len], &mut cev[..len]);
    if player != target {
        br.fill(0.0);
        ev.fill(0.0);
        for (&c, avg_j) in children.iter().zip(avg.chunks_exact(h)) {
            let cr = &mut reach[..h];
            if child_reach(opp, avg_j, cr) {
                br_and_ev_river(
                    tmpl, c as usize, ssum_slab, target, cr, eng, vp, rp, rest, term, cbr, cev,
                );
                add_into(br, cbr);
                add_into(ev, cev);
            }
        }
        return;
    }
    let mut own = OwnNode {
        best: &mut best[..len],
        model: model.filter(|_| rp > 0.0 && target == vp),
        rp,
    };
    own.start(br, ev);
    let mut start = 0;
    if let [c0, c1, ..] = *children {
        let (fold, show) = (&tmpl.nodes[c0 as usize], &tmpl.nodes[c1 as usize]);
        if fold.kind == 1 && show.kind == 2 {
            // Fold and call face the same opponent reach: one sweep yields both.
            let mult = if target == 0 { fold.k0 } else { fold.k1 };
            eng.fold_and_showdown_into(target, opp, mult, show.k0, show.k1, cbr, cev, term);
            own.add(0, &avg[..h], cbr, cbr, br, ev);
            own.add(1, &avg[h..2 * h], cev, cev, br, ev);
            start = 2;
        }
    }
    for (j, &c) in children.iter().enumerate().skip(start) {
        br_and_ev_river(
            tmpl, c as usize, ssum_slab, target, opp, eng, vp, rp, rest, term, cbr, cev,
        );
        own.add(j, &avg[j * h..(j + 1) * h], cbr, cev, br, ev);
    }
    own.finish(br);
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
        let k = match self.config.river_runouts {
            0 => 48,
            k => k,
        };
        self.solve_with_team(
            river_team_size(k),
            board4,
            oop,
            ip,
            pot,
            stack,
            acting,
            c0,
            c1,
            checks,
            raises,
            must,
            rake,
            cap,
            rnr,
            bias,
            unopened,
        )
    }

    /// The result is bit-identical for every `members >= 1`.
    #[allow(clippy::too_many_arguments)]
    fn solve_with_team(
        &self,
        members: usize,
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
        // 48 = the most river cards a turn board can have.
        Team::with(members, 48, |team| {
            self.solve_on(
                team, board4, oop, ip, pot, stack, acting, c0, c1, checks, raises, must, rake, cap,
                rnr, bias, unopened,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_on(
        &self,
        team: &Team,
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

        let mut slab_len = 0;
        root.assign_slabs(&mut slab_len);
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
            team,
        )?;
        let mut scratch = TwoStreetScratch::new(oc.len(), ic.len(), max_depth, max_actions);

        // Exact game probability norm: sum_{i,j} w0[i] * w1[j] * eff_compat[i, j].
        payoffs.eff_compat_mul_into(0, &w1, &mut scratch.out[0], &mut scratch.term);
        let norm: f64 = w0.iter().zip(&scratch.out[0]).map(|(a, b)| a * b).sum();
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

        let mut streets = RiverStreets::new(&root, &payoffs, slab_len, team, vp, rp)?;
        let game = TurnGame {
            pot,
            rake,
            cap,
            payoffs: &payoffs,
        };
        let weights = [w0.as_slice(), w1.as_slice()];
        let mut turn = Turn::new(&root, &game, weights, vp, rp)?;
        let TurnNode::Decision { node, children } = &root else {
            unreachable!("turn root is always a Decision node")
        };
        let mut root_ev = vec![0.0; node.hands * children.len()];
        let mut ev0 = pot * 0.5;
        let mut ev1 = pot * 0.5;
        let mut exploit = f64::INFINITY;
        let mut pct = f64::INFINITY;
        let mut iters = 0usize;
        let c = &self.config;
        let mut schedule = Schedule::new(c.dcfr_alpha, c.dcfr_beta, c.dcfr_gamma);
        for t in 1..=self.config.iterations {
            iters = t;
            let d = schedule.at(t);
            for upd in 0..2 {
                let Turn {
                    topology,
                    kernels,
                    state,
                    work,
                } = &mut turn;
                work.down(topology, kernels, state, upd);
                streets.update(upd, d, &mut turn);
                let Turn {
                    topology,
                    kernels,
                    state,
                    work,
                } = &mut turn;
                work.up(topology, kernels, state, upd, d);
            }
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            let hit_budget = elapsed >= self.config.time_budget_ms as f64;
            let should_check = t == self.config.iterations
                || hit_budget
                || (self.config.target_exploitability_pct > 0.0
                    && t % self.config.check_every.max(1) == 0);
            if should_check {
                turn.export(&mut root, &mut 0);
                streets.export();
                let (b0, b1, e0, e1) = Self::exploitability(
                    &root,
                    weights,
                    &game,
                    norm,
                    vp,
                    rp,
                    &mut scratch,
                    &mut streets,
                    &mut root_ev,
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

        if iters == 0 {
            // Zero iterations: still report the uniform strategy's action values.
            Self::exploitability(
                &root,
                weights,
                &game,
                norm,
                vp,
                rp,
                &mut scratch,
                &mut streets,
                &mut root_ev,
            );
        }
        let safety = if rp > 0.0 {
            Self::evaluate(
                &root,
                vp,
                weights,
                &game,
                vp,
                0.0,
                &mut scratch,
                &mut streets,
                None,
            );
            let val = weights[vp]
                .iter()
                .zip(&scratch.out[vp])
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
        let mut opp_cm = vec![0.0; avg.len()];
        payoffs.eff_compat_mul_into(acting, weights[vp], &mut opp_cm, &mut scratch.term);
        let evs = root_action_evs(&root_ev, &opp_cm);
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
            river_strategy: streets.into_strategies(),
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
        // One flat river template is shared by all K rivers.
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
        TurnNode::RiverChance { template, slab: 0 }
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
                target, pot, stack, n0, n1, k_rivers, rake, cap, vp, bias, unopened, modeled,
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

    /// Record the opponent's average-strategy reaches at every river chance node.
    #[allow(clippy::too_many_arguments)]
    fn collect_average(
        tn: &TurnNode,
        target: usize,
        opp: &[f64],
        vp: usize,
        rp: f64,
        frames: &mut [EvalFrame],
        batch: &mut ChanceBatch,
    ) {
        match tn {
            TurnNode::RiverChance { .. } => {
                batch.record(1 - target, opp);
                batch.cursor += 1;
            }
            TurnNode::Decision { node, children } if node.player == target => {
                for child in children {
                    Self::collect_average(child, target, opp, vp, rp, frames, batch);
                }
            }
            TurnNode::Decision { node, children } => {
                let (frame, rest) = frames.split_first_mut().unwrap();
                let h = node.hands;
                let EvalFrame {
                    avg, sums, reach, ..
                } = frame;
                RiverDCFRSolver::average_into(node, rp, vp, avg, sums);
                for (child, avg_j) in children.iter().zip(avg.chunks_exact(h)) {
                    let cr = &mut reach[..h];
                    if child_reach(opp, avg_j, cr) {
                        Self::collect_average(child, target, cr, vp, rp, rest, batch);
                    } else {
                        batch.cursor += child.chance_count();
                    }
                }
            }
            _ => {}
        }
    }

    /// Best response and average-strategy value of `target` over the whole game, left in
    /// `scratch.out[target]` / `scratch.ev[target]`. `root_ev` receives the root's per-action
    /// average values (action-major) when `target` acts there.
    #[allow(clippy::too_many_arguments)]
    fn evaluate(
        root: &TurnNode,
        target: usize,
        w: [&[f64]; 2],
        g: &TurnGame,
        vp: usize,
        rp: f64,
        scratch: &mut TwoStreetScratch,
        streets: &mut RiverStreets<'_>,
        root_ev: Option<&mut [f64]>,
    ) {
        let opp_w = w[1 - target];
        let TwoStreetScratch {
            eval,
            term,
            batch,
            out,
            ev,
            ..
        } = scratch;
        let mut chances = Vec::new();
        root.chances(&mut chances);
        if !chances.is_empty() {
            batch.reset(chances.len(), [w[0].len(), w[1].len()]);
            Self::collect_average(root, target, opp_w, vp, rp, eval, batch);
            streets.evaluate(&chances, target, g.payoffs, vp, rp, batch);
            batch.cursor = 0;
        }
        let (br, ev) = (&mut out[target], &mut ev[target]);
        Self::br_and_ev(
            root, target, opp_w, g, vp, rp, eval, term, batch, br, ev, root_ev,
        );
    }

    /// Turn-street part of [`Self::evaluate`]; river chance values come from `batch`.
    #[allow(clippy::too_many_arguments)]
    fn br_and_ev(
        tn: &TurnNode,
        target: usize,
        opp: &[f64],
        g: &TurnGame,
        vp: usize,
        rp: f64,
        frames: &mut [EvalFrame],
        term: &mut TermScratch,
        batch: &mut ChanceBatch,
        br: &mut [f64],
        ev: &mut [f64],
        mut root_ev: Option<&mut [f64]>,
    ) {
        if g.leaf_into(tn, target, opp, term, br) {
            ev.copy_from_slice(br);
            return;
        }
        let TurnNode::Decision { node, children } = tn else {
            let at = batch.take(br.len());
            br.copy_from_slice(&batch.value[0][at.clone()]);
            ev.copy_from_slice(&batch.value[1][at]);
            return;
        };
        let (frame, rest) = frames.split_first_mut().unwrap();
        let EvalFrame {
            avg,
            sums,
            reach,
            br: cbr,
            ev: cev,
            best,
        } = frame;
        let h = node.hands;
        let len = br.len();
        let (cbr, cev) = (&mut cbr[..len], &mut cev[..len]);
        RiverDCFRSolver::average_into(node, rp, vp, avg, sums);
        if node.player != target {
            br.fill(0.0);
            ev.fill(0.0);
            for (child, avg_j) in children.iter().zip(avg.chunks_exact(h)) {
                let cr = &mut reach[..h];
                if child_reach(opp, avg_j, cr) {
                    Self::br_and_ev(
                        child, target, cr, g, vp, rp, rest, term, batch, cbr, cev, None,
                    );
                    add_into(br, cbr);
                    add_into(ev, cev);
                } else {
                    batch.cursor += child.chance_count();
                }
            }
            return;
        }
        let mut own = OwnNode {
            best: &mut best[..len],
            model: node.model.as_deref().filter(|_| rp > 0.0 && target == vp),
            rp,
        };
        own.start(br, ev);
        for (j, (child, avg_j)) in children.iter().zip(avg.chunks_exact(h)).enumerate() {
            Self::br_and_ev(
                child, target, opp, g, vp, rp, rest, term, batch, cbr, cev, None,
            );
            own.add(j, avg_j, cbr, cev, br, ev);
            if let Some(out) = root_ev.as_deref_mut() {
                out[j * h..(j + 1) * h].copy_from_slice(cev);
            }
        }
        own.finish(br);
    }

    /// `(br0, br1, ev0, ev1)` of the average strategies, normalised by `norm`; also fills the
    /// acting player's per-action root values.
    #[allow(clippy::too_many_arguments)]
    fn exploitability(
        root: &TurnNode,
        w: [&[f64]; 2],
        g: &TurnGame,
        norm: f64,
        vp: usize,
        rp: f64,
        scratch: &mut TwoStreetScratch,
        streets: &mut RiverStreets<'_>,
        root_ev: &mut [f64],
    ) -> (f64, f64, f64, f64) {
        let acting = 1 - vp;
        let mut r = [[0.0; 2]; 2];
        for t in 0..2 {
            let capture = (t == acting).then_some(&mut *root_ev);
            Self::evaluate(root, t, w, g, vp, rp, scratch, streets, capture);
            let dot = |v: &[f64]| w[t].iter().zip(v).map(|(a, b)| a * b).sum::<f64>() / norm;
            r[t] = [dot(&scratch.out[t]), dot(&scratch.ev[t])];
        }
        (r[0][0], r[1][0], r[0][1], r[1][1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subgame_cfr::DepthFrame;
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
        assert!(
            has_flush,
            "stratified 12 rivers must include flush-completing spades"
        );
        assert!(
            has_pair,
            "stratified 12 rivers must include board-pairing cards"
        );
        assert!(
            has_brick,
            "stratified 12 rivers must include offsuit bricks"
        );

        let exact0 = select_stratified_rivers(&board, 0);
        let exact44 = select_stratified_rivers(&board, 44);
        assert_eq!(exact0.len(), 48);
        assert_eq!(exact0, exact44);
    }

    #[test]
    fn two_street_exact_44_and_sampled_12_core_invariants() {
        let board = [card("As"), card("9s"), card("4d"), card("2c")];
        let oop = HandRange::from_notation("AA,99,AQs,AJs,KQs,QJs,76s,KK,QQ,JTs", board).unwrap();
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
            assert_eq!(
                nuts_fold, 0.0,
                "runouts={runouts}: quads folded {nuts_fold}"
            );

            let (dead_s, _) = res.combo_decision(combo("3s", "4d")).unwrap();
            let dead_call = dead_s
                .iter()
                .find(|(k, _)| k == "call")
                .map_or(0.0, |x| x.1);
            assert_eq!(
                dead_call, 0.0,
                "runouts={runouts}: dead hand called {dead_call}"
            );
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
        let agg0 = no_rake
            .aggregate_strategy()
            .get("call")
            .copied()
            .unwrap_or(0.0);
        let agg8 = high_rake
            .aggregate_strategy()
            .get("call")
            .copied()
            .unwrap_or(0.0);
        assert!(
            agg8 <= agg0 + 0.005,
            "Higher rake must not increase turn calls: 0%={agg0:.4}, 8%={agg8:.4}"
        );
    }

    #[test]
    fn two_street_sampled_12_approximates_exact_44_closely() {
        let board = [card("As"), card("9s"), card("4d"), card("2c")];
        let oop = HandRange::from_notation("AA,99,AQs,AJs,KQs,QJs,87s,KK,QQ,JTs", board).unwrap();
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
        let set_call = set_s.iter().find(|(k, _)| k == "call").map_or(0.0, |x| x.1);
        assert!(
            set_call > 0.99,
            "Top set must call turn all-in, got {set_call}"
        );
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
            0,
            0.0,
            0.0,
            pot,
            stack,
            0,
            0,
            oc.len(),
            ic.len(),
            rivers.len(),
            0.0,
            0.0,
            1,
            None,
            None,
            &mut modeled,
        );
        let (max_depth, max_actions, has_all_in) = root_ref.stats();
        let payoffs_ref = Team::with(3, 48, |team| {
            TwoStreetPayoffs::build(&board, &oc, &ic, rivers, 0, has_all_in, false, team).unwrap()
        });
        let mut slab_len = 0;
        root_ref.assign_slabs(&mut slab_len);
        let templates: Vec<(RiverTemplate, usize)> = {
            let mut chances = Vec::new();
            root_ref.chances(&mut chances);
            chances.into_iter().map(|(t, s)| (t.clone(), s)).collect()
        };
        Team::with(1, 48, |team| {
            let mut streets =
                RiverStreets::new(&root_ref, &payoffs_ref, slab_len, team, 1, 0.0).unwrap();
            let mut regrets = vec![vec![0.0f32; slab_len]; 12];
            let mut scratch = TwoStreetScratch::new(oc.len(), ic.len(), max_depth, max_actions);
            let mut river_frames: Vec<DepthFrame> = (0..max_depth)
                .map(|_| DepthFrame::new(oc.len().max(ic.len()), max_actions))
                .collect();
            let mut turn_frames: Vec<DepthFrame> = (0..max_depth)
                .map(|_| DepthFrame::new(oc.len().max(ic.len()), max_actions))
                .collect();
            let mut river_term = TermScratch::new(oc.len().max(ic.len()));
            payoffs_ref.eff_compat_mul_into(0, &w1, &mut scratch.out[0], &mut scratch.term);
            let norm: f64 = w0.iter().zip(&scratch.out[0]).map(|(a, b)| a * b).sum();
            let game = TurnGame {
                pot,
                rake: 0.0,
                cap: 0.0,
                payoffs: &payoffs_ref,
            };
            let weights = [w0.as_slice(), w1.as_slice()];
            for t in 1..=160 {
                let ta = (t as f64).powf(cfg.dcfr_alpha);
                let params = TraverseParams {
                    pos: ta / (ta + 1.0),
                    neg: 0.0,
                    sd: (t as f64 / (t as f64 + 1.0)).powf(cfg.dcfr_gamma),
                    vp: 1,
                    rp: 0.0,
                };
                for upd in 0..2 {
                    let hands = [oc.len(), ic.len()];
                    let h = hands[upd];
                    let rivers = |batch: &mut ChanceBatch| {
                        batch.value[0].clear();
                        batch.value[0].resize(templates.len() * h, 0.0);
                        for (k, eng) in payoffs_ref.river_payoffs.iter().enumerate() {
                            let street = streets.boards[k].get_mut().unwrap();
                            for (c, (template, slab)) in templates.iter().enumerate() {
                                let masked = [0, 1].map(|p| {
                                    let mut r =
                                        batch.reach[p][c * hands[p]..(c + 1) * hands[p]].to_vec();
                                    for &i in eng.blocked(p) {
                                        r[i as usize] = 0.0;
                                    }
                                    r
                                });
                                let range = *slab..slab + template.slab_len;
                                let mut out = vec![0.0; h];
                                traverse_river_sweep(
                                    template,
                                    0,
                                    &mut regrets[k][range.clone()],
                                    &mut street.strategy[range],
                                    upd,
                                    &masked[0],
                                    &masked[1],
                                    eng,
                                    params.pos,
                                    params.neg,
                                    params.sd,
                                    1,
                                    0.0,
                                    &mut river_frames,
                                    &mut river_term,
                                    &mut out,
                                );
                                for (v, x) in batch.value[0][c * h..].iter_mut().zip(&out) {
                                    *v += x / 12.0;
                                }
                            }
                        }
                    };
                    update(
                        &mut root_ref,
                        upd,
                        weights,
                        &game,
                        &params,
                        &mut turn_frames,
                        &mut scratch,
                        rivers,
                    );
                }
            }
            let mut root_ev = vec![0.0; oc.len() * 8];
            let (b0, b1, e0, e1) = TurnTwoStreetSolver::exploitability(
                &root_ref,
                weights,
                &game,
                norm,
                1,
                0.0,
                &mut scratch,
                &mut streets,
                &mut root_ev,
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
        });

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

    struct TraverseParams {
        pos: f64,
        neg: f64,
        sd: f64,
        vp: usize,
        rp: f64,
    }

    // The original recursive `f64` traversals, kept as the reference for the flat kernels.

    /// One DCFR+ half-iteration: update `upd`'s regrets everywhere and leave `upd`'s root
    /// counterfactual values in `scratch.out[upd]`. `rivers` updates the river streets for the
    /// recorded reaches and stores their average values in the batch.
    #[allow(clippy::too_many_arguments)]
    fn update(
        root: &mut TurnNode,
        upd: usize,
        w: [&[f64]; 2],
        g: &TurnGame,
        p: &TraverseParams,
        frames: &mut [DepthFrame],
        scratch: &mut TwoStreetScratch,
        rivers: impl FnOnce(&mut ChanceBatch),
    ) {
        let TwoStreetScratch {
            term, batch, out, ..
        } = scratch;
        let n = root.chance_count();
        if n > 0 {
            batch.reset(n, [w[0].len(), w[1].len()]);
            collect_current(root, w[0], w[1], p, frames, batch);
            rivers(batch);
            batch.cursor = 0;
        }
        traverse(
            root,
            upd,
            w[0],
            w[1],
            g,
            p,
            frames,
            term,
            batch,
            &mut out[upd],
        );
    }

    /// Record the reaches with which the current strategies enter every river chance node.
    fn collect_current(
        tn: &TurnNode,
        r0: &[f64],
        r1: &[f64],
        p: &TraverseParams,
        frames: &mut [DepthFrame],
        batch: &mut ChanceBatch,
    ) {
        match tn {
            TurnNode::RiverChance { .. } => {
                batch.record(0, r0);
                batch.record(1, r1);
                batch.cursor += 1;
            }
            TurnNode::Decision { node, children } => {
                let (frame, rest) = frames.split_first_mut().unwrap();
                let h = node.hands;
                let DepthFrame {
                    c,
                    eff,
                    sums,
                    child_reach: cr,
                    ..
                } = frame;
                let has_rnr = RiverDCFRSolver::current_into(node, p.rp, p.vp, c, eff, sums);
                let eff = if has_rnr { eff } else { c };
                for (child, ej) in children.iter().zip(eff.chunks_exact(h)) {
                    let cr = &mut cr[..h];
                    if node.player == 0 {
                        child_reach(r0, ej, cr);
                        collect_current(child, cr, r1, p, rest, batch);
                    } else {
                        child_reach(r1, ej, cr);
                        collect_current(child, r0, cr, p, rest, batch);
                    }
                }
            }
            _ => {}
        }
    }

    /// Turn-street part of an update; river chance values come from `batch`.
    #[allow(clippy::too_many_arguments)]
    fn traverse(
        tn: &mut TurnNode,
        upd: usize,
        r0: &[f64],
        r1: &[f64],
        g: &TurnGame,
        p: &TraverseParams,
        frames: &mut [DepthFrame],
        term: &mut TermScratch,
        batch: &mut ChanceBatch,
        out: &mut [f64],
    ) {
        if g.leaf_into(tn, upd, if upd == 0 { r1 } else { r0 }, term, out) {
            return;
        }
        match tn {
            TurnNode::Fold { .. } | TurnNode::AllInShowdown { .. } => unreachable!("leaf"),
            TurnNode::RiverChance { .. } => {
                let at = batch.take(out.len());
                out.copy_from_slice(&batch.value[0][at]);
            }
            TurnNode::Decision { node, children } => {
                let (frame, rest) = frames.split_first_mut().unwrap();
                let a = children.len();
                let h = node.hands;
                let has_rnr = RiverDCFRSolver::current_into(
                    node,
                    p.rp,
                    p.vp,
                    &mut frame.c,
                    &mut frame.eff,
                    &mut frame.sums,
                );
                let eff = if has_rnr { &frame.eff } else { &frame.c };
                if node.player == upd {
                    let reach = if upd == 0 { r0 } else { r1 };
                    for (j, child) in children.iter_mut().enumerate() {
                        let val_j = &mut frame.action_vals[j * h..(j + 1) * h];
                        let cr = &mut frame.child_reach[..h];
                        child_reach(reach, &eff[j * h..(j + 1) * h], cr);
                        let (r0, r1): (&[f64], &[f64]) = if upd == 0 { (cr, r1) } else { (r0, cr) };
                        traverse(child, upd, r0, r1, g, p, rest, term, batch, val_j);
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
                    if p.neg == 0.0 {
                        for j in 0..a {
                            let reg = &mut node.regret[j * h..(j + 1) * h];
                            let ssum = &mut node.strategy_sum[j * h..(j + 1) * h];
                            let vj = &frame.action_vals[j * h..(j + 1) * h];
                            let cj = &frame.c[j * h..(j + 1) * h];
                            for i in 0..h {
                                reg[i] = (reg[i] * p.pos + (vj[i] - cv[i])).max(0.0);
                                ssum[i] = ssum[i] * p.sd + reach[i] * cj[i];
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
                                    r * (if r > 0.0 { p.pos } else { p.neg }) + (vj[i] - cv[i]);
                                ssum[i] = ssum[i] * p.sd + reach[i] * cj[i];
                            }
                        }
                    }
                } else {
                    let opp_reach = if node.player == 0 { r0 } else { r1 };
                    let child_out = &mut frame.child_out[..out.len()];
                    out.fill(0.0);
                    for (j, child) in children.iter_mut().enumerate() {
                        let cr = &mut frame.child_reach[..h];
                        let any = child_reach(opp_reach, &eff[j * h..(j + 1) * h], cr);
                        // Only leaves are pruned on zero reach: decision nodes must still be
                        // visited so their regrets and strategy sums keep discounting exactly.
                        let leaf = matches!(
                            child,
                            TurnNode::Fold { .. } | TurnNode::AllInShowdown { .. }
                        );
                        if !any && leaf {
                            continue;
                        }
                        let (r0, r1): (&[f64], &[f64]) =
                            if node.player == 0 { (cr, r1) } else { (r0, cr) };
                        traverse(child, upd, r0, r1, g, p, rest, term, batch, child_out);
                        add_into(out, child_out);
                    }
                }
            }
        }
    }

    /// The original recursive `f64` river traversal, kept as the reference for the flat kernels.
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
                            rest, term, val_j,
                        );
                    } else {
                        traverse_river_sweep(
                            tmpl, cid, reg_slab, ssum_slab, upd, r0, cr, eng, pos, neg, sd, vp, rp,
                            rest, term, val_j,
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
                if !any_nz && cnode.kind != 0 {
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
                        rest, term, dst,
                    );
                } else {
                    traverse_river_sweep(
                        tmpl, cid, reg_slab, ssum_slab, upd, r0, cr, eng, pos, neg, sd, vp, rp,
                        rest, term, dst,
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

    /// Parallel river branches must not change a single bit of the result, for the dense kernels,
    /// the `f64` sweep (> 64 combos), rake, all-ins and RNR.
    #[test]
    fn worker_count_never_changes_the_result() {
        let board = [card("Js"), card("9s"), card("5d"), card("2c")];
        let oop = HandRange::from_notation("22+,A2s+,K9s+,QTs+,JTs,T9s,ATo+,KJo+", board).unwrap();
        let ip = HandRange::from_notation("55+,A8s+,KTs+,QJs,AJo+,KQo", board).unwrap();
        let bias: BTreeMap<String, f64> = [("fold", 0.7), ("call", 0.2), ("raise", 0.1)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        for (combos, rivers, stack, c0, acting, rnr) in [
            (50, 12, 80.0, 0.0, 0, 0.0),
            (30, 0, 25.0, 10.0, 1, 0.0),
            (80, 9, 60.0, 0.0, 0, 0.5),
        ] {
            let solver = TurnTwoStreetSolver::new(TurnTwoStreetConfig {
                river_runouts: rivers,
                max_combos_per_side: combos,
                iterations: 25,
                check_every: 10,
                target_exploitability_pct: 1e-9,
                time_budget_ms: 600_000,
                ..Default::default()
            });
            let run = |workers: usize| {
                let (r, t) = solver
                    .solve_with_team(
                        workers,
                        &board,
                        &oop,
                        &ip,
                        20.0,
                        stack,
                        acting,
                        c0,
                        0.0,
                        0,
                        usize::from(c0 > 0.0),
                        None,
                        0.05,
                        2.0,
                        rnr,
                        Some(&bias),
                        None,
                    )
                    .unwrap();
                let turn = t.turn_average_strategy(&[0]);
                (
                    r.root_strategy,
                    r.root_action_evs,
                    [r.oop_ev, r.ip_ev, r.exploitability_chips],
                    r.gto_safety_exploitability_pct,
                    turn,
                )
            };
            let serial = run(1);
            for workers in [2, 7] {
                assert_eq!(serial, run(workers), "{combos} combos, {workers} workers");
            }
        }
    }
}
