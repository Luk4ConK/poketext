//! Card encoding, exact 5/6/7-card evaluation and equity estimation.
//! Port of `poketext/engine/cards.py` (bit-compatible hand scores).
//!
//! Card id 0..51: rank = id >> 2 (0='2' .. 12='A'), suit = id & 3 (0=c,1=d,2=h,3=s).
//! Score: (category << 20) | (r0 << 16) | (r1 << 12) | (r2 << 8) | (r3 << 4) | r4.

use once_cell::sync::Lazy;
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};

use crate::error::{PoketextError, Result};

pub type Card = u8;
pub type Combo = (Card, Card);

pub const RANKS: &[u8; 13] = b"23456789TJQKA";
pub const SUITS: &[u8; 4] = b"cdhs";

struct Tables {
    straight_high: Vec<i8>,
    top5: Vec<u32>,
}

static TABLES: Lazy<Tables> = Lazy::new(|| {
    let mut straight_high = vec![-1i8; 8192];
    let mut top5 = vec![0u32; 8192];
    for mask in 0..8192u32 {
        let mut best: i32 = -1;
        for top in (4..=12).rev() {
            let pattern = 0b11111u32 << (top - 4);
            if mask & pattern == pattern {
                best = top;
                break;
            }
        }
        if best == -1 && (mask & 0b1000000001111) == 0b1000000001111 {
            best = 3;
        }
        straight_high[mask as usize] = best as i8;

        let mut found = [0u32; 5];
        let mut n = 0;
        for r in (0..13).rev() {
            if mask & (1 << r) != 0 {
                found[n] = r;
                n += 1;
                if n == 5 {
                    break;
                }
            }
        }
        top5[mask as usize] =
            (found[0] << 16) | (found[1] << 12) | (found[2] << 8) | (found[3] << 4) | found[4];
    }
    Tables { straight_high, top5 }
});

/// All 1,326 two-card combos (c1 < c2) in `itertools.combinations(range(52), 2)` order.
pub static ALL_COMBOS: Lazy<Vec<Combo>> = Lazy::new(|| {
    let mut v = Vec::with_capacity(1326);
    for a in 0..52u8 {
        for b in (a + 1)..52u8 {
            v.push((a, b));
        }
    }
    v
});

/// Index of a canonical (c1 < c2) combo inside [`ALL_COMBOS`].
#[inline]
pub fn combo_index(c1: Card, c2: Card) -> usize {
    let (a, b) = canonical_combo(c1, c2);
    let a = a as usize;
    let b = b as usize;
    // sum_{i<a} (51 - i) + (b - a - 1)
    a * (103 - a) / 2 + (b - a - 1)
}

pub fn rank_to_int(ch: char) -> Option<u8> {
    RANKS.iter().position(|&r| r as char == ch.to_ascii_uppercase()).map(|p| p as u8)
}

pub fn suit_to_int(ch: char) -> Option<u8> {
    SUITS.iter().position(|&s| s as char == ch.to_ascii_lowercase()).map(|p| p as u8)
}

pub fn card_from_str(card_str: &str) -> Result<Card> {
    let s = card_str.trim();
    let chars: Vec<char> = s.chars().collect();
    if chars.len() != 2 {
        return Err(PoketextError::InvalidInput(format!("Invalid card string: {card_str:?}")));
    }
    match (rank_to_int(chars[0]), suit_to_int(chars[1])) {
        (Some(r), Some(su)) => Ok(r * 4 + su),
        _ => Err(PoketextError::InvalidInput(format!("Invalid card string: {card_str:?}"))),
    }
}

pub fn card_to_str(card: Card) -> Result<String> {
    if card >= 52 {
        return Err(PoketextError::InvalidInput(format!("Card id out of range: {card}")));
    }
    Ok(format!("{}{}", RANKS[(card >> 2) as usize] as char, SUITS[(card & 3) as usize] as char))
}

pub fn cards_from_strs<S: AsRef<str>>(cards: &[S]) -> Result<Vec<Card>> {
    cards.iter().map(|c| card_from_str(c.as_ref())).collect()
}

#[inline]
pub fn canonical_combo(c1: Card, c2: Card) -> Combo {
    if c1 < c2 {
        (c1, c2)
    } else {
        (c2, c1)
    }
}

