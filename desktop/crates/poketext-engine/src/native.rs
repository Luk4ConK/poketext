//! Pure Rust equivalents of `native/dcfr_core.cpp` with row parallelism.
use poketext_core::cards::{
    card_key, evaluate_hand, evaluate_key, flush_score, Card, Combo, RankCounts,
};
use rand::rngs::StdRng;
use rand::{seq::SliceRandom, SeedableRng};
use rayon::prelude::*;

#[derive(Debug, Clone, PartialEq)]
pub struct Matrix {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f64>,
}
impl Matrix {
    #[inline]
    pub fn get(&self, r: usize, c: usize) -> f64 {
        self.data[r * self.cols + c]
    }
    #[inline]
    pub fn row(&self, r: usize) -> &[f64] {
        let start = r * self.cols;
        &self.data[start..start + self.cols]
    }
    #[inline]
    pub fn transpose(&self) -> Matrix {
        let rows = self.rows;
        let cols = self.cols;
        let mut out = vec![0.0; rows * cols];
        for i in 0..rows {
            let src = self.row(i);
            for (j, &v) in src.iter().enumerate() {
                out[j * rows + i] = v;
            }
        }
        Matrix {
            rows: cols,
            cols: rows,
            data: out,
        }
    }
}
pub type ExpectedMatrices = (Matrix, Matrix);
#[cfg(test)]
#[inline]
fn compatible(a: Combo, b: Combo) -> bool {
    a.0 != b.0 && a.0 != b.1 && a.1 != b.0 && a.1 != b.1
}
#[cfg(test)]
#[inline]
fn sign(a: u32, b: u32) -> f64 {
    if a > b {
        1.0
    } else if a < b {
        -1.0
    } else {
        0.0
    }
}
/// Runouts per SIMD step of the rank comparison.
const LANES: usize = 32;
type Ranks = [i8; LANES];
/// Rank of a hand on a runout that contains one of its cards.
const BLOCKED: i8 = i8::MIN;

/// Showdown strength of every hand on every runout, as small per-runout ranks.
///
/// [`BLOCKED`] marks a runout that contains one of the hand's cards; otherwise a larger value is a
/// stronger hand *on that runout* (values of different runouts are not comparable). A `u8` always
/// suffices: a runout has at most 91 scores without a flush, one per pair of hole-card ranks, and
/// 45 with one, one per pair of the at most ten cards left in the suit.
struct RunoutRanks {
    /// Vectors per hand; the padding is [`BLOCKED`] for everybody.
    steps: usize,
    /// Hand-major `[hand * steps + runout / LANES]`.
    ranks: Vec<Ranks>,
}

/// Which hand beats which when nobody has a flush, for all runouts of the same ranks.
struct RankClass {
    /// Rank from 1 on per pair of hole-card ranks.
    rank: [u8; 91],
    /// How many ranks a flush beats, and how many there are.
    below_flush: u8,
    ranks: u8,
}

