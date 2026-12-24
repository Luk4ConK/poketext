//! High-speed bit-parallel 5..7-card hand evaluator and stack-allocated Monte Carlo equity
//! engine. Produces bit-identical scores to `poketext_core::cards::evaluate_hand`.

use poketext_core::cards::Card;
use rand::rngs::StdRng;
use rand::RngCore;

/// Packed 32 KB table indexed by 13-bit rank mask:
/// - bits 0..20: `TOP5` nibble-packed top 5 ranks `(r0<<16)|(r1<<12)|(r2<<8)|(r3<<4)|r4`
/// - bits 20..24: `0` if no straight, otherwise `(straight_high + 1)` in `4..=13`
static RANK_TABLE: [u32; 8192] = {
    let mut table = [0u32; 8192];
    let mut mask: u32 = 0;
    while mask < 8192 {
        let mut best: i32 = -1;
        let mut top: i32 = 12;
        while top >= 4 {
            let pattern = 0b11111u32 << (top - 4);
            if mask & pattern == pattern {
                best = top;
                break;
            }
            top -= 1;
        }
        if best == -1 && (mask & 0b1000000001111) == 0b1000000001111 {
            best = 3;
        }

        let mut found = [0u32; 5];
        let mut n = 0usize;
        let mut r: i32 = 12;
        while r >= 0 {
            if mask & (1u32 << r) != 0 {
                found[n] = r as u32;
                n += 1;
                if n == 5 {
                    break;
                }
            }
            r -= 1;
        }
        let top5 =
            (found[0] << 16) | (found[1] << 12) | (found[2] << 8) | (found[3] << 4) | found[4];
        let sh_enc = if best >= 0 { ((best + 1) as u32) << 20 } else { 0 };
        table[mask as usize] = sh_enc | top5;
        mask += 1;
    }
    table
};

/// Fast deterministic WyRand PRNG for tight MC loops.
#[derive(Clone, Copy)]
struct FastRng(u64);

impl FastRng {
    #[inline]
    fn from_std(rng: &mut StdRng) -> Self {
        Self(rng.next_u64() | 1)
    }

    #[inline(always)]
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0xa076_1d64_78bd_642f);
        let t = (self.0 as u128).wrapping_mul((self.0 ^ 0xe703_7ed1_a0b4_28db) as u128);
        (t as u64) ^ ((t >> 64) as u64)
    }

    /// Draw two unbiased indices in `[0, b0)` and `[0, b1)` from a single 64-bit RNG step.
    #[inline(always)]
    fn gen_pair_usize(&mut self, b0: usize, b1: usize) -> (usize, usize) {
        let r = self.next_u64();
        let i0 = (((r as u32) as u64 * b0 as u64) >> 32) as usize;
        let i1 = (((r >> 32) * b1 as u64) >> 32) as usize;
        (i0, i1)
    }

    #[inline(always)]
    fn gen_range_usize(&mut self, bound: usize) -> usize {
        (((self.next_u64() as u32) as u64 * bound as u64) >> 32) as usize
    }
}