/// One of the 169 canonical preflop labels ('AKs', 'QQ', 'T9o').
pub fn canonical_hand_name(c1: Card, c2: Card) -> String {
    let (r1, s1) = (c1 >> 2, c1 & 3);
    let (r2, s2) = (c2 >> 2, c2 & 3);
    let rc = |r: u8| RANKS[r as usize] as char;
    if r1 == r2 {
        return format!("{}{}", rc(r1), rc(r2));
    }
    let (hi, lo) = if r1 > r2 { (r1, r2) } else { (r2, r1) };
    let suffix = if s1 == s2 { 's' } else { 'o' };
    format!("{}{}{}", rc(hi), rc(lo), suffix)
}

/// Expand 'AA', 'AKs', 'AKo', 'AK' into exact card pairs (same order as Python).
pub fn combos_for_canonical(name: &str) -> Result<Vec<Combo>> {
    let token: Vec<char> = name.trim().chars().collect();
    let bad = || PoketextError::InvalidInput(format!("Invalid canonical hand label: {name:?}"));
    if token.len() == 2 || token.len() == 3 {
        let r1 = rank_to_int(token[0]).ok_or_else(bad)?;
        let r2 = rank_to_int(token[1]).ok_or_else(bad)?;
        if token.len() == 2 {
            if r1 == r2 {
                let cards: Vec<u8> = (0..4).map(|s| r1 * 4 + s).collect();
                let mut out = Vec::new();
                for i in 0..4 {
                    for j in (i + 1)..4 {
                        out.push(canonical_combo(cards[i], cards[j]));
                    }
                }
                return Ok(out);
            }
            let mut out = Vec::new();
            for s1 in 0..4 {
                for s2 in 0..4 {
                    out.push(canonical_combo(r1 * 4 + s1, r2 * 4 + s2));
                }
            }
            return Ok(out);
        }
        if r1 == r2 {
            return Err(PoketextError::InvalidInput(format!(
                "Pocket pair cannot have suited/offsuit suffix: {name:?}"
            )));
        }
        match token[2].to_ascii_lowercase() {
            's' => return Ok((0..4).map(|s| canonical_combo(r1 * 4 + s, r2 * 4 + s)).collect()),
            'o' => {
                let mut out = Vec::new();
                for s1 in 0..4 {
                    for s2 in 0..4 {
                        if s1 != s2 {
                            out.push(canonical_combo(r1 * 4 + s1, r2 * 4 + s2));
                        }
                    }
                }
                return Ok(out);
            }
            _ => {}
        }
    }
    Err(bad())
}

/// Exact best-5 evaluation of 5..=7 cards (panics in debug on other sizes; use [`try_evaluate_hand`]).
#[inline]
pub fn evaluate_hand(cards: &[Card]) -> u32 {
    debug_assert!((5..=7).contains(&cards.len()));
    let t = &*TABLES;
    let mut suit_masks = [0u32; 4];
    let mut rank_counts = [0u8; 13];
    let mut rank_mask = 0u32;
    for &c in cards {
        let r = (c >> 2) as usize;
        let bit = 1u32 << r;
        suit_masks[(c & 3) as usize] |= bit;
        rank_mask |= bit;
        rank_counts[r] += 1;
    }
    let mut flush_mask = 0u32;
    for sm in suit_masks {
        if sm.count_ones() >= 5 {
            flush_mask = sm;
            break;
        }
    }
    if flush_mask != 0 {
        let sf = t.straight_high[flush_mask as usize];
        if sf >= 0 {
            return (8 << 20) | ((sf as u32) << 16);
        }
    }
    let mut quads: i32 = -1;
    let mut trips = [0u32; 2];
    let mut nt = 0;
    let mut pairs = [0u32; 3];
    let mut np = 0;
    let mut singles = [0u32; 7];
    let mut ns = 0;
    for r in (0..13).rev() {
        match rank_counts[r] {
            4 => quads = r as i32,
            3 => {
                if nt < 2 {
                    trips[nt] = r as u32;
                }
                nt += 1;
            }
            2 => {
                if np < 3 {
                    pairs[np] = r as u32;
                }
                np += 1;
            }
            1 => {
                singles[ns] = r as u32;
                ns += 1;
            }
            _ => {}
        }
    }
    if quads >= 0 {
        let mut kicker = 0u32;
        for r in (0..13).rev() {
            if r as i32 != quads && rank_counts[r] > 0 {
                kicker = r as u32;
                break;
            }
        }
        return (7 << 20) | ((quads as u32) << 16) | (kicker << 12);
    }
    if nt > 0 {
        let top = trips[0];
        let mut second: i32 = -1;
        if nt >= 2 {
            second = trips[1] as i32;
        }
        if np > 0 && pairs[0] as i32 > second {
            second = pairs[0] as i32;
        }
        if second >= 0 {
            return (6 << 20) | (top << 16) | ((second as u32) << 12);
        }
    }
    if flush_mask != 0 {
        return (5 << 20) | t.top5[flush_mask as usize];
    }
    let sh = t.straight_high[rank_mask as usize];
    if sh >= 0 {
        return (4 << 20) | ((sh as u32) << 16);
    }
    if nt > 0 {
        return (3 << 20) | (trips[0] << 16) | (singles[0] << 12) | (singles[1] << 8);
    }
    if np >= 2 {
        let (p1, p2) = (pairs[0], pairs[1]);
        let mut kicker: i32 = if ns > 0 { singles[0] as i32 } else { -1 };
        if np >= 3 && pairs[2] as i32 > kicker {
            kicker = pairs[2] as i32;
        }
        // Python packs kicker<<8 even when -1 can't happen for >=5 cards with 2 pairs.
        return (2 << 20) | (p1 << 16) | (p2 << 12) | ((kicker.max(0) as u32) << 8);
    }
    if np == 1 {
        return (1 << 20)
            | (pairs[0] << 16)
            | (singles[0] << 12)
            | (singles[1] << 8)
            | (singles[2] << 4);
    }
    t.top5[rank_mask as usize]
}

