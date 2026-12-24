//! Exact canonicalization of flops under the 24 suit permutations.
use poketext_core::cards::{canonical_combo, card_to_str, Card, Combo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalFlop {
    pub canonical_cards: [Card; 3],
    pub suit_perm: [u8; 4],
    pub inv_suit_perm: [u8; 4],
    pub texture: String,
    pub paired: String,
}
impl CanonicalFlop {
    pub fn key(&self) -> String {
        self.canonical_cards
            .iter()
            .map(|c| card_to_str(*c).unwrap_or_default())
            .collect()
    }
    pub fn map_card(&self, c: Card) -> Card {
        (c & !3) | self.suit_perm[(c & 3) as usize]
    }
    pub fn unmap_card(&self, c: Card) -> Card {
        (c & !3) | self.inv_suit_perm[(c & 3) as usize]
    }
    pub fn map_combo(&self, c: Combo) -> Combo {
        canonical_combo(self.map_card(c.0), self.map_card(c.1))
    }
    pub fn unmap_combo(&self, c: Combo) -> Combo {
        canonical_combo(self.unmap_card(c.0), self.unmap_card(c.1))
    }
}
fn perms(prefix: &mut Vec<u8>, used: &mut [bool; 4], out: &mut Vec<[u8; 4]>) {
    if prefix.len() == 4 {
        out.push([prefix[0], prefix[1], prefix[2], prefix[3]]);
        return;
    }
    for s in 0..4 {
        if !used[s] {
            used[s] = true;
            prefix.push(s as u8);
            perms(prefix, used, out);
            prefix.pop();
            used[s] = false;
        }
    }
}
pub fn canonicalize_flop(board: &[Card]) -> anyhow::Result<CanonicalFlop> {
    if board.len() != 3 {
        anyhow::bail!("canonicalize_flop expects 3 cards, got {}", board.len());
    }
    if board.iter().any(|c| *c >= 52)
        || board[0] == board[1]
        || board[0] == board[2]
        || board[1] == board[2]
    {
        anyhow::bail!("Duplicate cards in flop: {board:?}");
    }
    let mut ps = Vec::with_capacity(24);
    perms(&mut Vec::new(), &mut [false; 4], &mut ps);
    let mut best = [0u8; 3];
    let mut best_perm = [0, 1, 2, 3];
    let mut first = true;
    for p in ps {
        let mut mapped = board
            .iter()
            .map(|c| (c & !3) | p[(c & 3) as usize])
            .collect::<Vec<_>>();
        mapped.sort_unstable_by(|a, b| b.cmp(a));
        let cur = [mapped[0], mapped[1], mapped[2]];
        if first || cur < best {
            best = cur;
            best_perm = p;
            first = false;
        }
    }
    let mut inv = [0u8; 4];
    for (orig, canon) in best_perm.iter().enumerate() {
        inv[*canon as usize] = orig as u8;
    }
    let suits = board
        .iter()
        .map(|c| c & 3)
        .collect::<std::collections::HashSet<_>>()
        .len();
    let ranks = board
        .iter()
        .map(|c| c >> 2)
        .collect::<std::collections::HashSet<_>>()
        .len();
    Ok(CanonicalFlop {
        canonical_cards: best,
        suit_perm: best_perm,
        inv_suit_perm: inv,
        texture: match suits {
            1 => "monotone",
            2 => "two_tone",
            _ => "rainbow",
        }
        .into(),
        paired: match ranks {
            1 => "trips",
            2 => "paired",
            _ => "unpaired",
        }
        .into(),
    })
}

/// Exact canonicalization of a 4-card turn board under the 24 suit permutations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalTurn {
    pub canonical_cards: [Card; 4],
    pub suit_perm: [u8; 4],
    pub inv_suit_perm: [u8; 4],
}