/// Bit-parallel exact 5..7-card evaluator from 4 suit rank-bitmasks (`bit r = 1 << (card >> 2)`).
/// Bit-identical to `poketext_core::cards::evaluate_hand`.
#[inline(always)]
pub(crate) fn fast_eval_suits(suit_masks: [u16; 4]) -> u32 {
    let s0 = suit_masks[0];
    let s1 = suit_masks[1];
    let s2 = suit_masks[2];
    let s3 = suit_masks[3];

    // Branchless flush detection (compiles to parallel popcnt + cmov).
    let flush_mask = (if s0.count_ones() >= 5 { s0 } else { 0 })
        | (if s1.count_ones() >= 5 { s1 } else { 0 })
        | (if s2.count_ones() >= 5 { s2 } else { 0 })
        | (if s3.count_ones() >= 5 { s3 } else { 0 });

    let a = s0 ^ s1;
    let b = s2 ^ s3;
    let c01 = s0 & s1;
    let c23 = s2 & s3;
    let odd = a ^ b;
    let ge2 = c01 | c23 | (a & b);
    let quads = c01 & c23;
    let trips = odd & ge2;
    let all = s0 | s1 | s2 | s3;

    // Fast path (~87% of 7-card hands): no quads and no trips.
    if (quads | trips) == 0 {
        if flush_mask != 0 {
            let fe = RANK_TABLE[flush_mask as usize];
            if fe >= (1 << 20) {
                return (8 << 20) | (((fe >> 20) - 1) << 16);
            }
            return (5 << 20) | fe;
        }
        let e = RANK_TABLE[all as usize];
        if e >= (1 << 20) {
            return (4 << 20) | (((e >> 20) - 1) << 16);
        }
        let pairs = ge2;
        if pairs == 0 {
            return e;
        }
        let p1 = 15 - pairs.leading_zeros();
        let rem_pairs = pairs ^ (1u16 << p1);
        if rem_pairs == 0 {
            let singles = all ^ pairs;
            return (1 << 20) | (p1 << 16) | ((RANK_TABLE[singles as usize] >> 4) & 0x0FFF0);
        }
        let p2 = 15 - rem_pairs.leading_zeros();
        let kickers = all ^ (1u16 << p1) ^ (1u16 << p2);
        let k = if kickers != 0 { 15 - kickers.leading_zeros() } else { 0 };
        return (2 << 20) | (p1 << 16) | (p2 << 12) | (k << 8);
    }

    // Slow path (~13% of hands): trips, full house, quads, or straight flush with trips/quads.
    if flush_mask != 0 {
        let fe = RANK_TABLE[flush_mask as usize];
        if fe >= (1 << 20) {
            return (8 << 20) | (((fe >> 20) - 1) << 16);
        }
    }
    if quads != 0 {
        let q = 15 - quads.leading_zeros();
        let rem = all ^ quads;
        let k = if rem != 0 { 15 - rem.leading_zeros() } else { 0 };
        return (7 << 20) | (q << 16) | (k << 12);
    }
    let pairs = ge2 & !odd;
    let t1 = 15 - trips.leading_zeros();
    let rem_trips = trips ^ (1u16 << t1);
    let full_candidates = rem_trips | pairs;
    if full_candidates != 0 {
        let second = 15 - full_candidates.leading_zeros();
        return (6 << 20) | (t1 << 16) | (second << 12);
    }
    if flush_mask != 0 {
        return (5 << 20) | (RANK_TABLE[flush_mask as usize] & 0xFFFFF);
    }
    let e = RANK_TABLE[all as usize];
    if e >= (1 << 20) {
        return (4 << 20) | (((e >> 20) - 1) << 16);
    }
    let singles = all ^ trips;
    (3 << 20) | (t1 << 16) | ((RANK_TABLE[singles as usize] >> 4) & 0x0FF00)
}

#[inline(always)]
fn add_card(suits: &mut [u16; 4], c: Card) {
    suits[(c & 3) as usize] |= 1u16 << (c >> 2);
}

/// Evaluate 5..=7 cards directly without allocating.
#[cfg(test)]
#[inline]
pub(crate) fn fast_eval_cards(cards: &[Card]) -> u32 {
    debug_assert!((5..=7).contains(&cards.len()));
    let mut suits = [0u16; 4];
    for &c in cards {
        add_card(&mut suits, c);
    }
    fast_eval_suits(suits)
}

/// Evaluate hole cards + board (3..=5 cards) without allocating.
#[inline]
pub(crate) fn fast_eval_hole_board(hole: (Card, Card), board: &[Card]) -> u32 {
    let mut suits = [0u16; 4];
    add_card(&mut suits, hole.0);
    add_card(&mut suits, hole.1);
    for &c in board {
        add_card(&mut suits, c);
    }
    fast_eval_suits(suits)
}

#[inline(always)]
fn cmp_score(s0: u32, s1: u32) -> f64 {
    if s0 > s1 {
        1.0
    } else if s0 == s1 {
        0.5
    } else {
        0.0
    }
}

