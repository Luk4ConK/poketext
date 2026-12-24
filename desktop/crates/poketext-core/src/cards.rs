//! Card encoding, exact 5/6/7-card evaluation and equity estimation.
//! Port of `poketext/engine/cards.py` (bit-compatible hand scores).
//!
//! Card id 0..51: rank = id >> 2 (0='2' .. 12='A'), suit = id & 3 (0=c,1=d,2=h,3=s).
//! Score: (category << 20) | (r0 << 16) | (r1 << 12) | (r2 << 8) | (r3 << 4) | r4.
//!
//! Every table is a compile-time constant. A set of distinct cards is evaluated from one additive
//! `u64` key (see [`card_key`]), so callers that score many hands on one board add the board up
//! once: `evaluate_key(board + card_key(a) + card_key(b))`.

use once_cell::sync::Lazy;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use crate::error::{PoketextError, Result};

pub type Card = u8;
pub type Combo = (Card, Card);

pub const RANKS: &[u8; 13] = b"23456789TJQKA";
pub const SUITS: &[u8; 4] = b"cdhs";

/// `TOP[rank mask]`: the five highest ranks as `r0 << 16 | r1 << 12 | .. | r4` (missing ranks are
/// zero), and in the bits from [`STRAIGHT`] on, one plus the high card of the best straight.
static TOP: [u32; 8192] = build_top();
const STRAIGHT: u32 = 24;
const FIVE_RANKS: u32 = 0xf_ffff;

const fn build_top() -> [u32; 8192] {
    let mut out = [0u32; 8192];
    let mut mask = 0u32;
    while mask < 8192 {
        let mut packed = 0;
        let mut left = mask;
        let mut shift = 20;
        while left != 0 && shift != 0 {
            let r = 31 - left.leading_zeros();
            shift -= 4;
            packed |= r << shift;
            left ^= 1 << r;
        }
        // Bit `i` of `run`: ranks `i - 1 ..= i + 3` are all present (the ace also counts as rank -1).
        let wheel = (mask << 1) | (mask >> 12);
        let run = wheel & (wheel >> 1) & (wheel >> 2) & (wheel >> 3) & (wheel >> 4);
        if run != 0 {
            let high = 31 - run.leading_zeros() + 3;
            packed |= (high + 1) << STRAIGHT;
        }
        out[mask as usize] = packed;
        mask += 1;
    }
    out
}

/// One 16-bit lane per suit: rank bits 0..=12 and a card counter in bits 13..=15.
static KEYS: [u64; 52] = {
    let mut k = [0; 52];
    let mut c = 0;
    while c < 52 {
        k[c] = ((1 << (c >> 2)) + (1 << 13)) << (16 * (c & 3));
        c += 1;
    }
    k
};
const RANK_BITS: u64 = 0x1fff_1fff_1fff_1fff;

/// Sum of the four suit counters of a key.
#[inline(always)]
fn cards_in(key: u64) -> u64 {
    ((key >> 13) & 0x0007_0007_0007_0007).wrapping_mul(0x0001_0001_0001_0001) >> 48
}

/// Additive evaluation key of one card; the key of a set of *distinct* cards is the sum.
#[inline(always)]
pub fn card_key(card: Card) -> u64 {
    KEYS[card as usize]
}

/// All 1,326 two-card combos (c1 < c2) in `itertools.combinations(range(52), 2)` order.
pub static ALL_COMBOS: Lazy<Vec<Combo>> =
    Lazy::new(|| (0..52).flat_map(|a| (a + 1..52).map(move |b| (a, b))).collect());