pub fn try_evaluate_hand(cards: &[Card]) -> Result<u32> {
    if !(5..=7).contains(&cards.len()) {
        return Err(PoketextError::InvalidInput(format!(
            "evaluate_hand expects 5..7 cards, got {}",
            cards.len()
        )));
    }
    Ok(evaluate_hand(cards))
}

pub const CATEGORY_NAMES: [&str; 9] = [
    "High Card",
    "One Pair",
    "Two Pair",
    "Three of a Kind",
    "Straight",
    "Flush",
    "Full House",
    "Four of a Kind",
    "Straight Flush",
];

pub fn hand_category_name(score: u32) -> &'static str {
    CATEGORY_NAMES[((score >> 20) as usize).min(8)]
}

/// Default RNG used where Python used `random.Random(seed)`.
/// Streams are NOT bit-identical with CPython's Mersenne Twister.
pub fn seeded_rng(seed: u64) -> StdRng {
    StdRng::seed_from_u64(seed)
}

/// Hero equity (0..1) vs a weighted single-opponent range or random hands.
/// Exact on the river against a provided single-opponent range.
pub fn estimate_equity<R: Rng + ?Sized>(
    hero: Combo,
    board: &[Card],
    opponent_combos: Option<&[(Combo, f64)]>,
    num_opponents: usize,
    samples: usize,
    rng: &mut R,
) -> f64 {
    let mut dead = [false; 52];
    dead[hero.0 as usize] = true;
    dead[hero.1 as usize] = true;
    for &b in board {
        dead[b as usize] = true;
    }
    let needed = 5usize.saturating_sub(board.len());
    let mut buf: Vec<Card> = Vec::with_capacity(7);

    if needed == 0 && num_opponents == 1 {
        if let Some(opp) = opponent_combos.filter(|o| !o.is_empty()) {
            buf.clear();
            buf.extend_from_slice(&[hero.0, hero.1]);
            buf.extend_from_slice(board);
            let hs = evaluate_hand(&buf);
            let (mut tw, mut wins) = (0.0, 0.0);
            for &((o1, o2), w) in opp {
                if w <= 0.0 || dead[o1 as usize] || dead[o2 as usize] {
                    continue;
                }
                buf.clear();
                buf.extend_from_slice(&[o1, o2]);
                buf.extend_from_slice(board);
                let os = evaluate_hand(&buf);
                tw += w;
                if hs > os {
                    wins += w;
                } else if hs == os {
                    wins += 0.5 * w;
                }
            }
            return if tw > 0.0 { wins / tw } else { 0.5 };
        }
    }

    let deck: Vec<Card> = (0..52u8).filter(|&c| !dead[c as usize]).collect();
    let mut valid_opp: Vec<Combo> = Vec::new();
    let mut cum: Vec<f64> = Vec::new();
    let mut total_w = 0.0;
    if num_opponents == 1 {
        if let Some(opp) = opponent_combos {
            for &(c, w) in opp {
                if w > 0.0 && !dead[c.0 as usize] && !dead[c.1 as usize] {
                    valid_opp.push(c);
                    total_w += w;
                    cum.push(total_w);
                }
            }
        }
    }

    let mut eq_sum = 0.0;
    let mut trials = 0usize;
    let mut rem: Vec<Card> = Vec::with_capacity(52);
    for _ in 0..samples {
        if !valid_opp.is_empty() {
            let pick = rng.gen::<f64>() * total_w;
            let idx = cum.partition_point(|&c| c < pick).min(cum.len() - 1);
            let (o1, o2) = valid_opp[idx];
            rem.clear();
            rem.extend(deck.iter().copied().filter(|&c| c != o1 && c != o2));
            let (runout, _) = rem.partial_shuffle(rng, needed);
            let mut full: [Card; 5] = [0; 5];
            full[..board.len()].copy_from_slice(board);
            full[board.len()..].copy_from_slice(runout);
            buf.clear();
            buf.extend_from_slice(&[hero.0, hero.1]);
            buf.extend_from_slice(&full);
            let hs = evaluate_hand(&buf);
            buf.clear();
            buf.extend_from_slice(&[o1, o2]);
            buf.extend_from_slice(&full);
            let os = evaluate_hand(&buf);
            if hs > os {
                eq_sum += 1.0;
            } else if hs == os {
                eq_sum += 0.5;
            }
            trials += 1;
        } else {
            let draw_n = needed + 2 * num_opponents;
            if draw_n > deck.len() {
                break;
            }
            rem.clear();
            rem.extend_from_slice(&deck);
            let (drawn, _) = rem.partial_shuffle(rng, draw_n);
            let mut full: [Card; 5] = [0; 5];
            full[..board.len()].copy_from_slice(board);
            full[board.len()..].copy_from_slice(&drawn[..needed]);
            buf.clear();
            buf.extend_from_slice(&[hero.0, hero.1]);
            buf.extend_from_slice(&full);
            let hs = evaluate_hand(&buf);
            let mut ties = 0;
            let mut lost = false;
            let mut idx = needed;
            for _ in 0..num_opponents {
                buf.clear();
                buf.extend_from_slice(&[drawn[idx], drawn[idx + 1]]);
                buf.extend_from_slice(&full);
                let os = evaluate_hand(&buf);
                idx += 2;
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
            trials += 1;
        }
    }
    if trials > 0 {
        eq_sum / trials as f64
    } else {
        0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &[&str]) -> u32 {
        evaluate_hand(&cards_from_strs(s).unwrap())
    }

    #[test]
    fn roundtrip_and_index() {
        for c in 0..52u8 {
            assert_eq!(card_from_str(&card_to_str(c).unwrap()).unwrap(), c);
        }
        for (i, &(a, b)) in ALL_COMBOS.iter().enumerate() {
            assert_eq!(combo_index(a, b), i);
            assert_eq!(combo_index(b, a), i);
        }
        assert_eq!(ALL_COMBOS.len(), 1326);
    }

    #[test]
    fn categories() {
        assert_eq!(hand_category_name(ev(&["As", "Ks", "Qs", "Js", "Ts"])), "Straight Flush");
        assert_eq!(hand_category_name(ev(&["Ah", "2c", "3d", "4s", "5h"])), "Straight");
        assert_eq!(hand_category_name(ev(&["Ah", "Ac", "Ad", "Kd", "Kh", "2c", "3c"])), "Full House");
        assert_eq!(hand_category_name(ev(&["2h", "7h", "9h", "Jh", "Kh", "Ac", "Ad"])), "Flush");
        assert!(ev(&["Ah", "2c", "3d", "4s", "5h"]) < ev(&["2h", "3c", "4d", "5s", "6h"]));
        assert_eq!(canonical_hand_name(card_from_str("Ks").unwrap(), card_from_str("As").unwrap()), "AKs");
        assert_eq!(combos_for_canonical("AKo").unwrap().len(), 12);
        assert_eq!(combos_for_canonical("QQ").unwrap().len(), 6);
    }

    #[test]
    fn equity_sane() {
        let mut rng = seeded_rng(42);
        let aa = (card_from_str("As").unwrap(), card_from_str("Ah").unwrap());
        let e = estimate_equity(aa, &[], None, 1, 4000, &mut rng);
        assert!((0.80..0.90).contains(&e), "{e}");
    }
}
