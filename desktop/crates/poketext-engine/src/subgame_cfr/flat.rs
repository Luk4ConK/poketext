//! Flat `f32` DCFR+ traversal shared by the single-street solver ([`super::RiverDCFRSolver`]) and
//! both streets of [`crate::turn_two_street`].
//!
//! The callers' trees stay the source of truth for action labels and the exact `f64` evaluation;
//! this module only runs the iterations. A [`Topology`] is a forest: one root for a single-street
//! solve, or every river subtree behind one river card, which share that card's hand ranks and are
//! therefore updated together. One traversal for the updating player `u` is three non-recursive
//! phases over contiguous SIMD-aligned arenas:
//!
//! 1. **forward** (preorder): regret matching and reach propagation for every decision node;
//! 2. **terminals**: every fold/showdown of the tree is evaluated in one batch. Leaves become
//!    *groups* `(A, B)` of opponent vectors with result `q = ls * compat * A + ts * win * B` (and
//!    `p = ps * compat * A` for our own fold). Because the kernels are linear, 8 or 16 groups go
//!    through the card-removal / hand-rank sweep at once, one per SIMD lane, so the
//!    index-dependent control flow is paid once per batch and no gathers are needed;
//! 3. **backward** (reverse preorder): counterfactual values, regrets and strategy sums.
//!
//! *External* leaves let a caller play a later street between the phases: it reads the reaches after
//! [`Work::down`] and provides the values before [`Work::up`].
//!
//! All kernels are generic over [`V8`]; the AVX2+FMA instantiation is chosen at runtime and the
//! portable one compiles everywhere.
use super::{BlockerMaps, CompatKernel, Node, PayoffEngine, RankEntry, SweepSegment, WinKernel};
use crate::native::Matrix;
use parking_lot::Mutex;
use std::sync::Arc;

/// Eight `f32` lanes. Every method must be `#[inline(always)]` so the AVX2 instantiation ends up
/// inside a `#[target_feature]` function.
trait V8: Copy {
    unsafe fn load(p: *const f32) -> Self;
    unsafe fn store(self, p: *mut f32);
    unsafe fn splat(x: f32) -> Self;
    unsafe fn add(self, o: Self) -> Self;
    unsafe fn sub(self, o: Self) -> Self;
    unsafe fn mul(self, o: Self) -> Self;
    /// `self * b + c`.
    unsafe fn mul_add(self, b: Self, c: Self) -> Self;
    unsafe fn max(self, o: Self) -> Self;
    unsafe fn recip(self) -> Self;
    /// Lane-wise `if self > thr { a } else { b }`.
    unsafe fn select_gt(self, thr: Self, a: Self, b: Self) -> Self;
    unsafe fn transpose(m: [Self; 8]) -> [Self; 8];
    /// `transpose` of the rows at `p`.
    #[inline(always)]
    unsafe fn load_transposed(p: [*const f32; 8]) -> [Self; 8] {
        let mut m = [Self::splat(0.0); 8];
        for (x, p) in m.iter_mut().zip(p) {
            *x = Self::load(p);
        }
        Self::transpose(m)
    }
}

#[derive(Clone, Copy)]
struct Portable([f32; 8]);
impl Portable {
    #[inline(always)]
    fn zip(self, o: Self, f: impl Fn(f32, f32) -> f32) -> Self {
        let mut r = [0.0; 8];
        for (r, (a, b)) in r.iter_mut().zip(self.0.iter().zip(&o.0)) {
            *r = f(*a, *b);
        }
        Self(r)
    }
}
impl V8 for Portable {
    #[inline(always)]
    unsafe fn load(p: *const f32) -> Self {
        Self(p.cast::<[f32; 8]>().read_unaligned())
    }
    #[inline(always)]
    unsafe fn store(self, p: *mut f32) {
        p.cast::<[f32; 8]>().write_unaligned(self.0);
    }
    #[inline(always)]
    unsafe fn splat(x: f32) -> Self {
        Self([x; 8])
    }
    #[inline(always)]
    unsafe fn add(self, o: Self) -> Self {
        self.zip(o, |a, b| a + b)
    }
    #[inline(always)]
    unsafe fn sub(self, o: Self) -> Self {
        self.zip(o, |a, b| a - b)
    }
    #[inline(always)]
    unsafe fn mul(self, o: Self) -> Self {
        self.zip(o, |a, b| a * b)
    }
    #[inline(always)]
    unsafe fn mul_add(self, b: Self, c: Self) -> Self {
        self.mul(b).add(c)
    }
    #[inline(always)]
    unsafe fn max(self, o: Self) -> Self {
        self.zip(o, |a, b| if a > b { a } else { b })
    }
    #[inline(always)]
    unsafe fn recip(self) -> Self {
        Self::splat(1.0).zip(self, |a, b| a / b)
    }
    #[inline(always)]
    unsafe fn select_gt(self, thr: Self, a: Self, b: Self) -> Self {
        let mut r = [0.0; 8];
        for i in 0..8 {
            r[i] = if self.0[i] > thr.0[i] { a.0[i] } else { b.0[i] };
        }
        Self(r)
    }
    #[inline(always)]
    unsafe fn transpose(m: [Self; 8]) -> [Self; 8] {
        let mut r = [Self([0.0; 8]); 8];
        for (i, row) in r.iter_mut().enumerate() {
            for (x, src) in row.0.iter_mut().zip(&m) {
                *x = src.0[i];
            }
        }
        r
    }
}