static CARD_BYTES: [[u8; 2]; 52] = {
    let mut t = [[0; 2]; 52];
    let mut c = 0;
    while c < 52 {
        t[c] = [RANKS[c >> 2], SUITS[c & 3]];
        c += 1;
    }
    t
};
static CARD_LABELS: [&str; 52] = {
    let mut t = [""; 52];
    let mut c = 0;
    while c < 52 {
        t[c] = ascii(&CARD_BYTES[c]);
        c += 1;
    }
    t
};
static HAND_BYTES: [[u8; 3]; 169] = {
    let mut t = [[0; 3]; 169];
    let mut i = 0;
    while i < 169 {
        let (r, c) = (i / 13, i % 13);
        t[i] = if r > c {
            [RANKS[r], RANKS[c], b's']
        } else {
            [RANKS[c], RANKS[r], b'o']
        };
        i += 1;
    }
    t
};
/// The 169 canonical preflop labels by [`canonical_hand_index`].
pub static HAND_LABELS: [&str; 169] = {
    let mut t = [""; 169];
    let mut i = 0;
    while i < 169 {
        let len = if i / 13 == i % 13 { 2 } else { 3 };
        t[i] = ascii(HAND_BYTES[i].split_at(len).0);
        i += 1;
    }
    t
};
const fn ascii(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(_) => panic!("labels are ASCII"),
    }
}

/// Index of a canonical (c1 < c2) combo inside [`ALL_COMBOS`].
#[inline]
pub fn combo_index(c1: Card, c2: Card) -> usize {
    let (a, b) = canonical_combo(c1, c2);
    let a = a as usize;
    let b = b as usize;
    // sum_{i<a} (51 - i) + (b - a - 1)
    a * (103 - a) / 2 + (b - a - 1)
}

/// `RANK_OF[byte]` / `SUIT_OF[byte]`, `u8::MAX` for anything else. Both cases are accepted.
static RANK_OF: [u8; 256] = index_of(RANKS);
static SUIT_OF: [u8; 256] = index_of(SUITS);
const fn index_of(symbols: &[u8]) -> [u8; 256] {
    let mut t = [u8::MAX; 256];
    let mut i = 0;
    while i < symbols.len() {
        t[symbols[i].to_ascii_lowercase() as usize] = i as u8;
        t[symbols[i].to_ascii_uppercase() as usize] = i as u8;
        i += 1;
    }
    t
}
fn lookup(table: &[u8; 256], ch: char) -> Option<u8> {
    let i = *table.get(ch as usize)?;
    (i != u8::MAX).then_some(i)
}

pub fn rank_to_int(ch: char) -> Option<u8> {
    lookup(&RANK_OF, ch)
}

pub fn suit_to_int(ch: char) -> Option<u8> {
    lookup(&SUIT_OF, ch)
}

#[inline]
pub fn card_from_str(card_str: &str) -> Result<Card> {
    // Only the slow path trims, which is Unicode aware.
    parse_card(card_str.as_bytes())
        .or_else(|| parse_card(card_str.trim().as_bytes()))
        .ok_or_else(|| PoketextError::InvalidInput(format!("Invalid card string: {card_str:?}")))
}
#[inline]
fn parse_card(bytes: &[u8]) -> Option<Card> {
    let &[r, s] = bytes else { return None };
    let (r, s) = (RANK_OF[usize::from(r)], SUIT_OF[usize::from(s)]);
    (r != u8::MAX && s != u8::MAX).then(|| r * 4 + s)
}

/// `'As'`, `'Td'`, ... without allocating; `None` for ids above 51.
#[inline]
pub fn card_label(card: Card) -> Option<&'static str> {
    CARD_LABELS.get(usize::from(card)).copied()
}

pub fn card_to_str(card: Card) -> Result<String> {
    card_label(card)
        .map(str::to_owned)
        .ok_or_else(|| PoketextError::InvalidInput(format!("Card id out of range: {card}")))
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

/// Index `0..169` of the canonical preflop hand: `13 * high + low` for suited hands,
/// `13 * low + high` for offsuit hands, `14 * rank` for pairs.
#[inline]
pub fn canonical_hand_index(c1: Card, c2: Card) -> usize {
    let (r1, r2) = (usize::from(c1 >> 2), usize::from(c2 >> 2));
    let (hi, lo) = (r1.max(r2), r1.min(r2));
    if (c1 ^ c2) & 3 == 0 {
        13 * hi + lo
    } else {
        13 * lo + hi
    }
}

/// [`canonical_hand_name`] without allocating.
#[inline]
pub fn canonical_hand_label(c1: Card, c2: Card) -> &'static str {
    HAND_LABELS[canonical_hand_index(c1, c2)]
}

