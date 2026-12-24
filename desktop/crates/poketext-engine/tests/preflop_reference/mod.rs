//! The string-keyed preflop logic that `PreflopEngine` used before its tables were compiled to
//! 169-entry arrays, kept unchanged as the reference for `tests/preflop_parity.rs`.
use poketext_core::cards::{canonical_hand_name, card_from_str};
use poketext_core::schema::{ActionType, GameState, Street};
use poketext_engine::preflop::{
    effective_preflop_rake, PreflopDecision, RangeTables, PREMIUM_HANDS,
};
use poketext_engine::ranges::HandRange;
use std::collections::BTreeMap;

pub struct ReferenceEngine {
    pub tables: RangeTables,
    cache: BTreeMap<String, BTreeMap<String, BTreeMap<String, f64>>>,
}

/// Calling frequency when the hero faces an all-in (raising is not legal). Re-raising hands want
/// the money in, so their full-weight (value) raise mass becomes a call, and premiums always
/// call; mixed-weight raises are the bluff part of the table and fold, since there is no fold
/// equity left. Before this, AA folded 97-100% to any preflop shove.
fn facing_all_in_call(h: &str, table_raise: f64, raise_mass: f64, call: f64, cancall: bool) -> f64 {
    if !cancall {
        return 0.0;
    }
    if premium(h) {
        return 1.0;
    }
    let value = if table_raise >= 1.0 { raise_mass } else { 0.0 };
    (call + value).clamp(0.0, 1.0)
}
fn speculative(h: &str) -> bool {
    [
        "22", "33", "44", "55", "54s", "65s", "76s", "87s", "98s", "T9s", "A2s", "A3s", "A4s",
        "A5s",
    ]
    .contains(&h)
}
fn premium(h: &str) -> bool {
    PREMIUM_HANDS.contains(&h)
}
/// The opening table one step tighter than `key` (earlier position = more players behind).
fn tighter_open_key(key: &str) -> Option<&'static str> {
    match key {
        "UTG+1_open" => Some("UTG_open"),
        "MP_open" => Some("UTG+1_open"),
        "LJ_open" => Some("MP_open"),
        "HJ_open" => Some("LJ_open"),
        "CO_open" => Some("HJ_open"),
        "BTN_open" | "SB_open" => Some("CO_open"),
        _ => None,
    }
}
impl ReferenceEngine {
    pub fn new(tables: RangeTables) -> Self {
        Self {
            tables,
            cache: BTreeMap::new(),
        }
    }
    /// Canonical-hand weight of `h` in table `key` (parsed once, then served from the cache
    /// without allocating: this runs several times per preflop decision).
    fn weight(&mut self, gt: &str, key: &str, h: &str) -> f64 {
        if let Some(w) = self.cache.get(gt).and_then(|t| t.get(key)) {
            return w.get(h).copied().unwrap_or(0.0);
        }
        let g = if self.tables.contains_key(gt) {
            gt
        } else {
            "nlhe_hu"
        };
        let expr = self
            .tables
            .get(g)
            .and_then(|x| x.get(key))
            .cloned()
            .unwrap_or_default();
        let summary = HandRange::from_notation(&expr, [])
            .map(|r| r.summary_canonical())
            .unwrap_or_default();
        let w = summary.get(h).copied().unwrap_or(0.0);
        self.cache
            .entry(gt.to_string())
            .or_default()
            .insert(key.to_string(), summary);
        w
    }
    /// True when `h` belongs to the value core of an opening range: full weight in the 3-bet
    /// table, or opened at full weight from the next-tighter position. The bunching, rake and
    /// RNR tightening terms only trim the marginal bottom of a range, never these hands
    /// (otherwise e.g. AA would fold 7.5% on a 6-max button after three folds).
    fn open_core(&mut self, gt: &str, key: &str, h: &str) -> bool {
        if premium(h) || self.weight(gt, "BB_3bet", h) >= 1.0 {
            return true;
        }
        tighter_open_key(key).is_some_and(|prev| {
            self.tables.get(gt).is_some_and(|t| t.contains_key(prev))
                && self.weight(gt, prev, h) >= 1.0
        })
    }
    pub fn evaluate(
        &mut self,
        s: &GameState,
        rnr_p: f64,
        villain_bias: Option<&BTreeMap<String, f64>>,
    ) -> anyhow::Result<PreflopDecision> {
        let c1 = card_from_str(&s.hole_cards[0])?;
        let c2 = card_from_str(&s.hole_cards[1])?;
        let h = canonical_hand_name(c1, c2);
        let gt = if s.seats.len() == 2 {
            "nlhe_hu"
        } else {
            "nlhe_6max"
        };
        let pos = s.position_name(s.hero_seat);
        let raises = s
            .actions
            .iter()
            .filter(|a| a.street == Street::Preflop && a.action.is_aggressive())
            .count();
        let folds = s
            .actions
            .iter()
            .filter(|a| a.street == Street::Preflop && a.action == ActionType::Fold)
            .count();
        let call = s.to_call();
        let bb = s.big_blind;
        let eff = s.effective_stack_bb();
        let rake_cap_bb = if s.rake_cap.is_finite() && s.rake_cap > 0.0 && bb > 0.0 {
            s.rake_cap / bb
        } else {
            0.0
        };
        let r_eff = effective_preflop_rake(s.rake_pct, rake_cap_bb);
        let rake = (r_eff * 3.0).clamp(0.0, 0.25);
        let bunch = if gt == "nlhe_6max" {
            0.025 * folds as f64
        } else {
            0.0
        };
        let bucket = if eff < 55.0 {
            "short_40bb"
        } else if eff > 150.0 {
            "deep_200bb"
        } else {
            "std_100bb"
        };
        let spec = if eff < 55.0 {
            if speculative(&h) {
                -0.15
            } else {
                0.03
            }
        } else if eff > 150.0 && speculative(&h) {
            0.12
        } else {
            0.0
        };
        let vf = villain_bias
            .and_then(|b| b.get("fold"))
            .copied()
            .unwrap_or(0.45);
        let ro = if rnr_p > 0.0 {
            rnr_p * ((vf - 0.45) * 0.6).clamp(-0.15, 0.20)
        } else {
            0.0
        };
        let r3 = if rnr_p > 0.0 {
            rnr_p * ((vf - 0.50) * 0.5).clamp(-0.12, 0.18)
        } else {
            0.0
        };
        let adj = serde_json::json!({"stack_bucket":bucket,"rake_call_penalty":(rake*10000.0).round()/10000.0,"bunching_tighten":(bunch*10000.0).round()/10000.0,"rnr_p":(rnr_p*10000.0).round()/10000.0});
        let has = |a| s.legal_actions.iter().any(|x| x.action == a);
        let cancheck = has(ActionType::Check);
        let cancall = has(ActionType::Call);
        let canraise = s.legal_actions.iter().any(|x| {
            matches!(
                x.action,
                ActionType::Bet | ActionType::Raise | ActionType::AllIn
            )
        });
        let (raw, ev, label, target) = if raises == 0 {
            if call == 0.0 && cancheck {
                let mut p = self.weight(gt, "BB_3bet", &h);
                if p > 0.0 {
                    p = (p + spec + ro).clamp(0.0, 1.0)
                }
                if !canraise {
                    p = 0.0
                }
                let target = if eff >= 80.0 { 3.5 } else { 3.0 };
                (
                    vec![("raise", p), ("check", 1.0 - p)],
                    vec![("raise", (p - 0.35) * 1.2 * bb), ("check", 0.1 * bb)],
                    format!("{pos}_vs_limp",),
                    target,
                )
            } else {
                let key = format!("{pos}_open");
                let k = if self.tables.get(gt).is_some_and(|t| t.contains_key(&key)) {
                    key.as_str()
                } else {
                    "BTN_open"
                };
                let base = self.weight(gt, k, &h);
                let mut p = base;
                if base > 0.0 || (ro > 0.05 && h.ends_with('s')) {
                    p = (base + spec - bunch - 0.4 * rake + ro).clamp(0.0, 1.0)
                }
                let k = k.to_string();
                if self.open_core(gt, &k, &h) {
                    p = p.max(base)
                }
                // Only a call (a short all-in, or a limp) is possible: an opening hand plays it.
                let open_as_call = !canraise && cancall && p > 0.0;
                let open_mass = p;
                if !canraise {
                    p = 0.0
                }
                let target = if gt == "nlhe_hu" {
                    2.5
                } else if pos == "SB" {
                    3.0
                } else {
                    2.5
                };
                let (r, e) = if gt == "nlhe_hu"
                    && pos == "BTN"
                    && base == 0.0
                    && p == 0.0
                    && cancall
                    && r_eff < 0.03
                {
                    let lim = if h.ends_with('s') { 0.15 } else { 0.0 };
                    (
                        vec![
                            ("raise", p),
                            ("call", lim),
                            ("fold", (1.0 - p - lim).max(0.0)),
                        ],
                        vec![("raise", (p - 0.4) * 1.5 * bb), ("fold", 0.0)],
                    )
                } else if open_as_call {
                    (
                        vec![("call", open_mass), ("fold", 1.0 - open_mass)],
                        vec![("call", (open_mass - 0.4) * 1.5 * bb), ("fold", 0.0)],
                    )
                } else {
                    (
                        vec![("raise", p), ("fold", 1.0 - p)],
                        vec![("raise", (p - 0.4) * 1.5 * bb), ("fold", 0.0)],
                    )
                };
                (r, e, format!("{pos}_rfi"), target)
            }
        } else if raises == 1 {
            let b3 = self.weight(gt, "BB_3bet", &h);
            let bc = if cancall {
                self.weight(gt, "BB_call_open", &h)
            } else {
                0.0
            };
            // The stack-depth delta only reshapes hands that are already in the calling range:
            // adding it to every hand made 72o call an open 3% of the time below 55bb.
            let pcall = if bc > 0.0 {
                (bc * (1.0 - rake) + spec).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let p3_free = (b3 + if b3 > 0.0 { 0.3 * rake } else { 0.0 } + r3).clamp(0.0, 1.0);
            let (p3, pcall) = if canraise {
                // A negative RNR nudge (villain rarely folds) turns 3-bets into flats, never folds.
                let flat = if cancall { (b3 - p3_free).max(0.0) } else { 0.0 };
                (p3_free, (pcall + flat).min(1.0))
            } else {
                (0.0, facing_all_in_call(&h, b3, p3_free, pcall, cancall))
            };
            let pc = if p3 + pcall > 1.0 {
                (1.0 - p3).max(0.0)
            } else {
                pcall
            };
            let pf = (1.0 - p3 - pc).max(0.0);
            (
                vec![("raise", p3), ("call", pc), ("fold", pf)],
                vec![
                    ("raise", (p3 - 0.3) * 2.5 * bb),
                    ("call", (pc - 0.35) * 1.2 * bb),
                    ("fold", 0.0),
                ],
                format!("{pos}_vs_open"),
                (3.2 * s.current_bet() / bb).max(if eff >= 80.0 { 8.5 } else { 7.0 }),
            )
        } else if raises == 2 {
            let k4 = if gt == "nlhe_hu" {
                "BTN_4bet"
            } else {
                "default_4bet"
            };
            let kc = if gt == "nlhe_hu" {
                "BTN_call_3bet"
            } else {
                "default_call_3bet"
            };
            let w4 = self.weight(gt, k4, &h);
            let pc = if cancall {
                self.weight(gt, kc, &h) * (1.0 - 0.6 * rake)
            } else {
                0.0
            };
            let (p4, pc) = if canraise {
                (w4, pc)
            } else {
                (0.0, facing_all_in_call(&h, w4, w4, pc, cancall))
            };
            let pc = if p4 + pc > 1.0 {
                (1.0 - p4).max(0.0)
            } else {
                pc
            };
            let pf = (1.0 - p4 - pc).max(0.0);
            (
                vec![("raise", p4), ("call", pc), ("fold", pf)],
                vec![
                    ("raise", (p4 - 0.25) * 4.0 * bb),
                    ("call", (pc - 0.3) * 2.0 * bb),
                    ("fold", 0.0),
                ],
                format!("{pos}_vs_3bet"),
                (2.4 * s.current_bet() / bb).max(22.0),
            )
        } else {
            let (table_gt, r5_key, c4_key) = if gt != "nlhe_hu"
                && self
                    .tables
                    .get(gt)
                    .is_some_and(|t| t.contains_key("default_5bet") && t.contains_key("default_call_4bet"))
            {
                (gt, "default_5bet", "default_call_4bet")
            } else {
                ("nlhe_hu", "BB_5bet", "BB_call_4bet")
            };
            let w5 = self.weight(table_gt, r5_key, &h);
            let pc = if cancall {
                self.weight(table_gt, c4_key, &h)
            } else {
                0.0
            };
            let (p5, pc) = if canraise {
                (w5, pc)
            } else {
                (0.0, facing_all_in_call(&h, w5, w5, pc, cancall))
            };
            let pc = if p5 + pc > 1.0 {
                (1.0 - p5).max(0.0)
            } else {
                pc
            };
            let pf = (1.0 - p5 - pc).max(0.0);
            (
                vec![("raise", p5), ("call", pc), ("fold", pf)],
                vec![
                    ("raise", (p5 - 0.2) * 8.0 * bb),
                    ("call", (pc - 0.25) * 4.0 * bb),
                    ("fold", 0.0),
                ],
                format!("{pos}_vs_4bet_plus"),
                eff + s.hero().committed_street / bb,
            )
        };
        let mut raw = raw;
        if raises >= 1 && cancall && premium(&h) {
            // Premiums never fold to a raise: the rake call penalty and the table mixes trim
            // calls of marginal hands, but e.g. JJ folding 15% to a 3-bet with 10% rake is a leak.
            let fold: f64 = raw.iter().filter(|(k, _)| *k == "fold").map(|(_, v)| v.max(0.0)).sum();
            if fold > 0.0 {
                for (k, v) in raw.iter_mut() {
                    if *k == "fold" {
                        *v = 0.0
                    } else if *k == "call" {
                        *v += fold
                    }
                }
            }
        }
        let mut strat = BTreeMap::new();
        for (k, v) in raw {
            if v > 1e-9 {
                strat.insert(k.into(), v.max(0.0));
            }
        }
        let sum: f64 = strat.values().sum();
        if sum <= 0.0 {
            strat.insert(if cancheck { "check" } else { "fold" }.into(), 1.0);
        } else {
            for v in strat.values_mut() {
                *v /= sum
            }
        }
        let action_evs = ev
            .into_iter()
            .map(|(k, v)| (k.into(), (v * 10000.0).round() / 10000.0))
            .collect();
        Ok(PreflopDecision {
            strategy: strat,
            action_evs,
            spot_label: label,
            bet_target_bb: target,
            adjustments: adj,
        })
    }
}
