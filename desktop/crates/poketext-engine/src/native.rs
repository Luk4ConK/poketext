//! Pure Rust equivalents of `native/dcfr_core.cpp` with row parallelism.
use poketext_core::cards::{evaluate_hand, Card, Combo};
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
/// Showdown strength of every hand on every runout, as small per-runout ranks.
///
/// `0` marks a runout that contains one of the hand's cards; otherwise a larger value is a
/// stronger hand *on that runout* (values of different runouts are not comparable). Without a
/// possible flush the score depends only on the two hole-card ranks, so each runout costs one
/// evaluation per distinct rank pair plus one per flush-capable hand.
struct RunoutRanks {
    runouts: usize,
    /// `runouts` rounded up to a multiple of 16 (padding is zero for every hand).
    stride: usize,
    /// Hand-major `[hand * stride + runout]`.
    ranks: Vec<i16>,
    words: usize,
    /// Hand-major bitmask of unblocked runouts.
    valid: Vec<u64>,
    valid_count: Vec<i32>,
}
impl RunoutRanks {
    /// `boards[r]` is the full five-card board of runout `r`, `drawn[r]` the mask of its cards that
    /// are not part of the current board.
    fn new(hands: &[Combo], boards: &[[Card; 5]], drawn: &[u64]) -> Self {
        let (n, runouts) = (hands.len(), boards.len());
        let mut pair_slot = [u8::MAX; 169];
        let mut pairs = Vec::with_capacity(91);
        let hand_pair: Vec<u8> = hands
            .iter()
            .map(|c| {
                let (a, b) = (c.0 >> 2, c.1 >> 2);
                let slot = &mut pair_slot[usize::from(a.min(b)) * 13 + usize::from(a.max(b))];
                if *slot == u8::MAX {
                    *slot = pairs.len() as u8;
                    pairs.push((a, b));
                }
                *slot
            })
            .collect();
        let masks = card_masks(hands);
        // Runout-major first: all hands of one runout share its rank table.
        let mut by_runout = vec![0i16; n * runouts];
        by_runout
            .par_chunks_mut(n.max(1))
            .zip(boards.par_iter().zip(drawn))
            .with_min_len(16)
            .for_each_init(
                || (Vec::new(), Vec::new()),
                |(keys, table), (row, (board, &drawn))| {
                    rank_runout(
                        hands, &masks, &hand_pair, &pairs, board, drawn, keys, table, row,
                    );
                },
            );
        let stride = runouts.div_ceil(16) * 16;
        let words = runouts.div_ceil(64);
        let mut ranks = vec![0i16; n * stride];
        let mut valid = vec![0u64; n * words];
        const BLOCK: usize = 16;
        for r0 in (0..runouts).step_by(BLOCK) {
            for h in 0..n {
                for r in r0..(r0 + BLOCK).min(runouts) {
                    let x = by_runout[r * n + h];
                    ranks[h * stride + r] = x;
                    valid[h * words + r / 64] |= u64::from(x != 0) << (r % 64);
                }
            }
        }
        let valid_count = (0..n)
            .map(|h| {
                let w = &valid[h * words..(h + 1) * words];
                w.iter().map(|x| x.count_ones() as i32).sum()
            })
            .collect();
        Self {
            runouts,
            stride,
            ranks,
            words,
            valid,
            valid_count,
        }
    }
    fn row(&self, h: usize) -> (&[i16], &[u64], i32) {
        (
            &self.ranks[h * self.stride..(h + 1) * self.stride],
            &self.valid[h * self.words..(h + 1) * self.words],
            self.valid_count[h],
        )
    }
}