/// One of the 169 canonical preflop labels ('AKs', 'QQ', 'T9o').
pub fn canonical_hand_name(c1: Card, c2: Card) -> String {
    canonical_hand_label(c1, c2).to_owned()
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
    let (mut sum, mut union) = (0u64, 0u64);
    for &c in cards {
        let k = card_key(c);
        sum = sum.wrapping_add(k);
        union |= k;
    }
    // Repeated cards (malformed input) make rank bits carry, at worst into the card counters.
    if (sum ^ union) & RANK_BITS != 0 || cards_in(sum) != cards.len() as u64 {
        return evaluate_with_repeats(cards);
    }
    evaluate_key(sum)
}

/// [`evaluate_hand`] for the sum of the [`card_key`]s of up to seven distinct cards.
#[inline(always)]
pub fn evaluate_key(key: u64) -> u32 {
    // A suit counter of 5, 6 or 7 has bit 2 and one of bits 0 and 1 set.
    let flush = (key >> 15) & ((key >> 14) | (key >> 13)) & 0x0001_0001_0001_0001;
    if flush != 0 {
        // Seven cards with a flush cannot hold quads or a full house.
        return flush_score((key >> flush.trailing_zeros()) as u32 & 0x1fff);
    }
    let lane = |s: u32| (key >> (16 * s)) as u32 & 0x1fff;
    let (c, d, h, s) = (lane(0), lane(1), lane(2), lane(3));
    let (c_or_d, h_or_s) = (c | d, h | s);
    RankCounts([
        c_or_d | h_or_s,
        (c & d) | (h & s) | (c_or_d & h_or_s),
        (c & d & h_or_s) | (h & s & c_or_d),
        c & d & h & s,
    ])
    .score()
}

/// Score of the best flush or straight flush in at least five suited cards with these rank bits.
#[inline]
pub fn flush_score(ranks: u32) -> u32 {
    let suited = TOP[(ranks & 0x1fff) as usize];
    match suited >> STRAIGHT {
        0 => (5 << 20) | suited,
        high => (8 << 20) | ((high - 1) << 16),
    }
}

/// Rank multiplicities of up to seven cards: bit `r` of entry `k` means "more than `k` cards of
/// rank `r`". Scores hands whose suits do not matter because no flush is possible.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RankCounts([u32; 4]);
impl RankCounts {
    #[inline(always)]
    #[must_use]
    pub fn with(self, card: Card) -> Self {
        let bit = 1 << (card >> 2);
        let [a, b, c, d] = self.0;
        Self([a | bit, b | (a & bit), c | (b & bit), d | (c & bit)])
    }
    /// [`evaluate_hand`] ignoring flushes.
    #[inline(always)]
    pub fn score(self) -> u32 {
        let [ranks, paired, trips, _] = self.0;
        if (TOP[(ranks & 0x1fff) as usize] >> STRAIGHT) | trips != 0 {
            return self.score_made();
        }
        // High card, one pair or two pair, without branching on which (they are hard to predict):
        // the best two pairs come first, the remaining ranks are kickers.
        let without_lowest = paired & paired.wrapping_sub(1);
        let third = without_lowest & without_lowest.wrapping_sub(1);
        let pairs = if third != 0 { without_lowest } else { paired };
        let n = usize::from(paired != 0) + usize::from(without_lowest != 0);
        const KICKERS: [u32; 4] = [FIVE_RANKS, 0xfff0, 0x0f00, 0];
        let kickers = (TOP[((ranks ^ pairs) & 0x1fff) as usize] >> (4 * n)) & KICKERS[n];
        ((n as u32) << 20) | TOP[(pairs & 0x1fff) as usize] | kickers
    }
    /// Three of a kind, straight, full house or four of a kind.
    #[inline(never)]
    fn score_made(self) -> u32 {
        let [ranks, paired, trips, quads] = self.0;
        let top = |mask: u32| TOP[(mask & 0x1fff) as usize];
        let highest = |mask: u32| (top(mask) >> 16) & 0xf;
        if quads != 0 {
            return (7 << 20) | (highest(quads) << 16) | (highest(ranks ^ quads) << 12);
        }
        let set = highest(trips);
        let full_of = paired & !(1 << set);
        if trips != 0 && full_of != 0 {
            return (6 << 20) | (set << 16) | (highest(full_of) << 12);
        }
        match top(ranks) >> STRAIGHT {
            0 => (3 << 20) | (set << 16) | ((top(ranks ^ (1 << set)) >> 4) & 0xff00),
            high => (4 << 20) | ((high - 1) << 16),
        }
    }
}