#[cfg(target_arch = "x86_64")]
mod avx {
    use super::V8;
    use std::arch::x86_64::*;
    #[derive(Clone, Copy)]
    pub(super) struct Avx(__m256);
    impl V8 for Avx {
        #[inline(always)]
        unsafe fn load(p: *const f32) -> Self {
            Self(_mm256_loadu_ps(p))
        }
        #[inline(always)]
        unsafe fn store(self, p: *mut f32) {
            _mm256_storeu_ps(p, self.0);
        }
        #[inline(always)]
        unsafe fn splat(x: f32) -> Self {
            Self(_mm256_set1_ps(x))
        }
        #[inline(always)]
        unsafe fn add(self, o: Self) -> Self {
            Self(_mm256_add_ps(self.0, o.0))
        }
        #[inline(always)]
        unsafe fn sub(self, o: Self) -> Self {
            Self(_mm256_sub_ps(self.0, o.0))
        }
        #[inline(always)]
        unsafe fn mul(self, o: Self) -> Self {
            Self(_mm256_mul_ps(self.0, o.0))
        }
        #[inline(always)]
        unsafe fn mul_add(self, b: Self, c: Self) -> Self {
            Self(_mm256_fmadd_ps(self.0, b.0, c.0))
        }
        #[inline(always)]
        unsafe fn max(self, o: Self) -> Self {
            Self(_mm256_max_ps(self.0, o.0))
        }
        #[inline(always)]
        unsafe fn recip(self) -> Self {
            Self(_mm256_div_ps(_mm256_set1_ps(1.0), self.0))
        }
        #[inline(always)]
        unsafe fn select_gt(self, thr: Self, a: Self, b: Self) -> Self {
            Self(_mm256_blendv_ps(
                b.0,
                a.0,
                _mm256_cmp_ps::<_CMP_GT_OQ>(self.0, thr.0),
            ))
        }
        /// Joining 128-bit halves while loading saves a third of the shuffles.
        #[inline(always)]
        unsafe fn load_transposed(p: [*const f32; 8]) -> [Self; 8] {
            let mut out = [Self(_mm256_setzero_ps()); 8];
            // No closures here: they would not inherit the caller's target features.
            for half in 0..2 {
                let mut m = [_mm256_setzero_ps(); 4];
                for (r, m) in m.iter_mut().enumerate() {
                    let lo = _mm_loadu_ps(p[r].add(4 * half));
                    let hi = _mm_loadu_ps(p[r + 4].add(4 * half));
                    *m = _mm256_insertf128_ps::<1>(_mm256_castps128_ps256(lo), hi);
                }
                let a0 = _mm256_unpacklo_ps(m[0], m[1]);
                let a1 = _mm256_unpackhi_ps(m[0], m[1]);
                let a2 = _mm256_unpacklo_ps(m[2], m[3]);
                let a3 = _mm256_unpackhi_ps(m[2], m[3]);
                out[4 * half] = Self(_mm256_shuffle_ps::<0x44>(a0, a2));
                out[4 * half + 1] = Self(_mm256_shuffle_ps::<0xEE>(a0, a2));
                out[4 * half + 2] = Self(_mm256_shuffle_ps::<0x44>(a1, a3));
                out[4 * half + 3] = Self(_mm256_shuffle_ps::<0xEE>(a1, a3));
            }
            out
        }
        #[inline(always)]
        unsafe fn transpose(m: [Self; 8]) -> [Self; 8] {
            let a0 = _mm256_unpacklo_ps(m[0].0, m[1].0);
            let a1 = _mm256_unpackhi_ps(m[0].0, m[1].0);
            let a2 = _mm256_unpacklo_ps(m[2].0, m[3].0);
            let a3 = _mm256_unpackhi_ps(m[2].0, m[3].0);
            let a4 = _mm256_unpacklo_ps(m[4].0, m[5].0);
            let a5 = _mm256_unpackhi_ps(m[4].0, m[5].0);
            let a6 = _mm256_unpacklo_ps(m[6].0, m[7].0);
            let a7 = _mm256_unpackhi_ps(m[6].0, m[7].0);
            let b0 = _mm256_shuffle_ps::<0x44>(a0, a2);
            let b1 = _mm256_shuffle_ps::<0xEE>(a0, a2);
            let b2 = _mm256_shuffle_ps::<0x44>(a1, a3);
            let b3 = _mm256_shuffle_ps::<0xEE>(a1, a3);
            let b4 = _mm256_shuffle_ps::<0x44>(a4, a6);
            let b5 = _mm256_shuffle_ps::<0xEE>(a4, a6);
            let b6 = _mm256_shuffle_ps::<0x44>(a5, a7);
            let b7 = _mm256_shuffle_ps::<0xEE>(a5, a7);
            [
                Self(_mm256_permute2f128_ps::<0x20>(b0, b4)),
                Self(_mm256_permute2f128_ps::<0x20>(b1, b5)),
                Self(_mm256_permute2f128_ps::<0x20>(b2, b6)),
                Self(_mm256_permute2f128_ps::<0x20>(b3, b7)),
                Self(_mm256_permute2f128_ps::<0x31>(b0, b4)),
                Self(_mm256_permute2f128_ps::<0x31>(b1, b5)),
                Self(_mm256_permute2f128_ps::<0x31>(b2, b6)),
                Self(_mm256_permute2f128_ps::<0x31>(b3, b7)),
            ]
        }
    }
}

/// Zero-initialised, 32-byte aligned `f32` buffer whose length is a multiple of 8.
struct Arena(Vec<Aligned>);
#[derive(Clone, Copy)]
#[repr(C, align(32))]
struct Aligned([f32; 8]);
impl Arena {
    fn new(len: usize) -> Self {
        Self(vec![Aligned([0.0; 8]); len.div_ceil(8)])
    }
    fn as_slice(&self) -> &[f32] {
        // SAFETY: `Aligned` is exactly eight `f32` without padding.
        unsafe { std::slice::from_raw_parts(self.0.as_ptr().cast(), self.0.len() * 8) }
    }
    fn as_mut_slice(&mut self) -> &mut [f32] {
        // SAFETY: as above, and `self` is borrowed mutably.
        unsafe { std::slice::from_raw_parts_mut(self.0.as_mut_ptr().cast(), self.0.len() * 8) }
    }
}

fn pad(n: usize) -> usize {
    n.div_ceil(8) * 8
}

const NONE: usize = usize::MAX;
/// Largest action count of one decision node the fixed-size kernels support.
const MAX_ACTIONS: usize = 512;
/// Kernels for up to this many actions are fully unrolled; larger `N` only bounds the arrays.
const MAX_CONST_ACTIONS: usize = 6;

pub(crate) struct FlatNode {
    player: usize,
    actions: usize,
    first_kid: usize,
    /// Offset of this node's action-major regret / strategy-sum block.
    slab: usize,
    /// Offset of its regret normalisers.
    norm: usize,
    model: Option<Vec<f32>>,
}

#[derive(Clone, Copy)]
pub(crate) enum Kid {
    Decision(usize),
    /// Fold payoff per target player.
    Fold([f32; 2]),
    /// `(half, half + c)`.
    Showdown(f32, f32),
    /// Leaf number `.0` whose value the caller computes.
    External(usize),
}

/// Terminal children of an opponent node, folded into the two group input vectors. A missing fold
/// or showdown is action 0 with zero payoffs.
#[derive(Clone, Copy)]
struct OppLeaf {
    fold_j: usize,
    fold_mult: f32,
    show_j: usize,
    /// Showdown payoff per unit of compatible reach.
    base: f32,
    win: f32,
    a: usize,
    b: usize,
}

/// `q = ls * (compat * A) + ts * (win * B)` and optionally `p = ps * (compat * A)`.
struct Group {
    a: usize,
    b: usize,
    q: usize,
    p: usize,
    ls: f32,
    ts: f32,
    ps: f32,
}

/// Static buffer layout of a traversal for one updating player.
struct Plan {
    /// Reach slots of the updating player / the opponent, per decision node.
    own: Vec<usize>,
    opp: Vec<usize>,
    /// Value slot per kid (`NONE` for terminal kids of opponent nodes).
    val: Vec<usize>,
    /// Reach slot each kid receives. Terminal kids share one slot nobody reads, so the forward
    /// kernels need no branches.
    reach: Vec<usize>,
    /// Value slots that add up to the value of each opponent node, as ranges of `terms`.
    terms_at: Vec<(usize, usize)>,
    terms: Vec<usize>,
    /// Decision nodes with nothing to pass on in the forward phase.
    idle: Vec<bool>,
    /// Value slot per decision node.
    out: Vec<usize>,
    leaf: Vec<Option<OppLeaf>>,
    /// `(own reach, opponent reach, value)` slot per external leaf.
    external: Vec<(usize, usize, usize)>,
    /// Groups evaluated together, at most 16 each.
    batches: Vec<Vec<Group>>,
    own_len: usize,
    opp_len: usize,
    val_len: usize,
}

/// Card-removal view of one direction (`target` hands against `their` hands).
struct Blockers {
    their: Vec<(u8, u8)>,
    /// `(card, card, index of the identical combo in their range or the zero row)`.
    mine: Vec<(u8, u8, u16)>,
}

enum FlatCompat {
    AllOnes,
    Blockers([Blockers; 2]),
    Dense([DenseMat; 2]),
}

/// `rows = opponent hands`, `stride = padded target hands`.
struct DenseMat {
    data: Arena,
    stride: usize,
}
impl DenseMat {
    fn from_fn(rows: usize, cols: usize, f: impl Fn(usize, usize) -> f32) -> Self {
        let stride = pad(cols);
        let mut data = Arena::new(rows * stride);
        for (r, row) in data.as_mut_slice().chunks_exact_mut(stride).enumerate() {
            for (c, x) in row[..cols].iter_mut().enumerate() {
                *x = f(r, c);
            }
        }
        Self { data, stride }
    }
}

enum FlatWin {
    /// Hands of both players are stored in ascending rank order.
    Sweep([Vec<SweepSegment>; 2]),
    Dense([DenseMat; 2]),
    /// The tree has no showdowns.
    Unused,
}

