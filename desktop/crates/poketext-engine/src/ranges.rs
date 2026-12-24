//! Weighted 1,326-combo ranges, range notation, and off-tree bet translation.
use std::collections::{BTreeMap, HashSet};

use poketext_core::cards::{
    canonical_combo, canonical_hand_index, combos_for_canonical, Card, Combo, HAND_LABELS, RANKS,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandRange {
    pub weights: BTreeMap<Combo, f64>,
}

impl HandRange {
    pub fn new(weights: impl IntoIterator<Item = (Combo, f64)>) -> Self {
        Self {
            weights: weights
                .into_iter()
                .map(|(c, w)| (canonical_combo(c.0, c.1), w))
                .collect(),
        }
    }
    pub fn uniform(dead_cards: impl IntoIterator<Item = Card>) -> Self {
        let dead: HashSet<_> = dead_cards.into_iter().collect();
        Self::new(
            poketext_core::cards::ALL_COMBOS
                .iter()
                .copied()
                .filter(|(a, b)| !dead.contains(a) && !dead.contains(b))
                .map(|c| (c, 1.0)),
        )
    }
    pub fn from_notation(
        expr: &str,
        dead_cards: impl IntoIterator<Item = Card>,
    ) -> anyhow::Result<Self> {
        let dead: HashSet<_> = dead_cards.into_iter().collect();
        let mut weights = BTreeMap::new();
        for token in expr.split(',') {
            for (combo, weight) in expand_token(token)? {
                if !dead.contains(&combo.0) && !dead.contains(&combo.1) {
                    weights
                        .entry(combo)
                        .and_modify(|w: &mut f64| *w = w.max(weight))
                        .or_insert(weight);
                }
            }
        }
        Ok(Self { weights })
    }
    pub fn from_canonical_probs(
        probs: &[(String, f64)],
        dead_cards: impl IntoIterator<Item = Card>,
    ) -> anyhow::Result<Self> {
        let dead: HashSet<_> = dead_cards.into_iter().collect();
        let mut out = BTreeMap::new();
        for (name, weight) in probs {
            if *weight <= 0.0 {
                continue;
            }
            for c in combos_for_canonical(name)? {
                if !dead.contains(&c.0) && !dead.contains(&c.1) {
                    out.insert(c, *weight);
                }
            }
        }
        Ok(Self { weights: out })
    }
    pub fn remove_dead(&self, dead_cards: impl IntoIterator<Item = Card>) -> Self {
        let dead: HashSet<_> = dead_cards.into_iter().collect();
        Self {
            weights: self
                .weights
                .iter()
                .filter(|(c, w)| **w > 0.0 && !dead.contains(&c.0) && !dead.contains(&c.1))
                .map(|(c, w)| (*c, *w))
                .collect(),
        }
    }
    pub fn total_combos(&self) -> f64 {
        self.weights.values().sum()
    }
    pub fn normalized_items(&self) -> Vec<(Combo, f64)> {
        let sum = self.total_combos();
        if sum <= 0.0 {
            Vec::new()
        } else {
            self.weights
                .iter()
                .filter(|(_, w)| **w > 0.0)
                .map(|(c, w)| (*c, *w / sum))
                .collect()
        }
    }
    pub fn bayesian_update(&self, likelihoods: &BTreeMap<Combo, f64>) -> Self {
        let updated: BTreeMap<_, _> = self
            .weights
            .iter()
            .filter_map(|(c, w)| {
                let nw = w * likelihoods.get(c).copied().unwrap_or(0.0);
                (nw > 1e-12).then_some((*c, nw))
            })
            .collect();
        if updated.is_empty() {
            self.clone()
        } else {
            Self { weights: updated }
        }
    }
    pub fn weight_of(&self, c1: Card, c2: Card) -> f64 {
        self.weights
            .get(&canonical_combo(c1, c2))
            .copied()
            .unwrap_or(0.0)
    }
    pub fn summary_canonical(&self) -> BTreeMap<String, f64> {
        let (mean, combos) = self.canonical_means();
        (0..169)
            .filter(|&i| combos[i] > 0)
            .map(|i| (HAND_LABELS[i].to_owned(), mean[i]))
            .collect()
    }
    /// Mean weight and number of listed combos per canonical hand, by [`canonical_hand_index`].
    pub(crate) fn canonical_means(&self) -> ([f64; 169], [u32; 169]) {
        let mut mean = [0.0; 169];
        let mut combos = [0u32; 169];
        for (c, w) in &self.weights {
            let i = canonical_hand_index(c.0, c.1);
            mean[i] += w;
            combos[i] += 1;
        }
        for (m, &n) in mean.iter_mut().zip(&combos) {
            if n > 0 {
                *m /= f64::from(n);
            }
        }
        (mean, combos)
    }
}

fn rank(c: char) -> anyhow::Result<u8> {
    RANKS
        .iter()
        .position(|x| *x as char == c.to_ascii_uppercase())
        .map(|x| x as u8)
        .ok_or_else(|| anyhow::anyhow!("bad rank"))
}
fn canonical(name: &str) -> anyhow::Result<Vec<Combo>> {
    Ok(combos_for_canonical(name)?)
}
fn expand_token(token: &str) -> anyhow::Result<Vec<(Combo, f64)>> {
    let mut t = token.trim();
    if t.is_empty() {
        return Ok(Vec::new());
    }
    let mut weight = 1.0;
    if let Some((name, w)) = t.split_once(':') {
        t = name;
        weight = w.trim().parse::<f64>()?.clamp(0.0, 1.0);
    }
    if weight == 0.0 {
        return Ok(Vec::new());
    }
    let mut names = Vec::<String>::new();
    if let Some(base) = t.strip_suffix('+') {
        let x: Vec<char> = base.chars().collect();
        if x.len() == 2 && x[0] == x[1] {
            let lo = rank(x[0])?;
            for r in lo..13 {
                names.push(format!(
                    "{}{}",
                    RANKS[r as usize] as char, RANKS[r as usize] as char
                ));
            }
        } else if x.len() == 2 || x.len() == 3 {
            let hi = rank(x[0])?;
            let lo = rank(x[1])?;
            let suffix = if x.len() == 3 {
                x[2].to_ascii_lowercase().to_string()
            } else {
                String::new()
            };
            for r in lo..hi {
                names.push(format!(
                    "{}{}{}",
                    RANKS[hi as usize] as char, RANKS[r as usize] as char, suffix
                ));
            }
        } else {
            anyhow::bail!("Unsupported plus-range token: {token:?}");
        }
    } else if let Some((l, r)) = t.split_once('-') {
        let lc: Vec<char> = l.chars().collect();
        let rc: Vec<char> = r.chars().collect();
        if lc.len() == 2 && rc.len() == 2 && lc[0] == lc[1] && rc[0] == rc[1] {
            let a = rank(lc[0])?;
            let b = rank(rc[0])?;
            for i in a.min(b)..=a.max(b) {
                names.push(format!(
                    "{}{}",
                    RANKS[i as usize] as char, RANKS[i as usize] as char
                ));
            }
        } else if lc.len() == rc.len() && (lc.len() == 2 || lc.len() == 3) {
            let sl = if lc.len() == 3 {
                lc[2].to_ascii_lowercase()
            } else {
                '\0'
            };
            let sr = if rc.len() == 3 {
                rc[2].to_ascii_lowercase()
            } else {
                '\0'
            };
            if sl != sr {
                anyhow::bail!("Mismatched suitedness in dash range: {token:?}");
            }
            let a = rank(lc[0])?;
            let b = rank(lc[1])?;
            let c = rank(rc[0])?;
            let d = rank(rc[1])?;
            let suffix = if sl == '\0' {
                String::new()
            } else {
                sl.to_string()
            };
            if a == c {
                for lo in b.min(d)..=b.max(d) {
                    names.push(format!(
                        "{}{}{}",
                        RANKS[a as usize] as char, RANKS[lo as usize] as char, suffix
                    ));
                }
            } else if a as i16 - b as i16 == c as i16 - d as i16 {
                let gap = a as i16 - b as i16;
                for hi in a.min(c)..=a.max(c) {
                    let lo = hi as i16 - gap;
                    if (0..13).contains(&lo) {
                        names.push(format!(
                            "{}{}{}",
                            RANKS[hi as usize] as char, RANKS[lo as usize] as char, suffix
                        ));
                    }
                }
            } else {
                anyhow::bail!("Unsupported dash-range token: {token:?}");
            }
        } else {
            anyhow::bail!("Unsupported dash-range token: {token:?}");
        }
    } else {
        names.push(t.to_string());
    }
    let mut out = Vec::new();
    for name in names {
        for c in canonical(&name)? {
            out.push((c, weight));
        }
    }
    Ok(out)
}

pub fn pseudo_harmonic_prob_lower(x: f64, a: f64, b: f64) -> anyhow::Result<f64> {
    if b <= a {
        anyhow::bail!("Upper bound b ({b}) must be > lower bound a ({a})");
    }
    Ok(if x <= a {
        1.0
    } else if x >= b {
        0.0
    } else {
        (b - x) * (1.0 + a) / ((b - a) * (1.0 + x))
    })
}
pub fn translate_off_tree_bet(
    x: f64,
    abstract_fractions: &[f64],
) -> anyhow::Result<Vec<(f64, f64)>> {
    if abstract_fractions.is_empty() {
        anyhow::bail!("abstract_fractions must be non-empty");
    }
    let mut sizes = abstract_fractions.to_vec();
    sizes.sort_by(f64::total_cmp);
    sizes.dedup_by(|a, b| *a == *b);
    if x <= sizes[0] {
        return Ok(vec![(sizes[0], 1.0)]);
    }
    if x >= *sizes.last().unwrap() {
        return Ok(vec![(*sizes.last().unwrap(), 1.0)]);
    }
    for pair in sizes.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if x <= b {
            if x == a {
                return Ok(vec![(a, 1.0)]);
            }
            if x == b {
                return Ok(vec![(b, 1.0)]);
            }
            let p = pseudo_harmonic_prob_lower(x, a, b)?;
            return Ok(vec![(a, p), (b, 1.0 - p)]);
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        let r = HandRange::from_notation("QQ+,AKs,A5s:0.5,87s-T9s", []).unwrap();
        assert!(r.weights.values().any(|w| *w == 0.5));
        assert_eq!(HandRange::uniform([]).weights.len(), 1326);
        assert_eq!(HandRange::from_notation("AA", []).unwrap().weights.len(), 6);
        let dead = [0u8];
        assert_eq!(HandRange::uniform(dead).weights.len(), 1275);
        let p = pseudo_harmonic_prob_lower(0.75, 0.5, 1.0).unwrap();
        assert!((p - 3.0 / 7.0).abs() < 1e-12);
        let mapped = translate_off_tree_bet(0.75, &[0.5, 1.0]).unwrap();
        assert_eq!(mapped.len(), 2);
    }
}