/// Rank-counting evaluation that also accepts repeated cards.
#[cold]
fn evaluate_with_repeats(cards: &[Card]) -> u32 {
    let straight_high = |mask: u32| (TOP[mask as usize] >> STRAIGHT) as i32 - 1;
    let top5 = |mask: u32| TOP[mask as usize] & FIVE_RANKS;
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
        let sf = straight_high(flush_mask);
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
        return (5 << 20) | top5(flush_mask);
    }
    let sh = straight_high(rank_mask);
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
    top5(rank_mask)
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

/// The board cards of one equity trial.
struct Runout {
    cards: [Card; 5],
    key: u64,
}
impl Runout {
    fn new(board: &[Card], drawn: &[Card]) -> Self {
        let mut cards = [0; 5];
        cards[..board.len()].copy_from_slice(board);
        cards[board.len()..].copy_from_slice(drawn);
        let key = cards.iter().map(|&c| card_key(c)).sum();
        Self { cards, key }
    }
    /// Score of `hole` (whose key is `hole_key`); `distinct` promises that no card is repeated.
    #[inline(always)]
    fn score(&self, hole: Combo, hole_key: u64, distinct: bool) -> u32 {
        if distinct {
            return evaluate_key(self.key + hole_key);
        }
        let [a, b, c, d, e] = self.cards;
        evaluate_hand(&[hole.0, hole.1, a, b, c, d, e])
    }
}
fn combo_key(c: Combo) -> u64 {
    card_key(c.0) + card_key(c.1)
}

/// Live cards in ascending order, dealt from the end like `SliceRandom::partial_shuffle`.
#[derive(Clone, Copy)]
struct Deck {
    cards: [Card; 52],
    len: usize,
}
impl Deck {
    /// Drop the card at position `i`.
    fn remove(&mut self, i: usize) {
        self.cards.copy_within(i + 1..self.len, i);
        self.len -= 1;
    }
    /// `n` random cards, consuming `rng` exactly as `cards.partial_shuffle(rng, n).0` does.
    fn draw<R: Rng + ?Sized>(&mut self, n: usize, rng: &mut R) -> &[Card] {
        let end = self.len - n.min(self.len);
        for i in (end..self.len).rev() {
            let j = rng.gen_range(0..(i + 1) as u32) as usize;
            self.cards.swap(i, j);
        }
        &self.cards[end..self.len]
    }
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
    let known = board.iter().fold(1u64 << hero.0, |m, &c| m | (1 << c)) | (1 << hero.1);
    let distinct = known.count_ones() as usize == 2 + board.len();
    let live = |c: Combo| known & ((1 << c.0) | (1 << c.1)) == 0 && c.0 != c.1;
    let needed = 5usize.saturating_sub(board.len());
    let hero_key = combo_key(hero);
    let opponents = opponent_combos.filter(|_| num_opponents == 1).unwrap_or(&[]);

    if needed == 0 && !opponents.is_empty() {
        let runout = Runout::new(board, &[]);
        let hs = runout.score(hero, hero_key, distinct);
        let (mut tw, mut wins) = (0.0, 0.0);
        for &(o, w) in opponents {
            if w > 0.0 && live(o) {
                let os = runout.score(o, combo_key(o), distinct);
                tw += w;
                wins += w * share(hs, os);
            }
        }
        return if tw > 0.0 { wins / tw } else { 0.5 };
    }