impl RunoutRanks {
    /// `draws[r]` holds the `N <= 2` cards that complete `board` to five cards on runout `r`.
    fn new<const N: usize>(hands: &[Combo], board: &[Card], draws: &[[Card; N]]) -> Self {
        // The distinct pairs of hole-card ranks.
        let mut pair_slot = [u8::MAX; 169];
        let mut pairs = Vec::with_capacity(91);
        let hand_pair: Vec<u8> = hands
            .iter()
            .map(|c| {
                let (a, b) = (c.0 >> 2, c.1 >> 2);
                let slot = &mut pair_slot[usize::from(a.min(b)) * 13 + usize::from(a.max(b))];
                if *slot == u8::MAX {
                    *slot = pairs.len() as u8;
                    pairs.push(*c);
                }
                *slot
            })
            .collect();
        // Without a flush only the ranks of a runout matter: a flop has 1,176 runouts, but just 91
        // pairs of ranks to score.
        let mut class_slot = [u8::MAX; 169];
        let mut classes = Vec::with_capacity(91);
        let on_board = board.iter().fold(RankCounts::default(), |r, &c| r.with(c));
        let mut keys = Vec::with_capacity(91.max(hands.len()));
        let class_of: Vec<u8> = draws
            .iter()
            .map(|d| {
                let mut ranks = d.map(|c| c >> 2);
                ranks.sort_unstable();
                let slot = ranks.iter().fold(0, |k, &r| 13 * k + usize::from(r));
                let slot = &mut class_slot[slot];
                if *slot == u8::MAX {
                    *slot = classes.len() as u8;
                    let on_board = d.iter().fold(on_board, |r, &c| r.with(c));
                    classes.push(RankClass::new(on_board, &pairs, &mut keys));
                }
                *slot
            })
            .collect();

        let steps = draws.len().div_ceil(LANES);
        let width = steps * LANES;
        let mut flushes = Flushes::new(hands);
        // Adjustments that make room for the flushes of every runout: ranks above `from` move up.
        let (mut from, mut by) = (vec![u8::MAX; width], vec![0u8; width]);
        for (r, (d, &class)) in draws.iter().zip(&class_of).enumerate() {
            (from[r], by[r]) = flushes.rank(r, board, d, &classes[usize::from(class)]);
        }
        let mut pair_rows = vec![[BLOCKED; LANES]; pairs.len() * steps];
        for (p, row) in pair_rows.chunks_exact_mut(steps.max(1)).enumerate() {
            let row = row.as_flattened_mut();
            for (dst, &class) in row.iter_mut().zip(&class_of) {
                *dst = classes[usize::from(class)].rank[p] as i8;
            }
            for ((x, &from), &by) in row[..draws.len()].iter_mut().zip(&from).zip(&by) {
                let rank = *x as u8;
                *x = ((rank + if rank > from { by } else { 0 }) ^ 0x80) as i8;
            }
        }
        let mut ranks = Vec::with_capacity(hands.len() * steps);
        for &p in &hand_pair {
            let at = usize::from(p) * steps;
            ranks.extend_from_slice(&pair_rows[at..at + steps]);
        }
        let flat = ranks.as_flattened_mut();
        for &(h, r, rank) in &flushes.found {
            flat[h as usize * width + r as usize] = (rank ^ 0x80) as i8;
        }
        let mut with_card = vec![Vec::new(); 52];
        for (r, d) in draws.iter().enumerate() {
            for &c in d {
                with_card[usize::from(c)].push(r);
            }
        }
        for (row, c) in flat.chunks_exact_mut(width.max(1)).zip(hands) {
            for &r in with_card[usize::from(c.0)].iter().chain(&with_card[usize::from(c.1)]) {
                row[r] = BLOCKED;
            }
        }
        Self { steps, ranks }
    }
    fn row(&self, h: usize) -> &[Ranks] {
        &self.ranks[h * self.steps..(h + 1) * self.steps]
    }
}

impl RankClass {
    fn new(board: RankCounts, pairs: &[Combo], keys: &mut Vec<u64>) -> Self {
        keys.clear();
        keys.extend(pairs.iter().enumerate().map(|(p, c)| {
            (u64::from(board.with(c.0).with(c.1).score()) << 8) | p as u64
        }));
        keys.sort_unstable();
        let mut class = Self {
            rank: [0; 91],
            below_flush: 0,
            ranks: 0,
        };
        let mut last = u64::MAX;
        for &k in keys.iter() {
            let score = k >> 8;
            if score != last {
                last = score;
                class.ranks += 1;
                class.below_flush += u8::from(score < 5 << 20);
            }
            class.rank[(k & 0xff) as usize] = class.ranks;
        }
        class
    }
}

