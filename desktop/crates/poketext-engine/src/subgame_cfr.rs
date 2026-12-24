//! Discounted CFR+ for river and matrix-defined turn/flop subgames.
use crate::{
    native::{self, Matrix},
    ranges::HandRange,
};
use poketext_core::cards::{canonical_combo, combo_index, evaluate_hand, Card, Combo};
use std::time::Instant;

pub(crate) mod flat;

#[derive(Debug, Clone)]
pub struct RiverSolverConfig {
    pub bet_sizes_pot: Vec<f64>,
    pub raise_sizes_pot: Vec<f64>,
    pub include_all_in: bool,
    pub all_in_spr_threshold: f64,
    pub max_raises: usize,
    pub iterations: usize,
    pub target_exploitability_pct: f64,
    pub check_every: usize,
    pub time_budget_ms: u64,
    pub dcfr_alpha: f64,
    pub dcfr_beta: f64,
    pub dcfr_gamma: f64,
    pub max_combos_per_side: usize,
}
impl Default for RiverSolverConfig {
    fn default() -> Self {
        Self {
            bet_sizes_pot: vec![0.5, 1.0],
            raise_sizes_pot: vec![1.0],
            include_all_in: true,
            all_in_spr_threshold: 2.0,
            max_raises: 2,
            iterations: 250,
            target_exploitability_pct: 0.25,
            check_every: 50,
            time_budget_ms: 2000,
            dcfr_alpha: 1.5,
            dcfr_beta: -100.0,
            dcfr_gamma: 2.0,
            max_combos_per_side: 220,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RiverSolveResult {
    pub acting_player: usize,
    pub root_actions: Vec<(String, f64)>,
    pub root_strategy: Vec<Vec<f64>>,
    pub root_action_evs: Vec<Vec<f64>>,
    pub oop_combos: Vec<Combo>,
    pub ip_combos: Vec<Combo>,
    pub oop_ev: f64,
    pub ip_ev: f64,
    pub exploitability_chips: f64,
    pub exploitability_pct_pot: f64,
    pub iterations_run: usize,
    pub latency_ms: f64,
    pub rnr_p: f64,
    pub rnr_nodes_modeled: usize,
    pub gto_safety_exploitability_pct: Option<f64>,
    pub rake_pct: f64,
    pub rake_cap: f64,
    pub acting_weights: Vec<f64>,
}
pub type ActionValues = Vec<(String, f64)>;
pub type ComboDecision = (ActionValues, ActionValues);
impl RiverSolveResult {
    pub fn combo_decision(&self, combo: Combo) -> anyhow::Result<ComboDecision> {
        let c = canonical_combo(combo.0, combo.1);
        let cs = if self.acting_player == 0 {
            &self.oop_combos
        } else {
            &self.ip_combos
        };
        let i = cs
            .iter()
            .position(|x| *x == c)
            .ok_or_else(|| anyhow::anyhow!("Combo {c:?} not present in solved range"))?;
        let mut s = Vec::new();
        let mut e = Vec::new();
        for (a, (name, _)) in self.root_actions.iter().enumerate() {
            s.push((name.clone(), self.root_strategy[i][a]));
            e.push((name.clone(), self.root_action_evs[i][a]));
        }
        Ok((s, e))
    }
    pub fn aggregate_strategy(&self) -> std::collections::BTreeMap<String, f64> {
        let sum: f64 = self.acting_weights.iter().sum();
        let mut out = std::collections::BTreeMap::new();
        for (a, (name, _)) in self.root_actions.iter().enumerate() {
            let v = if sum > 1e-12 {
                self.root_strategy
                    .iter()
                    .zip(&self.acting_weights)
                    .map(|(r, w)| r[a] * w)
                    .sum::<f64>()
                    / sum
            } else {
                self.root_strategy.iter().map(|r| r[a]).sum::<f64>()
                    / self.root_strategy.len().max(1) as f64
            };
            out.insert(name.clone(), v);
        }
        out
    }
}

/// A solved subgame tree. Nodes are addressed by a path of action indices from the root
/// (e.g. `[1]` = the node reached after the root's second action).
#[derive(Clone)]
pub struct SolvedTree {
    solver: RiverDCFRSolver,
    root: Node,
    vp: usize,
    rp: f64,
}
impl SolvedTree {
    fn node(&self, path: &[usize]) -> Option<&Node> {
        let mut n = &self.root;
        for &i in path {
            n = n.children.get(i)?;
        }
        Some(n)
    }
    /// `(acting player, actions with their target street commitments)` of a decision node;
    /// `None` for terminal nodes or invalid paths.
    pub fn node_actions(&self, path: &[usize]) -> Option<(usize, Vec<(String, f64)>)> {
        let n = self.node(path)?;
        (n.kind == 0).then(|| (n.player, n.actions.clone()))
    }
    /// Average strategy at a decision node, one row per combo of the acting player
    /// (RNR mixing included, exactly as the solver plays it).
    pub fn average_strategy(&self, path: &[usize]) -> Option<Vec<Vec<f64>>> {
        let n = self.node(path)?;
        (n.kind == 0).then(|| self.solver.avg_strategy(n, self.vp, self.rp))
    }
}

#[derive(Clone)]
pub(crate) struct Node {
    pub(crate) kind: u8,
    pub(crate) player: usize,
    pub(crate) c0: f64,
    pub(crate) c1: f64,
    pub(crate) actions: Vec<(String, f64)>,
    pub(crate) children: Vec<Node>,
    /// Action-major `[j * hands + i]` so inner loops over hands `i` are unit-stride SIMD.
    pub(crate) regret: Vec<f64>,
    /// Action-major `[j * hands + i]`.
    pub(crate) strategy_sum: Vec<f64>,
    /// Per-action RNR model distribution of length `actions.len()` (identical across hands).
    pub(crate) model: Option<Vec<f64>>,
    pub(crate) hands: usize,
}
impl Node {
    pub(crate) fn decision(player: usize, c0: f64, c1: f64, hands: usize) -> Self {
        Self {
            kind: 0,
            player,
            c0,
            c1,
            actions: Vec::new(),
            children: Vec::new(),
            regret: Vec::new(),
            strategy_sum: Vec::new(),
            model: None,
            hands,
        }
    }
    pub(crate) fn terminal(kind: u8, player: usize, c0: f64, c1: f64) -> Self {
        Self {
            kind,
            player,
            c0,
            c1,
            actions: Vec::new(),
            children: Vec::new(),
            regret: Vec::new(),
            strategy_sum: Vec::new(),
            model: None,
            hands: 0,
        }
    }
    /// Payoff per unit of compatible opponent reach at a fold terminal (`self.player` folded).
    fn fold_payoff(&self, target: usize, pot: f64, rake: f64, cap: f64) -> f64 {
        if self.player == target {
            return -if target == 0 { self.c0 } else { self.c1 };
        }
        let called = pot + 2.0 * self.c0.min(self.c1);
        let lost = if target == 0 { self.c1 } else { self.c0 };
        pot + lost - rake_taken(called, rake, cap)
    }
    /// `(half, half + c)` at a showdown terminal: payoff `half * compat + (half + c) * win`.
    fn showdown_payoff(&self, pot: f64, rake: f64, cap: f64) -> (f64, f64) {
        let c = self.c0.min(self.c1);
        let half = 0.5 * (pot - rake_taken(pot + 2.0 * c, rake, cap));
        (half, half + c)
    }
    pub(crate) fn max_depth_and_actions(&self) -> (usize, usize) {
        if self.kind != 0 {
            return (0, 0);
        }
        let mut max_d = 0usize;
        let mut max_a = self.actions.len();
        for ch in &self.children {
            let (d, a) = ch.max_depth_and_actions();
            max_d = max_d.max(d);
            max_a = max_a.max(a);
        }
        (max_d + 1, max_a)
    }
}

fn rake_taken(called: f64, rake: f64, cap: f64) -> f64 {
    if rake > 0.0 {
        (called * rake).min(if cap > 0.0 { cap } else { called })
    } else {
        0.0
    }
}

/// Computes `out[j] = sum_i m[i, j] * v[i]` (= `m^T * v`) in cache-friendly row-major order,
/// skipping exact-zero entries in `v` and accumulating 4 non-zero rows per pass over `out`
/// to cut L1 load/store traffic by 4x while enabling full SIMD auto-vectorization.
#[inline]
pub(crate) fn saxpy_mat_into(
    m: &Matrix,
    v: &[f64],
    out: &mut [f64],
    nz_buf: &mut Vec<(usize, f64)>,
) {
    let cols = m.cols;
    debug_assert_eq!(v.len(), m.rows);
    debug_assert_eq!(out.len(), cols);
    out.fill(0.0);
    nz_buf.clear();
    for (i, &vi) in v.iter().enumerate() {
        if vi != 0.0 {
            nz_buf.push((i * cols, vi));
        }
    }
    if nz_buf.is_empty() {
        return;
    }
    let data = m.data.as_slice();
    let out = &mut out[..cols];
    let (chunks, rem) = nz_buf.as_chunks::<4>();
    for ch in chunks {
        let (o0, v0) = ch[0];
        let (o1, v1) = ch[1];
        let (o2, v2) = ch[2];
        let (o3, v3) = ch[3];
        let r0 = &data[o0..o0 + cols];
        let r1 = &data[o1..o1 + cols];
        let r2 = &data[o2..o2 + cols];
        let r3 = &data[o3..o3 + cols];
        for j in 0..cols {
            out[j] += r0[j] * v0 + r1[j] * v1 + r2[j] * v2 + r3[j] * v3;
        }
    }
    for &(off, vi) in rem {
        let row = &data[off..off + cols];
        for j in 0..cols {
            out[j] += row[j] * vi;
        }
    }
}

enum CompatKernel {
    /// Uniform `1.0` compatibility matrix (e.g. toy games).
    AllOnes,
    /// Exact Hold'em card removal: `compat[i, j] = 1` iff `oc[i]` and `ic[j]` share no cards.
    /// Evaluates `compat * opp` in `O(n0 + n1)` via 52-card inclusion-exclusion.
    CardBlocker {
        oop_cards: Vec<(u8, u8)>,
        ip_cards: Vec<(u8, u8)>,
        same_in_ip: Vec<u16>,
        same_in_oop: Vec<u16>,
    },
    /// Arbitrary caller-supplied compatibility matrix.
    Dense { mat: Matrix, mat_t: Matrix },
}

struct RiverRankGroup {
    oop_start: u32,
    oop_end: u32,
    ip_start: u32,
    ip_end: u32,
}

#[derive(Clone, Copy)]
struct SweepSegment {
    my_start: u16,
    my_end: u16,
    opp_start: u16,
    opp_end: u16,
}

#[derive(Clone, Copy)]
struct RankEntry {
    idx: u16,
    c0: u8,
    c1: u8,
    /// Index into opponent's `entries` slice, or `opp_entries.len() as u16` (sentinel `0.0`)
    /// when the opponent range does not contain this exact combo.
    same_opp: u16,
}

fn build_collapsed_segments(groups: &[RiverRankGroup], oop_is_my: bool) -> Vec<SweepSegment> {
    let mut segs: Vec<SweepSegment> = Vec::with_capacity(groups.len());
    for g in groups {
        let (ms, me, os, oe) = if oop_is_my {
            (
                g.oop_start as u16,
                g.oop_end as u16,
                g.ip_start as u16,
                g.ip_end as u16,
            )
        } else {
            (
                g.ip_start as u16,
                g.ip_end as u16,
                g.oop_start as u16,
                g.oop_end as u16,
            )
        };
        let my_empty = ms == me;
        let opp_empty = os == oe;
        if my_empty && opp_empty {
            continue;
        }
        if let Some(last) = segs.last_mut() {
            if my_empty && last.my_start == last.my_end && last.opp_end == os {
                last.opp_end = oe;
                continue;
            }
            if opp_empty && last.opp_start == last.opp_end && last.my_end == ms {
                last.my_end = me;
                continue;
            }
        }
        segs.push(SweepSegment {
            my_start: ms,
            my_end: me,
            opp_start: os,
            opp_end: oe,
        });
    }
    segs
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn river_sweep_inner<const WRITE_FOLD: bool>(
    segs: &[SweepSegment],
    my_entries: &[RankEntry],
    opp_entries: &[RankEntry],
    my_blocked: &[u16],
    my_n: usize,
    opp_n: usize,
    opp: &[f64],
    fold_mult: f64,
    lose_pay: f64,
    half_plus_c: f64,
    fold_out: &mut [f64],
    sd_out: &mut [f64],
    term: &mut TermScratch,
) {
    let opp_len = opp_entries.len();
    assert!(opp.len() >= opp_n && sd_out.len() >= my_n && term.win.len() > opp_len);
    if WRITE_FOLD {
        assert!(fold_out.len() >= my_n);
    }
    let total_card = &mut term.card_sum;
    total_card.fill(0.0);
    let mut total = 0.0;
    let opp_w = &mut term.win[..opp_len + 1];
    for (k, e) in opp_entries.iter().enumerate() {
        // SAFETY: `e.idx < opp_n <= opp.len()`, `e.c0, e.c1 < 52`, `k < opp_len`.
        let w = unsafe { *opp.get_unchecked(e.idx as usize) };
        unsafe { *opp_w.get_unchecked_mut(k) = w };
        if w != 0.0 {
            total += w;
            unsafe {
                *total_card.get_unchecked_mut(e.c0 as usize) += w;
                *total_card.get_unchecked_mut(e.c1 as usize) += w;
            }
        }
    }
    unsafe { *opp_w.get_unchecked_mut(opp_len) = 0.0 };
    if total == 0.0 {
        sd_out[..my_n].fill(0.0);
        if WRITE_FOLD {
            fold_out[..my_n].fill(0.0);
        }
        return;
    }
    let acc_card = &mut term.card_sum2;
    acc_card.fill(0.0);
    let mut acc = 0.0;
    for seg in segs {
        let ms = seg.my_start as usize;
        let me = seg.my_end as usize;
        let os = seg.opp_start as usize;
        let oe = seg.opp_end as usize;
        if ms == me {
            for k in os..oe {
                // SAFETY: `k < opp_len`, `e.c0, e.c1 < 52`.
                let w = unsafe { *opp_w.get_unchecked(k) };
                if w != 0.0 {
                    let w2 = w + w;
                    let e = unsafe { opp_entries.get_unchecked(k) };
                    acc += w2;
                    unsafe {
                        *acc_card.get_unchecked_mut(e.c0 as usize) += w2;
                        *acc_card.get_unchecked_mut(e.c1 as usize) += w2;
                    }
                }
            }
        } else if os == oe {
            for k in ms..me {
                // SAFETY: `k < my_entries.len()`, `e.idx < my_n`, `e.c0, e.c1 < 52`.
                let e = unsafe { my_entries.get_unchecked(k) };
                let c0 = e.c0 as usize;
                let c1 = e.c1 as usize;
                let cm = unsafe {
                    (total - *total_card.get_unchecked(c0) - *total_card.get_unchecked(c1)).max(0.0)
                };
                let tw = unsafe {
                    (acc - *acc_card.get_unchecked(c0) - *acc_card.get_unchecked(c1)).max(0.0)
                };
                let i = e.idx as usize;
                unsafe {
                    *sd_out.get_unchecked_mut(i) = lose_pay * cm + half_plus_c * tw;
                    if WRITE_FOLD {
                        *fold_out.get_unchecked_mut(i) = fold_mult * cm;
                    }
                }
            }
        } else {
            for k in os..oe {
                // SAFETY: `k < opp_len`, `e.c0, e.c1 < 52`.
                let w = unsafe { *opp_w.get_unchecked(k) };
                if w != 0.0 {
                    let e = unsafe { opp_entries.get_unchecked(k) };
                    acc += w;
                    unsafe {
                        *acc_card.get_unchecked_mut(e.c0 as usize) += w;
                        *acc_card.get_unchecked_mut(e.c1 as usize) += w;
                    }
                }
            }
            for k in ms..me {
                // SAFETY: `k < my_entries.len()`, `e.same_opp <= opp_len`, `e.idx < my_n`, `c0/c1 < 52`.
                let e = unsafe { my_entries.get_unchecked(k) };
                let c0 = e.c0 as usize;
                let c1 = e.c1 as usize;
                let same = unsafe { *opp_w.get_unchecked(e.same_opp as usize) };
                let cm = unsafe {
                    (total - *total_card.get_unchecked(c0) - *total_card.get_unchecked(c1) + same)
                        .max(0.0)
                };
                let tw = unsafe {
                    (acc - *acc_card.get_unchecked(c0) - *acc_card.get_unchecked(c1) + same)
                        .max(0.0)
                };
                let i = e.idx as usize;
                unsafe {
                    *sd_out.get_unchecked_mut(i) = lose_pay * cm + half_plus_c * tw;
                    if WRITE_FOLD {
                        *fold_out.get_unchecked_mut(i) = fold_mult * cm;
                    }
                }
            }
            for k in os..oe {
                // SAFETY: `k < opp_len`, `e.c0, e.c1 < 52`.
                let w = unsafe { *opp_w.get_unchecked(k) };
                if w != 0.0 {
                    let e = unsafe { opp_entries.get_unchecked(k) };
                    acc += w;
                    unsafe {
                        *acc_card.get_unchecked_mut(e.c0 as usize) += w;
                        *acc_card.get_unchecked_mut(e.c1 as usize) += w;
                    }
                }
            }
        }
    }
    for &idx in my_blocked {
        // SAFETY: `idx < my_n`.
        unsafe {
            *sd_out.get_unchecked_mut(idx as usize) = 0.0;
            if WRITE_FOLD {
                *fold_out.get_unchecked_mut(idx as usize) = 0.0;
            }
        }
    }
}

enum WinKernel {
    /// Exact `O(n0 + n1)` single-pass river showdown kernel via collapsed hand-rank segments + 52-card blockers.
    RiverSweep {
        groups: Vec<RiverRankGroup>,
        oop_segs: Vec<SweepSegment>,
        ip_segs: Vec<SweepSegment>,
        oop_entries: Vec<RankEntry>,
        ip_entries: Vec<RankEntry>,
    },
    /// General expected-equity win matrix (turn, flop, or custom matrices).
    Dense { win: Matrix, win_t: Matrix },
}

pub(crate) struct PayoffEngine {
    pub(crate) n0: usize,
    pub(crate) n1: usize,
    compat: CompatKernel,
    win: WinKernel,
    oop_blocked: Vec<u16>,
    ip_blocked: Vec<u16>,
}

/// Per-depth reusable scratch buffers so DCFR+ iterations perform zero heap allocations.
#[cfg(test)]
pub(crate) struct DepthFrame {
    pub(crate) c: Vec<f64>,
    pub(crate) eff: Vec<f64>,
    pub(crate) sums: Vec<f64>,
    pub(crate) child_reach: Vec<f64>,
    pub(crate) action_vals: Vec<f64>,
    pub(crate) child_out: Vec<f64>,
}
#[cfg(test)]
impl DepthFrame {
    pub(crate) fn new(max_hands: usize, max_actions: usize) -> Self {
        Self {
            c: vec![0.0; max_hands * max_actions],
            eff: vec![0.0; max_hands * max_actions],
            sums: vec![0.0; max_hands],
            child_reach: vec![0.0; max_hands],
            action_vals: vec![0.0; max_hands * max_actions],
            child_out: vec![0.0; max_hands],
        }
    }
}

pub(crate) struct TermScratch {
    pub(crate) cm: Vec<f64>,
    pub(crate) win: Vec<f64>,
    pub(crate) nz: Vec<(usize, f64)>,
    pub(crate) card_sum: [f64; 52],
    pub(crate) card_sum2: [f64; 52],
}
impl TermScratch {
    pub(crate) fn new(max_hands: usize) -> Self {
        Self {
            cm: vec![0.0; max_hands + 1],
            win: vec![0.0; max_hands + 1],
            nz: Vec::with_capacity(max_hands),
            card_sum: [0.0; 52],
            card_sum2: [0.0; 52],
        }
    }
}

/// Constants of one exact evaluation pass.
#[derive(Clone, Copy)]
struct EvalGame<'a> {
    pot: f64,
    payoff: &'a PayoffEngine,
    rake: f64,
    cap: f64,
    vp: usize,
    rp: f64,
}

/// Per-depth buffers of the fused best-response / average-value passes.
pub(crate) struct EvalFrame {
    pub(crate) avg: Vec<f64>,
    pub(crate) sums: Vec<f64>,
    pub(crate) reach: Vec<f64>,
    pub(crate) br: Vec<f64>,
    pub(crate) ev: Vec<f64>,
    pub(crate) best: Vec<f64>,
}
impl EvalFrame {
    pub(crate) fn stack(depth: usize, hands: usize, actions: usize) -> Vec<Self> {
        (0..depth.max(1))
            .map(|_| Self {
                avg: vec![0.0; hands * actions.max(1)],
                sums: vec![0.0; hands],
                reach: vec![0.0; hands],
                br: vec![0.0; hands],
                ev: vec![0.0; hands],
                best: vec![0.0; hands],
            })
            .collect()
    }
}

/// `target`'s side of a decision node in a fused evaluation: folds each child's `(br, ev)` into
/// the node's. RNR's restricted player best-responds only on the unmodeled `1 - rp` share.
pub(crate) struct OwnNode<'a> {
    pub(crate) best: &'a mut [f64],
    pub(crate) model: Option<&'a [f64]>,
    pub(crate) rp: f64,
}
impl OwnNode<'_> {
    pub(crate) fn start(&mut self, br: &mut [f64], ev: &mut [f64]) {
        self.best.fill(f64::NEG_INFINITY);
        br.fill(0.0);
        ev.fill(0.0);
    }
    /// `child_br` / `child_ev` are the values of action `j`, `avg_j` its average frequency.
    pub(crate) fn add(
        &mut self,
        j: usize,
        avg_j: &[f64],
        child_br: &[f64],
        child_ev: &[f64],
        br: &mut [f64],
        ev: &mut [f64],
    ) {
        for (dst, &v) in self.best.iter_mut().zip(child_br) {
            *dst = if v > *dst { v } else { *dst };
        }
        if let Some(m) = self.model {
            for (dst, &v) in br.iter_mut().zip(child_br) {
                *dst += m[j] * v;
            }
        }
        for ((dst, &p), &v) in ev.iter_mut().zip(avg_j).zip(child_ev) {
            *dst += p * v;
        }
    }
    pub(crate) fn finish(&self, br: &mut [f64]) {
        if self.model.is_some() {
            for (dst, &b) in br.iter_mut().zip(self.best.iter()) {
                *dst = (1.0 - self.rp) * b + self.rp * *dst;
            }
        } else {
            br.copy_from_slice(self.best);
        }
    }
}

/// `out = opp * avg_j`; returns whether anything is non-zero.
pub(crate) fn child_reach(opp: &[f64], avg_j: &[f64], out: &mut [f64]) -> bool {
    let mut any = false;
    for ((dst, &r), &p) in out.iter_mut().zip(opp).zip(avg_j) {
        *dst = r * p;
        any |= *dst != 0.0;
    }
    any
}

pub(crate) fn add_into(dst: &mut [f64], src: &[f64]) {
    for (d, &v) in dst.iter_mut().zip(src) {
        *d += v;
    }
}

struct Scratch {
    frames: Vec<EvalFrame>,
    term: TermScratch,
    br: Vec<f64>,
    ev: Vec<f64>,
}
impl Scratch {
    fn new(n0: usize, n1: usize, max_depth: usize, max_actions: usize) -> Self {
        let h = n0.max(n1);
        Self {
            frames: EvalFrame::stack(max_depth, h, max_actions),
            term: TermScratch::new(h),
            br: vec![0.0; h],
            ev: vec![0.0; h],
        }
    }
}

struct BlockerMaps {
    oop_cards: Vec<(u8, u8)>,
    ip_cards: Vec<(u8, u8)>,
    same_in_ip: Vec<u16>,
    same_in_oop: Vec<u16>,
}

fn build_blocker_maps(oc: &[Combo], ic: &[Combo]) -> Option<BlockerMaps> {
    if oc.len() >= u16::MAX as usize || ic.len() >= u16::MAX as usize {
        return None;
    }
    let mut oop_cards = Vec::with_capacity(oc.len());
    let mut oop_lookup = [u16::MAX; 1326];
    for (i, &c) in oc.iter().enumerate() {
        if c.0 >= 52 || c.1 >= 52 || c.0 == c.1 {
            return None;
        }
        let cc = canonical_combo(c.0, c.1);
        let slot = combo_index(cc.0, cc.1);
        if oop_lookup[slot] != u16::MAX {
            return None;
        }
        oop_lookup[slot] = i as u16;
        oop_cards.push(cc);
    }
    let mut ip_cards = Vec::with_capacity(ic.len());
    let mut ip_lookup = [u16::MAX; 1326];
    let mut same_in_oop = Vec::with_capacity(ic.len());
    for (j, &c) in ic.iter().enumerate() {
        if c.0 >= 52 || c.1 >= 52 || c.0 == c.1 {
            return None;
        }
        let cc = canonical_combo(c.0, c.1);
        let slot = combo_index(cc.0, cc.1);
        if ip_lookup[slot] != u16::MAX {
            return None;
        }
        ip_lookup[slot] = j as u16;
        ip_cards.push(cc);
        same_in_oop.push(oop_lookup[slot]);
    }
    let mut same_in_ip = Vec::with_capacity(oc.len());
    for &cc in &oop_cards {
        same_in_ip.push(ip_lookup[combo_index(cc.0, cc.1)]);
    }
    Some(BlockerMaps {
        oop_cards,
        ip_cards,
        same_in_ip,
        same_in_oop,
    })
}

impl PayoffEngine {
    pub(crate) fn from_river_ranks(
        oc: &[Combo],
        ic: &[Combo],
        s0: &[u32],
        s1: &[u32],
    ) -> Option<Self> {
        Self::from_river_ranks_masked(oc, ic, s0, s1, None)
    }