/// Decision trees under construction. Nodes must be added in preorder.
#[derive(Default)]
pub(crate) struct Forest {
    nodes: Vec<FlatNode>,
    kids: Vec<Kid>,
    roots: Vec<usize>,
    stride: [usize; 2],
    slab_len: usize,
    norm_len: usize,
}
impl Forest {
    pub(crate) fn new(hands: [usize; 2]) -> Self {
        Self {
            stride: hands.map(pad),
            ..Default::default()
        }
    }
    /// Declare the next added node to be a root.
    pub(crate) fn begin_tree(&mut self) {
        self.roots.push(self.nodes.len());
    }
    pub(crate) fn add(&mut self, player: usize, actions: usize, model: Option<&[f64]>) -> usize {
        self.nodes.push(FlatNode {
            player,
            actions,
            first_kid: self.kids.len(),
            slab: self.slab_len,
            norm: self.norm_len,
            model: model.map(|m| m.iter().map(|&x| x as f32).collect()),
        });
        self.slab_len += actions * self.stride[player];
        self.norm_len += self.stride[player];
        self.kids
            .resize(self.kids.len() + actions, Kid::Fold([0.0; 2]));
        self.nodes.len() - 1
    }
    pub(crate) fn set_kid(&mut self, node: usize, j: usize, kid: Kid) {
        let k = self.nodes[node].first_kid + j;
        self.kids[k] = kid;
    }
}

/// Immutable tree structure and buffer layout; one instance serves any number of [`Kernels`].
pub(crate) struct Topology {
    nodes: Vec<FlatNode>,
    roots: Vec<usize>,
    stride: [usize; 2],
    slab_len: usize,
    norm_len: usize,
    plans: [Plan; 2],
    vp: usize,
    rp: f32,
}
impl Topology {
    /// Padded hand count per player.
    pub(crate) fn stride(&self) -> [usize; 2] {
        self.stride
    }
    /// `sweep` must match [`Kernels::is_sweep`] of every kernel set used with this topology: the
    /// sweep yields `2 * won + tied = compat + win`, a matrix `win` itself, so the compat
    /// coefficient of a showdown is `half - win_pay` or `half` respectively.
    pub(crate) fn new(f: Forest, sweep: bool, vp: usize, rp: f64) -> anyhow::Result<Self> {
        anyhow::ensure!(
            f.nodes.iter().all(|n| n.actions <= MAX_ACTIONS),
            "too many bet sizes at one decision node (max {MAX_ACTIONS})"
        );
        anyhow::ensure!(
            f.stride.iter().all(|&s| s < u16::MAX as usize),
            "too many combos per side"
        );
        let plans = [0, 1].map(|u| build_plan(&f, u, sweep));
        Ok(Self {
            nodes: f.nodes,
            roots: f.roots,
            stride: f.stride,
            slab_len: f.slab_len,
            norm_len: f.norm_len,
            plans,
            vp,
            rp: rp as f32,
        })
    }
}

/// Terminal evaluation of one board. Flat hand positions list only live hands.
pub(crate) struct Kernels {
    hands: [usize; 2],
    /// Flat position -> original hand index per player.
    perm: [Vec<u16>; 2],
    compat: FlatCompat,
    win: FlatWin,
}

/// Regrets and strategy sums of one forest on one board.
pub(crate) struct State {
    regret: Arena,
    /// `1 / sum(regret+)` per node and hand, or zero when no regret is positive. Every node is read
    /// by three passes per iteration but written by one, so only the update pass has to divide.
    norm: Arena,
    strategy_sum: Arena,
}
impl State {
    pub(crate) fn new(t: &Topology) -> Self {
        Self {
            regret: Arena::new(t.slab_len),
            norm: Arena::new(t.norm_len),
            strategy_sum: Arena::new(t.slab_len),
        }
    }
    /// Copy the strategy sums of `node` to `dst` (`[action * hands + hand]`, original order).
    /// Hands without a flat position (blocked by the board) get zero.
    pub(crate) fn export<T: From<f32> + Copy>(
        &self,
        t: &Topology,
        k: &Kernels,
        node: usize,
        hands: usize,
        dst: &mut [T],
    ) {
        let n = &t.nodes[node];
        let s = t.stride[n.player];
        let block = &self.strategy_sum.as_slice()[n.slab..n.slab + n.actions * s];
        dst.fill(T::from(0.0));
        for (dst, src) in dst.chunks_exact_mut(hands).zip(block.chunks_exact(s)) {
            for (&i, &x) in k.perm[n.player].iter().zip(src) {
                dst[i as usize] = T::from(x);
            }
        }
    }
}

/// Mutable traversal buffers; one per thread, reusable across boards of the same topology.
pub(crate) struct Work {
    own: [Arena; 2],
    opp: [Arena; 2],
    val: Arena,
    lane_a: Arena,
    lane_b: Arena,
    lane_p: Arena,
    lane_q: Arena,
    nz: Vec<(usize, f32)>,
    avx2: bool,
}
impl Work {
    pub(crate) fn new(t: &Topology) -> Self {
        #[cfg(target_arch = "x86_64")]
        let avx2 = std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma");
        #[cfg(not(target_arch = "x86_64"))]
        let avx2 = false;
        // One extra all-zero row: the "no identical combo" sentinel.
        let lane = || Arena::new((t.stride[0].max(t.stride[1]) + 1) * 16);
        Self {
            own: [0, 1].map(|u| Arena::new(t.plans[u].own_len)),
            opp: [0, 1].map(|u| Arena::new(t.plans[u].opp_len)),
            val: Arena::new(t.plans[0].val_len.max(t.plans[1].val_len)),
            lane_a: lane(),
            lane_b: lane(),
            lane_p: lane(),
            lane_q: lane(),
            nz: Vec::with_capacity(t.stride[0].max(t.stride[1]) + 1),
            avx2,
        }
    }
    /// Set `player`'s reach (original hand order) entering root `r` for `u`-traversals.
    pub(crate) fn set_root_reach(
        &mut self,
        t: &Topology,
        k: &Kernels,
        u: usize,
        r: usize,
        player: usize,
        reach: &[f32],
    ) {
        let (plan, root) = (&t.plans[u], t.roots[r]);
        let (buf, at) = if player == u {
            (&mut self.own[u], plan.own[root])
        } else {
            (&mut self.opp[u], plan.opp[root])
        };
        assert!(reach.len() >= k.hands[player]);
        let dst = &mut buf.as_mut_slice()[at..at + t.stride[player]];
        let (live, blocked) = dst.split_at_mut(k.perm[player].len());
        for (d, &i) in live.iter_mut().zip(&k.perm[player]) {
            // SAFETY: `perm` holds hand indices below `k.hands`, see the assertion.
            *d = unsafe { *reach.get_unchecked(i as usize) };
        }
        blocked.fill(0.0);
    }
    /// Counterfactual values of `u` at root `r` after a `u`-traversal, in original hand order;
    /// blocked hands get zero.
    pub(crate) fn root_values(
        &self,
        t: &Topology,
        k: &Kernels,
        u: usize,
        r: usize,
        out: &mut [f32],
    ) {
        assert!(out.len() >= k.hands[u]);
        let at = t.plans[u].out[t.roots[r]];
        out.fill(0.0);
        for (&i, &x) in k.perm[u].iter().zip(&self.val.as_slice()[at..]) {
            // SAFETY: as in `set_root_reach`.
            unsafe { *out.get_unchecked_mut(i as usize) = x };
        }
    }
    /// Reach (padded, flat hand order) of `player` at external leaf `x` after [`Self::down`].
    pub(crate) fn external_reach(&self, t: &Topology, u: usize, x: usize, player: usize) -> &[f32] {
        let (own, opp, _) = t.plans[u].external[x];
        let (buf, at) = if player == u {
            (&self.own[u], own)
        } else {
            (&self.opp[u], opp)
        };
        &buf.as_slice()[at..at + t.stride[player]]
    }
    /// Where [`Self::up`] expects `u`'s values (padded, flat hand order) of external leaf `x`.
    pub(crate) fn external_value(&mut self, t: &Topology, u: usize, x: usize) -> &mut [f32] {
        let at = t.plans[u].external[x].2;
        &mut self.val.as_mut_slice()[at..at + t.stride[u]]
    }
    /// One DCFR+ half-iteration: update `u`'s regrets and strategy sums in `state`.
    pub(crate) fn traverse(
        &mut self,
        t: &Topology,
        k: &Kernels,
        state: &mut State,
        u: usize,
        d: Discount,
    ) {
        self.phases::<true, true>(t, k, state, u, d);
    }
    /// First half of [`Self::traverse`]: reaches and terminal values.
    pub(crate) fn down(&mut self, t: &Topology, k: &Kernels, state: &mut State, u: usize) {
        self.phases::<true, false>(t, k, state, u, Discount::NONE);
    }
    /// Second half of [`Self::traverse`]: values and updates.
    pub(crate) fn up(
        &mut self,
        t: &Topology,
        k: &Kernels,
        state: &mut State,
        u: usize,
        d: Discount,
    ) {
        self.phases::<false, true>(t, k, state, u, d);
    }
    fn phases<const DOWN: bool, const UP: bool>(
        &mut self,
        t: &Topology,
        k: &Kernels,
        state: &mut State,
        u: usize,
        d: Discount,
    ) {
        #[cfg(target_arch = "x86_64")]
        if self.avx2 {
            // SAFETY: AVX2 and FMA were detected at construction.
            unsafe { traverse_avx2::<DOWN, UP>(self, t, k, state, u, d) };
            return;
        }
        // SAFETY: the portable kernels have no CPU requirement; see `traverse` for bounds.
        unsafe { traverse::<Portable, DOWN, UP>(self, t, k, state, u, d) };
    }
}

