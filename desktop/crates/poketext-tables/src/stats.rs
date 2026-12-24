//! Port of `poketext/evaluation/stats.py`: bb/100 estimates with 95% CIs, all-in EV,
//! duplicate paired-difference and AIVAT estimators, and sample-size projections.

use serde_json::{json, Map, Value};

use crate::util::jr;

const Z95: f64 = 1.959963984540054;

/// One completed benchmark hand from the hero's perspective.
#[derive(Debug, Clone, PartialEq)]
pub struct HandOutcome {
    pub hand_id: String,
    pub deal_id: i64,
    /// 0: hero is BTN/IP, 1: hero is BB/OOP.
    pub seat_assignment: i64,
    pub hero_net_bb: f64,
    pub all_in_ev_bb: f64,
    /// Zero-mean chance-luck control variate (subtracted from raw).
    pub aivat_control_bb: f64,
    pub final_street: String,
    pub went_to_showdown: bool,
    pub tiers_used: Vec<String>,
    pub hero_latencies_ms: Vec<f64>,
}

impl HandOutcome {
    #[inline]
    pub fn aivat_net_bb(&self) -> f64 {
        self.hero_net_bb - self.aivat_control_bb
    }

    pub fn to_value(&self) -> Value {
        json!({
            "hand_id": self.hand_id,
            "deal_id": self.deal_id,
            "seat_assignment": self.seat_assignment,
            "hero_net_bb": jr(self.hero_net_bb, 4),
            "all_in_ev_bb": jr(self.all_in_ev_bb, 4),
            "aivat_control_bb": jr(self.aivat_control_bb, 4),
            "aivat_net_bb": jr(self.aivat_net_bb(), 4),
            "final_street": self.final_street,
            "went_to_showdown": self.went_to_showdown,
            "tiers_used": self.tiers_used,
            "hero_latencies_ms": self.hero_latencies_ms.iter().map(|x| jr(*x, 3)).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetricEstimate {
    pub bb_per_100: f64,
    /// Standard deviation normalized per 100 hands (std_per_hand * 10).
    pub std_bb_per_100: f64,
    pub se_bb_per_100: f64,
    pub ci95_low: f64,
    pub ci95_high: f64,
}

impl MetricEstimate {
    pub const ZERO: MetricEstimate =
        MetricEstimate { bb_per_100: 0.0, std_bb_per_100: 0.0, se_bb_per_100: 0.0, ci95_low: 0.0, ci95_high: 0.0 };

    pub fn to_value(&self) -> Value {
        json!({
            "bb_per_100": jr(self.bb_per_100, 3),
            "std_bb_per_100": jr(self.std_bb_per_100, 3),
            "se_bb_per_100": jr(self.se_bb_per_100, 3),
            "ci95_low": jr(self.ci95_low, 3),
            "ci95_high": jr(self.ci95_high, 3),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchSummary {
    pub hero_name: String,
    pub villain_name: String,
    pub hands: usize,
    pub duplicate_pairs: usize,
    pub raw: MetricEstimate,
    pub all_in_ev: MetricEstimate,
    pub duplicate_paired: Option<MetricEstimate>,
    pub aivat: MetricEstimate,
    pub aivat_duplicate_paired: Option<MetricEstimate>,
    pub variance_reduction_aivat_vs_raw: f64,
    pub variance_reduction_dup_vs_raw: Option<f64>,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    /// Insertion-ordered (first use) tier counts.
    pub tier_usage: Vec<(String, i64)>,
    /// Insertion-ordered AIVAT bb/100 by final street.
    pub ev_by_final_street: Vec<(String, f64)>,
}

impl MatchSummary {
    pub fn to_value(&self) -> Value {
        let mut tiers = Map::new();
        for (k, v) in &self.tier_usage {
            tiers.insert(k.clone(), json!(v));
        }
        let mut by_street = Map::new();
        for (k, v) in &self.ev_by_final_street {
            by_street.insert(k.clone(), jr(*v, 3));
        }
        json!({
            "hero_name": self.hero_name,
            "villain_name": self.villain_name,
            "hands": self.hands,
            "duplicate_pairs": self.duplicate_pairs,
            "raw": self.raw.to_value(),
            "all_in_ev": self.all_in_ev.to_value(),
            "duplicate_paired": self.duplicate_paired.map(|m| m.to_value()),
            "aivat": self.aivat.to_value(),
            "aivat_duplicate_paired": self.aivat_duplicate_paired.map(|m| m.to_value()),
            "variance_reduction_aivat_vs_raw": jr(self.variance_reduction_aivat_vs_raw, 3),
            "variance_reduction_dup_vs_raw": self.variance_reduction_dup_vs_raw.map(|x| jr(x, 3)),
            "latency_p50_ms": jr(self.latency_p50_ms, 3),
            "latency_p95_ms": jr(self.latency_p95_ms, 3),
            "tier_usage": tiers,
            "ev_by_final_street": by_street,
        })
    }
}

#[inline]
fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

/// `np.std(v, ddof=1)`.
#[inline]
fn std_ddof1(v: &[f64]) -> f64 {
    let n = v.len();
    if n < 2 {
        return 0.0;
    }
    let m = mean(v);
    (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (n as f64 - 1.0)).sqrt()
}

pub fn estimate_from_per_hand(values_bb: &[f64]) -> MetricEstimate {
    let n = values_bb.len();
    if n == 0 {
        return MetricEstimate::ZERO;
    }
    let mean_h = mean(values_bb);
    let std_h = if n > 1 { std_ddof1(values_bb) } else { 0.0 };
    let bb100 = 100.0 * mean_h;
    let std_bb100 = 10.0 * std_h;
    let se_bb100 = 100.0 * (std_h / (n as f64).sqrt());
    MetricEstimate {
        bb_per_100: bb100,
        std_bb_per_100: std_bb100,
        se_bb_per_100: se_bb100,
        ci95_low: bb100 - Z95 * se_bb100,
        ci95_high: bb100 + Z95 * se_bb100,
    }
}

/// Estimate bb/100 from duplicate pairs where each entry is the average of 2 mirrored hands.
pub fn estimate_from_paired_deals(pair_avg_bb: &[f64]) -> MetricEstimate {
    let m = pair_avg_bb.len();
    if m == 0 {
        return MetricEstimate::ZERO;
    }
    let mean_h = mean(pair_avg_bb);
    let std_pair_avg = if m > 1 { std_ddof1(pair_avg_bb) } else { 0.0 };
    // Var(100 hands) = 50 * Var(2 * pair_avg) = 200 * Var(pair_avg).
    let std_bb100 = 200f64.sqrt() * std_pair_avg;
    let se_bb100 = 100.0 * (std_pair_avg / (m as f64).sqrt());
    let bb100 = 100.0 * mean_h;
    MetricEstimate {
        bb_per_100: bb100,
        std_bb_per_100: std_bb100,
        se_bb_per_100: se_bb100,
        ci95_low: bb100 - Z95 * se_bb100,
        ci95_high: bb100 + Z95 * se_bb100,
    }
}

/// Hands needed so the 95% CI excludes zero: n = 100 * (z * sigma_100 / mu_100)^2.
pub fn hands_required_for_significance(edge_bb_per_100: f64, std_bb_per_100: f64, z_alpha: Option<f64>) -> i64 {
    let z = z_alpha.unwrap_or(Z95);
    if edge_bb_per_100 <= 0.0 || std_bb_per_100 <= 0.0 {
        return 0;
    }
    (100.0 * (z * std_bb_per_100 / edge_bb_per_100).powi(2)).ceil() as i64
}

struct DealSlot<'a> {
    first: Option<&'a HandOutcome>,
    second: Option<&'a HandOutcome>,
    count: u8,
}

pub fn summarize_match(outcomes: &[HandOutcome], hero_name: &str, villain_name: &str) -> MatchSummary {
    let n = outcomes.len();
    let mut raw_arr = Vec::with_capacity(n);
    let mut aiev_arr = Vec::with_capacity(n);
    let mut aivat_arr = Vec::with_capacity(n);
    let mut by_deal: indexmap::IndexMap<i64, DealSlot<'_>> = indexmap::IndexMap::with_capacity(n / 2 + 1);
    let mut all_lat: Vec<f64> = Vec::with_capacity(n * 2);
    let mut tier_counts: Vec<(String, i64)> = Vec::new();
    let mut by_street: Vec<(String, f64, usize)> = Vec::with_capacity(4);

    for o in outcomes {
        let aivat = o.aivat_net_bb();
        raw_arr.push(o.hero_net_bb);
        aiev_arr.push(o.all_in_ev_bb);
        aivat_arr.push(aivat);

        by_deal
            .entry(o.deal_id)
            .and_modify(|slot| {
                slot.count = slot.count.saturating_add(1);
                if slot.count == 2 {
                    slot.second = Some(o);
                }
            })
            .or_insert(DealSlot { first: Some(o), second: None, count: 1 });

        all_lat.extend_from_slice(&o.hero_latencies_ms);
        for t in &o.tiers_used {
            match tier_counts.iter_mut().find(|(k, _)| k == t) {
                Some((_, c)) => *c += 1,
                None => tier_counts.push((t.clone(), 1)),
            }
        }
        match by_street.iter_mut().find(|(k, _, _)| *k == o.final_street) {
            Some((_, sum, cnt)) => {
                *sum += aivat;
                *cnt += 1;
            }
            None => by_street.push((o.final_street.clone(), aivat, 1)),
        }
    }

    let raw_est = estimate_from_per_hand(&raw_arr);
    let aiev_est = estimate_from_per_hand(&aiev_arr);
    let aivat_est = estimate_from_per_hand(&aivat_arr);

    let mut paired_raw = Vec::with_capacity(by_deal.len());
    let mut paired_aivat = Vec::with_capacity(by_deal.len());
    for slot in by_deal.values() {
        if slot.count == 2 {
            if let (Some(p0), Some(p1)) = (slot.first, slot.second) {
                let (a, b) = (p0.seat_assignment, p1.seat_assignment);
                if (a == 0 && b == 1) || (a == 1 && b == 0) {
                    paired_raw.push(0.5 * (p0.hero_net_bb + p1.hero_net_bb));
                    paired_aivat.push(0.5 * (p0.aivat_net_bb() + p1.aivat_net_bb()));
                }
            }
        }
    }
    let dup_est = (!paired_raw.is_empty()).then(|| estimate_from_paired_deals(&paired_raw));
    let aivat_dup_est = (!paired_aivat.is_empty()).then(|| estimate_from_paired_deals(&paired_aivat));

    let vr_aivat = if aivat_est.std_bb_per_100 > 1e-9 {
        raw_est.std_bb_per_100.powi(2) / aivat_est.std_bb_per_100.powi(2)
    } else {
        1.0
    };
    let vr_dup = match dup_est {
        Some(d) if d.std_bb_per_100 > 1e-9 => Some(raw_est.std_bb_per_100.powi(2) / d.std_bb_per_100.powi(2)),
        _ => None,
    };

    all_lat.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n_lat = all_lat.len();
    let p50 = if n_lat > 0 { all_lat[n_lat / 2] } else { 0.0 };
    let p95 = if n_lat > 0 { all_lat[(n_lat - 1).min((0.95 * n_lat as f64) as usize)] } else { 0.0 };

    let ev_by_street = by_street
        .into_iter()
        .filter(|(_, _, cnt)| *cnt > 0)
        .map(|(k, sum, cnt)| (k, 100.0 * (sum / cnt as f64)))
        .collect();

    MatchSummary {
        hero_name: hero_name.to_string(),
        villain_name: villain_name.to_string(),
        hands: outcomes.len(),
        duplicate_pairs: paired_raw.len(),
        raw: raw_est,
        all_in_ev: aiev_est,
        duplicate_paired: dup_est,
        aivat: aivat_est,
        aivat_duplicate_paired: aivat_dup_est,
        variance_reduction_aivat_vs_raw: vr_aivat,
        variance_reduction_dup_vs_raw: vr_dup,
        latency_p50_ms: p50,
        latency_p95_ms: p95,
        tier_usage: tier_counts,
        ev_by_final_street: ev_by_street,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(deal: i64, seat: i64, net: f64, ctrl: f64) -> HandOutcome {
        HandOutcome {
            hand_id: format!("d{deal}_{seat}"),
            deal_id: deal,
            seat_assignment: seat,
            hero_net_bb: net,
            all_in_ev_bb: net,
            aivat_control_bb: ctrl,
            final_street: "river".into(),
            went_to_showdown: true,
            tiers_used: vec!["t".into()],
            hero_latencies_ms: vec![1.0, 2.0],
        }
    }

    #[test]
    fn estimates_and_pairs() {
        let outs = vec![outcome(0, 0, 2.0, 1.0), outcome(0, 1, -1.0, -1.0), outcome(1, 0, 0.0, 0.0), outcome(1, 1, 1.0, 0.5)];
        let s = summarize_match(&outs, "H", "V");
        assert_eq!(s.hands, 4);
        assert_eq!(s.duplicate_pairs, 2);
        assert!((s.raw.bb_per_100 - 50.0).abs() < 1e-9);
        assert_eq!(s.tier_usage, vec![("t".to_string(), 4)]);
        let v = s.to_value();
        assert!(v["duplicate_paired"].is_object());
        assert_eq!(v["tier_usage"]["t"], 4);
        assert_eq!(hands_required_for_significance(5.0, 100.0, None), 153659);
        assert_eq!(estimate_from_per_hand(&[]), MetricEstimate::ZERO);
    }
}
