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
/// Branchless SIMD-friendly comparison of two score slices where `0` marks a blocked runout
/// (every valid 5..=7 card `evaluate_hand` score is strictly positive and < 10_000_000 < i32::MAX).
#[inline]
fn compare_scores(a_scores: &[i32], b_scores: &[i32]) -> f64 {
    let n = a_scores.len().min(b_scores.len());
    let a = &a_scores[..n];
    let b = &b_scores[..n];
    let mut diff: i32 = 0;
    let mut cnt: u32 = 0;
    for (&x, &y) in a.iter().zip(b) {
        let valid = x.min(y) > 0;
        let v = i32::from(valid);
        diff += v * (i32::from(x > y) - i32::from(x < y));
        cnt += v as u32;
    }
    if cnt > 0 {
        diff as f64 / cnt as f64
    } else {
        0.0
    }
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
    let n0 = oop.len();
    let n1 = ip.len();
    let board_mask = board4.iter().fold(0u64, |m, c| m | (1u64 << *c));
    let rivers: Vec<u8> = (0..52u8)
        .filter(|&r| board_mask & (1u64 << r) == 0)
        .collect();
    let nr = rivers.len();
    let mut card_to_slot = [u8::MAX; 52];
    for (k, &r) in rivers.iter().enumerate() {
        card_to_slot[r as usize] = k as u8;
    }
    let o_masks: Vec<u64> = oop.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
    let i_masks: Vec<u64> = ip.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
    let o_slots: Vec<(u8, u8)> = oop
        .iter()
        .map(|c| (card_to_slot[c.0 as usize], card_to_slot[c.1 as usize]))
        .collect();
    let i_slots: Vec<(u8, u8)> = ip
        .iter()
        .map(|c| (card_to_slot[c.0 as usize], card_to_slot[c.1 as usize]))
        .collect();
    let score_for = |c: Combo| {
        let mut scores = [0i32; 52];
        for (k, &river) in rivers.iter().enumerate() {
            if c.0 != river && c.1 != river {
                scores[k] =
                    evaluate_hand(&[c.0, c.1, board4[0], board4[1], board4[2], board4[3], river])
                        as i32;
            }
        }
        scores
    };
    let s0: Vec<_> = oop.par_iter().map(|c| score_for(*c)).collect();
    let s1: Vec<_> = ip.par_iter().map(|c| score_for(*c)).collect();
    let mut compat = vec![0.0; n0 * n1];
    let mut wins = vec![0.0; n0 * n1];
    if n0 > 0 && n1 > 0 {
        compat
            .par_chunks_mut(n1)
            .zip(wins.par_chunks_mut(n1))
            .enumerate()
            .for_each(|(i, (crow, wrow))| {
                let om = o_masks[i];
                let a_scores = &s0[i][..nr];
                let (o0, o1) = o_slots[i];
                let o_cnt = u32::from(o0 != u8::MAX) + u32::from(o1 != u8::MAX && o1 != o0);
                for j in 0..n1 {
                    if om & i_masks[j] != 0 {
                        continue;
                    }
                    crow[j] = 1.0;
                    let b_scores = &s1[j][..nr];
                    let mut diff: i32 = 0;
                    for (&x, &y) in a_scores.iter().zip(b_scores) {
                        diff += i32::from(x > y) - i32::from(x < y);
                    }
                    // Undo the <=4 blocked slots where one side is 0 and the other > 0.
                    let (i0, i1) = i_slots[j];
                    let i_cnt = u32::from(i0 != u8::MAX) + u32::from(i1 != u8::MAX && i1 != i0);
                    diff += o_cnt as i32 - i_cnt as i32;
                    let cnt = (nr as u32).saturating_sub(o_cnt + i_cnt);
                    if cnt > 0 {
                        wrow[j] = diff as f64 / cnt as f64;
                    }
                }
            });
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
            data: wins,
        },
    ))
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
    let n0 = oop.len();
    let n1 = ip.len();
    let mut compat = vec![0.0; n0 * n1];
    let mut wins = vec![0.0; n0 * n1];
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
    let o_masks: Vec<u64> = oop.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
    let i_masks: Vec<u64> = ip.iter().map(|c| (1u64 << c.0) | (1u64 << c.1)).collect();
    let score_for = |c: Combo| {
        draws
            .iter()
            .map(|&(t, r)| {
                if c.0 == t || c.0 == r || c.1 == t || c.1 == r {
                    0i32
                } else {
                    evaluate_hand(&[c.0, c.1, board3[0], board3[1], board3[2], t, r]) as i32
                }
            })
            .collect::<Vec<i32>>()
    };
    let s0: Vec<_> = oop.par_iter().map(|c| score_for(*c)).collect();
    let s1: Vec<_> = ip.par_iter().map(|c| score_for(*c)).collect();
    if n0 > 0 && n1 > 0 {
        compat
            .par_chunks_mut(n1)
            .zip(wins.par_chunks_mut(n1))
            .enumerate()
            .for_each(|(i, (crow, wrow))| {
                let om = o_masks[i];
                let a_scores = s0[i].as_slice();
                for j in 0..n1 {
                    if om & i_masks[j] != 0 {
                        continue;
                    }
                    crow[j] = 1.0;
                    wrow[j] = compare_scores(a_scores, s1[j].as_slice());
                }
            });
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
            data: wins,
        },
    ))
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