/// Per-iteration DCFR discount factors.
#[derive(Clone, Copy)]
pub(crate) struct Discount {
    pub(crate) pos: f32,
    pub(crate) neg: f32,
    pub(crate) sd: f32,
}
impl Discount {
    const NONE: Self = Self {
        pos: 1.0,
        neg: 1.0,
        sd: 1.0,
    };
    /// Factors of iteration `t` (1-based); `beta <= -50` means CFR+ style regret clamping.
    pub(crate) fn at(t: usize, alpha: f64, beta: f64, gamma: f64) -> Self {
        let t = t as f64;
        let ta = t.powf(alpha);
        let neg = if beta <= -50.0 {
            0.0
        } else {
            let tb = t.powf(beta);
            tb / (tb + 1.0)
        };
        Self {
            pos: (ta / (ta + 1.0)) as f32,
            neg: neg as f32,
            sd: (t / (t + 1.0)).powf(gamma) as f32,
        }
    }
}

/// The discount factors of all iterations. Tables are shared by all solves with equal parameters,
/// so a solve normally computes no power at all.
pub(crate) struct Schedule {
    params: [f64; 3],
    table: Arc<[Discount]>,
}
impl Schedule {
    pub(crate) fn new(alpha: f64, beta: f64, gamma: f64) -> Self {
        Self {
            params: [alpha, beta, gamma],
            table: Arc::new([]),
        }
    }
    /// [`Discount::at`] of iteration `t` (1-based).
    pub(crate) fn at(&mut self, t: usize) -> Discount {
        if t > self.table.len() {
            self.table = Self::shared(self.params, t);
        }
        self.table[t - 1]
    }
    fn shared(params: [f64; 3], len: usize) -> Arc<[Discount]> {
        type Tables = Vec<([u64; 3], Arc<[Discount]>)>;
        static TABLES: Mutex<Tables> = Mutex::new(Vec::new());
        /// More distinct parameter sets than any configuration uses.
        const MAX_TABLES: usize = 16;
        let key = params.map(f64::to_bits);
        let mut tables = TABLES.lock();
        let known = tables.iter().position(|(k, _)| *k == key);
        if let Some(i) = known {
            if tables[i].1.len() >= len {
                return Arc::clone(&tables[i].1);
            }
            tables.swap_remove(i);
        }
        let [alpha, beta, gamma] = params;
        let table: Arc<[Discount]> = (1..=len.next_power_of_two().max(256))
            .map(|t| Discount::at(t, alpha, beta, gamma))
            .collect();
        if tables.len() >= MAX_TABLES {
            tables.clear();
        }
        tables.push((key, Arc::clone(&table)));
        table
    }
}

/// The single-street solver's iteration engine: one tree, one board.
pub(super) struct FlatDcfr {
    topology: Topology,
    kernels: Kernels,
    state: State,
    work: Work,
}

/// Up to this many hands per side the dense matrix kernel is at least as fast as the sweep.
const DENSE_RIVER_MAX: usize = 64;