impl CanonicalTurn {
    pub fn key(&self) -> String {
        self.canonical_cards
            .iter()
            .map(|c| card_to_str(*c).unwrap_or_default())
            .collect()
    }
    pub fn map_card(&self, c: Card) -> Card {
        (c & !3) | self.suit_perm[(c & 3) as usize]
    }
    pub fn unmap_card(&self, c: Card) -> Card {
        (c & !3) | self.inv_suit_perm[(c & 3) as usize]
    }
    pub fn map_combo(&self, c: Combo) -> Combo {
        canonical_combo(self.map_card(c.0), self.map_card(c.1))
    }
    pub fn unmap_combo(&self, c: Combo) -> Combo {
        canonical_combo(self.unmap_card(c.0), self.unmap_card(c.1))
    }
}

pub fn canonicalize_turn(board: &[Card]) -> anyhow::Result<CanonicalTurn> {
    if board.len() != 4 {
        anyhow::bail!("canonicalize_turn expects 4 cards, got {}", board.len());
    }
    if board.iter().any(|c| *c >= 52) {
        anyhow::bail!("Out-of-range card in turn board: {board:?}");
    }
    for i in 0..4 {
        for j in (i + 1)..4 {
            if board[i] == board[j] {
                anyhow::bail!("Duplicate cards in turn board: {board:?}");
            }
        }
    }
    let mut ps = Vec::with_capacity(24);
    perms(&mut Vec::new(), &mut [false; 4], &mut ps);
    let mut best = [0u8; 4];
    let mut best_perm = [0, 1, 2, 3];
    let mut first = true;
    for p in ps {
        let mut mapped = [
            (board[0] & !3) | p[(board[0] & 3) as usize],
            (board[1] & !3) | p[(board[1] & 3) as usize],
            (board[2] & !3) | p[(board[2] & 3) as usize],
            (board[3] & !3) | p[(board[3] & 3) as usize],
        ];
        mapped.sort_unstable_by(|a, b| b.cmp(a));
        if first || mapped < best {
            best = mapped;
            best_perm = p;
            first = false;
        }
    }
    let mut inv = [0u8; 4];
    for (orig, canon) in best_perm.iter().enumerate() {
        inv[*canon as usize] = orig as u8;
    }
    Ok(CanonicalTurn {
        canonical_cards: best,
        suit_perm: best_perm,
        inv_suit_perm: inv,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::cards::card_from_str;
    #[test]
    fn flop_iso() {
        let a = [
            card_from_str("As").unwrap(),
            card_from_str("Ks").unwrap(),
            card_from_str("2d").unwrap(),
        ];
        let b = [
            card_from_str("Ah").unwrap(),
            card_from_str("Kh").unwrap(),
            card_from_str("2c").unwrap(),
        ];
        let x = canonicalize_flop(&a).unwrap();
        let y = canonicalize_flop(&b).unwrap();
        assert_eq!(x.key(), y.key());
        assert_eq!(x.texture, "two_tone");
        let c = canonical_combo(card_from_str("Qs").unwrap(), card_from_str("Js").unwrap());
        assert_eq!(x.unmap_combo(x.map_combo(c)), c);
    }
    #[test]
    fn turn_iso() {
        let a = ["As", "Ks", "2d", "7c"].map(|s| card_from_str(s).unwrap());
        let b = ["7d", "Ah", "2c", "Kh"].map(|s| card_from_str(s).unwrap());
        let x = canonicalize_turn(&a).unwrap();
        let y = canonicalize_turn(&b).unwrap();
        assert_eq!(x.key(), y.key());
        assert_eq!(x.canonical_cards, y.canonical_cards);
        let c = canonical_combo(card_from_str("Qs").unwrap(), card_from_str("Jd").unwrap());
        assert_eq!(x.unmap_combo(x.map_combo(c)), c);
        // Reject duplicates and wrong lengths.
        assert!(canonicalize_turn(&a[..3]).is_err());
        assert!(canonicalize_turn(&[a[0], a[1], a[2], a[0]]).is_err());
    }
    #[test]
    fn all_1755_classes() {
        let mut keys = std::collections::HashSet::new();
        for a in 0..52 {
            for b in a + 1..52 {
                for c in b + 1..52 {
                    keys.insert(canonicalize_flop(&[a, b, c]).unwrap().key());
                }
            }
        }
        assert_eq!(keys.len(), 1755);
    }
}