    let mut deck = Deck {
        cards: [0; 52],
        len: 0,
    };
    let mut position = [0u8; 52];
    for c in (0..52u8).filter(|&c| known & (1 << c) == 0) {
        position[usize::from(c)] = deck.len as u8;
        deck.cards[deck.len] = c;
        deck.len += 1;
    }
    let mut total_w = 0.0;
    let mut cum = Vec::with_capacity(opponents.len());
    let mut valid = Vec::with_capacity(opponents.len());
    for &(o, w) in opponents {
        if w > 0.0 && live(o) {
            total_w += w;
            cum.push(total_w);
            valid.push(o);
        }
    }

    let mut eq_sum = 0.0;
    let mut trials = 0usize;
    for _ in 0..samples {
        let mut deck = deck;
        if !valid.is_empty() {
            let pick = rng.gen::<f64>() * total_w;
            let o = valid[cum.partition_point(|&c| c < pick).min(cum.len() - 1)];
            let (p, q) = (position[usize::from(o.0)], position[usize::from(o.1)]);
            deck.remove(usize::from(p.max(q)));
            deck.remove(usize::from(p.min(q)));
            let runout = Runout::new(board, deck.draw(needed, rng));
            let hs = runout.score(hero, hero_key, distinct);
            eq_sum += share(hs, runout.score(o, combo_key(o), distinct));
        } else {
            let draw_n = needed + 2 * num_opponents;
            if draw_n > deck.len {
                break;
            }
            let (common, holes) = deck.draw(draw_n, rng).split_at(needed);
            let runout = Runout::new(board, common);
            let hs = runout.score(hero, hero_key, distinct);
            let mut ties = 0;
            let mut lost = false;
            for h in holes.as_chunks::<2>().0 {
                let os = runout.score((h[0], h[1]), combo_key((h[0], h[1])), distinct);
                if os > hs {
                    lost = true;
                    break;
                }
                ties += u32::from(os == hs);
            }
            if !lost {
                eq_sum += 1.0 / (f64::from(ties) + 1.0);
            }
        }
        trials += 1;
    }
    if trials > 0 {
        eq_sum / trials as f64
    } else {
        0.5
    }
}