/// Zero-allocation exact/MC HU equity (drop-in replacement for `exact_or_mc_hu_equity`).
pub(crate) fn fast_hu_equity(
    h0: (Card, Card),
    h1: (Card, Card),
    board: &[Card],
    mc_samples: usize,
    rng: &mut StdRng,
) -> f64 {
    let n_board = board.len();
    if n_board < 4 && mc_samples == 0 {
        return 0.5;
    }

    let mut b_suits = [0u16; 4];
    let mut dead_mask: u64 =
        (1u64 << h0.0) | (1u64 << h0.1) | (1u64 << h1.0) | (1u64 << h1.1);
    for &c in board {
        add_card(&mut b_suits, c);
        dead_mask |= 1u64 << c;
    }

    let mut h0_base = b_suits;
    add_card(&mut h0_base, h0.0);
    add_card(&mut h0_base, h0.1);

    let mut h1_base = b_suits;
    add_card(&mut h1_base, h1.0);
    add_card(&mut h1_base, h1.1);

    if n_board == 5 {
        return cmp_score(fast_eval_suits(h0_base), fast_eval_suits(h1_base));
    }

    let mut deck = [0u8; 52];
    let mut deck_len = 0usize;
    for c in 0..52u8 {
        if dead_mask & (1u64 << c) == 0 {
            deck[deck_len] = c;
            deck_len += 1;
        }
    }

    if n_board == 4 {
        let mut wins = 0.0;
        for &r in &deck[..deck_len] {
            let mut s0 = h0_base;
            let mut s1 = h1_base;
            let suit = (r & 3) as usize;
            let bit = 1u16 << (r >> 2);
            s0[suit] |= bit;
            s1[suit] |= bit;
            wins += cmp_score(fast_eval_suits(s0), fast_eval_suits(s1));
        }
        return wins / deck_len as f64;
    }

    if n_board == 3 && mc_samples >= 990 {
        let mut wins = 0.0;
        let mut total = 0usize;
        for i in 0..deck_len {
            let ci = deck[i];
            let si = (ci & 3) as usize;
            let bi = 1u16 << (ci >> 2);
            let mut h0_i = h0_base;
            let mut h1_i = h1_base;
            h0_i[si] |= bi;
            h1_i[si] |= bi;
            for &cj in &deck[(i + 1)..deck_len] {
                let sj = (cj & 3) as usize;
                let bj = 1u16 << (cj >> 2);
                let mut s0 = h0_i;
                let mut s1 = h1_i;
                s0[sj] |= bj;
                s1[sj] |= bj;
                wins += cmp_score(fast_eval_suits(s0), fast_eval_suits(s1));
                total += 1;
            }
        }
        return wins / total as f64;
    }

    let needed = 5 - n_board;
    let mut fast_rng = FastRng::from_std(rng);
    let mut wins = 0.0;
    if needed == 2 {
        for _ in 0..mc_samples {
            let (d0, d1) = fast_rng.gen_pair_usize(deck_len, deck_len - 1);
            deck.swap(0, d0);
            deck.swap(1, 1 + d1);
            let mut s0 = h0_base;
            let mut s1 = h1_base;
            let c0 = deck[0];
            let suit0 = (c0 & 3) as usize;
            let bit0 = 1u16 << (c0 >> 2);
            s0[suit0] |= bit0;
            s1[suit0] |= bit0;
            let c1 = deck[1];
            let suit1 = (c1 & 3) as usize;
            let bit1 = 1u16 << (c1 >> 2);
            s0[suit1] |= bit1;
            s1[suit1] |= bit1;
            wins += cmp_score(fast_eval_suits(s0), fast_eval_suits(s1));
        }
    } else {
        for _ in 0..mc_samples {
            let mut s0 = h0_base;
            let mut s1 = h1_base;
            let mut k = 0usize;
            while k + 1 < needed {
                let (d0, d1) = fast_rng.gen_pair_usize(deck_len - k, deck_len - k - 1);
                deck.swap(k, k + d0);
                deck.swap(k + 1, k + 1 + d1);
                let c0 = deck[k];
                let suit0 = (c0 & 3) as usize;
                let bit0 = 1u16 << (c0 >> 2);
                s0[suit0] |= bit0;
                s1[suit0] |= bit0;
                let c1 = deck[k + 1];
                let suit1 = (c1 & 3) as usize;
                let bit1 = 1u16 << (c1 >> 2);
                s0[suit1] |= bit1;
                s1[suit1] |= bit1;
                k += 2;
            }
            if k < needed {
                let j = k + fast_rng.gen_range_usize(deck_len - k);
                deck.swap(k, j);
                let c = deck[k];
                let suit = (c & 3) as usize;
                let bit = 1u16 << (c >> 2);
                s0[suit] |= bit;
                s1[suit] |= bit;
            }
            wins += cmp_score(fast_eval_suits(s0), fast_eval_suits(s1));
        }
    }
    wins / mc_samples as f64
}