/// Finds and ranks the flushes of each runout.
struct Flushes {
    /// Per suit: `(hand, its rank bits in that suit, both cards)` of all hands with such a card.
    suited: [Vec<(u16, u16, u64)>; 4],
    everybody: Vec<(u16, u64)>,
    scores: Vec<(u32, u16)>,
    /// `(hand, runout, rank)`.
    found: Vec<(u16, u16, u8)>,
}
impl Flushes {
    fn new(hands: &[Combo]) -> Self {
        let mut suited: [Vec<_>; 4] = Default::default();
        let mut everybody = Vec::with_capacity(hands.len());
        for (h, c) in hands.iter().enumerate() {
            let mut bits = [0u16; 4];
            for c in [c.0, c.1] {
                bits[usize::from(c & 3)] |= 1 << (c >> 2);
            }
            let cards = (1 << c.0) | (1 << c.1);
            everybody.push((h as u16, cards));
            for (list, b) in suited.iter_mut().zip(bits) {
                if b != 0 {
                    list.push((h as u16, b, cards));
                }
            }
        }
        Self {
            suited,
            everybody,
            scores: Vec::with_capacity(hands.len()),
            found: Vec::new(),
        }
    }
    /// Record the flushes of runout `r`. Returns `(from, by)`: in the presence of these flushes the
    /// ranks of `class` above `from` move up `by` places.
    fn rank(&mut self, r: usize, board: &[Card], draw: &[Card], class: &RankClass) -> (u8, u8) {
        let mut on_board = [0u16; 4];
        for &c in board.iter().chain(draw) {
            on_board[usize::from(c & 3)] |= 1 << (c >> 2);
        }
        let Some(s) = on_board.iter().position(|m| m.count_ones() >= 3) else {
            return (u8::MAX, 0);
        };
        let drawn = draw.iter().fold(0u64, |m, &c| m | (1 << c));
        let common = on_board[s];
        self.scores.clear();
        if common.count_ones() == 5 {
            // Everybody plays at least the flush on the board.
            let score = flush_score(u32::from(common));
            let live = self.everybody.iter().filter(|(_, cards)| cards & drawn == 0);
            self.scores.extend(live.map(|&(h, _)| (score, h)));
            for &(h, own, _) in &self.suited[s] {
                if let Some(x) = self.scores.iter_mut().find(|x| x.1 == h) {
                    x.0 = flush_score(u32::from(common | own));
                }
            }
        } else {
            let missing = 5 - common.count_ones();
            for &(h, own, cards) in &self.suited[s] {
                if own.count_ones() >= missing && cards & drawn == 0 {
                    self.scores.push((flush_score(u32::from(common | own)), h));
                }
            }
        }
        self.scores.sort_unstable();
        // Flushes sit between straights and full houses, straight flushes above everything.
        let mut last = 0;
        let (mut rank, mut plain) = (class.below_flush, 0);
        for &(score, h) in &self.scores {
            if score != last {
                last = score;
                if score < 8 << 20 {
                    plain += 1;
                    rank = class.below_flush + plain;
                } else {
                    rank = rank.max(class.ranks + plain) + 1;
                }
            }
            self.found.push((h, r as u16, rank));
        }
        (class.below_flush, plain)
    }
}

/// How many runouts hands block, by inclusion-exclusion over their cards.
struct BlockCounts {
    runouts: i32,
    /// Runouts containing a card.
    one: [i32; 52],
    /// Runouts containing both cards.
    two: Vec<[i32; 52]>,
}
impl BlockCounts {
    fn new<const N: usize>(draws: &[[Card; N]]) -> Self {
        let mut one = [0; 52];
        let mut two = vec![[0; 52]; 52];
        for d in draws {
            for &a in d {
                one[usize::from(a)] += 1;
                for &b in d.iter().filter(|&&b| b != a) {
                    two[usize::from(a)][usize::from(b)] += 1;
                }
            }
        }
        Self {
            runouts: draws.len() as i32,
            one,
            two,
        }
    }
    fn blocked_by(&self, c: Combo) -> i32 {
        let (a, b) = (usize::from(c.0), usize::from(c.1));
        self.one[a] + self.one[b] - self.two[a][b]
    }
    /// Entry `x`: runouts containing `x` and a card of `c` (for `x` not in `c`; a runout has at
    /// most two drawn cards).
    fn shared_with(&self, c: Combo) -> [i32; 52] {
        let (a, b) = (&self.two[usize::from(c.0)], &self.two[usize::from(c.1)]);
        std::array::from_fn(|x| a[x] + b[x])
    }
}