fn card_masks(hands: &[Combo]) -> Vec<u64> {
    hands
        .iter()
        .map(|c| (1u64 << c.0) | (1u64 << c.1))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn rank_runout(
    hands: &[Combo],
    masks: &[u64],
    hand_pair: &[u8],
    pairs: &[(u8, u8)],
    board: &[Card; 5],
    drawn: u64,
    keys: &mut Vec<u64>,
    table: &mut Vec<i16>,
    row: &mut [i16],
) {
    keys.clear();
    // Ranks of the real board with suits spread out so that no flush can appear.
    let mut cards = [0u8; 7];
    for (i, &b) in board.iter().enumerate() {
        cards[i + 2] = (b & !3) | ((i as u8 + 2) & 3);
    }
    for (slot, &(a, b)) in pairs.iter().enumerate() {
        cards[0] = a << 2;
        cards[1] = (b << 2) | 1;
        keys.push((u64::from(evaluate_hand(&cards)) << 16) | slot as u64);
    }
    // Flush-capable hands get their own exact evaluation and a slot after the rank pairs.
    let mut suits = [0u8; 4];
    for &b in board {
        suits[usize::from(b & 3)] += 1;
    }
    let flush = suits
        .iter()
        .position(|&c| c >= 3)
        .map(|s| (s as u8, suits[s]));
    let makes_flush = |c: Combo, m: u64| {
        flush.is_some_and(|(s, on_board)| {
            m & drawn == 0 && on_board + u8::from(c.0 & 3 == s) + u8::from(c.1 & 3 == s) >= 5
        })
    };
    if flush.is_some() {
        for (h, (&c, &m)) in hands.iter().zip(masks).enumerate() {
            if makes_flush(c, m) {
                let score =
                    evaluate_hand(&[c.0, c.1, board[0], board[1], board[2], board[3], board[4]]);
                keys.push((u64::from(score) << 16) | (pairs.len() + h) as u64);
            }
        }
    }
    keys.sort_unstable();
    table.clear();
    table.resize(pairs.len() + hands.len(), 0);
    let (mut rank, mut last) = (0i16, u64::MAX);
    for &k in keys.iter() {
        if k >> 16 != last {
            last = k >> 16;
            rank += 1;
        }
        table[(k & 0xffff) as usize] = rank;
    }
    for (h, dst) in row.iter_mut().enumerate() {
        *dst = if masks[h] & drawn != 0 {
            0
        } else if makes_flush(hands[h], masks[h]) {
            table[pairs.len() + h]
        } else {
            table[usize::from(hand_pair[h])]
        };
    }
}

/// `sum(sign(a - b))` over all runouts, blocked ones (`0`) included.
#[inline(always)]
fn sign_sum(a: &[i16], b: &[i16]) -> i32 {
    // At most `runouts / 16 <= 74` per lane, so `i16` cannot overflow.
    let mut acc = [0i16; 16];
    for (x, y) in a.as_chunks::<16>().0.iter().zip(b.as_chunks::<16>().0) {
        for l in 0..16 {
            acc[l] += i16::from(x[l] > y[l]) - i16::from(x[l] < y[l]);
        }
    }
    acc.iter().map(|&x| i32::from(x)).sum()
}

#[inline(always)]
fn equity_row(
    (ranks, valid, count): (&[i16], &[u64], i32),
    mask: u64,
    ip: &RunoutRanks,
    ip_masks: &[u64],
    compat: &mut [f64],
    win: &mut [f64],
) {
    for (j, &im) in ip_masks.iter().enumerate() {
        if mask & im != 0 {
            continue;
        }
        compat[j] = 1.0;
        let (b_ranks, b_valid, b_count) = ip.row(j);
        let both: u32 = valid
            .iter()
            .zip(b_valid)
            .map(|(x, y)| (x & y).count_ones())
            .sum();
        if both > 0 {
            // A runout blocked for one side only was counted as a win for the other; the runouts
            // valid for both cancel out of `b_count - count`.
            let diff = sign_sum(ranks, b_ranks) + b_count - count;
            win[j] = f64::from(diff) / f64::from(both);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,popcnt")]
unsafe fn equity_row_avx2(
    row: (&[i16], &[u64], i32),
    mask: u64,
    ip: &RunoutRanks,
    ip_masks: &[u64],
    compat: &mut [f64],
    win: &mut [f64],
) {
    equity_row(row, mask, ip, ip_masks, compat, win);
}

/// Expected showdown result of every hand pair over the runouts unblocked for that pair.
fn expected_matrices(
    boards: &[[Card; 5]],
    drawn: &[u64],
    oop: &[Combo],
    ip: &[Combo],
) -> ExpectedMatrices {
    let (n0, n1) = (oop.len(), ip.len());
    let all: Vec<Combo> = oop.iter().chain(ip).copied().collect();
    let mut o = RunoutRanks::new(&all, boards, drawn);
    let i = RunoutRanks {
        runouts: o.runouts,
        stride: o.stride,
        ranks: o.ranks.split_off(n0 * o.stride),
        words: o.words,
        valid: o.valid.split_off(n0 * o.words),
        valid_count: o.valid_count.split_off(n0),
    };
    debug_assert_eq!(i.valid_count.len(), n1);
    let (o_masks, i_masks) = (card_masks(oop), card_masks(ip));
    let mut compat = vec![0.0; n0 * n1];
    let mut wins = vec![0.0; n0 * n1];
    #[cfg(target_arch = "x86_64")]
    let avx2 = std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("popcnt");
    if n1 > 0 {
        compat
            .par_chunks_mut(n1)
            .zip(wins.par_chunks_mut(n1))
            .enumerate()
            .with_min_len(8)
            .for_each(|(h, (crow, wrow))| {
                #[cfg(target_arch = "x86_64")]
                if avx2 {
                    // SAFETY: AVX2 and POPCNT were detected above.
                    unsafe { equity_row_avx2(o.row(h), o_masks[h], &i, &i_masks, crow, wrow) };
                    return;
                }
                equity_row(o.row(h), o_masks[h], &i, &i_masks, crow, wrow);
            });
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
    hands.par_iter().map(|h| evaluate_hand(h)).collect()
}

pub fn river_matrices(
    board5: &[Card],
    oop: &[Combo],
    ip: &[Combo],
) -> anyhow::Result<ExpectedMatrices> {
    if board5.len() != 5 {
        anyhow::bail!("river_matrices expects 5 board cards");
    }
    let n0 = oop.len();
    let n1 = ip.len();
    let s0: Vec<u32> = oop
        .iter()
        .map(|c| {
            evaluate_hand(&[
                c.0, c.1, board5[0], board5[1], board5[2], board5[3], board5[4],
            ])
        })
        .collect();
    let s1: Vec<u32> = ip
        .iter()
        .map(|c| {
            evaluate_hand(&[
                c.0, c.1, board5[0], board5[1], board5[2], board5[3], board5[4],
            ])
        })
        .collect();
    let o_masks: Vec<u64> = oop.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
    let i_masks: Vec<u64> = ip.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
    let mut compat = vec![0.0; n0 * n1];
    let mut win = vec![0.0; n0 * n1];
    for i in 0..n0 {
        let om = o_masks[i];
        let si = s0[i];
        let crow = &mut compat[i * n1..(i + 1) * n1];
        let wrow = &mut win[i * n1..(i + 1) * n1];
        for j in 0..n1 {
            if om & i_masks[j] == 0 {
                crow[j] = 1.0;
                wrow[j] = sign(si, s1[j]);
            }
        }
    }
    Ok((
        Matrix {
            rows: n0,
            cols: n1,
            data: compat,
        },
        Matrix {
            rows: n0,
            cols: n1,
            data: win,
        },
    ))
}

pub fn turn_expected_matrices(
    board4: &[Card],
    oop: &[Combo],
    ip: &[Combo],
) -> anyhow::Result<ExpectedMatrices> {
    if board4.len() != 4 {
        anyhow::bail!("turn_expected_matrices expects 4 board cards");
    }
    let rivers: Vec<Card> = (0..52).filter(|r| !board4.contains(r)).collect();
    let boards: Vec<[Card; 5]> = rivers
        .iter()
        .map(|&r| [board4[0], board4[1], board4[2], board4[3], r])
        .collect();
    let drawn: Vec<u64> = rivers.iter().map(|r| 1 << r).collect();
    Ok(expected_matrices(&boards, &drawn, oop, ip))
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
    let mut all = Vec::new();
    for a in 0..rem.len() {
        for b in a + 1..rem.len() {
            all.push((rem[a], rem[b]));
        }
    }
    let draws = if runouts == 0 || runouts >= all.len() {
        all
    } else {
        let mut rng = StdRng::seed_from_u64(seed);
        all.choose_multiple(&mut rng, runouts).copied().collect()
    };
    let boards: Vec<[Card; 5]> = draws
        .iter()
        .map(|&(t, r)| [board3[0], board3[1], board3[2], t, r])
        .collect();
    let drawn: Vec<u64> = draws.iter().map(|&(t, r)| (1 << t) | (1 << r)).collect();
    Ok(expected_matrices(&boards, &drawn, oop, ip))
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
            let boards = [[b[0], b[1], b[2], 0, 5], [b[0], b[1], b[2], 17, 33]];
            let drawn = [(1 << 0) | (1 << 5), (1 << 17) | (1 << 33)];
            let (compat, win) = expected_matrices(&boards, &drawn, oop, ip);
            // Ranks are only comparable within one table, so score the union.
            let all: Vec<Combo> = oop.iter().chain(ip).copied().collect();
            let o = RunoutRanks::new(&all, &boards, &drawn);
            let i = RunoutRanks {
                ranks: o.ranks[oop.len() * o.stride..].to_vec(),
                valid: o.valid[oop.len() * o.words..].to_vec(),
                valid_count: o.valid_count[oop.len()..].to_vec(),
                ..RunoutRanks::new(&[], &boards, &drawn)
            };
            for (h, &m) in card_masks(oop).iter().enumerate() {
                let (mut c, mut w) = (vec![0.0; ip.len()], vec![0.0; ip.len()]);
                equity_row(o.row(h), m, &i, &card_masks(ip), &mut c, &mut w);
                assert_eq!((c.as_slice(), w.as_slice()), (compat.row(h), win.row(h)));
            }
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