impl FlatDcfr {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        root: &Node,
        payoff: &PayoffEngine,
        w0: &[f64],
        w1: &[f64],
        pot: f64,
        rake: f64,
        cap: f64,
        vp: usize,
        rp: f64,
    ) -> anyhow::Result<Self> {
        let mut forest = Forest::new([payoff.n0, payoff.n1]);
        forest.begin_tree();
        flatten(root, pot, rake, cap, &mut forest);
        let dense = payoff.n0.max(payoff.n1) <= DENSE_RIVER_MAX;
        let kernels = Kernels::new(payoff, forest.stride, dense);
        let topology = Topology::new(forest, kernels.is_sweep(), vp, rp)?;
        let mut work = Work::new(&topology);
        for u in 0..2 {
            for (player, w) in [w0, w1].into_iter().enumerate() {
                let w: Vec<f32> = w.iter().map(|&x| x as f32).collect();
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

    /// One DCFR+ iteration: update player 0, then player 1.
    pub(super) fn iterate(&mut self, d: Discount) {
        for u in 0..2 {
            self.work
                .traverse(&self.topology, &self.kernels, &mut self.state, u, d);
        }
    }

    /// Copy the strategy sums back into `root` (original hand order, exact `f32 -> f64`).
    pub(super) fn export(&self, root: &mut Node) {
        let mut next = 0;
        self.export_node(root, &mut next);
    }
    fn export_node(&self, n: &mut Node, next: &mut usize) {
        let (t, k) = (&self.topology, &self.kernels);
        self.state.export(t, k, *next, n.hands, &mut n.strategy_sum);
        *next += 1;
        for ch in n.children.iter_mut().filter(|c| c.kind == 0) {
            self.export_node(ch, next);
        }
    }
}

fn flatten(n: &Node, pot: f64, rake: f64, cap: f64, f: &mut Forest) -> usize {
    let id = f.add(n.player, n.children.len(), n.model.as_deref());
    for (j, c) in n.children.iter().enumerate() {
        let kid = match c.kind {
            1 => Kid::Fold([0, 1].map(|t| c.fold_payoff(t, pot, rake, cap) as f32)),
            2 => {
                let (half, win) = c.showdown_payoff(pot, rake, cap);
                Kid::Showdown(half as f32, win as f32)
            }
            _ => Kid::Decision(flatten(c, pot, rake, cap, f)),
        };
        f.set_kid(id, j, kid);
    }
    id
}

fn build_plan(f: &Forest, u: usize, sweep: bool) -> Plan {
    let Forest {
        nodes,
        kids,
        roots,
        stride,
        ..
    } = f;
    let (su, so) = (stride[u], stride[1 - u]);
    fn take(len: &mut usize, by: usize) -> usize {
        let at = *len;
        *len += by;
        at
    }
    let (mut own_len, mut opp_len, mut val_len) = (0, 0, 0);
    let mut own = vec![0; nodes.len()];
    let mut opp = vec![0; nodes.len()];
    for &r in roots {
        own[r] = take(&mut own_len, su);
        opp[r] = take(&mut opp_len, so);
    }
    let mut val = vec![NONE; kids.len()];
    let mut reach = vec![NONE; kids.len()];
    let out: Vec<usize> = nodes.iter().map(|_| take(&mut val_len, su)).collect();
    let mut leaf = vec![None; nodes.len()];
    let externals = kids
        .iter()
        .filter(|k| matches!(k, Kid::External(_)))
        .count();
    let mut external = vec![(NONE, NONE, NONE); externals];
    let mut groups = Vec::new();
    for (d, n) in nodes.iter().enumerate() {
        let (mut fold, mut show) = (None, None);
        for j in 0..n.actions {
            let k = n.first_kid + j;
            match kids[k] {
                Kid::Decision(c) => {
                    val[k] = out[c];
                    if n.player == u {
                        own[c] = take(&mut own_len, su);
                        opp[c] = opp[d];
                        reach[k] = own[c];
                    } else {
                        own[c] = own[d];
                        opp[c] = take(&mut opp_len, so);
                        reach[k] = opp[c];
                    }
                }
                Kid::External(ix) => {
                    val[k] = take(&mut val_len, su);
                    external[ix] = if n.player == u {
                        reach[k] = take(&mut own_len, su);
                        (reach[k], opp[d], val[k])
                    } else {
                        reach[k] = take(&mut opp_len, so);
                        (own[d], reach[k], val[k])
                    };
                }
                Kid::Fold(m) => fold = Some((j, m[u])),
                Kid::Showdown(half, win) => {
                    show = Some((j, if sweep { half - win } else { half }, win));
                }
            }
        }
        // The betting tree gives a node at most one fold and one call/check-back showdown.
        if fold.is_none() && show.is_none() {
            continue;
        }
        let (fold_j, fold_mult) = fold.unwrap_or((NONE, 0.0));
        let (show_j, base, win) = show.unwrap_or((NONE, 0.0, 0.0));
        if n.player == u {
            let mut slot = |j: usize| {
                let at = take(&mut val_len, su);
                if j != NONE {
                    val[n.first_kid + j] = at;
                }
                at
            };
            groups.push(Group {
                a: opp[d],
                b: opp[d],
                q: slot(show_j),
                p: if fold_j == NONE { NONE } else { slot(fold_j) },
                ls: base,
                ts: win,
                ps: fold_mult,
            });
        } else {
            let (a, b) = (take(&mut opp_len, so), take(&mut opp_len, so));
            let action = |j: usize| if j == NONE { 0 } else { j };
            leaf[d] = Some(OppLeaf {
                fold_j: action(fold_j),
                fold_mult,
                show_j: action(show_j),
                base,
                win,
                a,
                b,
            });
            groups.push(Group {
                a,
                b,
                q: out[d],
                p: NONE,
                ls: 1.0,
                ts: 1.0,
                ps: 0.0,
            });
        }
    }
    // Own-node groups evaluate a single vector and are the only ones with a fold value.
    let (own_groups, opp_groups): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| g.a == g.b);
    let batches = plan_batches(own_groups, opp_groups);
    let idle = nodes
        .iter()
        .zip(&leaf)
        .map(|(n, leaf)| {
            let mut kids = reach[n.first_kid..n.first_kid + n.actions].iter();
            leaf.is_none() && kids.all(|&r| r == NONE)
        })
        .collect();
    let (mut terms, mut terms_at) = (Vec::new(), Vec::with_capacity(nodes.len()));
    for (d, n) in nodes.iter().enumerate() {
        let start = terms.len();
        if n.player != u {
            terms.extend(leaf[d].map(|_| out[d]));
            let kids = &val[n.first_kid..n.first_kid + n.actions];
            terms.extend(kids.iter().filter(|&&v| v != NONE));
        }
        terms_at.push((start, terms.len()));
    }
    let unread = [take(&mut own_len, su), take(&mut opp_len, so)];
    for n in nodes {
        for r in &mut reach[n.first_kid..n.first_kid + n.actions] {
            if *r == NONE {
                *r = unread[usize::from(n.player != u)];
            }
        }
    }
    Plan {
        own,
        opp,
        val,
        reach,
        terms_at,
        terms,
        idle,
        out,
        leaf,
        external,
        batches,
        own_len,
        opp_len,
        val_len,
    }
}

/// Distribute the groups over batches of 8 or 16 lanes. Batches with only one kind of group are
/// cheaper, but never worth an additional batch or register.
fn plan_batches(own: Vec<Group>, opp: Vec<Group>) -> Vec<Vec<Group>> {
    let (n, m) = (own.len(), opp.len());
    let extra = |lanes: usize| n.div_ceil(lanes) + m.div_ceil(lanes) > (n + m).div_ceil(lanes);
    let split = !extra(8) && !extra(16);
    let mut batches: Vec<Vec<Group>> = Vec::new();
    for (i, g) in own.into_iter().chain(opp).enumerate() {
        match batches.last_mut() {
            Some(b) if b.len() < 16 && !(split && i == n) => b.push(g),
            _ => batches.push(vec![g]),
        }
    }
    batches
}

impl Kernels {
    /// Kernels from player 0's `compat[i, j]` weights and, if the tree has showdowns, expected
    /// results `win[i, j]` (already multiplied by the weights).
    pub(crate) fn from_matrices(
        [n0, n1]: [usize; 2],
        compat: impl Fn(usize, usize) -> f64,
        win: Option<&Matrix>,
    ) -> Self {
        Self {
            hands: [n0, n1],
            perm: [identity(n0), identity(n1)],
            compat: FlatCompat::Dense([
                DenseMat::from_fn(n1, n0, |j, i| compat(i, j) as f32),
                DenseMat::from_fn(n0, n1, |i, j| compat(i, j) as f32),
            ]),
            win: win.map_or(FlatWin::Unused, |w| {
                FlatWin::Dense([
                    DenseMat::from_fn(n1, n0, |j, i| w.get(i, j) as f32),
                    DenseMat::from_fn(n0, n1, |i, j| (0.0 - w.get(i, j)) as f32),
                ])
            }),
        }
    }

    pub(crate) fn is_sweep(&self) -> bool {
        matches!(self.win, FlatWin::Sweep(_))
    }

    /// `dense` selects matrix kernels for river ranks too (never needed for correctness).
    pub(crate) fn new(payoff: &PayoffEngine, stride: [usize; 2], dense: bool) -> Self {
        let (n0, n1) = (payoff.n0, payoff.n1);
        let WinKernel::RiverSweep {
            groups,
            oop_segs,
            ip_segs,
            oop_entries,
            ip_entries,
        } = &payoff.win
        else {
            let WinKernel::Dense { win, win_t } = &payoff.win else {
                unreachable!("only two win kernels exist")
            };
            return Self {
                hands: [n0, n1],
                perm: [identity(n0), identity(n1)],
                compat: build_compat(payoff, stride),
                win: FlatWin::Dense([
                    DenseMat::from_fn(n1, n0, |j, i| win_t.get(j, i) as f32),
                    DenseMat::from_fn(n0, n1, |i, j| (0.0 - win.get(i, j)) as f32),
                ]),
            };
        };
        if !dense {
            let side = |mine: &[RankEntry], their: &[RankEntry], zero_row: usize| Blockers {
                their: their.iter().map(|e| (e.c0, e.c1)).collect(),
                mine: mine
                    .iter()
                    .map(|e| {
                        let same = if e.same_opp as usize == their.len() {
                            zero_row as u16
                        } else {
                            e.same_opp
                        };
                        (e.c0, e.c1, same)
                    })
                    .collect(),
            };
            let order = |es: &[RankEntry]| es.iter().map(|e| e.idx).collect();
            return Self {
                hands: [n0, n1],
                perm: [order(oop_entries), order(ip_entries)],
                compat: FlatCompat::Blockers([
                    side(oop_entries, ip_entries, stride[1]),
                    side(ip_entries, oop_entries, stride[0]),
                ]),
                win: FlatWin::Sweep([oop_segs.clone(), ip_segs.clone()]),
            };
        }
        // Exact {-1, 0, 1} matrices from the shared rank groups.
        assert!(payoff.blocked(0).is_empty() && payoff.blocked(1).is_empty());
        let (mut g0, mut g1) = (vec![0usize; n0], vec![0usize; n1]);
        for (g, r) in groups.iter().enumerate() {
            for e in &oop_entries[r.oop_start as usize..r.oop_end as usize] {
                g0[e.idx as usize] = g;
            }
            for e in &ip_entries[r.ip_start as usize..r.ip_end as usize] {
                g1[e.idx as usize] = g;
            }
        }
        let mask = |es: &[RankEntry]| {
            let mut m = vec![0u64; es.len()];
            for e in es {
                m[e.idx as usize] = (1 << e.c0) | (1 << e.c1);
            }
            m
        };
        let (m0, m1) = (mask(oop_entries), mask(ip_entries));
        let w = |i: usize, j: usize| {
            if m0[i] & m1[j] != 0 {
                0.0
            } else {
                f32::from(i8::from(g0[i] > g1[j]) - i8::from(g0[i] < g1[j]))
            }
        };
        Self {
            hands: [n0, n1],
            perm: [identity(n0), identity(n1)],
            compat: build_compat(payoff, stride),
            win: FlatWin::Dense([
                DenseMat::from_fn(n1, n0, |j, i| w(i, j)),
                DenseMat::from_fn(n0, n1, |i, j| 0.0 - w(i, j)),
            ]),
        }
    }
}

fn identity(n: usize) -> Vec<u16> {
    (0..n as u16).collect()
}

fn build_compat(payoff: &PayoffEngine, stride: [usize; 2]) -> FlatCompat {
    match &payoff.compat {
        CompatKernel::AllOnes => FlatCompat::AllOnes,
        CompatKernel::CardBlocker(maps) => {
            let BlockerMaps {
                oop_cards,
                ip_cards,
                same_in_ip,
                same_in_oop,
            } = &**maps;
            let side =
                |mine: &[(u8, u8)], their: &[(u8, u8)], same: &[u16], zero: usize| Blockers {
                    their: their.to_vec(),
                    mine: mine
                        .iter()
                        .zip(same)
                        .map(|(&(a, b), &s)| (a, b, if s == u16::MAX { zero as u16 } else { s }))
                        .collect(),
                };
            FlatCompat::Blockers([
                side(oop_cards, ip_cards, same_in_ip, stride[1]),
                side(ip_cards, oop_cards, same_in_oop, stride[0]),
            ])
        }
        CompatKernel::Dense { mat, mat_t } => FlatCompat::Dense([
            DenseMat::from_fn(payoff.n1, payoff.n0, |j, i| mat_t.get(j, i) as f32),
            DenseMat::from_fn(payoff.n0, payoff.n1, |i, j| mat.get(i, j) as f32),
        ]),
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn traverse_avx2<const DOWN: bool, const UP: bool>(
    w: &mut Work,
    t: &Topology,
    k: &Kernels,
    s: &mut State,
    u: usize,
    d: Discount,
) {
    traverse::<avx::Avx, DOWN, UP>(w, t, k, s, u, d);
}

/// # Safety
/// The CPU must support `V`'s instructions. `work` and `state` must have been created for `t`,
/// and `k` for at most `t.stride` hands: all offsets come from [`build_plan`], which hands out
/// disjoint slots of `stride` (a multiple of 8) values, and the arenas are sized from it.
#[inline(always)]
unsafe fn traverse<V: V8, const DOWN: bool, const UP: bool>(
    work: &mut Work,
    t: &Topology,
    k: &Kernels,
    state: &mut State,
    u: usize,
    disc: Discount,
) {
    let o = 1 - u;
    let (su, so) = (t.stride[u], t.stride[o]);
    let plan = &t.plans[u];
    let own = work.own[u].as_mut_slice().as_mut_ptr();
    let opp = work.opp[u].as_mut_slice().as_mut_ptr();
    let val = work.val.as_mut_slice().as_mut_ptr();
    let regret = state.regret.as_mut_slice().as_mut_ptr();
    let norm = state.norm.as_mut_slice().as_mut_ptr();
    let ssum = state.strategy_sum.as_mut_slice().as_mut_ptr();
    debug_assert!(state.regret.as_slice().len() >= t.slab_len);

    if DOWN {
        // 1. Forward: reaches.
        for (d, n) in t.nodes.iter().enumerate() {
            if plan.idle[d] {
                continue;
            }
            let dst = &plan.reach[n.first_kid..n.first_kid + n.actions];
            let (buf, slot) = if n.player == u {
                (own, plan.own[d])
            } else {
                (opp, plan.opp[d])
            };
            let mix = n
                .model
                .as_deref()
                .filter(|_| t.rp > 0.0 && n.player == t.vp);
            let f = Forward {
                regret: regret.add(n.slab),
                norm: norm.add(n.norm),
                stride: t.stride[n.player],
                reach: buf.add(slot),
                buf,
                dst,
                leaf: plan.leaf[d],
                mix,
                rp: t.rp,
            };
            match n.actions {
                1 => forward::<V, 1>(&f),
                2 => forward::<V, 2>(&f),
                3 => forward::<V, 3>(&f),
                4 => forward::<V, 4>(&f),
                5 => forward::<V, 5>(&f),
                6 => forward::<V, 6>(&f),
                7..=16 => forward::<V, 16>(&f),
                _ => forward::<V, MAX_ACTIONS>(&f),
            }
        }

        // 2. Terminals.
        let blockers = match &k.compat {
            FlatCompat::Blockers(b) => Some(&b[u]),
            _ => None,
        };
        if let Some(b) = blockers {
            let segs = match &k.win {
                FlatWin::Sweep(s) => Some(s[u].as_slice()),
                _ => None,
            };
            let lanes = Lanes {
                blockers: b,
                segs,
                su,
                so,
                opp,
                val,
                a: work.lane_a.as_mut_slice().as_mut_ptr(),
                b: work.lane_b.as_mut_slice().as_mut_ptr(),
                p: work.lane_p.as_mut_slice().as_mut_ptr(),
                q: work.lane_q.as_mut_slice().as_mut_ptr(),
            };
            for b in &plan.batches {
                if b.len() > 8 {
                    lane_batch::<V, 2>(&lanes, b);
                } else {
                    lane_batch::<V, 1>(&lanes, b);
                }
            }
        } else {
            for g in plan.batches.iter().flatten() {
                match &k.compat {
                    FlatCompat::Dense(m) => {
                        collect_nonzero(opp.add(g.a), so, &mut work.nz);
                        std::slice::from_raw_parts_mut(val.add(g.q), su).fill(0.0);
                        dense_add::<V>(&m[u], &work.nz, g.ls, val.add(g.q));
                        if g.p != NONE {
                            std::slice::from_raw_parts_mut(val.add(g.p), su).fill(0.0);
                            dense_add::<V>(&m[u], &work.nz, g.ps, val.add(g.p));
                        }
                    }
                    _ => {
                        let total: f32 = std::slice::from_raw_parts(opp.add(g.a), so).iter().sum();
                        std::slice::from_raw_parts_mut(val.add(g.q), su).fill(g.ls * total);
                        if g.p != NONE {
                            std::slice::from_raw_parts_mut(val.add(g.p), su).fill(g.ps * total);
                        }
                    }
                }
            }
        }
        if let FlatWin::Dense(m) = &k.win {
            for g in plan.batches.iter().flatten() {
                collect_nonzero(opp.add(g.b), so, &mut work.nz);
                dense_add::<V>(&m[u], &work.nz, g.ts, val.add(g.q));
            }
        }
    }
    if !UP {
        return;
    }

    // 3. Backward: values and updates.
    for (d, n) in t.nodes.iter().enumerate().rev() {
        let kids = n.first_kid..n.first_kid + n.actions;
        let out = val.add(plan.out[d]);
        if n.player != u {
            // The terminal phase already wrote this node's leaf values into `out`.
            let (start, end) = plan.terms_at[d];
            if let [first, rest @ ..] = &plan.terms[start..end] {
                for i in (0..su).step_by(8) {
                    let mut x = V::load(val.add(first + i));
                    for at in rest {
                        x = x.add(V::load(val.add(at + i)));
                    }
                    x.store(out.add(i));
                }
            }
            continue;
        }
        let b = Backward {
            regret: regret.add(n.slab),
            norm: norm.add(n.norm),
            ssum: ssum.add(n.slab),
            stride: su,
            reach: own.add(plan.own[d]),
            val,
            kids: &plan.val[kids],
            out,
            mix: n
                .model
                .as_deref()
                .filter(|_| t.rp > 0.0 && n.player == t.vp),
            rp: t.rp,
            disc,
        };
        match n.actions {
            1 => backward::<V, 1>(&b),
            2 => backward::<V, 2>(&b),
            3 => backward::<V, 3>(&b),
            4 => backward::<V, 4>(&b),
            5 => backward::<V, 5>(&b),
            6 => backward::<V, 6>(&b),
            7..=16 => backward::<V, 16>(&b),
            _ => backward::<V, MAX_ACTIONS>(&b),
        }
    }
}

struct Forward<'a> {
    regret: *const f32,
    norm: *const f32,
    stride: usize,
    reach: *const f32,
    buf: *mut f32,
    /// Reach slot per action.
    dst: &'a [usize],
    leaf: Option<OppLeaf>,
    mix: Option<&'a [f32]>,
    rp: f32,
}

/// Regret matching for eight hands: `r+ / sum(r+)`, uniform when nothing is positive.
#[inline(always)]
unsafe fn match_regret<V: V8>(raw: V, norm: V, uniform: V) -> V {
    let zero = V::splat(0.0);
    norm.select_gt(zero, raw.max(zero).mul(norm), uniform)
}

#[inline(always)]
unsafe fn forward<V: V8, const N: usize>(f: &Forward) {
    let a = if N > MAX_CONST_ACTIONS {
        f.dst.len()
    } else {
        N
    };
    debug_assert!(a <= N && f.dst.len() == a);
    let zero = V::splat(0.0);
    let uniform = V::splat(1.0 / a as f32);
    let mut c = [zero; N];
    for i in (0..f.stride).step_by(8) {
        let norm = V::load(f.norm.add(i));
        for (j, c) in c.iter_mut().enumerate().take(a) {
            let raw = V::load(f.regret.add(j * f.stride + i));
            *c = match_regret(raw, norm, uniform);
        }
        if let Some(m) = f.mix {
            let keep = V::splat(1.0 - f.rp);
            for j in 0..a {
                c[j] = keep.mul_add(c[j], V::splat(f.rp * m[j]));
            }
        }
        let reach = V::load(f.reach.add(i));
        for j in 0..a {
            c[j] = reach.mul(c[j]);
            c[j].store(f.buf.add(f.dst[j] + i));
        }
        if let Some(l) = f.leaf {
            let show = c[l.show_j];
            let x = c[l.fold_j].mul_add(V::splat(l.fold_mult), show.mul(V::splat(l.base)));
            let y = show.mul(V::splat(l.win));
            x.store(f.buf.add(l.a + i));
            y.store(f.buf.add(l.b + i));
        }
    }
}

struct Backward<'a> {
    regret: *mut f32,
    norm: *mut f32,
    ssum: *mut f32,
    stride: usize,
    reach: *const f32,
    val: *const f32,
    kids: &'a [usize],
    out: *mut f32,
    mix: Option<&'a [f32]>,
    rp: f32,
    disc: Discount,
}

#[inline(always)]
unsafe fn backward<V: V8, const N: usize>(b: &Backward) {
    let a = if N > MAX_CONST_ACTIONS {
        b.kids.len()
    } else {
        N
    };
    debug_assert!(a <= N && b.kids.len() == a);
    let zero = V::splat(0.0);
    let (pos, neg, sd) = (
        V::splat(b.disc.pos),
        V::splat(b.disc.neg),
        V::splat(b.disc.sd),
    );
    let plus = b.disc.neg == 0.0;
    let (eps, uniform) = (V::splat(1e-15), V::splat(1.0 / a as f32));
    let (mut raw, mut c, mut v) = ([zero; N], [zero; N], [zero; N]);
    for i in (0..b.stride).step_by(8) {
        let norm = V::load(b.norm.add(i));
        let mut cv = zero;
        for j in 0..a {
            raw[j] = V::load(b.regret.add(j * b.stride + i));
            c[j] = match_regret(raw[j], norm, uniform);
            v[j] = V::load(b.val.add(b.kids[j] + i));
            cv = c[j].mul_add(v[j], cv);
        }
        let mut out = cv;
        if let Some(m) = b.mix {
            let keep = V::splat(1.0 - b.rp);
            out = zero;
            for j in 0..a {
                out = keep.mul_add(c[j], V::splat(b.rp * m[j])).mul_add(v[j], out);
            }
        }
        out.store(b.out.add(i));
        let reach = V::load(b.reach.add(i));
        let mut sum = zero;
        for j in 0..a {
            let at = j * b.stride + i;
            let s = V::load(b.ssum.add(at)).mul_add(sd, reach.mul(c[j]));
            s.store(b.ssum.add(at));
            let delta = v[j].sub(cv);
            let r = if plus {
                raw[j].mul_add(pos, delta).max(zero)
            } else {
                raw[j].mul_add(raw[j].select_gt(zero, pos, neg), delta)
            };
            r.store(b.regret.add(at));
            sum = sum.add(if plus { r } else { r.max(zero) });
        }
        let norm = sum.select_gt(eps, sum.recip(), zero);
        norm.store(b.norm.add(i));
    }
}

struct Lanes<'a> {
    blockers: &'a Blockers,
    segs: Option<&'a [SweepSegment]>,
    su: usize,
    so: usize,
    opp: *const f32,
    val: *mut f32,
    /// `[hand][W * 8 lanes]` scratch; `a[so]` is the permanent zero row.
    a: *mut f32,
    b: *mut f32,
    p: *mut f32,
    q: *mut f32,
}