/// `sum(sign(a - b))` over all runouts, blocked ones included.
trait SignSum {
    unsafe fn sum(a: &[Ranks], b: &[Ranks]) -> i32;
}
struct Portable;
impl SignSum for Portable {
    #[inline(always)]
    unsafe fn sum(a: &[Ranks], b: &[Ranks]) -> i32 {
        // At most `1176 / 32 = 37` per lane, so `i8` cannot overflow.
        let mut acc = [0i8; LANES];
        for (x, y) in a.iter().zip(b) {
            for l in 0..LANES {
                acc[l] += i8::from(x[l] > y[l]) - i8::from(x[l] < y[l]);
            }
        }
        acc.iter().map(|&x| i32::from(x)).sum()
    }
}
#[cfg(target_arch = "x86_64")]
struct Avx2;
#[cfg(target_arch = "x86_64")]
impl SignSum for Avx2 {
    /// # Safety
    /// Requires AVX2.
    #[inline(always)]
    unsafe fn sum(a: &[Ranks], b: &[Ranks]) -> i32 {
        use std::arch::x86_64::*;
        let mut acc = _mm256_setzero_si256();
        for (x, y) in a.iter().zip(b) {
            let x = _mm256_loadu_si256(x.as_ptr().cast());
            let y = _mm256_loadu_si256(y.as_ptr().cast());
            acc = _mm256_sub_epi8(acc, _mm256_cmpgt_epi8(x, y));
            acc = _mm256_add_epi8(acc, _mm256_cmpgt_epi8(y, x));
        }
        // Sum the lanes as unsigned bytes, offset by 128 each.
        let bytes = _mm256_xor_si256(acc, _mm256_set1_epi8(i8::MIN));
        let sums = _mm256_sad_epu8(bytes, _mm256_setzero_si256());
        let sums = _mm_add_epi64(
            _mm256_castsi256_si128(sums),
            _mm256_extracti128_si256::<1>(sums),
        );
        let sums = _mm_add_epi64(sums, _mm_unpackhi_epi64(sums, sums));
        _mm_cvtsi128_si32(sums) - 128 * LANES as i32
    }
}

/// Everything [`equity_rows`] needs about the hands of one side.
struct Side<'a> {
    hands: &'a [Combo],
    masks: Vec<u64>,
    blocked: Vec<i32>,
    /// Index of the side's first hand in the shared [`RunoutRanks`].
    first: usize,
}
impl<'a> Side<'a> {
    fn new(hands: &'a [Combo], first: usize, counts: &BlockCounts) -> Self {
        Self {
            hands,
            masks: card_masks(hands),
            blocked: hands.iter().map(|&c| counts.blocked_by(c)).collect(),
            first,
        }
    }
}

struct EquityJob<'a> {
    ranks: RunoutRanks,
    counts: BlockCounts,
    oop: Side<'a>,
    ip: Side<'a>,
}