    pub(crate) fn from_river_ranks_masked(
        oc: &[Combo],
        ic: &[Combo],
        s0: &[u32],
        s1: &[u32],
        dead_card: Option<Card>,
    ) -> Option<Self> {
        let maps = build_blocker_maps(oc, ic)?;
        let mut oop_blocked = Vec::new();
        let mut ip_blocked = Vec::new();
        let mut o_order: Vec<(u32, usize)> = Vec::with_capacity(oc.len());
        for (i, (&s, &(c0, c1))) in s0.iter().zip(&maps.oop_cards).enumerate() {
            if dead_card.is_some_and(|d| c0 == d || c1 == d) {
                oop_blocked.push(i as u16);
            } else {
                o_order.push((s, i));
            }
        }
        let mut i_order: Vec<(u32, usize)> = Vec::with_capacity(ic.len());
        for (j, (&s, &(c0, c1))) in s1.iter().zip(&maps.ip_cards).enumerate() {
            if dead_card.is_some_and(|d| c0 == d || c1 == d) {
                ip_blocked.push(j as u16);
            } else {
                i_order.push((s, j));
            }
        }
        o_order.sort_unstable();
        i_order.sort_unstable();

        let mut groups = Vec::with_capacity(o_order.len().min(i_order.len()) + 1);
        let mut oop_entries = Vec::with_capacity(o_order.len());
        let mut ip_entries = Vec::with_capacity(i_order.len());
        let mut oop_pos = vec![u16::MAX; oc.len()];
        let mut ip_pos = vec![u16::MAX; ic.len()];
        let (mut oi, mut ii) = (0usize, 0usize);
        while oi < o_order.len() || ii < i_order.len() {
            let next_rank = match (o_order.get(oi), i_order.get(ii)) {
                (Some(&(a, _)), Some(&(b, _))) => a.min(b),
                (Some(&(a, _)), None) => a,
                (None, Some(&(b, _))) => b,
                (None, None) => break,
            };
            let oop_start = oop_entries.len() as u32;
            while oi < o_order.len() && o_order[oi].0 == next_rank {
                let idx = o_order[oi].1;
                let (c0, c1) = maps.oop_cards[idx];
                oop_pos[idx] = oop_entries.len() as u16;
                oop_entries.push(RankEntry {
                    idx: idx as u16,
                    c0,
                    c1,
                    same_opp: maps.same_in_ip[idx],
                });
                oi += 1;
            }
            let oop_end = oop_entries.len() as u32;
            let ip_start = ip_entries.len() as u32;
            while ii < i_order.len() && i_order[ii].0 == next_rank {
                let idx = i_order[ii].1;
                let (c0, c1) = maps.ip_cards[idx];
                ip_pos[idx] = ip_entries.len() as u16;
                ip_entries.push(RankEntry {
                    idx: idx as u16,
                    c0,
                    c1,
                    same_opp: maps.same_in_oop[idx],
                });
                ii += 1;
            }
            let ip_end = ip_entries.len() as u32;
            groups.push(RiverRankGroup {
                oop_start,
                oop_end,
                ip_start,
                ip_end,
            });
        }
        let ip_sentinel = ip_entries.len() as u16;
        for e in &mut oop_entries {
            e.same_opp = if e.same_opp == u16::MAX {
                ip_sentinel
            } else {
                let pos = ip_pos[e.same_opp as usize];
                if pos == u16::MAX {
                    ip_sentinel
                } else {
                    pos
                }
            };
        }
        let oop_sentinel = oop_entries.len() as u16;
        for e in &mut ip_entries {
            e.same_opp = if e.same_opp == u16::MAX {
                oop_sentinel
            } else {
                let pos = oop_pos[e.same_opp as usize];
                if pos == u16::MAX {
                    oop_sentinel
                } else {
                    pos
                }
            };
        }
        let oop_segs = build_collapsed_segments(&groups, true);
        let ip_segs = build_collapsed_segments(&groups, false);
        Some(Self {
            n0: oc.len(),
            n1: ic.len(),
            compat: CompatKernel::CardBlocker {
                oop_cards: maps.oop_cards,
                ip_cards: maps.ip_cards,
                same_in_ip: maps.same_in_ip,
                same_in_oop: maps.same_in_oop,
            },
            win: WinKernel::RiverSweep {
                groups,
                oop_segs,
                ip_segs,
                oop_entries,
                ip_entries,
            },
            oop_blocked,
            ip_blocked,
        })
    }