/// Interleave up to `8 * W` contiguous vectors of `len` into `dst[hand][lane]`; null means zeros.
#[inline(always)]
unsafe fn interleave<V: V8, const W: usize>(src: &[*const f32; 16], len: usize, dst: *mut f32) {
    let zeros = [0.0f32; 8];
    for w in 0..W {
        // A null source reads the same eight zeros at every step.
        let (mut p, mut step) = ([zeros.as_ptr(); 8], [0; 8]);
        for (l, &s) in src[w * 8..w * 8 + 8].iter().enumerate() {
            if !s.is_null() {
                (p[l], step[l]) = (s, 1);
            }
        }
        for k in (0..len).step_by(8) {
            let mut rows = p;
            for (row, step) in rows.iter_mut().zip(step) {
                *row = row.add(k * step);
            }
            for (r, x) in V::load_transposed(rows).into_iter().enumerate() {
                x.store(dst.add((k + r) * W * 8 + w * 8));
            }
        }
    }
}

/// Inverse of [`interleave`]; null destinations are skipped.
#[inline(always)]
unsafe fn deinterleave<V: V8, const W: usize>(src: *const f32, len: usize, dst: &[*mut f32; 16]) {
    for w in 0..W {
        if dst[w * 8..w * 8 + 8].iter().all(|p| p.is_null()) {
            continue;
        }
        for k in (0..len).step_by(8) {
            let mut m = [V::splat(0.0); 8];
            for (r, x) in m.iter_mut().enumerate() {
                *x = V::load(src.add((k + r) * W * 8 + w * 8));
            }
            for (l, x) in V::transpose(m).into_iter().enumerate() {
                let p = dst[w * 8 + l];
                if !p.is_null() {
                    x.store(p.add(k));
                }
            }
        }
    }
}

