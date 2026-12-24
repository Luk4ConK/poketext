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
        model_strategy, prepare_range_items, purify_dominated_root, saxpy_mat_into, DepthFrame,
        Node, PayoffEngine, RiverDCFRSolver, RiverSolveResult, RiverSolverConfig, TermScratch,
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
        branches: Vec<Node>,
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
            TurnNode::RiverChance { branches } => {
                let mut max_d = 0usize;
                let mut max_a = 0usize;
                if let Some(first) = branches.first() {
                    let (d, a) = first.max_depth_and_actions();
                    max_d = d;
                    max_a = a;
                }
                (max_d, max_a, false)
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
            TurnNode::RiverChance { branches } => {
                let rnode = branches.get(branch_ix)?;
                (rnode.kind == 0)
                    .then(|| (rnode.actions.clone(), node_avg_strategy(rnode, self.vp, self.rp)))
            }
            _ => None,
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

struct TwoStreetPayoffs {
    rivers: Vec<Card>,
    inv_k: f64,
    is_exact_full: bool,
    turn_compat: PayoffEngine,
    oop_b: Vec<f64>,
    ip_b: Vec<f64>,
    river_payoffs: Vec<PayoffEngine>,
    /// Weighted exact-44-card win matrix `win_eff[i,j] = eff_compat[i,j] * win_44[i,j]` and its
    /// transpose, built only when the turn tree contains an `AllInShowdown` leaf.
    all_in_win: Option<(Matrix, Matrix)>,
    /// Unweighted exact-44-card payoff engine for `purify_dominated_root` when facing a bet.
    exact_turn_payoff: Option<PayoffEngine>,
}

impl TwoStreetPayoffs {
    fn build(
        board4: &[Card],
        oc: &[Combo],
        ic: &[Combo],
        rivers: Vec<Card>,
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

        // Build exact 44-card expected win matrix if needed for turn all-ins or root purification.
        let (all_in_win, exact_turn_payoff) = if need_all_in || need_purify {
            let o_masks: Vec<u64> = oc.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
            let i_masks: Vec<u64> = ic.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
            let o_slots: Vec<(u8, u8)> = oc
                .iter()
                .map(|c| (card_to_slot[c.0 as usize], card_to_slot[c.1 as usize]))
                .collect();
            let i_slots: Vec<(u8, u8)> = ic
                .iter()
                .map(|c| (card_to_slot[c.0 as usize], card_to_slot[c.1 as usize]))
                .collect();

            let mut raw_compat = if need_purify {
                vec![0.0; n0 * n1]
            } else {
                Vec::new()
            };
            let mut raw_win = if need_purify {
                vec![0.0; n0 * n1]
            } else {
                Vec::new()
            };
            let mut eff_win = if need_all_in {
                vec![0.0; n0 * n1]
            } else {
                Vec::new()
            };
            let k_f = k as f64;
            for i in 0..n0 {
                let om = o_masks[i];
                let a_scores = &s0_all[i][..nr];
                let (o0, o1) = o_slots[i];
                let o_cnt = u32::from(o0 != u8::MAX) + u32::from(o1 != u8::MAX && o1 != o0);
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
                    let (i0, i1) = i_slots[j];
                    let i_cnt = u32::from(i0 != u8::MAX) + u32::from(i1 != u8::MAX && i1 != i0);
                    diff += o_cnt as i32 - i_cnt as i32;
                    let cnt = (nr as u32).saturating_sub(o_cnt + i_cnt);
                    let w44 = if cnt > 0 {
                        diff as f64 / cnt as f64
                    } else {
                        0.0
                    };
                    let idx = i * n1 + j;
                    if need_purify {
                        raw_compat[idx] = 1.0;
                        raw_win[idx] = w44;
                    }
                    if need_all_in {
                        let eff_c = if is_exact_full {
                            44.0 / 48.0
                        } else {
                            (k_f - bi - ip_b[j]).max(0.0) * inv_k
                        };
                        eff_win[idx] = eff_c * w44;
                    }
                }
            }
            let ai = if need_all_in {
                let m = Matrix {
                    rows: n0,
                    cols: n1,
                    data: eff_win,
                };
                let mt = m.transpose();
                Some((m, mt))
            } else {
                None
            };
            let exact_p = if need_purify {
                Some(PayoffEngine::from_matrices(
                    oc,
                    ic,
                    Matrix {
                        rows: n0,
                        cols: n1,
                        data: raw_compat,
                    },
                    Matrix {
                        rows: n0,
                        cols: n1,
                        data: raw_win,
                    },
                ))
            } else {
                None
            };
            (ai, exact_p)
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
            all_in_win,
            exact_turn_payoff,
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

struct TwoStreetScratch {
    frames: Vec<DepthFrame>,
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
        let frames = (0..max_depth.max(1))
            .map(|_| DepthFrame::new(max_hands, max_actions.max(1)))
            .collect();
        Self {
            frames,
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
        let river_builder = RiverDCFRSolver::new(RiverSolverConfig {
            bet_sizes_pot: self.config.river_bet_sizes_pot.clone(),
            raise_sizes_pot: self.config.river_raise_sizes_pot.clone(),
            include_all_in: self.config.include_all_in,
            all_in_spr_threshold: self.config.river_all_in_spr_threshold,
            max_raises: self.config.river_max_raises,
            ..Default::default()
        });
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
            &river_builder,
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
                &mut scratch.frames,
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
                &mut scratch.frames,
                &mut scratch.term,
                &mut scratch.masked_r0,
                &mut scratch.masked_r1,
                &mut scratch.branch_out,
                &mut scratch.root_out1,
            );
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            if t % self.config.check_every.max(1) == 0
                || t == self.config.iterations
                || elapsed >= self.config.time_budget_ms as f64
            {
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
                if pct <= self.config.target_exploitability_pct
                    || elapsed >= self.config.time_budget_ms as f64
                {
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
        if let Some(exact_p) = &payoffs.exact_turn_payoff {
            purify_dominated_root(
                &mut avg,
                &root_actions,
                acting,
                exact_p,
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
        river_builder: &RiverDCFRSolver,
        vp: usize,
        bias: Option<&BTreeMap<String, f64>>,
        unopened: Option<&BTreeMap<String, f64>>,
        modeled: &mut usize,
    ) -> TurnNode {
        if stack - c_turn <= 1e-6 {
            return TurnNode::AllInShowdown { c_turn };
        }
        // Build one river template and clone it `k_rivers` times (all K rivers share identical
        // betting structure and RNR model vectors; only per-river regrets/strategy_sums diverge).
        let mut river_modeled = 0usize;
        let template = river_builder.build(
            0,
            c_turn,
            c_turn,
            pot,
            stack,
            0,
            0,
            n0,
            n1,
            vp,
            bias,
            unopened,
            &mut river_modeled,
        );
        *modeled += river_modeled * k_rivers;
        let branches = vec![template; k_rivers];
        TurnNode::RiverChance { branches }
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
        river_builder: &RiverDCFRSolver,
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
                river_builder,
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
                        river_builder,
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
                        river_builder,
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
                    river_builder,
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
                    river_builder,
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
                        river_builder,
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
                        river_builder,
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
        frames: &mut [DepthFrame],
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
            TurnNode::RiverChance { branches } => {
                let out_len = out.len();
                out.fill(0.0);
                let bo = &mut branch_out[..out_len];
                for (k, branch) in branches.iter_mut().enumerate() {
                    let eng = &payoffs.river_payoffs[k];
                    masked_r0.copy_from_slice(r0);
                    for &idx in eng.blocked(0) {
                        masked_r0[idx as usize] = 0.0;
                    }
                    masked_r1.copy_from_slice(r1);
                    for &idx in eng.blocked(1) {
                        masked_r1[idx as usize] = 0.0;
                    }
                    RiverDCFRSolver::traverse(
                        branch, upd, masked_r0, masked_r1, pot, eng, pos, neg, sd, rake, cap, vp,
                        rp, frames, term, bo,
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
                                rest, term, masked_r0, masked_r1, branch_out, val_j,
                            );
                        } else {
                            Self::traverse(
                                child, upd, r0, cr, pot, payoffs, pos, neg, sd, rake, cap, vp, rp,
                                rest, term, masked_r0, masked_r1, branch_out, val_j,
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
                        if !any_nz && matches!(child, TurnNode::Fold { .. } | TurnNode::AllInShowdown { .. }) {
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
                                rest, term, masked_r0, masked_r1, branch_out, dst,
                            );
                        } else {
                            Self::traverse(
                                child, upd, r0, cr, pot, payoffs, pos, neg, sd, rake, cap, vp, rp,
                                rest, term, masked_r0, masked_r1, branch_out, dst,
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
            TurnNode::RiverChance { branches } => {
                let out_len = out.len();
                out.fill(0.0);
                if !opp.iter().any(|&v| v != 0.0) {
                    return;
                }
                let opp_player = 1 - target;
                let mo = &mut masked_opp[..opp.len()];
                let bo = &mut branch_out[..out_len];
                for (k, branch) in branches.iter().enumerate() {
                    let eng = &payoffs.river_payoffs[k];
                    mo.copy_from_slice(opp);
                    for &idx in eng.blocked(opp_player) {
                        mo[idx as usize] = 0.0;
                    }
                    RiverDCFRSolver::eval(
                        branch, target, mo, pot, eng, rake, cap, vp, rp, frames, term, bo,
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
            TurnNode::RiverChance { branches } => {
                let out_len = out.len();
                out.fill(0.0);
                if !opp.iter().any(|&v| v != 0.0) {
                    return;
                }
                let opp_player = 1 - br;
                let mo = &mut masked_opp[..opp.len()];
                let bo = &mut branch_out[..out_len];
                for (k, branch) in branches.iter().enumerate() {
                    let eng = &payoffs.river_payoffs[k];
                    mo.copy_from_slice(opp);
                    for &idx in eng.blocked(opp_player) {
                        mo[idx as usize] = 0.0;
                    }
                    RiverDCFRSolver::best_response(
                        branch, br, mo, pot, eng, rake, cap, vp, rp, frames, term, bo,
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
}