/// Rows `h0..` of the compatibility and expected-result matrices.
#[inline(always)]
unsafe fn equity_rows<S: SignSum>(
    job: &EquityJob,
    h0: usize,
    compat: &mut [f64],
    win: &mut [f64],
) {
    let EquityJob {
        ranks,
        counts,
        oop,
        ip,
    } = job;
    let n1 = ip.hands.len();
    let mut diff = vec![0i32; n1];
    let mut both = vec![0i32; n1];
    let rows = compat.chunks_exact_mut(n1).zip(win.chunks_exact_mut(n1));
    for (h, (crow, wrow)) in (h0..).zip(rows) {
        let (mask, blocked) = (oop.masks[h], oop.blocked[h]);
        let shared = counts.shared_with(oop.hands[h]);
        let mine = ranks.row(oop.first + h);
        for (j, (&im, &c)) in ip.masks.iter().zip(ip.hands).enumerate() {
            both[j] = 0;
            if mask & im == 0 {
                let shared = shared[usize::from(c.0)] + shared[usize::from(c.1)];
                both[j] = counts.runouts - blocked - ip.blocked[j] + shared;
                // A runout blocked for one side only was counted as a win for the other; those
                // blocked for both cancel out.
                diff[j] = S::sum(mine, ranks.row(ip.first + j)) + blocked - ip.blocked[j];
            }
        }
        for ((c, w), ((&d, &n), &im)) in crow
            .iter_mut()
            .zip(wrow)
            .zip(diff.iter().zip(&both).zip(&ip.masks))
        {
            *c = f64::from(u8::from(mask & im == 0));
            *w = if n > 0 { f64::from(d) / f64::from(n) } else { 0.0 };
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn equity_rows_avx2(job: &EquityJob, h0: usize, compat: &mut [f64], win: &mut [f64]) {
    equity_rows::<Avx2>(job, h0, compat, win);
}

fn card_masks(hands: &[Combo]) -> Vec<u64> {
    hands
        .iter()
        .map(|c| (1u64 << c.0) | (1u64 << c.1))
        .collect()
}

/// Expected showdown result of every hand pair over the runouts unblocked for that pair.
fn expected_matrices<const N: usize>(
    board: &[Card],
    draws: &[[Card; N]],
    oop: &[Combo],
    ip: &[Combo],
) -> ExpectedMatrices {
    let (n0, n1) = (oop.len(), ip.len());
    let all: Vec<Combo> = oop.iter().chain(ip).copied().collect();
    let counts = BlockCounts::new(draws);
    let job = EquityJob {
        ranks: RunoutRanks::new(&all, board, draws),
        oop: Side::new(oop, 0, &counts),
        ip: Side::new(ip, n0, &counts),
        counts,
    };
    let mut compat = vec![0.0; n0 * n1];
    let mut wins = vec![0.0; n0 * n1];
    let rows = |h0: usize, crows: &mut [f64], wrows: &mut [f64]| {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 was detected.
            unsafe { equity_rows_avx2(&job, h0, crows, wrows) };
            return;
        }
        // SAFETY: the portable kernel has no CPU requirement.
        unsafe { equity_rows::<Portable>(&job, h0, crows, wrows) };
    };
    if n1 > 0 {
        // Waking the pool costs about as much as 100,000 vector comparisons.
        const ROWS: usize = 8;
        if n0 * n1 * job.ranks.steps < 200_000 {
            rows(0, &mut compat, &mut wins);
        } else {
            compat
                .par_chunks_mut(n1 * ROWS)
                .zip(wins.par_chunks_mut(n1 * ROWS))
                .enumerate()
                .for_each(|(k, (crows, wrows))| rows(k * ROWS, crows, wrows));
        }
    }
    let matrix = |data| Matrix {
        rows: n0,
        cols: n1,
        data,
    };
    (matrix(compat), matrix(wins))
}
pub fn evaluate_7card(cards: &[Card]) -> anyhow::Result<u32> {
    if !(5..=7).contains(&cards.len()) {
        anyhow::bail!("evaluate expects 5..7 cards");
    }
    Ok(evaluate_hand(cards))
}
pub fn evaluate_batch(hands: &[[Card; 7]]) -> Vec<u32> {
    hands
        .par_iter()
        .with_min_len(1024)
        .map(|h| evaluate_hand(h))
        .collect()
}

pub fn river_matrices(
    board5: &[Card],
    oop: &[Combo],
    ip: &[Combo],
) -> anyhow::Result<ExpectedMatrices> {
    if board5.len() != 5 {
        anyhow::bail!("river_matrices expects 5 board cards");
    }
    let (n0, n1) = (oop.len(), ip.len());
    let scores = |hands: &[Combo]| river_scores(board5, hands);
    let (s0, s1) = (scores(oop), scores(ip));
    let (o_masks, i_masks) = (card_masks(oop), card_masks(ip));
    let mut compat = vec![0.0; n0 * n1];
    let mut win = vec![0.0; n0 * n1];
    #[cfg(target_arch = "x86_64")]
    let avx2 = std::arch::is_x86_feature_detected!("avx2");
    for i in 0..n0 {
        let crow = &mut compat[i * n1..(i + 1) * n1];
        let wrow = &mut win[i * n1..(i + 1) * n1];
        #[cfg(target_arch = "x86_64")]
        if avx2 {
            // SAFETY: AVX2 was detected.
            unsafe { river_row_avx2(o_masks[i], s0[i], &i_masks, &s1, crow, wrow) };
            continue;
        }
        river_row(o_masks[i], s0[i], &i_masks, &s1, crow, wrow);
    }
    let matrix = |data| Matrix {
        rows: n0,
        cols: n1,
        data,
    };
    Ok((matrix(compat), matrix(win)))
}

/// Scores hole cards against one fixed board of up to five cards.
pub(crate) struct BoardScorer<'a> {
    board: &'a [Card],
    key: u64,
    used: u64,
}
impl<'a> BoardScorer<'a> {
    pub(crate) fn new(board: &'a [Card]) -> Self {
        Self {
            board,
            key: board.iter().map(|&c| card_key(c)).sum(),
            used: board.iter().fold(0, |m, &c| m | (1 << c)),
        }
    }
    /// [`evaluate_hand`] of `c` and the board. A hand may repeat a board card (its score is then
    /// only a placeholder that no compatible pair ever reads).
    #[inline]
    pub(crate) fn score(&self, c: Combo) -> u32 {
        let cards = self.used | (1 << c.0) | (1 << c.1);
        if cards.count_ones() as usize == self.board.len() + 2 {
            return evaluate_key(self.key + card_key(c.0) + card_key(c.1));
        }
        let mut hand = [0; 7];
        let n = self.board.len() + 2;
        hand[..2].copy_from_slice(&[c.0, c.1]);
        hand[2..n].copy_from_slice(self.board);
        evaluate_hand(&hand[..n])
    }
}

/// Scores of `hands` on a complete board, see [`BoardScorer::score`].
pub(crate) fn river_scores(board5: &[Card], hands: &[Combo]) -> Vec<u32> {
    let board = BoardScorer::new(board5);
    hands.iter().map(|&c| board.score(c)).collect()
}

#[inline(always)]
fn river_row(
    mask: u64,
    score: u32,
    their_masks: &[u64],
    their_scores: &[u32],
    compat: &mut [f64],
    win: &mut [f64],
) {
    let theirs = their_masks.iter().zip(their_scores);
    for ((c, w), (&m, &s)) in compat.iter_mut().zip(win).zip(theirs) {
        let live = mask & m == 0;
        *c = if live { 1.0 } else { 0.0 };
        let sign = f64::from(i32::from(score > s) - i32::from(score < s));
        *w = if live { sign } else { 0.0 };
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn river_row_avx2(
    mask: u64,
    score: u32,
    their_masks: &[u64],
    their_scores: &[u32],
    compat: &mut [f64],
    win: &mut [f64],
) {
    river_row(mask, score, their_masks, their_scores, compat, win);
}

pub fn turn_expected_matrices(
    board4: &[Card],
    oop: &[Combo],
    ip: &[Combo],
) -> anyhow::Result<ExpectedMatrices> {
    if board4.len() != 4 {
        anyhow::bail!("turn_expected_matrices expects 4 board cards");
    }
    let rivers: Vec<[Card; 1]> = (0..52)
        .filter(|r| !board4.contains(r))
        .map(|r| [r])
        .collect();
    Ok(expected_matrices(board4, &rivers, oop, ip))
}

pub fn flop_expected_matrices(
    board3: &[Card],
    oop: &[Combo],
    ip: &[Combo],
    runouts: usize,
    seed: u64,
) -> anyhow::Result<ExpectedMatrices> {
    if board3.len() != 3 {
        anyhow::bail!("flop_expected_matrices expects 3 board cards");
    }
    // The same runout set is used for every hand pair; exact mode enumerates all C(49,2) board-only pairs,
    // then skips pair-specific blocked cards as the Python kernel does.
    let rem: Vec<Card> = (0..52).filter(|c| !board3.contains(c)).collect();
    let mut all = Vec::with_capacity(1176);
    for a in 0..rem.len() {
        for b in a + 1..rem.len() {
            all.push([rem[a], rem[b]]);
        }
    }
    let draws = if runouts == 0 || runouts >= all.len() {
        all
    } else {
        let mut rng = StdRng::seed_from_u64(seed);
        all.choose_multiple(&mut rng, runouts).copied().collect()
    };
    Ok(expected_matrices(board3, &draws, oop, ip))
}

#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::cards::{card_from_str, ALL_COMBOS};
    use rand::seq::SliceRandom;
    #[test]
    fn turn_river_count_and_range() {
        let b = [
            card_from_str("Js").unwrap(),
            card_from_str("9s").unwrap(),
            card_from_str("5d").unwrap(),
            card_from_str("2c").unwrap(),
        ];
        let a = (card_from_str("As").unwrap(), card_from_str("Ks").unwrap());
        let c = (card_from_str("Kh").unwrap(), card_from_str("Kd").unwrap());
        let (co, w) = turn_expected_matrices(&b, &[a], &[c]).unwrap();
        assert_eq!(co.get(0, 0), 1.0);
        assert!((-1.0..=1.0).contains(&w.get(0, 0)));
        let mut wins = 0;
        let mut losses = 0;
        let mut ties = 0;
        for r in 0..52u8 {
            if b.contains(&r) || a.0 == r || a.1 == r || c.0 == r || c.1 == r {
                continue;
            }
            let x = evaluate_hand(&[a.0, a.1, b[0], b[1], b[2], b[3], r]);
            let y = evaluate_hand(&[c.0, c.1, b[0], b[1], b[2], b[3], r]);
            if x > y {
                wins += 1
            } else if x < y {
                losses += 1
            } else {
                ties += 1
            }
        }
        assert_eq!(wins + losses + ties, 44);
        assert!((w.get(0, 0) - (wins as f64 - losses as f64) / 44.0).abs() < 1e-12);

        // Multi-combo brute-force parity for turn_expected_matrices (verifies 4-slot blocker math).
        let cs: Vec<_> = ALL_COMBOS
            .iter()
            .copied()
            .filter(|x| !b.contains(&x.0) && !b.contains(&x.1))
            .take(20)
            .collect();
        let (co_m, w_m) = turn_expected_matrices(&b, &cs[..12], &cs[6..18]).unwrap();
        for i in 0..12 {
            for j in 0..12 {
                let ca = cs[i];
                let cb = cs[6 + j];
                if !compatible(ca, cb) {
                    assert_eq!(co_m.get(i, j), 0.0);
                    assert_eq!(w_m.get(i, j), 0.0);
                    continue;
                }
                assert_eq!(co_m.get(i, j), 1.0);
                let mut diff = 0.0;
                let mut cnt = 0;
                for r in 0..52u8 {
                    if b.contains(&r) || ca.0 == r || ca.1 == r || cb.0 == r || cb.1 == r {
                        continue;
                    }
                    diff += sign(
                        evaluate_hand(&[ca.0, ca.1, b[0], b[1], b[2], b[3], r]),
                        evaluate_hand(&[cb.0, cb.1, b[0], b[1], b[2], b[3], r]),
                    );
                    cnt += 1;
                }
                assert!((w_m.get(i, j) - diff / cnt as f64).abs() < 1e-12);
            }
        }
    }
    #[test]
    fn river_matrix_parity() {
        let b = ["As", "Kd", "7s", "4c", "2s"].map(|s| card_from_str(s).unwrap());
        let dead: Vec<_> = b.into_iter().collect();
        let cs: Vec<_> = ALL_COMBOS
            .iter()
            .copied()
            .filter(|c| !dead.contains(&c.0) && !dead.contains(&c.1))
            .take(80)
            .collect();
        let (co, w) = river_matrices(&b, &cs[..30], &cs[20..60]).unwrap();
        assert_eq!(
            co.get(0, 0),
            if compatible(cs[0], cs[20]) { 1.0 } else { 0.0 }
        );
        for i in 0..30 {
            for j in 0..40 {
                let expected = if compatible(cs[i], cs[j + 20]) {
                    sign(
                        evaluate_hand(&[cs[i].0, cs[i].1, b[0], b[1], b[2], b[3], b[4]]),
                        evaluate_hand(&[cs[j + 20].0, cs[j + 20].1, b[0], b[1], b[2], b[3], b[4]]),
                    )
                } else {
                    0.0
                };
                assert_eq!(w.get(i, j), expected)
            }
        }
    }
    #[test]
    fn exact_flop_has_990_pair_specific_runouts() {
        let board = ["As", "Ks", "2d"].map(|s| card_from_str(s).unwrap());
        let oop = (card_from_str("9c").unwrap(), card_from_str("8c").unwrap());
        let ip = (card_from_str("Qh").unwrap(), card_from_str("Qd").unwrap());
        let (compat, win) = flop_expected_matrices(&board, &[oop], &[ip], 0, 2026).unwrap();
        let dead = [board[0], board[1], board[2], oop.0, oop.1, ip.0, ip.1];
        let rem: Vec<_> = (0..52u8).filter(|c| !dead.contains(c)).collect();
        assert_eq!(rem.len(), 45);
        let mut sum = 0.0;
        let mut count = 0;
        for a in 0..rem.len() {
            for b in a + 1..rem.len() {
                sum += sign(
                    evaluate_hand(&[oop.0, oop.1, board[0], board[1], board[2], rem[a], rem[b]]),
                    evaluate_hand(&[ip.0, ip.1, board[0], board[1], board[2], rem[a], rem[b]]),
                );
                count += 1;
            }
        }
        assert_eq!(count, 990);
        assert_eq!(compat.get(0, 0), 1.0);
        assert!((win.get(0, 0) - sum / 990.0).abs() < 1e-12);
    }
    /// Rank-class scoring and the `i16` kernel must reproduce brute-force evaluation bit for bit on
    /// every flush texture, for sampled and exact runouts, on both the AVX2 and portable path.
    #[test]
    fn expected_matrices_are_bit_identical_to_brute_force() {
        let mut rng = StdRng::seed_from_u64(77);
        for flop in [
            ["As", "Ks", "2s"],
            ["As", "Ks", "2d"],
            ["7c", "8d", "9h"],
            ["Qh", "Qd", "Qs"],
            ["5h", "4h", "4d"],
        ] {
            let b = flop.map(|s| card_from_str(s).unwrap());
            let mut cs: Vec<Combo> = ALL_COMBOS
                .iter()
                .copied()
                .filter(|c| !b.contains(&c.0) && !b.contains(&c.1))
                .collect();
            cs.shuffle(&mut rng);
            let (oop, ip) = (&cs[..37], &cs[20..61]);
            for runouts in [5, 240, 0] {
                let (compat, win) = flop_expected_matrices(&b, oop, ip, runouts, 9).unwrap();
                let rem: Vec<Card> = (0..52).filter(|c| !b.contains(c)).collect();
                let mut draws = Vec::new();
                for x in 0..rem.len() {
                    for y in x + 1..rem.len() {
                        draws.push((rem[x], rem[y]));
                    }
                }
                if runouts > 0 {
                    let mut r = StdRng::seed_from_u64(9);
                    draws = draws.choose_multiple(&mut r, runouts).copied().collect();
                }
                for (i, &a) in oop.iter().enumerate() {
                    for (j, &c) in ip.iter().enumerate() {
                        if !compatible(a, c) {
                            assert_eq!((compat.get(i, j), win.get(i, j)), (0.0, 0.0));
                            continue;
                        }
                        let (mut diff, mut n) = (0.0, 0);
                        for &(t, r) in &draws {
                            if [a.0, a.1, c.0, c.1].iter().any(|&x| x == t || x == r) {
                                continue;
                            }
                            let score =
                                |h: Combo| evaluate_hand(&[h.0, h.1, b[0], b[1], b[2], t, r]);
                            diff += sign(score(a), score(c));
                            n += 1;
                        }
                        let expected = if n > 0 { diff / f64::from(n) } else { 0.0 };
                        assert_eq!(compat.get(i, j), 1.0);
                        assert_eq!(win.get(i, j), expected, "{flop:?} {runouts} {a:?} {c:?}");
                    }
                }
            }
            // Portable kernel parity.
            let draws = [[0, 5], [17, 33], [17, 5]];
            let (compat, win) = expected_matrices(&b, &draws, oop, ip);
            let all: Vec<Combo> = oop.iter().chain(ip).copied().collect();
            let counts = BlockCounts::new(&draws);
            let job = EquityJob {
                ranks: RunoutRanks::new(&all, &b, &draws),
                oop: Side::new(oop, 0, &counts),
                ip: Side::new(ip, oop.len(), &counts),
                counts,
            };
            let (mut c, mut w) = (vec![0.0; compat.data.len()], vec![0.0; win.data.len()]);
            // SAFETY: the portable kernel has no CPU requirement.
            unsafe { equity_rows::<Portable>(&job, 0, &mut c, &mut w) };
            assert_eq!((c, w), (compat.data, win.data));
        }
    }
    #[test]
    fn batch_evaluator_matches_shared_core() {
        let mut rng = StdRng::seed_from_u64(20_261_220);
        let mut deck: Vec<u8> = (0..52).collect();
        let hands: Vec<[u8; 7]> = (0..5_000)
            .map(|_| {
                deck.shuffle(&mut rng);
                deck[..7].try_into().unwrap()
            })
            .collect();
        let scores = evaluate_batch(&hands);
        assert_eq!(scores.len(), hands.len());
        for (hand, score) in hands.iter().zip(scores) {
            assert_eq!(score, evaluate_hand(hand));
        }
    }
}