#[inline(always)]
unsafe fn load_row<V: V8, const W: usize>(p: *const f32) -> [V; W] {
    let mut r = [V::splat(0.0); W];
    for (w, x) in r.iter_mut().enumerate() {
        *x = V::load(p.add(w * 8));
    }
    r
}

/// Card removal (and, on sorted river ranges, the showdown sweep) for `8 * W` groups at once.
///
/// `compat * A = total - card[c0] - card[c1] + same` by inclusion-exclusion over the two hole
/// cards. The sweep walks both ranges in ascending rank order and keeps
/// `acc = 2 * (weight beaten) + (weight tied)`, whose blocker-corrected value `tw` turns the
/// showdown payoff `half * compat + (half + c) * win` into `-c * compat + (half + c) * tw`.
#[inline(always)]
unsafe fn lane_batch<V: V8, const W: usize>(l: &Lanes, groups: &[Group]) {
    let lanes = 8 * W;
    let (mut a_src, mut b_src) = ([std::ptr::null(); 16], [std::ptr::null(); 16]);
    let (mut p_dst, mut q_dst) = ([std::ptr::null_mut(); 16], [std::ptr::null_mut(); 16]);
    let (mut ls, mut ts, mut ps) = ([0.0f32; 16], [0.0f32; 16], [0.0f32; 16]);
    let mut need_p = false;
    for (i, g) in groups.iter().enumerate() {
        a_src[i] = l.opp.add(g.a);
        b_src[i] = l.opp.add(g.b);
        q_dst[i] = l.val.add(g.q);
        if g.p != NONE {
            p_dst[i] = l.val.add(g.p);
            need_p = true;
        }
        (ls[i], ts[i], ps[i]) = (g.ls, g.ts, g.ps);
    }
    let ls = load_row::<V, W>(ls.as_ptr());
    let ts = load_row::<V, W>(ts.as_ptr());
    let ps = load_row::<V, W>(ps.as_ptr());
    let zero = V::splat(0.0);

    // Our own nodes weight compat and showdown with the same vector.
    let shared = a_src == b_src;
    let l_b = if shared { l.a } else { l.b };
    interleave::<V, W>(&a_src, l.so, l.a);
    for w in 0..W {
        zero.store(l.a.add(l.so * lanes + w * 8));
    }
    let mut card = [[zero; W]; 52];
    let mut total = [zero; W];
    for (k, &(c0, c1)) in l.blockers.their.iter().enumerate() {
        let x = load_row::<V, W>(l.a.add(k * lanes));
        for w in 0..W {
            total[w] = total[w].add(x[w]);
            let c = card.get_unchecked_mut(c0 as usize);
            c[w] = c[w].add(x[w]);
            let c = card.get_unchecked_mut(c1 as usize);
            c[w] = c[w].add(x[w]);
        }
    }
    let mine = l.blockers.mine.as_slice();
    for (i, &(c0, c1, same)) in mine.iter().enumerate() {
        for w in 0..W {
            let cm = total[w]
                .sub(card.get_unchecked(c0 as usize)[w])
                .sub(card.get_unchecked(c1 as usize)[w])
                .add(V::load(l.a.add(same as usize * lanes + w * 8)));
            cm.mul(ls[w]).store(l.q.add(i * lanes + w * 8));
            if need_p {
                cm.mul(ps[w]).store(l.p.add(i * lanes + w * 8));
            }
        }
    }

    if let Some(segs) = l.segs {
        if !shared {
            interleave::<V, W>(&b_src, l.so, l_b);
            for w in 0..W {
                zero.store(l_b.add(l.so * lanes + w * 8));
            }
        }
        card = [[zero; W]; 52];
        let mut acc = [zero; W];
        let their = l.blockers.their.as_slice();
        for s in segs {
            let (ms, me) = (s.my_start as usize, s.my_end as usize);
            let (os, oe) = (s.opp_start as usize, s.opp_end as usize);
            let double = ms == me;
            for k in os..oe {
                let &(c0, c1) = their.get_unchecked(k);
                let x = load_row::<V, W>(l_b.add(k * lanes));
                for w in 0..W {
                    let x = if double { x[w].add(x[w]) } else { x[w] };
                    acc[w] = acc[w].add(x);
                    let c = card.get_unchecked_mut(c0 as usize);
                    c[w] = c[w].add(x);
                    let c = card.get_unchecked_mut(c1 as usize);
                    c[w] = c[w].add(x);
                }
            }
            if double {
                continue;
            }
            // An identical combo always sits in the same rank group, i.e. in this very segment.
            for i in ms..me {
                let &(c0, c1, same) = mine.get_unchecked(i);
                for w in 0..W {
                    let mut tw = acc[w]
                        .sub(card.get_unchecked(c0 as usize)[w])
                        .sub(card.get_unchecked(c1 as usize)[w]);
                    if os != oe {
                        tw = tw.add(V::load(l_b.add(same as usize * lanes + w * 8)));
                    }
                    let q = l.q.add(i * lanes + w * 8);
                    tw.mul_add(ts[w], V::load(q)).store(q);
                }
            }
            for k in os..oe {
                let &(c0, c1) = their.get_unchecked(k);
                let x = load_row::<V, W>(l_b.add(k * lanes));
                for w in 0..W {
                    acc[w] = acc[w].add(x[w]);
                    let c = card.get_unchecked_mut(c0 as usize);
                    c[w] = c[w].add(x[w]);
                    let c = card.get_unchecked_mut(c1 as usize);
                    c[w] = c[w].add(x[w]);
                }
            }
        }
    }
    deinterleave::<V, W>(l.q, l.su, &q_dst);
    if need_p {
        deinterleave::<V, W>(l.p, l.su, &p_dst);
    }
}