/// Share of the pot won with score `mine` against `theirs`.
#[inline(always)]
fn share(mine: u32, theirs: u32) -> f64 {
    0.5 * f64::from(u8::from(mine > theirs) + u8::from(mine >= theirs))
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

    /// The rank-counting evaluator is the direct port of the Python reference.
    fn assert_same(cards: &[Card]) {
        assert_eq!(evaluate_hand(cards), evaluate_with_repeats(cards), "{cards:?}");
    }

    #[test]
    fn tables_match_their_definition() {
        for mask in 0..8192u32 {
            let windows = (0..=8).map(|lo| (0b1_1111 << lo, lo + 5));
            let straight = windows
                .chain([(0b1_0000_0000_1111, 4)])
                .filter(|(w, _)| mask & w == *w)
                .map(|(_, high_plus_one)| high_plus_one)
                .max()
                .unwrap_or(0);
            let mut packed = 0;
            let ranks = (0..13).rev().filter(|r| mask & (1 << r) != 0);
            for (k, r) in ranks.take(5).enumerate() {
                packed |= r << (16 - 4 * k);
            }
            assert_eq!(TOP[mask as usize], packed | straight << STRAIGHT);
        }
    }

    #[test]
    fn evaluator_matches_reference_on_every_five_card_hand() {
        let mut categories = [0u32; 9];
        for a in 0..52u8 {
            for b in a + 1..52 {
                for c in b + 1..52 {
                    for d in c + 1..52 {
                        for e in d + 1..52 {
                            let hand = [a, b, c, d, e];
                            assert_same(&hand);
                            categories[(evaluate_hand(&hand) >> 20) as usize] += 1;
                        }
                    }
                }
            }
        }
        // Textbook frequencies: an independent check of both implementations.
        let expected = [1302540, 1098240, 123552, 54912, 10200, 5108, 3744, 624, 40];
        assert_eq!(categories, expected);
    }

    #[test]
    fn evaluator_matches_reference_on_random_six_and_seven_card_hands() {
        let mut rng = seeded_rng(20_261_224);
        let mut deck: Vec<Card> = (0..52).collect();
        for i in 0..4_000_000 {
            let n = 6 + i % 2;
            // Every other pair of hands is suit- or rank-heavy so that rare categories are common.
            let pool = if i % 4 < 2 { 52 } else { 16 };
            if pool == 16 {
                deck.sort_unstable_by_key(|&c| if i % 8 < 4 { (c & 3, c) } else { (c >> 2, c) });
                deck.rotate_left(rng.gen_range(0..52));
            }
            for k in 0..n {
                let j = rng.gen_range(k..pool);
                deck.swap(k, j);
            }
            assert_same(&deck[..n]);
            let key = deck[..n].iter().map(|&c| card_key(c)).sum();
            assert_eq!(evaluate_key(key), evaluate_hand(&deck[..n]));
            if evaluate_key(key) >> 20 != 5 && evaluate_key(key) >> 20 != 8 {
                let counts = deck[..n].iter().fold(RankCounts::default(), |r, &c| r.with(c));
                assert_eq!(counts.score(), evaluate_key(key));
            }
        }
    }

    #[test]
    fn repeated_cards_keep_their_rank_counting_score() {
        let mut rng = seeded_rng(5);
        for i in 0..500_000 {
            let pool = [3, 8, 52][i % 3];
            let base = rng.gen_range(0..=52 - pool);
            let hand: Vec<Card> = (0..5 + i % 3).map(|_| base + rng.gen_range(0..pool)).collect();
            if (0..13).all(|r| hand.iter().filter(|&&c| c >> 2 == r).count() < 5) {
                assert_same(&hand);
            }
        }
        let aces = [51, 51, 51, 0, 5];
        assert_eq!(evaluate_hand(&aces) >> 20, 3);
    }

    #[test]
    fn labels_and_parsing() {
        let mut seen = [0; 169];
        for &(a, b) in ALL_COMBOS.iter() {
            let i = canonical_hand_index(a, b);
            assert_eq!(i, canonical_hand_index(b, a));
            assert_eq!(canonical_hand_name(a, b), HAND_LABELS[i]);
            assert!(combos_for_canonical(HAND_LABELS[i]).unwrap().contains(&(a, b)));
            seen[i] += 1;
        }
        for (label, n) in HAND_LABELS.iter().zip(seen) {
            assert_eq!(combos_for_canonical(label).unwrap().len(), n);
        }
        assert_eq!(card_from_str(" aS\t").unwrap(), 51);
        assert_eq!(card_from_str("\u{2003}2C").unwrap(), 0);
        for bad in ["", "A", "Asd", "sA", "1s", "é", "Aé", "A s", "ＡS", "ſs", "Aſ"] {
            let e = card_from_str(bad).unwrap_err().to_string();
            assert!(e.contains(&format!("Invalid card string: {bad:?}")), "{e}");
        }
        assert!(card_to_str(52).is_err());
        assert_eq!((rank_to_int('t'), suit_to_int('S')), (Some(8), Some(3)));
        assert_eq!((rank_to_int('1'), suit_to_int('€')), (None, None));
    }

    #[test]
    fn deck_draws_like_partial_shuffle() {
        use rand::seq::SliceRandom;
        for n in 0..=20 {
            let mut deck = Deck {
                cards: std::array::from_fn(|i| i as Card),
                len: 52,
            };
            deck.remove(40);
            deck.remove(7);
            let mut plain: Vec<Card> = (0..52).filter(|c| ![7, 40].contains(c)).collect();
            let (mut r1, mut r2) = (seeded_rng(n), seeded_rng(n));
            let expected = plain.partial_shuffle(&mut r1, n as usize).0;
            assert_eq!(deck.draw(n as usize, &mut r2), expected);
            assert_eq!(r1.gen::<u64>(), r2.gen::<u64>());
        }
    }
}