/// Zero-allocation MC equity vs `num_opponents` uniform random hands (for HeuristicBaseline).
pub(crate) fn fast_estimate_equity_random(
    hero: (Card, Card),
    board: &[Card],
    num_opponents: usize,
    samples: usize,
    rng: &mut StdRng,
) -> f64 {
    if samples == 0 {
        return 0.5;
    }
    let needed = 5usize.saturating_sub(board.len());
    let draw_n = needed + 2 * num_opponents;

    let mut b_suits = [0u16; 4];
    let mut dead_mask: u64 = (1u64 << hero.0) | (1u64 << hero.1);
    for &c in board {
        add_card(&mut b_suits, c);
        dead_mask |= 1u64 << c;
    }

    let mut deck = [0u8; 52];
    let mut deck_len = 0usize;
    for c in 0..52u8 {
        if dead_mask & (1u64 << c) == 0 {
            deck[deck_len] = c;
            deck_len += 1;
        }
    }
    if draw_n > deck_len {
        return 0.5;
    }

    let mut hero_base = b_suits;
    add_card(&mut hero_base, hero.0);
    add_card(&mut hero_base, hero.1);

    let mut fast_rng = FastRng::from_std(rng);
    let mut eq_sum = 0.0;

    if needed == 0 {
        // River: hero hand score is invariant across all opponent rollouts!
        let hs = fast_eval_suits(hero_base);
        for _ in 0..samples {
            let mut ties = 0u32;
            let mut lost = false;
            let mut k = 0usize;
            for _ in 0..num_opponents {
                let (d0, d1) = fast_rng.gen_pair_usize(deck_len - k, deck_len - k - 1);
                deck.swap(k, k + d0);
                let c0 = deck[k];
                k += 1;
                deck.swap(k, k + d1);
                let c1 = deck[k];
                k += 1;
                let mut o_suits = b_suits;
                add_card(&mut o_suits, c0);
                add_card(&mut o_suits, c1);
                let os = fast_eval_suits(o_suits);
                if os > hs {
                    lost = true;
                    break;
                }
                if os == hs {
                    ties += 1;
                }
            }
            if !lost {
                eq_sum += 1.0 / (ties as f64 + 1.0);
            }
        }
        return eq_sum / samples as f64;
    }

    for _ in 0..samples {
        let mut full_b = b_suits;
        let mut h_suits = hero_base;
        let mut k = 0usize;
        while k + 1 < needed {
            let (d0, d1) = fast_rng.gen_pair_usize(deck_len - k, deck_len - k - 1);
            deck.swap(k, k + d0);
            let c0 = deck[k];
            let s0 = (c0 & 3) as usize;
            let b0 = 1u16 << (c0 >> 2);
            full_b[s0] |= b0;
            h_suits[s0] |= b0;
            k += 1;
            deck.swap(k, k + d1);
            let c1 = deck[k];
            let s1 = (c1 & 3) as usize;
            let b1 = 1u16 << (c1 >> 2);
            full_b[s1] |= b1;
            h_suits[s1] |= b1;
            k += 1;
        }
        if k < needed {
            let j = k + fast_rng.gen_range_usize(deck_len - k);
            deck.swap(k, j);
            let c = deck[k];
            let suit = (c & 3) as usize;
            let bit = 1u16 << (c >> 2);
            full_b[suit] |= bit;
            h_suits[suit] |= bit;
            k += 1;
        }
        let hs = fast_eval_suits(h_suits);
        let mut ties = 0u32;
        let mut lost = false;
        for _ in 0..num_opponents {
            let (d0, d1) = fast_rng.gen_pair_usize(deck_len - k, deck_len - k - 1);
            deck.swap(k, k + d0);
            let c0 = deck[k];
            k += 1;
            deck.swap(k, k + d1);
            let c1 = deck[k];
            k += 1;

            let mut o_suits = full_b;
            add_card(&mut o_suits, c0);
            add_card(&mut o_suits, c1);
            let os = fast_eval_suits(o_suits);
            if os > hs {
                lost = true;
                break;
            }
            if os == hs {
                ties += 1;
            }
        }
        if !lost {
            eq_sum += 1.0 / (ties as f64 + 1.0);
        }
    }
    eq_sum / samples as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::cards::{card_from_str, evaluate_hand, seeded_rng};

    #[test]
    fn bit_exact_parity_with_core_evaluator() {
        let mut rng = seeded_rng(0x5EED_CAFE);
        let mut fast = FastRng::from_std(&mut rng);
        let mut deck: [u8; 52] = core::array::from_fn(|i| i as u8);

        for n in [5usize, 6, 7] {
            for _ in 0..25_000 {
                for k in 0..n {
                    let j = k + fast.gen_range_usize(52 - k);
                    deck.swap(k, j);
                }
                let hand = &deck[..n];
                assert_eq!(
                    fast_eval_cards(hand),
                    evaluate_hand(hand),
                    "mismatch for {n}-card hand {hand:?}"
                );
            }
        }

        // Explicit edge cases: wheel, steel wheel, royal flush, 3-pair, two trips, quads+trips, 7-flush, straight flush + trips.
        let cases: &[&[&str]] = &[
            &["As", "Ks", "Qs", "Js", "Ts"],
            &["Ah", "2h", "3h", "4h", "5h", "Kh", "9c"],
            &["Ah", "2c", "3d", "4s", "5h", "Kd", "Kc"],
            &["Ah", "Ac", "Ad", "Kd", "Kh", "Ks", "2c"],
            &["Ah", "Ac", "Kd", "Kh", "Qd", "Qh", "2c"],
            &["Ah", "Ac", "Ad", "As", "Kd", "Kh", "Ks"],
            &["2h", "4h", "6h", "8h", "Th", "Qh", "Ah"],
            &["5h", "6h", "7h", "8h", "9h", "9c", "9d"],
            &["2h", "3h", "4h", "5h", "6h", "6c", "6d"],
        ];
        for case in cases {
            let cards: Vec<u8> = case.iter().map(|s| card_from_str(s).unwrap()).collect();
            assert_eq!(fast_eval_cards(&cards), evaluate_hand(&cards), "edge case {case:?}");
        }
    }
}