/// Collect `(row, value)` for the non-zero entries of a reach vector.
#[inline(always)]
unsafe fn collect_nonzero(v: *const f32, len: usize, nz: &mut Vec<(usize, f32)>) {
    nz.clear();
    nz.reserve(len + 1);
    let base = nz.as_mut_ptr();
    let mut n = 0;
    for i in 0..len {
        let x = *v.add(i);
        // Branchless compaction: `n <= i < len <= capacity`.
        base.add(n).write((i, x));
        n += usize::from(x != 0.0);
    }
    nz.set_len(n);
}

/// `dst += scale * sum_r nz[r].1 * m[nz[r].0]`, in column blocks that keep all sums in registers.
#[inline(always)]
unsafe fn dense_add<V: V8>(m: &DenseMat, nz: &[(usize, f32)], scale: f32, dst: *mut f32) {
    let data = m.data.as_slice();
    debug_assert!(nz.iter().all(|&(r, _)| (r + 1) * m.stride <= data.len()));
    let mut col = 0;
    let mut left = m.stride / 8;
    while left > 0 {
        // Even blocks of at most 6 vectors: 13 becomes 5 + 4 + 4 rather than 6 + 6 + 1.
        let w = left.div_ceil(left.div_ceil(6));
        let (base, dst) = (data.as_ptr().add(col), dst.add(col));
        match w {
            1 => dense_block::<V, 1>(base, m.stride, nz, scale, dst),
            2 => dense_block::<V, 2>(base, m.stride, nz, scale, dst),
            3 => dense_block::<V, 3>(base, m.stride, nz, scale, dst),
            4 => dense_block::<V, 4>(base, m.stride, nz, scale, dst),
            5 => dense_block::<V, 5>(base, m.stride, nz, scale, dst),
            _ => dense_block::<V, 6>(base, m.stride, nz, scale, dst),
        }
        col += w * 8;
        left -= w;
    }
}

#[inline(always)]
unsafe fn dense_block<V: V8, const W: usize>(
    base: *const f32,
    stride: usize,
    nz: &[(usize, f32)],
    scale: f32,
    dst: *mut f32,
) {
    // Two rows per step with separate sums, so the FMA latency chain is not the bottleneck.
    let (mut x, mut y) = ([V::splat(0.0); W], [V::splat(0.0); W]);
    let (pairs, last) = nz.as_chunks::<2>();
    for [(r0, v0), (r1, v1)] in pairs {
        let (p0, v0) = (base.add(r0 * stride), V::splat(*v0));
        let (p1, v1) = (base.add(r1 * stride), V::splat(*v1));
        for w in 0..W {
            x[w] = V::load(p0.add(w * 8)).mul_add(v0, x[w]);
            y[w] = V::load(p1.add(w * 8)).mul_add(v1, y[w]);
        }
    }
    if let [(r, v)] = last {
        let (p, v) = (base.add(r * stride), V::splat(*v));
        for (w, x) in x.iter_mut().enumerate() {
            *x = V::load(p.add(w * 8)).mul_add(v, *x);
        }
    }
    let s = V::splat(scale);
    for w in 0..W {
        let d = dst.add(w * 8);
        x[w].add(y[w]).mul_add(s, V::load(d)).store(d);
    }
}

#[cfg(test)]
impl FlatDcfr {
    pub(super) fn force_portable(&mut self) {
        self.work.avx2 = false;
    }
}