    pub(crate) fn from_matrices(oc: &[Combo], ic: &[Combo], compat: Matrix, win: Matrix) -> Self {
        let n0 = oc.len();
        let n1 = ic.len();
        let compat_kernel = if compat.data.iter().all(|&x| x == 1.0) {
            CompatKernel::AllOnes
        } else if let Some(maps) = build_blocker_maps(oc, ic) {
            let o_masks: Vec<u64> = maps
                .oop_cards
                .iter()
                .map(|&(a, b)| (1u64 << a) | (1u64 << b))
                .collect();
            let i_masks: Vec<u64> = maps
                .ip_cards
                .iter()
                .map(|&(a, b)| (1u64 << a) | (1u64 << b))
                .collect();
            let mut exact = true;
            'outer: for (i, &om) in o_masks.iter().enumerate() {
                let row = compat.row(i);
                for (&im, &cv) in i_masks.iter().zip(row) {
                    let expected = if om & im == 0 { 1.0 } else { 0.0 };
                    if cv != expected {
                        exact = false;
                        break 'outer;
                    }
                }
            }
            if exact {
                CompatKernel::CardBlocker {
                    oop_cards: maps.oop_cards,
                    ip_cards: maps.ip_cards,
                    same_in_ip: maps.same_in_ip,
                    same_in_oop: maps.same_in_oop,
                }
            } else {
                let mat_t = compat.transpose();
                CompatKernel::Dense { mat: compat, mat_t }
            }
        } else {
            let mat_t = compat.transpose();
            CompatKernel::Dense { mat: compat, mat_t }
        };
        let win_t = win.transpose();
        Self {
            n0,
            n1,
            compat: compat_kernel,
            win: WinKernel::Dense { win, win_t },
            oop_blocked: Vec::new(),
            ip_blocked: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn blocked(&self, player: usize) -> &[u16] {
        if player == 0 {
            &self.oop_blocked
        } else {
            &self.ip_blocked
        }
    }

    #[inline]
    pub(crate) fn compat_mul_into(
        &self,
        target: usize,
        opp: &[f64],
        out: &mut [f64],
        card_sum: &mut [f64; 52],
        nz: &mut Vec<(usize, f64)>,
    ) {
        match &self.compat {
            CompatKernel::AllOnes => {
                let total: f64 = opp.iter().sum();
                out.fill(total);
            }
            CompatKernel::CardBlocker {
                oop_cards,
                ip_cards,
                same_in_ip,
                same_in_oop,
            } => {
                let (my_cards, their_cards, same_in_their) = if target == 0 {
                    (
                        oop_cards.as_slice(),
                        ip_cards.as_slice(),
                        same_in_ip.as_slice(),
                    )
                } else {
                    (
                        ip_cards.as_slice(),
                        oop_cards.as_slice(),
                        same_in_oop.as_slice(),
                    )
                };
                assert!(opp.len() >= their_cards.len() && out.len() >= my_cards.len());
                card_sum.fill(0.0);
                let mut total = 0.0;
                for (&(c0, c1), &w) in their_cards.iter().zip(opp) {
                    if w != 0.0 {
                        total += w;
                        // SAFETY: `c0, c1 < 52` validated in `build_blocker_maps`.
                        unsafe {
                            *card_sum.get_unchecked_mut(c0 as usize) += w;
                            *card_sum.get_unchecked_mut(c1 as usize) += w;
                        }
                    }
                }
                if total == 0.0 {
                    out.fill(0.0);
                    return;
                }
                for ((&(a, b), &same), slot) in
                    my_cards.iter().zip(same_in_their).zip(out.iter_mut())
                {
                    // SAFETY: `same < their_cards.len() <= opp.len()` when != u16::MAX; `a, b < 52`.
                    let s = if same == u16::MAX {
                        0.0
                    } else {
                        unsafe { *opp.get_unchecked(same as usize) }
                    };
                    *slot = unsafe {
                        (total
                            - *card_sum.get_unchecked(a as usize)
                            - *card_sum.get_unchecked(b as usize)
                            + s)
                            .max(0.0)
                    };
                }
                let blocked = self.blocked(target);
                if !blocked.is_empty() {
                    for &idx in blocked {
                        // SAFETY: `idx < my_cards.len() <= out.len()`.
                        unsafe {
                            *out.get_unchecked_mut(idx as usize) = 0.0;
                        }
                    }
                }
            }
            CompatKernel::Dense { mat, mat_t } => {
                let m = if target == 0 { mat_t } else { mat };
                saxpy_mat_into(m, opp, out, nz);
            }
        }
    }

    #[inline]
    pub(crate) fn showdown_into(
        &self,
        target: usize,
        opp: &[f64],
        half: f64,
        half_plus_c: f64,
        out: &mut [f64],
        term: &mut TermScratch,
    ) {
        let my_len = out.len();
        match &self.win {
            WinKernel::RiverSweep {
                oop_segs,
                ip_segs,
                oop_entries,
                ip_entries,
                ..
            } => {
                let lose_pay = half - half_plus_c;
                let mut empty_fold: [f64; 0] = [];
                if target == 0 {
                    river_sweep_inner::<false>(
                        oop_segs,
                        oop_entries,
                        ip_entries,
                        &self.oop_blocked,
                        self.n0,
                        self.n1,
                        opp,
                        0.0,
                        lose_pay,
                        half_plus_c,
                        &mut empty_fold,
                        out,
                        term,
                    );
                } else {
                    river_sweep_inner::<false>(
                        ip_segs,
                        ip_entries,
                        oop_entries,
                        &self.ip_blocked,
                        self.n1,
                        self.n0,
                        opp,
                        0.0,
                        lose_pay,
                        half_plus_c,
                        &mut empty_fold,
                        out,
                        term,
                    );
                }
            }
            WinKernel::Dense { win, win_t } => {
                let cm = &mut term.cm[..my_len];
                self.compat_mul_into(target, opp, cm, &mut term.card_sum, &mut term.nz);
                let winv = &mut term.win[..my_len];
                if target == 0 {
                    saxpy_mat_into(win_t, opp, winv, &mut term.nz);
                    for ((dst, &x), &y) in out.iter_mut().zip(cm.iter()).zip(winv.iter()) {
                        *dst = half * x + half_plus_c * y;
                    }
                } else {
                    saxpy_mat_into(win, opp, winv, &mut term.nz);
                    for ((dst, &x), &y) in out.iter_mut().zip(cm.iter()).zip(winv.iter()) {
                        *dst = half * x - half_plus_c * y;
                    }
                }
            }
        }
    }

    /// Computes both fold (`fold_mult * compat * opp`) and showdown (`half * cm + half_plus_c * (wins - losses)`)
    /// in a single `RiverSweep` pass when both share the same opponent reach vector.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fold_and_showdown_into(
        &self,
        target: usize,
        opp: &[f64],
        fold_mult: f64,
        half: f64,
        half_plus_c: f64,
        fold_out: &mut [f64],
        sd_out: &mut [f64],
        term: &mut TermScratch,
    ) {
        if fold_mult == 0.0 {
            fold_out.fill(0.0);
            self.showdown_into(target, opp, half, half_plus_c, sd_out, term);
            return;
        }
        match &self.win {
            WinKernel::RiverSweep {
                oop_segs,
                ip_segs,
                oop_entries,
                ip_entries,
                ..
            } => {
                let lose_pay = half - half_plus_c;
                if target == 0 {
                    river_sweep_inner::<true>(
                        oop_segs,
                        oop_entries,
                        ip_entries,
                        &self.oop_blocked,
                        self.n0,
                        self.n1,
                        opp,
                        fold_mult,
                        lose_pay,
                        half_plus_c,
                        fold_out,
                        sd_out,
                        term,
                    );
                } else {
                    river_sweep_inner::<true>(
                        ip_segs,
                        ip_entries,
                        oop_entries,
                        &self.ip_blocked,
                        self.n1,
                        self.n0,
                        opp,
                        fold_mult,
                        lose_pay,
                        half_plus_c,
                        fold_out,
                        sd_out,
                        term,
                    );
                }
            }
            WinKernel::Dense { .. } => {
                self.compat_mul_into(target, opp, fold_out, &mut term.card_sum, &mut term.nz);
                for dst in fold_out.iter_mut() {
                    *dst *= fold_mult;
                }
                self.showdown_into(target, opp, half, half_plus_c, sd_out, term);
            }
        }
    }
}

fn action_group(s: &str) -> &str {
    if s == "fold" || s == "check" || s == "call" || s.starts_with("bet") {
        if s.starts_with("bet") {
            "bet"
        } else {
            s
        }
    } else if s.starts_with("raise") || s == "all_in" {
        "raise"
    } else {
        s
    }
}

#[derive(Debug, Clone)]
pub struct RiverDCFRSolver {
    pub config: RiverSolverConfig,
}
impl Default for RiverDCFRSolver {
    fn default() -> Self {
        Self::new(RiverSolverConfig::default())
    }
}
impl RiverDCFRSolver {
    pub fn new(config: RiverSolverConfig) -> Self {
        Self { config }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn solve(
        &self,
        board: &[Card],
        oop: &HandRange,
        ip: &HandRange,
        pot: f64,
        effective_stack: f64,
        acting_player: usize,
        c0: f64,
        c1: f64,
        checks_in_row: usize,
        raises_so_far: usize,
        must_include: Option<Combo>,
        rake_pct: f64,
        rake_cap: f64,
        rnr_p: f64,
        villain_bias: Option<&std::collections::BTreeMap<String, f64>>,
        unopened_bias: Option<&std::collections::BTreeMap<String, f64>>,
    ) -> anyhow::Result<RiverSolveResult> {
        if board.len() != 5 {
            anyhow::bail!(
                "River solver requires exactly 5 board cards, got {}",
                board.len()
            )
        }
        if !pot.is_finite() || pot <= 0.0 {
            anyhow::bail!("pot_before_river must be positive")
        }
        let dead: std::collections::HashSet<_> = board.iter().copied().collect();
        let o = prepare_range_items(
            oop,
            &dead,
            self.config.max_combos_per_side,
            if acting_player == 0 {
                must_include
            } else {
                None
            },
            Some(board),
        );
        let p = prepare_range_items(
            ip,
            &dead,
            self.config.max_combos_per_side,
            if acting_player == 1 {
                must_include
            } else {
                None
            },
            Some(board),
        );
        if o.is_empty() || p.is_empty() {
            anyhow::bail!("Both OOP and IP ranges must have at least one valid combo");
        }
        let oc: Vec<_> = o.iter().map(|x| x.0).collect();
        let ic: Vec<_> = p.iter().map(|x| x.0).collect();
        let w0: Vec<_> = o.iter().map(|x| x.1).collect();
        let w1: Vec<_> = p.iter().map(|x| x.1).collect();
        let s0: Vec<u32> = oc
            .iter()
            .map(|c| evaluate_hand(&[c.0, c.1, board[0], board[1], board[2], board[3], board[4]]))
            .collect();
        let s1: Vec<u32> = ic
            .iter()
            .map(|c| evaluate_hand(&[c.0, c.1, board[0], board[1], board[2], board[3], board[4]]))
            .collect();
        if let Some(payoff) = PayoffEngine::from_river_ranks(&oc, &ic, &s0, &s1) {
            return self
                .solve_with_payoff(
                    oc,
                    ic,
                    w0,
                    w1,
                    payoff,
                    pot,
                    effective_stack,
                    acting_player,
                    c0,
                    c1,
                    checks_in_row,
                    raises_so_far,
                    rake_pct,
                    rake_cap,
                    rnr_p,
                    villain_bias,
                    unopened_bias,
                )
                .map(|(r, _)| r);
        }
        let (compat, win) = native::river_matrices(board, &oc, &ic)?;
        self.solve_from_matrices(
            oc,
            ic,
            w0,
            w1,
            compat,
            win,
            pot,
            effective_stack,
            acting_player,
            c0,
            c1,
            checks_in_row,
            raises_so_far,
            rake_pct,
            rake_cap,
            rnr_p,
            villain_bias,
            unopened_bias,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn solve_from_matrices(
        &self,
        oc: Vec<Combo>,
        ic: Vec<Combo>,
        w0: Vec<f64>,
        w1: Vec<f64>,
        compat: Matrix,
        win: Matrix,
        pot: f64,
        stack: f64,
        acting: usize,
        c0: f64,
        c1: f64,
        checks: usize,
        raises: usize,
        rake: f64,
        cap: f64,
        rnr: f64,
        bias: Option<&std::collections::BTreeMap<String, f64>>,
        unopened: Option<&std::collections::BTreeMap<String, f64>>,
    ) -> anyhow::Result<RiverSolveResult> {
        self.solve_from_matrices_with_tree(
            oc, ic, w0, w1, compat, win, pot, stack, acting, c0, c1, checks, raises, rake, cap,
            rnr, bias, unopened,
        )
        .map(|(result, _)| result)
    }
    /// Same as [`Self::solve_from_matrices`] but also returns the solved game tree, so callers
    /// (tests, audits) can read the average strategy at any node, not only at the root.
    #[allow(clippy::too_many_arguments)]
    pub fn solve_from_matrices_with_tree(
        &self,
        oc: Vec<Combo>,
        ic: Vec<Combo>,
        w0: Vec<f64>,
        w1: Vec<f64>,
        compat: Matrix,
        win: Matrix,
        pot: f64,
        stack: f64,
        acting: usize,
        c0: f64,
        c1: f64,
        checks: usize,
        raises: usize,
        rake: f64,
        cap: f64,
        rnr: f64,
        bias: Option<&std::collections::BTreeMap<String, f64>>,
        unopened: Option<&std::collections::BTreeMap<String, f64>>,
    ) -> anyhow::Result<(RiverSolveResult, SolvedTree)> {
        if w0.len() != oc.len()
            || w1.len() != ic.len()
            || compat.rows != oc.len()
            || compat.cols != ic.len()
            || win.rows != oc.len()
            || win.cols != ic.len()
        {
            anyhow::bail!("range, weight and matrix dimensions do not match")
        }
        let payoff = PayoffEngine::from_matrices(&oc, &ic, compat, win);
        self.solve_with_payoff(
            oc, ic, w0, w1, payoff, pot, stack, acting, c0, c1, checks, raises, rake, cap, rnr,
            bias, unopened,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_with_payoff(
        &self,
        oc: Vec<Combo>,
        ic: Vec<Combo>,
        w0: Vec<f64>,
        w1: Vec<f64>,
        payoff: PayoffEngine,
        pot: f64,
        stack: f64,
        acting: usize,
        c0: f64,
        c1: f64,
        checks: usize,
        raises: usize,
        rake: f64,
        cap: f64,
        rnr: f64,
        bias: Option<&std::collections::BTreeMap<String, f64>>,
        unopened: Option<&std::collections::BTreeMap<String, f64>>,
    ) -> anyhow::Result<(RiverSolveResult, SolvedTree)> {
        let start = Instant::now();
        // NaN/inf pots would otherwise poison every value silently.
        if !pot.is_finite() || pot <= 0.0 {
            anyhow::bail!("pot_before_street must be positive")
        };
        if !stack.is_finite() || !c0.is_finite() || !c1.is_finite() {
            anyhow::bail!("stack and street contributions must be finite numbers")
        }
        if acting > 1 {
            anyhow::bail!("acting_player must be 0 (OOP) or 1 (IP)")
        }
        if w0.len() != oc.len() || w1.len() != ic.len() {
            anyhow::bail!("range, weight and matrix dimensions do not match")
        }
        if w0.iter().chain(&w1).any(|w| !w.is_finite() || *w < 0.0) {
            anyhow::bail!("range weights must be finite and non-negative")
        }
        let mut norm_cm = vec![0.0; oc.len()];
        let mut norm_cards = [0.0; 52];
        let mut norm_nz = Vec::new();
        payoff.compat_mul_into(0, &w1, &mut norm_cm, &mut norm_cards, &mut norm_nz);
        let norm: f64 = w0.iter().zip(&norm_cm).map(|(a, b)| a * b).sum();
        if norm <= 0.0 {
            anyhow::bail!("No non-overlapping combo pairs exist between OOP and IP ranges")
        }
        let vp = 1 - acting;
        let mut modeled = 0;
        let mut root = self.build(
            acting,
            c0,
            c1,
            pot,
            stack,
            checks,
            raises,
            oc.len(),
            ic.len(),
            vp,
            bias,
            unopened,
            &mut modeled,
        );
        let mut rp = if rnr.is_finite() {
            rnr.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if bias.is_none() && unopened.is_none() || modeled == 0 {
            rp = 0.0
        }
        let (max_depth, max_actions) = root.max_depth_and_actions();
        let mut scratch = Scratch::new(oc.len(), ic.len(), max_depth, max_actions);
        let mut flat = flat::FlatDcfr::new(&root, &payoff, &w0, &w1, pot, rake, cap, vp, rp)?;
        let game = EvalGame {
            pot,
            payoff: &payoff,
            rake,
            cap,
            vp,
            rp,
        };
        let mut root_ev = vec![0.0; root.hands * root.children.len()];
        let mut ev0 = pot * 0.5;
        let mut ev1 = pot * 0.5;
        let mut exploit = f64::INFINITY;
        let mut pct = f64::INFINITY;
        let mut iters = 0;
        for t in 1..=self.config.iterations {
            iters = t;
            flat.iterate(self.discount(t));
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            if t % self.config.check_every.max(1) == 0
                || t == self.config.iterations
                || elapsed >= self.config.time_budget_ms as f64
            {
                flat.export(&mut root);
                let (b0, b1, e0, e1) = Self::exploitability(
                    &root,
                    [&w0, &w1],
                    &game,
                    norm,
                    &mut scratch,
                    &mut root_ev,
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
        if iters == 0 {
            // Zero iterations: still report the uniform strategy's action values.
            Self::exploitability(&root, [&w0, &w1], &game, norm, &mut scratch, &mut root_ev);
        }
        let safety = if rp > 0.0 {
            let (own, opp) = if vp == 1 { (&w1, &w0) } else { (&w0, &w1) };
            let len = own.len();
            Self::br_and_ev(
                &root,
                vp,
                opp,
                &EvalGame { rp: 0.0, ..game },
                &mut scratch.frames,
                &mut scratch.term,
                &mut scratch.br[..len],
                &mut scratch.ev[..len],
                None,
            );
            let val = own.iter().zip(&scratch.br).map(|(w, v)| w * v).sum::<f64>() / norm;
            let cur = if vp == 1 { ev1 } else { ev0 };
            Some((100.0 * (val - cur) / pot).max(0.0))
        } else {
            None
        };
        let mut avg = self.avg_strategy(&root, vp, rp);
        purify_dominated_root(
            &mut avg,
            &root.actions,
            acting,
            &payoff,
            pot,
            c0,
            c1,
            rake,
            cap,
        );
        let opp_w = if acting == 0 { &w1 } else { &w0 };
        let mut opp_cm = vec![0.0; root.hands];
        let TermScratch { card_sum, nz, .. } = &mut scratch.term;
        payoff.compat_mul_into(acting, opp_w, &mut opp_cm, card_sum, nz);
        let evs = root_action_evs(&root_ev, &opp_cm);
        let acting_weights = if acting == 0 { w0 } else { w1 };
        let result = RiverSolveResult {
            acting_player: acting,
            root_actions: root.actions.clone(),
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
        let tree = SolvedTree {
            solver: self.clone(),
            root,
            vp,
            rp,
        };
        Ok((result, tree))
    }
    /// DCFR discount factors of iteration `t` (1-based).
    fn discount(&self, t: usize) -> flat::Discount {
        let c = &self.config;
        flat::Discount::at(t, c.dcfr_alpha, c.dcfr_beta, c.dcfr_gamma)
    }
    #[allow(clippy::too_many_arguments)]
    fn build(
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
        vp: usize,
        bias: Option<&std::collections::BTreeMap<String, f64>>,
        unopened: Option<&std::collections::BTreeMap<String, f64>>,
        modeled: &mut usize,
    ) -> Node {
        let opp = 1 - p;
        let my = if p == 0 { c0 } else { c1 };
        let other = if p == 0 { c1 } else { c0 };
        let to_call = (other - my).max(0.0);
        let rem = (stack - my).max(0.0);
        let current = pot + c0 + c1;
        let mut node = Node::decision(p, c0, c1, if p == 0 { n0 } else { n1 });
        if to_call > 1e-9 {
            node.actions.push(("fold".into(), my));
            node.children.push(Node::terminal(1, p, c0, c1));
            let target = stack.min(other);
            let (x, y) = if p == 0 { (target, c1) } else { (c0, target) };
            node.actions.push(("call".into(), target));
            node.children.push(Node::terminal(2, 0, x, y));
            if rem > to_call + 1e-6 && raises < self.config.max_raises {
                let mut seen = Vec::<i64>::new();
                let min = stack.min(other + to_call);
                let will = self.config.include_all_in && stack > other + 1e-6;
                for f in &self.config.raise_sizes_pot {
                    let mut t = (other + f * (current + to_call)).min(stack);
                    if t < min {
                        t = min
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
                    node.children.push(self.build(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        raises + 1,
                        n0,
                        n1,
                        vp,
                        bias,
                        unopened,
                        modeled,
                    ));
                }
                if will {
                    let (x, y) = if p == 0 { (stack, c1) } else { (c0, stack) };
                    node.actions.push(("all_in".into(), stack));
                    node.children.push(self.build(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        self.config.max_raises,
                        n0,
                        n1,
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
                node.children.push(Node::terminal(2, 0, c0, c1))
            } else {
                node.children.push(self.build(
                    opp,
                    c0,
                    c1,
                    pot,
                    stack,
                    checks + 1,
                    raises,
                    n0,
                    n1,
                    vp,
                    bias,
                    unopened,
                    modeled,
                ))
            }
            if rem > 1e-6 && raises < self.config.max_raises {
                let spr = if current > 0.0 { rem / current } else { 99.0 };
                let will = self.config.include_all_in && spr <= self.config.all_in_spr_threshold;
                let mut seen = Vec::<i64>::new();
                for f in &self.config.bet_sizes_pot {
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
                    node.children.push(self.build(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        raises + 1,
                        n0,
                        n1,
                        vp,
                        bias,
                        unopened,
                        modeled,
                    ));
                }
                if self.config.include_all_in && (will || seen.is_empty()) {
                    let (x, y) = if p == 0 { (stack, c1) } else { (c0, stack) };
                    node.actions.push(("all_in".into(), stack));
                    node.children.push(self.build(
                        opp,
                        x,
                        y,
                        pot,
                        stack,
                        0,
                        self.config.max_raises,
                        n0,
                        n1,
                        vp,
                        bias,
                        unopened,
                        modeled,
                    ));
                }
            }
        }
        let a = node.actions.len();
        // Regrets live in the flat engine; the node only carries the exported strategy sums.
        node.strategy_sum = vec![0.0; node.hands * a];
        if p == vp {
            node.model = model_strategy(&node.actions, bias, unopened);
            if node.model.is_some() {
                *modeled += 1
            }
        }
        node
    }
    #[inline]
    #[cfg(test)]
    pub(crate) fn current_into(
        n: &Node,
        rnr_p: f64,
        vp: usize,
        c_out: &mut [f64],
        eff_out: &mut [f64],
        sums: &mut [f64],
    ) -> bool {
        let a = n.actions.len();
        let h = n.hands;
        let sums = &mut sums[..h];
        sums.fill(0.0);
        for j in 0..a {
            let reg = &n.regret[j * h..(j + 1) * h];
            for (s, &r) in sums.iter_mut().zip(reg) {
                *s += r.max(0.0);
            }
        }
        for s in sums.iter_mut() {
            *s = if *s > 1e-15 { 1.0 / *s } else { 0.0 };
        }
        let inv_a = 1.0 / a as f64;
        for j in 0..a {
            let reg = &n.regret[j * h..(j + 1) * h];
            let cj = &mut c_out[j * h..(j + 1) * h];
            for ((dst, &r), &inv_s) in cj.iter_mut().zip(reg).zip(sums.iter()) {
                *dst = if inv_s > 0.0 {
                    r.max(0.0) * inv_s
                } else {
                    inv_a
                };
            }
        }
        if rnr_p > 0.0 && n.player == vp {
            if let Some(m) = &n.model {
                let one_m = 1.0 - rnr_p;
                for j in 0..a {
                    let mj = rnr_p * m[j];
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
    #[inline]
    pub(crate) fn average_into(n: &Node, rnr_p: f64, vp: usize, out: &mut [f64], sums: &mut [f64]) {
        let a = n.actions.len();
        let h = n.hands;
        let sums = &mut sums[..h];
        sums.fill(0.0);
        for j in 0..a {
            let ss = &n.strategy_sum[j * h..(j + 1) * h];
            for (s, &v) in sums.iter_mut().zip(ss) {
                *s += v;
            }
        }
        for s in sums.iter_mut() {
            *s = if *s > 1e-15 { 1.0 / *s } else { 0.0 };
        }
        let inv_a = 1.0 / a as f64;
        for j in 0..a {
            let ss = &n.strategy_sum[j * h..(j + 1) * h];
            let dst_j = &mut out[j * h..(j + 1) * h];
            for ((dst, &v), &inv_s) in dst_j.iter_mut().zip(ss).zip(sums.iter()) {
                *dst = if inv_s > 0.0 { v * inv_s } else { inv_a };
            }
        }
        if rnr_p > 0.0 && n.player == vp {
            if let Some(m) = &n.model {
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
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn terminal_into(
        n: &Node,
        target: usize,
        opp: &[f64],
        pot: f64,
        payoff: &PayoffEngine,
        rake: f64,
        cap: f64,
        term: &mut TermScratch,
        out: &mut [f64],
    ) {
        if n.kind == 1 {
            let mult = n.fold_payoff(target, pot, rake, cap);
            if mult == 0.0 {
                out.fill(0.0);
                return;
            }
            payoff.compat_mul_into(target, opp, out, &mut term.card_sum, &mut term.nz);
            for dst in out.iter_mut() {
                *dst *= mult;
            }
            return;
        }
        let (half, half_plus_c) = n.showdown_payoff(pot, rake, cap);
        payoff.showdown_into(target, opp, half, half_plus_c, out, term);
    }
    /// Recursive `f64` DCFR+ traversal: the reference the flat `f32` engine is tested against.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn traverse(
        n: &mut Node,
        upd: usize,
        r0: &[f64],
        r1: &[f64],
        pot: f64,
        payoff: &PayoffEngine,
        pos: f64,
        neg: f64,
        sd: f64,
        rake: f64,
        cap: f64,
        vp: usize,
        rp: f64,
        frames: &mut [DepthFrame],
        term: &mut TermScratch,
        out: &mut [f64],
    ) {
        if n.kind != 0 {
            Self::terminal_into(
                n,
                upd,
                if upd == 0 { r1 } else { r0 },
                pot,
                payoff,
                rake,
                cap,
                term,
                out,
            );
            return;
        }
        let (frame, rest) = frames.split_first_mut().unwrap();
        let a = n.children.len();
        let h = n.hands;
        let has_rnr = Self::current_into(n, rp, vp, &mut frame.c, &mut frame.eff, &mut frame.sums);
        let eff = if has_rnr {
            &frame.eff[..h * a]
        } else {
            &frame.c[..h * a]
        };
        if n.player == upd {
            let reach = if upd == 0 { r0 } else { r1 };
            let opp = if upd == 0 { r1 } else { r0 };
            for j in 0..a {
                let val_j = &mut frame.action_vals[j * h..(j + 1) * h];
                if n.children[j].kind != 0 {
                    Self::terminal_into(
                        &n.children[j],
                        upd,
                        opp,
                        pot,
                        payoff,
                        rake,
                        cap,
                        term,
                        val_j,
                    );
                } else {
                    let ej = &eff[j * h..(j + 1) * h];
                    let cr = &mut frame.child_reach[..h];
                    for ((dst, &ri), &eji) in cr.iter_mut().zip(reach).zip(ej) {
                        *dst = ri * eji;
                    }
                    if upd == 0 {
                        Self::traverse(
                            &mut n.children[j],
                            upd,
                            cr,
                            r1,
                            pot,
                            payoff,
                            pos,
                            neg,
                            sd,
                            rake,
                            cap,
                            vp,
                            rp,
                            rest,
                            term,
                            val_j,
                        );
                    } else {
                        Self::traverse(
                            &mut n.children[j],
                            upd,
                            r0,
                            cr,
                            pot,
                            payoff,
                            pos,
                            neg,
                            sd,
                            rake,
                            cap,
                            vp,
                            rp,
                            rest,
                            term,
                            val_j,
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
                    let reg = &mut n.regret[j * h..(j + 1) * h];
                    let ssum = &mut n.strategy_sum[j * h..(j + 1) * h];
                    let vj = &frame.action_vals[j * h..(j + 1) * h];
                    let cj = &frame.c[j * h..(j + 1) * h];
                    for i in 0..h {
                        reg[i] = (reg[i] * pos + (vj[i] - cv[i])).max(0.0);
                        ssum[i] = ssum[i] * sd + reach[i] * cj[i];
                    }
                }
            } else {
                for j in 0..a {
                    let reg = &mut n.regret[j * h..(j + 1) * h];
                    let ssum = &mut n.strategy_sum[j * h..(j + 1) * h];
                    let vj = &frame.action_vals[j * h..(j + 1) * h];
                    let cj = &frame.c[j * h..(j + 1) * h];
                    for i in 0..h {
                        let r = reg[i];
                        reg[i] = r * (if r > 0.0 { pos } else { neg }) + (vj[i] - cv[i]);
                        ssum[i] = ssum[i] * sd + reach[i] * cj[i];
                    }
                }
            }
        } else {
            let opp_reach = if n.player == 0 { r0 } else { r1 };
            let out_len = out.len();
            let mut out_initialized = false;
            for j in 0..a {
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
                if !any_nz && n.children[j].kind != 0 {
                    continue;
                }
                let first = !out_initialized;
                let dst = if first {
                    out_initialized = true;
                    &mut *out
                } else {
                    &mut frame.child_out[..out_len]
                };
                if n.player == 0 {
                    Self::traverse(
                        &mut n.children[j],
                        upd,
                        cr,
                        r1,
                        pot,
                        payoff,
                        pos,
                        neg,
                        sd,
                        rake,
                        cap,
                        vp,
                        rp,
                        rest,
                        term,
                        dst,
                    );
                } else {
                    Self::traverse(
                        &mut n.children[j],
                        upd,
                        r0,
                        cr,
                        pot,
                        payoff,
                        pos,
                        neg,
                        sd,
                        rake,
                        cap,
                        vp,
                        rp,
                        rest,
                        term,
                        dst,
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
    /// Best response (`br`) and average-strategy value (`ev`) of `target` in one pass: both need
    /// exactly the same opponent reaches and terminal values and differ only in how `target`'s own
    /// nodes combine their children. `root_ev`, if given, receives the per-action values
    /// (action-major) at `n`, which must be a decision node of `target`.
    #[allow(clippy::too_many_arguments)]
    fn br_and_ev(
        n: &Node,
        target: usize,
        opp: &[f64],
        g: &EvalGame,
        frames: &mut [EvalFrame],
        term: &mut TermScratch,
        br: &mut [f64],
        ev: &mut [f64],
        mut root_ev: Option<&mut [f64]>,
    ) {
        let EvalGame {
            pot,
            payoff,
            rake,
            cap,
            vp,
            rp,
        } = *g;
        if n.kind != 0 {
            Self::terminal_into(n, target, opp, pot, payoff, rake, cap, term, br);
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
        let h = n.hands;
        let len = br.len();
        let (cbr, cev) = (&mut cbr[..len], &mut cev[..len]);
        Self::average_into(n, rp, vp, avg, sums);
        if n.player != target {
            br.fill(0.0);
            ev.fill(0.0);
            for (child, avg_j) in n.children.iter().zip(avg.chunks_exact(h)) {
                let cr = &mut reach[..h];
                if child_reach(opp, avg_j, cr) {
                    Self::br_and_ev(child, target, cr, g, rest, term, cbr, cev, None);
                    add_into(br, cbr);
                    add_into(ev, cev);
                }
            }
            return;
        }
        let mut own = OwnNode {
            best: &mut best[..len],
            model: n.model.as_deref().filter(|_| rp > 0.0 && target == vp),
            rp,
        };
        own.start(br, ev);
        for (j, (child, avg_j)) in n.children.iter().zip(avg.chunks_exact(h)).enumerate() {
            Self::br_and_ev(child, target, opp, g, rest, term, cbr, cev, None);
            own.add(j, avg_j, cbr, cev, br, ev);
            if let Some(out) = root_ev.as_deref_mut() {
                out[j * h..(j + 1) * h].copy_from_slice(cev);
            }
        }
        own.finish(br);
    }
    /// Evaluate the average strategy: `(br0, br1, ev0, ev1)` per unit of `norm`, plus the
    /// acting player's per-action root values (action-major) in `root_ev`.
    fn exploitability(
        n: &Node,
        w: [&[f64]; 2],
        g: &EvalGame,
        norm: f64,
        scratch: &mut Scratch,
        root_ev: &mut [f64],
    ) -> (f64, f64, f64, f64) {
        let mut br = [0.0; 2];
        let mut ev = [0.0; 2];
        for t in 0..2 {
            let len = w[t].len();
            let (b, e) = (&mut scratch.br[..len], &mut scratch.ev[..len]);
            let capture = (n.player == t).then_some(&mut *root_ev);
            Self::br_and_ev(
                n,
                t,
                w[1 - t],
                g,
                &mut scratch.frames,
                &mut scratch.term,
                b,
                e,
                capture,
            );
            let dot = |v: &[f64]| w[t].iter().zip(v).map(|(a, b)| a * b).sum::<f64>() / norm;
            (br[t], ev[t]) = (dot(b), dot(e));
        }
        (br[0], br[1], ev[0], ev[1])
    }
    pub(crate) fn avg_strategy(&self, n: &Node, vp: usize, rp: f64) -> Vec<Vec<f64>> {
        let a = n.actions.len().max(1);
        let h = n.hands;
        let mut avg = vec![0.0; h * a];
        let mut sums = vec![0.0; h];
        Self::average_into(n, rp, vp, &mut avg, &mut sums);
        let mut rows = vec![vec![0.0; a]; h];
        for j in 0..a {
            let col = &avg[j * h..(j + 1) * h];
            for (i, &v) in col.iter().enumerate() {
                rows[i][j] = v;
            }
        }
        rows
    }
}

/// Per-hand root action EVs: action-major counterfactual values divided by the compatible
/// opponent weight of each hand.
pub(crate) fn root_action_evs(root_ev: &[f64], opp_cm: &[f64]) -> Vec<Vec<f64>> {
    let h = opp_cm.len();
    opp_cm
        .iter()
        .enumerate()
        .map(|(i, &cm)| {
            root_ev
                .iter()
                .skip(i)
                .step_by(h)
                .map(|&v| if cm > 1e-15 { v / cm } else { 0.0 })
                .collect()
        })
        .collect()
}

/// Remove the residue CFR leaves on actions that are dominated against *every* opponent
/// strategy, at a root facing a bet:
/// - a hand that is never behind (expected showdown result >= 0 against every compatible
///   opponent combo) gains at least half the pot by calling, so it never folds;
/// - a drawing-dead hand (loses to every compatible combo) loses its whole call by calling,
///   so it never calls.
///
/// Regret matching gives a dominated action positive regret whenever the current mix is worse
/// than it (e.g. during an early all-in-bluff phase), so a run stopped at the exploitability
/// target can still show e.g. 0.26% calls with a dead hand. The mass moves to fold/call; one
/// pass after the iterations, so the solve itself is unchanged.
#[allow(clippy::too_many_arguments)]
pub(crate) fn purify_dominated_root(
    avg: &mut [Vec<f64>],
    actions: &[(String, f64)],
    acting: usize,
    payoff: &PayoffEngine,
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
    let r = if rake > 0.0 {
        (called * rake).min(if cap > 0.0 { cap } else { called })
    } else {
        0.0
    };
    let never_behind_dominates = 0.5 * (pot - r) > -my;
    match &payoff.win {
        WinKernel::RiverSweep {
            groups,
            oop_entries,
            ip_entries,
            ..
        } => {
            let n = if acting == 0 { payoff.n0 } else { payoff.n1 };
            let mut total_cnt = 0i32;
            let mut total_card = [0i32; 52];
            let th_entries = if acting == 0 { ip_entries } else { oop_entries };
            let th_sentinel = th_entries.len() as u16;
            for e in th_entries {
                total_cnt += 1;
                total_card[e.c0 as usize] += 1;
                total_card[e.c1 as usize] += 1;
            }
            let mut above_cnt = 0i32;
            let mut above_card = [0i32; 52];
            for g in groups.iter().rev() {
                let (my_slice, th_slice) = if acting == 0 {
                    (
                        &oop_entries[g.oop_start as usize..g.oop_end as usize],
                        &ip_entries[g.ip_start as usize..g.ip_end as usize],
                    )
                } else {
                    (
                        &ip_entries[g.ip_start as usize..g.ip_end as usize],
                        &oop_entries[g.oop_start as usize..g.oop_end as usize],
                    )
                };
                for e in my_slice {
                    let i = e.idx as usize;
                    if i >= n {
                        continue;
                    }
                    let same = i32::from(e.same_opp != th_sentinel);
                    let total_compat =
                        total_cnt - total_card[e.c0 as usize] - total_card[e.c1 as usize] + same;
                    if total_compat <= 0 {
                        continue;
                    }
                    let losses = above_cnt - above_card[e.c0 as usize] - above_card[e.c1 as usize];
                    let row = &mut avg[i];
                    if losses == 0 && never_behind_dominates && row[fold] > 0.0 {
                        row[call] += row[fold];
                        row[fold] = 0.0;
                    } else if losses == total_compat && row[call] > 0.0 {
                        row[fold] += row[call];
                        row[call] = 0.0;
                    }
                }
                for e in th_slice {
                    above_cnt += 1;
                    above_card[e.c0 as usize] += 1;
                    above_card[e.c1 as usize] += 1;
                }
            }
        }
        WinKernel::Dense { win, win_t } => {
            let (n, m, w_mat, sgn) = if acting == 0 {
                (payoff.n0, payoff.n1, win, 1.0)
            } else {
                (payoff.n1, payoff.n0, win_t, -1.0)
            };
            let blocker_masks: Option<(Vec<u64>, Vec<u64>)> = match &payoff.compat {
                CompatKernel::CardBlocker {
                    oop_cards,
                    ip_cards,
                    ..
                } => {
                    let om: Vec<u64> = oop_cards
                        .iter()
                        .map(|&(a, b)| (1u64 << a) | (1u64 << b))
                        .collect();
                    let im: Vec<u64> = ip_cards
                        .iter()
                        .map(|&(a, b)| (1u64 << a) | (1u64 << b))
                        .collect();
                    Some(if acting == 0 { (om, im) } else { (im, om) })
                }
                _ => None,
            };
            for (i, row) in avg.iter_mut().enumerate().take(n) {
                let wrow = w_mat.row(i);
                let (mut any, mut never_behind, mut dead) = (false, true, true);
                match (&payoff.compat, &blocker_masks) {
                    (CompatKernel::AllOnes, _) => {
                        for &wv in wrow.iter().take(m) {
                            let w = sgn * wv;
                            any = true;
                            never_behind &= w >= 0.0;
                            dead &= w <= -1.0;
                            if !never_behind && !dead {
                                break;
                            }
                        }
                    }
                    (CompatKernel::CardBlocker { .. }, Some((my_m, th_m))) => {
                        let mm = my_m[i];
                        for (&tm, &wv) in th_m.iter().zip(wrow).take(m) {
                            if mm & tm != 0 {
                                continue;
                            }
                            let w = sgn * wv;
                            any = true;
                            never_behind &= w >= 0.0;
                            dead &= w <= -1.0;
                            if !never_behind && !dead {
                                break;
                            }
                        }
                    }
                    (CompatKernel::Dense { mat, mat_t }, _) => {
                        let crow = if acting == 0 {
                            mat.row(i)
                        } else {
                            mat_t.row(i)
                        };
                        for (&cv, &wv) in crow.iter().zip(wrow).take(m) {
                            if cv == 0.0 {
                                continue;
                            }
                            let w = sgn * wv;
                            any = true;
                            never_behind &= w >= 0.0;
                            dead &= w <= -1.0;
                            if !never_behind && !dead {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
                if !any {
                    continue;
                }
                if never_behind && never_behind_dominates && row[fold] > 0.0 {
                    row[call] += row[fold];
                    row[fold] = 0.0;
                } else if dead && row[call] > 0.0 {
                    row[fold] += row[call];
                    row[call] = 0.0;
                }
            }
        }
    }
}

pub(crate) fn model_strategy(
    actions: &[(String, f64)],
    facing: Option<&std::collections::BTreeMap<String, f64>>,
    unopened: Option<&std::collections::BTreeMap<String, f64>>,
) -> Option<Vec<f64>> {
    let is_facing = actions.iter().any(|(s, _)| s == "fold");
    let bias = if is_facing {
        facing
    } else {
        unopened.or(facing)
    }?;
    let groups: Vec<_> = actions
        .iter()
        .map(|(s, _)| {
            if !is_facing && action_group(s) == "raise" {
                "bet"
            } else {
                action_group(s)
            }
        })
        .collect();
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for g in &groups {
        *counts.entry(g).or_default() += 1
    }
    let mut row = vec![0.0; actions.len()];
    let mut matched = 0.0;
    let mut unmatched = Vec::new();
    for (i, g) in groups.iter().enumerate() {
        if let Some(v) = bias.get(*g) {
            let x = v.max(0.0) / counts[g] as f64;
            row[i] = x;
            matched += x
        } else {
            unmatched.push(i)
        }
    }
    if row.iter().all(|x| *x == 0.0) {
        return None;
    }
    if !unmatched.is_empty() && matched < 1.0 - 1e-9 {
        let share = (1.0 - matched) / unmatched.len() as f64;
        for i in unmatched {
            row[i] = share
        }
    }
    let sum: f64 = row.iter().sum();
    if sum <= 1e-12 {
        return None;
    }
    for x in &mut row {
        *x /= sum
    }
    Some(row)
}

pub(crate) fn prepare_range_items(
    hr: &HandRange,
    dead: &std::collections::HashSet<Card>,
    max: usize,
    must: Option<Combo>,
    board: Option<&[Card]>,
) -> Vec<(Combo, f64)> {
    // One combo per side is the smallest solvable range.
    let max = max.max(1);
    let dead = dead.iter().fold(0u64, |m, &c| m | (1 << c));
    let alive = |c: Combo| dead & ((1 << c.0) | (1 << c.1)) == 0;
    let mut items: Vec<(Combo, f64)> = Vec::with_capacity(hr.weights.len() + 1);
    items.extend(
        hr.weights
            .iter()
            .filter(|(c, w)| **w > 0.0 && w.is_finite() && alive(**c))
            .map(|(c, w)| (*c, *w)),
    );
    if items.len() <= max {
        items.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        if let Some(c) = must {
            let c = canonical_combo(c.0, c.1);
            if alive(c) && !items.iter().any(|x| x.0 == c) {
                items.push((c, *hr.weights.get(&c).unwrap_or(&0.25)))
            }
        }
        return items;
    }
    // Ascending (strength, second rank, first rank, combo), packed into one integer key with the
    // item index in the low bits.
    let mut cards = [0u8; 7];
    let len = 2 + board.map_or(0, |b| b.len().min(5));
    if let Some(b) = board {
        cards[2..len].copy_from_slice(&b[..len - 2]);
    }
    let mut order: Vec<u64> = items
        .iter()
        .enumerate()
        .map(|(i, &(c, _))| {
            let strength = if board.is_some() {
                (cards[0], cards[1]) = c;
                evaluate_hand(&cards[..len])
            } else {
                u32::from(c.0 >> 2 == c.1 >> 2)
            };
            let tie = (u64::from(c.1 >> 2) << 16)
                | (u64::from(c.0 >> 2) << 12)
                | (u64::from(c.0) << 6)
                | u64::from(c.1);
            (u64::from(strength) << 32) | (tie << 12) | i as u64
        })
        .collect();
    order.sort_unstable();
    let items: Vec<_> = order.iter().map(|k| items[(k & 0xfff) as usize]).collect();
    let m = items.len();
    let scale = m as f64 / max as f64;
    let mut out = Vec::with_capacity(max);
    for i in 0..max {
        let ix = (((i as f64 + 0.5) * m as f64 / max as f64) as usize).min(m - 1);
        out.push((items[ix].0, items[ix].1 * scale))
    }
    if let Some(c) = must {
        let c = canonical_combo(c.0, c.1);
        if alive(c) && !out.iter().any(|x| x.0 == c) {
            if let Some(i) = items.iter().position(|x| x.0 == c) {
                let slot = (i * max / m).min(max - 1);
                out[slot] = (c, *hr.weights.get(&c).unwrap_or(&0.5) * scale)
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::cards::card_from_str;
    fn setup() -> ([Card; 5], Combo, Combo, Combo, RiverDCFRSolver) {
        let b = ["2c", "3d", "7h", "9s", "Js"].map(|x| card_from_str(x).unwrap());
        let n = canonical_combo(card_from_str("Ah").unwrap(), card_from_str("Ad").unwrap());
        let a = canonical_combo(card_from_str("4h").unwrap(), card_from_str("5h").unwrap());
        let c = canonical_combo(card_from_str("Kc").unwrap(), card_from_str("Kd").unwrap());
        let s = RiverDCFRSolver::new(RiverSolverConfig {
            bet_sizes_pot: vec![1.0],
            raise_sizes_pot: vec![],
            include_all_in: false,
            max_raises: 1,
            iterations: 600,
            target_exploitability_pct: 0.01,
            check_every: 50,
            ..Default::default()
        });
        (b, n, a, c, s)
    }
    #[test]
    fn toy_equilibrium() {
        let (b, n, a, c, s) = setup();
        let r = s
            .solve(
                &b,
                &HandRange::new([(n, 1.0), (a, 1.0)]),
                &HandRange::new([(c, 1.0)]),
                10.0,
                10.0,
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
            )
            .unwrap();
        assert!((r.oop_ev - 7.5).abs() < 0.08, "{}", r.oop_ev);
        assert!(r.exploitability_pct_pot < 0.1);
        let ns = r.combo_decision(n).unwrap().0;
        let as_ = r.combo_decision(a).unwrap().0;
        assert!(ns.iter().find(|(k, _)| k == "bet_100p").unwrap().1 > 0.98);
        assert!((as_.iter().find(|(k, _)| k == "bet_100p").unwrap().1 - 0.5).abs() < 0.04);
    }
    #[test]
    fn rnr_and_rake_safety() {
        let (b, n, a, c, s) = setup();
        let o = HandRange::new([(n, 1.0), (a, 1.0)]);
        let i = HandRange::new([(c, 1.0)]);
        let bias = [("fold".to_string(), 0.9), ("call".to_string(), 0.1)]
            .into_iter()
            .collect();
        let r = s
            .solve(
                &b,
                &o,
                &i,
                10.0,
                10.0,
                0,
                0.0,
                0.0,
                0,
                0,
                None,
                0.0,
                0.0,
                0.65,
                Some(&bias),
                None,
            )
            .unwrap();
        assert!(r.gto_safety_exploitability_pct.is_some());
        assert!((r.oop_ev - 7.925).abs() < 0.06, "{}", r.oop_ev);
        let raked = s
            .solve(
                &b, &o, &i, 10.0, 10.0, 0, 0.0, 0.0, 0, 0, None, 0.05, 1.0, 0.0, None, None,
            )
            .unwrap();
        assert!(raked.oop_ev + raked.ip_ev < 10.0);
        let station = [("fold".to_string(), 0.1), ("call".to_string(), 0.9)]
            .into_iter()
            .collect();
        let res = s
            .solve(
                &b,
                &o,
                &i,
                10.0,
                10.0,
                0,
                0.0,
                0.0,
                0,
                0,
                None,
                0.0,
                0.0,
                0.65,
                Some(&station),
                None,
            )
            .unwrap();
        let air_mix = res
            .combo_decision(a)
            .unwrap()
            .0
            .iter()
            .find(|(k, _)| k == "bet_100p")
            .unwrap()
            .1;
        let nuts_mix = res
            .combo_decision(n)
            .unwrap()
            .0
            .iter()
            .find(|(k, _)| k == "bet_100p")
            .unwrap()
            .1;
        assert!(air_mix < 0.05);
        assert!(nuts_mix > 0.98);
        assert!((res.oop_ev - 7.925).abs() < 0.06);
    }

    #[test]
    fn mid_river_response_and_ranges() {
        let b = ["As", "Kd", "7c", "2s", "9h"].map(|s| card_from_str(s).unwrap());
        let dead: std::collections::HashSet<_> = b.into_iter().collect();
        let oop = HandRange::from_notation("AA,KK,QQ,76s,65s", dead.iter().copied()).unwrap();
        let ip = HandRange::from_notation("JJ,TT,99,AJs,KQs", dead.iter().copied()).unwrap();
        let solver = RiverDCFRSolver::new(RiverSolverConfig {
            iterations: 300,
            max_combos_per_side: 80,
            target_exploitability_pct: 0.25,
            ..Default::default()
        });
        let initial = solver
            .solve(
                &b, &oop, &ip, 20.0, 60.0, 0, 0.0, 0.0, 0, 0, None, 0.0, 0.0, 0.0, None, None,
            )
            .unwrap();
        assert!((initial.oop_ev + initial.ip_ev - 20.0).abs() < 1e-6);
        assert!(initial.exploitability_pct_pot < 0.3);
        let facing = solver
            .solve(
                &b, &oop, &ip, 20.0, 60.0, 1, 10.0, 0.0, 0, 1, None, 0.0, 0.0, 0.0, None, None,
            )
            .unwrap();
        assert!((facing.oop_ev + facing.ip_ev - 20.0).abs() < 1e-6);
        assert!(facing.root_actions.iter().any(|(k, _)| k == "fold"));
        assert!(facing.root_actions.iter().any(|(k, _)| k == "call"));
    }

    #[test]
    fn river_sweep_matches_dense_matrix_kernel_exactly() {
        let board = ["As", "Kd", "7c", "2s", "9h"].map(|s| card_from_str(s).unwrap());
        let dead: std::collections::HashSet<_> = board.into_iter().collect();
        let oop = HandRange::from_notation(
            "AA,KK,QQ,JJ,77,AKs,AQs,KQs,QJs,JTs,T9s,98s,76s,65s,54s",
            dead.iter().copied(),
        )
        .unwrap();
        let ip = HandRange::from_notation(
            "KK,QQ,JJ,TT,99,AJs,ATs,KJs,KTs,QTs,AQo,KQo,87s",
            dead.iter().copied(),
        )
        .unwrap();
        let solver = RiverDCFRSolver::new(RiverSolverConfig {
            iterations: 120,
            target_exploitability_pct: 0.0,
            check_every: 40,
            time_budget_ms: 60_000,
            max_combos_per_side: 60,
            ..Default::default()
        });
        let facing_bias: std::collections::BTreeMap<String, f64> = [
            ("fold".into(), 0.72),
            ("call".into(), 0.22),
            ("raise".into(), 0.06),
        ]
        .into_iter()
        .collect();
        let unopened_bias: std::collections::BTreeMap<String, f64> =
            [("check".into(), 0.68), ("bet".into(), 0.32)]
                .into_iter()
                .collect();

        let o = prepare_range_items(&oop, &dead, 60, None, Some(&board));
        let p = prepare_range_items(&ip, &dead, 60, None, Some(&board));
        let oc: Vec<_> = o.iter().map(|x| x.0).collect();
        let ic: Vec<_> = p.iter().map(|x| x.0).collect();
        let w0: Vec<_> = o.iter().map(|x| x.1).collect();
        let w1: Vec<_> = p.iter().map(|x| x.1).collect();
        let (compat, win) = native::river_matrices(&board, &oc, &ic).unwrap();

        for (acting, c0, c1, raises, rake, cap, rnr_p) in [
            (0usize, 0.0, 0.0, 0usize, 0.0, 0.0, 0.0),
            (1, 10.0, 0.0, 1, 0.05, 3.0, 0.0),
            (0, 0.0, 0.0, 0, 0.04, 2.0, 0.55),
            (1, 10.0, 0.0, 1, 0.0, 0.0, 0.65),
        ] {
            let fb = (rnr_p > 0.0).then_some(&facing_bias);
            let ub = (rnr_p > 0.0).then_some(&unopened_bias);
            let fast = solver
                .solve(
                    &board, &oop, &ip, 20.0, 60.0, acting, c0, c1, 0, raises, None, rake, cap,
                    rnr_p, fb, ub,
                )
                .unwrap();
            let dense = solver
                .solve_from_matrices(
                    oc.clone(),
                    ic.clone(),
                    w0.clone(),
                    w1.clone(),
                    compat.clone(),
                    win.clone(),
                    20.0,
                    60.0,
                    acting,
                    c0,
                    c1,
                    0,
                    raises,
                    rake,
                    cap,
                    rnr_p,
                    fb,
                    ub,
                )
                .unwrap();
            assert!((fast.oop_ev - dense.oop_ev).abs() < 1e-10, "oop_ev diff");
            assert!((fast.ip_ev - dense.ip_ev).abs() < 1e-10, "ip_ev diff");
            assert!(
                (fast.exploitability_pct_pot - dense.exploitability_pct_pot).abs() < 1e-10,
                "exploit diff"
            );
            assert_eq!(fast.rnr_nodes_modeled, dense.rnr_nodes_modeled);
            for (r1, r2) in fast.root_strategy.iter().zip(&dense.root_strategy) {
                for (a, b) in r1.iter().zip(r2) {
                    assert!((a - b).abs() < 1e-10, "strategy diff: {a} vs {b}");
                }
            }
            for (r1, r2) in fast.root_action_evs.iter().zip(&dense.root_action_evs) {
                for (a, b) in r1.iter().zip(r2) {
                    assert!((a - b).abs() < 1e-10, "ev diff: {a} vs {b}");
                }
            }
        }
    }

    /// Runs `iters` iterations on the recursive `f64` reference and on the flat engine and returns
    /// both trees with exported strategy sums.
    #[allow(clippy::too_many_arguments)]
    fn run_both(
        s: &RiverDCFRSolver,
        payoff: &PayoffEngine,
        w: [&[f64]; 2],
        (acting, c0, c1, raises): (usize, f64, f64, usize),
        (rake, cap): (f64, f64),
        (rp, bias): (f64, Option<&std::collections::BTreeMap<String, f64>>),
        iters: usize,
        portable: bool,
    ) -> [Node; 2] {
        let vp = 1 - acting;
        let mut modeled = 0;
        let (pot, stack) = (20.0, 70.0);
        let root = s.build(
            acting,
            c0,
            c1,
            pot,
            stack,
            0,
            raises,
            payoff.n0,
            payoff.n1,
            vp,
            bias,
            bias,
            &mut modeled,
        );
        assert_eq!(rp > 0.0, modeled > 0);
        let mut flat =
            flat::FlatDcfr::new(&root, payoff, w[0], w[1], pot, rake, cap, vp, rp).unwrap();
        if portable {
            flat.force_portable();
        }
        let mut exported = root.clone();
        let mut reference = root;
        fn alloc(n: &mut Node) {
            n.regret = vec![0.0; n.strategy_sum.len()];
            n.children.iter_mut().for_each(alloc);
        }
        alloc(&mut reference);
        let (d, a) = reference.max_depth_and_actions();
        let h = payoff.n0.max(payoff.n1);
        let mut frames: Vec<_> = (0..d).map(|_| DepthFrame::new(h, a)).collect();
        let mut term = TermScratch::new(h);
        for t in 1..=iters {
            let disc = s.discount(t);
            flat.iterate(disc);
            for u in 0..2 {
                let mut out = vec![0.0; w[u].len()];
                RiverDCFRSolver::traverse(
                    &mut reference,
                    u,
                    w[0],
                    w[1],
                    pot,
                    payoff,
                    f64::from(disc.pos),
                    f64::from(disc.neg),
                    f64::from(disc.sd),
                    rake,
                    cap,
                    vp,
                    rp,
                    &mut frames,
                    &mut term,
                    &mut out,
                );
            }
        }
        flat.export(&mut exported);
        [reference, exported]
    }

    fn assert_sums_close(a: &Node, b: &Node, tol: f64, what: &str) {
        let scale = a.strategy_sum.iter().fold(1e-3f64, |m, x| m.max(x.abs()));
        for (x, y) in a.strategy_sum.iter().zip(&b.strategy_sum) {
            assert!(
                (x - y).abs() <= tol * scale,
                "{what}: {x} vs {y} (scale {scale})"
            );
        }
        for (x, y) in a.children.iter().zip(&b.children) {
            assert_sums_close(x, y, tol, what);
        }
    }

    /// The flat `f32` engine must follow the `f64` reference on every kernel: rank sweep, dense
    /// win matrix, card-removal / all-ones / arbitrary compat, RNR mixing, negative-regret
    /// discounting, wide nodes, AVX2 and portable.
    #[test]
    fn flat_engine_matches_f64_reference() {
        let board = ["As", "Kd", "7c", "2s", "9h"].map(|s| card_from_str(s).unwrap());
        let live: Vec<Combo> = poketext_core::cards::ALL_COMBOS
            .iter()
            .copied()
            .filter(|c| !board.contains(&c.0) && !board.contains(&c.1))
            .collect();
        let pick = |n: usize, step: usize| -> Vec<Combo> {
            (0..n).map(|i| live[(i * step + 3) % live.len()]).collect()
        };
        let ranks = |cs: &[Combo]| -> Vec<u32> {
            cs.iter()
                .map(|c| {
                    evaluate_hand(&[c.0, c.1, board[0], board[1], board[2], board[3], board[4]])
                })
                .collect()
        };
        let weight =
            |n: usize| -> Vec<f64> { (0..n).map(|i| 0.1 + (i % 7) as f64 / 7.0).collect() };
        let river = |o: &[Combo], i: &[Combo]| {
            PayoffEngine::from_river_ranks(o, i, &ranks(o), &ranks(i)).unwrap()
        };
        let mut games = Vec::new();
        for (n0, n1) in [(130, 97), (70, 9), (1, 81), (61, 40), (3, 2)] {
            let (o, i) = (pick(n0, 17), pick(n1, 29));
            games.push((format!("river {n0}x{n1}"), river(&o, &i)));
        }
        let (o, i) = (pick(83, 17), pick(75, 29));
        let (compat, win) = native::flop_expected_matrices(&board[..3], &o, &i, 60, 1).unwrap();
        let mut odd = compat.clone();
        odd.data.iter_mut().step_by(5).for_each(|x| *x *= 0.5);
        let ones = Matrix {
            data: vec![1.0; compat.data.len()],
            ..compat.clone()
        };
        for (name, c) in [("blocker", compat), ("dense", odd), ("ones", ones)] {
            let payoff = PayoffEngine::from_matrices(&o, &i, c, win.clone());
            games.push((format!("matrices {name}"), payoff));
        }
        let bias = [
            ("fold", 0.6),
            ("call", 0.3),
            ("raise", 0.1),
            ("bet", 0.3),
            ("check", 0.7),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let base = RiverSolverConfig::default();
        let wide = RiverSolverConfig {
            bet_sizes_pot: vec![0.2, 0.33, 0.5, 0.66, 0.8, 1.0, 1.25, 1.5],
            raise_sizes_pot: vec![0.7, 1.0, 1.3],
            dcfr_beta: 0.5,
            ..base.clone()
        };
        for (name, payoff) in &games {
            let (w0, w1) = (weight(payoff.n0), weight(payoff.n1));
            for (config, spot, rake, rnr) in [
                (&base, (0, 0.0, 0.0, 0), (0.0, 0.0), (0.0, None)),
                (&base, (1, 10.0, 0.0, 1), (0.05, 2.0), (0.0, None)),
                (&base, (0, 0.0, 0.0, 0), (0.05, 0.0), (0.4, Some(&bias))),
                (&wide, (0, 0.0, 0.0, 0), (0.0, 0.0), (0.0, None)),
                (&wide, (1, 0.0, 0.0, 0), (0.0, 0.0), (0.4, Some(&bias))),
            ] {
                let s = RiverDCFRSolver::new(config.clone());
                for portable in [false, true] {
                    let [a, b] = run_both(&s, payoff, [&w0, &w1], spot, rake, rnr, 4, portable);
                    let what = format!("{name} {spot:?} rnr {} portable {portable}", rnr.0);
                    assert_sums_close(&a, &b, 2e-3, &what);
                }
            }
        }
    }

    /// Rounding must not change what the solver converges to.
    #[test]
    fn flat_engine_converges_like_f64_reference() {
        let board = ["Qs", "8d", "4c", "2h", "Jh"].map(|s| card_from_str(s).unwrap());
        let dead = board.into_iter().collect();
        let o = prepare_range_items(&HandRange::uniform(board), &dead, 150, None, Some(&board));
        let split = |v: Vec<(Combo, f64)>| -> (Vec<Combo>, Vec<f64>) { v.into_iter().unzip() };
        let (oc, w0) = split(o);
        let ip = HandRange::from_notation("22+,A2s+,K8s+,Q9s+,ATo+,KTo+", board).unwrap();
        let (ic, w1) = split(prepare_range_items(&ip, &dead, 110, None, Some(&board)));
        let ranks = |cs: &[Combo]| -> Vec<u32> {
            cs.iter()
                .map(|c| {
                    evaluate_hand(&[c.0, c.1, board[0], board[1], board[2], board[3], board[4]])
                })
                .collect()
        };
        let payoff = PayoffEngine::from_river_ranks(&oc, &ic, &ranks(&oc), &ranks(&ic)).unwrap();
        let s = RiverDCFRSolver::new(RiverSolverConfig::default());
        let w = [w0.as_slice(), w1.as_slice()];
        let trees = run_both(
            &s,
            &payoff,
            w,
            (0, 0.0, 0.0, 0),
            (0.05, 3.0),
            (0.0, None),
            250,
            false,
        );
        let mut scratch = Scratch::new(oc.len(), ic.len(), 8, 8);
        let mut cm = vec![0.0; oc.len()];
        payoff.compat_mul_into(0, &w1, &mut cm, &mut [0.0; 52], &mut Vec::new());
        let norm: f64 = w0.iter().zip(&cm).map(|(a, b)| a * b).sum();
        let game = EvalGame {
            pot: 20.0,
            payoff: &payoff,
            rake: 0.05,
            cap: 3.0,
            vp: 1,
            rp: 0.0,
        };
        let mut root_ev = vec![0.0; oc.len() * 8];
        let [r, f] = trees.map(|t| {
            RiverDCFRSolver::exploitability(&t, w, &game, norm, &mut scratch, &mut root_ev)
        });
        assert!(
            (r.2 - f.2).abs() < 2e-3 && (r.3 - f.3).abs() < 2e-3,
            "{r:?} vs {f:?}"
        );
        let gap = |x: (f64, f64, f64, f64)| 0.5 * (x.0 - x.2 + x.1 - x.3);
        assert!(gap(r) > 0.0 && gap(f) > 0.0);
        assert!((gap(r) - gap(f)).abs() < 2e-3, "{} vs {}", gap(r), gap(f));
    }
}
