//! Rake, stack, and position aware preflop lookup engine.
use crate::{native::BoardScorer, ranges::HandRange};
use once_cell::sync::Lazy;
use poketext_core::cards::{canonical_combo, canonical_hand_index, card_from_str, Combo, ALL_COMBOS};
use poketext_core::schema::{ActionType, GameState, Street};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const LIMP_RANGE_EXPR: &str =
    "22+,A2s+,K2s+,Q2s+,J4s+,T5s+,95s+,85s+,75s+,64s+,54s,A2o+,K5o+,Q7o+,J8o+,T8o+";

static DEFAULT_PARSED_RANGES: Lazy<HashMap<String, HandRange>> = Lazy::new(|| {
    let mut map = HashMap::new();
    let tables = default_range_tables();
    let mut insert_expr = |expr: &str| {
        if !map.contains_key(expr) {
            if let Ok(r) = HandRange::from_notation(expr, []) {
                map.insert(expr.to_string(), r);
            }
        }
    };
    insert_expr(LIMP_RANGE_EXPR);
    for group in tables.values() {
        for expr in group.values() {
            insert_expr(expr);
        }
    }
    // Also pre-cache the combined 4-bet defense strings used in estimate_postflop_hu_ranges.
    if let Some(hu) = tables.get("nlhe_hu") {
        if let (Some(c4), Some(r5)) = (hu.get("BB_call_4bet"), hu.get("BB_5bet")) {
            insert_expr(&format!("{c4},{r5}"));
        }
    }
    if let Some(six) = tables.get("nlhe_6max") {
        if let (Some(c4), Some(r5)) = (six.get("default_call_4bet"), six.get("default_5bet")) {
            insert_expr(&format!("{c4},{r5}"));
        }
    }
    map
});

fn range_from_notation_cached(
    expr: &str,
    dead: &std::collections::HashSet<u8>,
) -> anyhow::Result<HandRange> {
    if let Some(cached) = DEFAULT_PARSED_RANGES.get(expr) {
        let dead = dead.iter().fold(0u64, |m, &c| m | (1 << c));
        return Ok(HandRange {
            weights: cached
                .weights
                .iter()
                .filter(|(c, w)| **w > 0.0 && dead & ((1 << c.0) | (1 << c.1)) == 0)
                .map(|(c, w)| (*c, *w))
                .collect(),
        });
    }
    HandRange::from_notation(expr, dead.iter().copied())
}

pub type RangeTables = BTreeMap<String, BTreeMap<String, String>>;
#[derive(Debug, Clone)]
pub struct PreflopDecision {
    pub strategy: BTreeMap<String, f64>,
    pub action_evs: BTreeMap<String, f64>,
    pub spot_label: String,
    pub bet_target_bb: f64,
    pub adjustments: serde_json::Value,
}
/// Observed opponent preflop profile used to smoothly condition Villain's starting postflop
/// range when RNR is active and sample size is sufficient (`hands_played >= 30`).
#[derive(Debug, Clone, Copy)]
pub struct OpponentRangeProfile {
    pub hands_played: i64,
    pub vpip: f64,
    pub pfr: Option<f64>,
    pub three_bet: Option<f64>,
    pub rnr_p: f64,
}
/// At most three `(action, value)` pairs in alphabetical order (the order of the map in
/// [`PreflopDecision`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActionValues {
    items: [(&'static str, f64); 3],
    len: usize,
}
impl ActionValues {
    fn new<const N: usize>(items: [(&'static str, f64); N]) -> Self {
        let mut all = [("", 0.0); 3];
        all[..N].copy_from_slice(&items);
        all[..N].sort_unstable_by_key(|x| x.0);
        Self { items: all, len: N }
    }
    pub fn as_slice(&self) -> &[(&'static str, f64)] {
        &self.items[..self.len]
    }
    fn values_mut(&mut self) -> impl Iterator<Item = &mut (&'static str, f64)> {
        self.items[..self.len].iter_mut()
    }
    fn retain(&mut self, keep: impl Fn(f64) -> bool) {
        let mut n = 0;
        for i in 0..self.len {
            if keep(self.items[i].1) {
                self.items[n] = self.items[i];
                n += 1;
            }
        }
        self.len = n;
    }
    fn to_map(self) -> BTreeMap<String, f64> {
        let items = self.as_slice().iter();
        items.map(|&(k, v)| (k.to_owned(), v)).collect()
    }
}

/// [`PreflopDecision`] without its heap-allocated containers.
#[derive(Debug, Clone, PartialEq)]
pub struct PreflopLookup {
    pub strategy: ActionValues,
    pub action_evs: ActionValues,
    pub position: Cow<'static, str>,
    /// Node type; the spot label is `{position}_{spot}`.
    pub spot: &'static str,
    pub bet_target_bb: f64,
    pub stack_bucket: &'static str,
    pub rake_call_penalty: f64,
    pub bunching_tighten: f64,
    pub rnr_p: f64,
}
impl PreflopLookup {
    pub fn spot_label(&self) -> String {
        [&self.position, "_", self.spot].concat()
    }
    pub fn adjustments(&self) -> serde_json::Map<String, serde_json::Value> {
        let round4 = |x: f64| serde_json::Value::from((x * 10000.0).round() / 10000.0);
        let mut m = serde_json::Map::with_capacity(4);
        m.insert("stack_bucket".into(), self.stack_bucket.into());
        m.insert("rake_call_penalty".into(), round4(self.rake_call_penalty));
        m.insert("bunching_tighten".into(), round4(self.bunching_tighten));
        m.insert("rnr_p".into(), round4(self.rnr_p));
        m
    }
}
impl From<PreflopLookup> for PreflopDecision {
    fn from(l: PreflopLookup) -> Self {
        Self {
            strategy: l.strategy.to_map(),
            action_evs: l.action_evs.to_map(),
            spot_label: l.spot_label(),
            bet_target_bb: l.bet_target_bb,
            adjustments: l.adjustments().into(),
        }
    }
}

/// Table groups, by number of seats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    HeadsUp,
    SixMax,
}
impl Group {
    fn name(self) -> &'static str {
        match self {
            Self::HeadsUp => "nlhe_hu",
            Self::SixMax => "nlhe_6max",
        }
    }
}

macro_rules! table_keys {
    ($($variant:ident = $name:literal),* $(,)?) => {
        /// Every table the engine knows by name.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Key { $($variant),* }
        impl Key {
            const COUNT: usize = [$($name),*].len();
            fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),* }
            }
        }
    };
}
table_keys! {
    UtgOpen = "UTG_open",
    Utg1Open = "UTG+1_open",
    MpOpen = "MP_open",
    LjOpen = "LJ_open",
    HjOpen = "HJ_open",
    CoOpen = "CO_open",
    BtnOpen = "BTN_open",
    SbOpen = "SB_open",
    BbOpen = "BB_open",
    Bb3Bet = "BB_3bet",
    BbCallOpen = "BB_call_open",
    Btn4Bet = "BTN_4bet",
    BtnCall3Bet = "BTN_call_3bet",
    Bb5Bet = "BB_5bet",
    BbCall4Bet = "BB_call_4bet",
    Default4Bet = "default_4bet",
    DefaultCall3Bet = "default_call_3bet",
    Default5Bet = "default_5bet",
    DefaultCall4Bet = "default_call_4bet",
}
impl Key {
    /// Opening table of a position; `None` for the unnamed seats of very large tables.
    fn open(position: &str) -> Option<Self> {
        Some(match position {
            "UTG" => Self::UtgOpen,
            "UTG+1" => Self::Utg1Open,
            "MP" => Self::MpOpen,
            "LJ" => Self::LjOpen,
            "HJ" => Self::HjOpen,
            "CO" => Self::CoOpen,
            "BTN" => Self::BtnOpen,
            "SB" => Self::SbOpen,
            "BB" => Self::BbOpen,
            _ => return None,
        })
    }
    /// The opening table one step tighter (earlier position = more players behind).
    fn tighter_open(self) -> Option<Self> {
        Some(match self {
            Self::Utg1Open => Self::UtgOpen,
            Self::MpOpen => Self::Utg1Open,
            Self::LjOpen => Self::MpOpen,
            Self::HjOpen => Self::LjOpen,
            Self::CoOpen => Self::HjOpen,
            Self::BtnOpen | Self::SbOpen => Self::CoOpen,
            _ => return None,
        })
    }
}

/// One range table by canonical hand index.
#[derive(Debug, Clone)]
struct Compiled {
    /// Whether the group itself has this table (a group missing altogether borrows heads-up's).
    present: bool,
    weight: [f64; 169],
}

#[derive(Debug, Clone)]
pub struct PreflopEngine {
    /// Range notation per group and table. Each table is compiled when it is first used, so edits
    /// must happen before the first decision.
    pub tables: RangeTables,
    compiled: [[Option<Box<Compiled>>; Key::COUNT]; 2],
}
pub fn default_range_tables() -> RangeTables {
    let mut d = RangeTables::new();
    let mut hu = BTreeMap::new();
    // Solver-calibrated 100bb HU NLHE baseline ranges (deliberate improvement over the
    // over-tight Python spec where BTN opened ~57.5%, BB defended ~46.6%, and BTN continued
    // only ~23% of its opens vs a 3-bet). Targets equilibrium HU frequencies at 0% rake:
    //   - BTN RFI (~2.5x): ~82% of all hands (~78% at 5% rake), excluding offsuit junk
    //   - BB vs 2.5x open: ~70% total defense (~15% 3-bet + ~55% call)
    //   - BTN vs 3-bet (9bb): ~54% of BTN's opening range (~7% 4-bet + ~37% call of all hands)
    //   - BB vs 4-bet (22bb): ~50% of BB's 3-bet range (~2.2% 5-bet + ~5.3% call of all hands)
    hu.insert(
        "BTN_open".into(),
        "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,83s+,73s+,63s+,52s+,43s,82s:0.5,62s:0.5,42s:0.5,A2o+,K2o+,Q2o+,J4o+,T5o+,95o+,85o+,75o+,64o+,54o,J3o:0.5,T4o:0.5,84o:0.5,74o:0.5,53o:0.5,43o:0.5".into(),
    );
    hu.insert(
        "BTN_call_3bet".into(),
        "22-JJ,A2s-AQs,K2s-KQs,Q2s-QJs,J5s-JTs,T6s-T9s,95s-98s,85s-87s,74s-76s,64s-65s,53s-54s,43s,A5o-AQo,A4o:0.5,K8o-KQo,K7o:0.5,Q9o-QJo,Q8o:0.5,J9o-JTo,J8o:0.5,T9o,T8o:0.5,98o:0.5".into(),
    );
    hu.insert(
        "BTN_4bet".into(),
        "QQ+,AKs,AKo,JJ:0.4,TT:0.3,AQs:0.5,AQo:0.5,KQs:0.5,A5s-A2s:0.5,A9s-A8s:0.4,K9s-K7s:0.4,Q9s:0.4,J9s:0.3,KQo:0.4,KJo:0.4,AJo:0.4,ATo:0.3,KTo:0.3,QJo:0.3".into(),
    );
    hu.insert(
        "BB_3bet".into(),
        "88+,77:0.5,ATs+,KTs+,QTs+,JTs,A9s:0.5,A5s-A2s:0.6,K9s-K6s:0.5,K5s-K4s:0.4,Q9s:0.5,J9s:0.5,T9s:0.5,87s:0.5,76s:0.5,65s:0.5,54s:0.5,AJo+,KQo,ATo:0.5,KJo:0.5,QJo:0.4,A9o:0.3,KTo:0.3,A5o:0.3,A4o:0.3".into(),
    );
    hu.insert(
        "BB_call_open".into(),
        "22-77,A2s-A9s,K2s-K9s,Q2s-Q9s,J2s-J9s,T2s-T9s,93s-98s,84s-87s,74s-76s,63s-65s,53s-54s,43s,A2o-ATo,K4o-KJo,K3o:0.5,K2o:0.5,Q5o-QJo,J6o-JTo,T6o-T9o,96o-98o,86o-87o,85o:0.5,75o-76o,65o,64o:0.5,54o".into(),
    );
    // Premiums (AA,KK,QQ,JJ,AKs,AKo) sum to >= 1.0 across BB_5bet + BB_call_4bet so they never fold.
    hu.insert(
        "BB_call_4bet".into(),
        "TT-QQ,99:0.5,88:0.5,AJs-AKs,ATs:0.5,KQs,KJs:0.5,QJs:0.5,JTs:0.5,AQo-AKo,AJo:0.5,KQo:0.5".into(),
    );
    hu.insert(
        "BB_5bet".into(),
        "KK+,QQ:0.5,JJ:0.3,AKs:0.7,AKo:0.5,A5s-A4s:0.5".into(),
    );
    d.insert("nlhe_hu".into(), hu);
    let mut six = BTreeMap::new();
    six.insert(
        "UTG_open".into(),
        "66+,ATs+,KJs+,QJs,JTs,T9s:0.5,AJo+,KQo".into(),
    );
    six.insert(
        "UTG+1_open".into(),
        "66+,A9s+,KTs+,QJs,JTs,T9s:0.6,AJo+,KQo".into(),
    );
    six.insert(
        "MP_open".into(),
        "55+,A8s+,A5s:0.5,KTs+,QTs+,JTs,T9s,98s:0.5,ATo+,KQo".into(),
    );
    six.insert(
        "LJ_open".into(),
        "55+,A8s+,A5s,KTs+,QTs+,JTs,T9s,98s,ATo+,KQo".into(),
    );
    six.insert(
        "HJ_open".into(),
        "55+,A8s+,A5s,KTs+,QTs+,JTs,T9s,98s,ATo+,KQo".into(),
    );
    six.insert(
        "CO_open".into(),
        "22+,A2s+,K8s+,Q9s+,J9s+,T8s+,98s,87s,76s,ATo+,KJo+,QJo".into(),
    );
    six.insert(
        "BTN_open".into(),
        "22+,A2s+,K4s+,Q6s+,J7s+,T7s+,97s+,86s+,75s+,65s,54s,A7o+,A5o,K9o+,Q9o+,J9o+,T9o".into(),
    );
    six.insert(
        "SB_open".into(),
        "22+,A2s+,K5s+,Q7s+,J7s+,T7s+,97s+,86s+,76s,65s,54s,A7o+,K9o+,QTo+,JTo".into(),
    );
    six.insert("BB_3bet".into(), "JJ+,AQs+,AKo,A5s-A4s:0.6,KQs:0.5".into());
    six.insert("BB_call_open".into(),"22-TT,A2s-AJs,K6s-KJs,Q8s-QJs,J8s-JTs,T8s-T9s,97s-98s,86s-87s,75s-76s,65s,54s,A9o-AQo,KTo-KQo,QTo-QJo,JTo".into());
    six.insert(
        "default_call_3bet".into(),
        "77-JJ,AJs-AQs,KQs,QJs,JTs,T9s,AQo".into(),
    );
    six.insert("default_4bet".into(), "QQ+,AKs,AKo,A5s:0.5".into());
    // Keep 6-max 4-bet defense tight (separate from the wider HU 4-bet defense table).
    six.insert(
        "default_call_4bet".into(),
        "TT-QQ,AQs,AKs:0.5,AKo:0.5,KQs:0.5".into(),
    );
    six.insert("default_5bet".into(), "KK+,AKs:0.5,AKo:0.5".into());
    d.insert("nlhe_6max".into(), six);
    d
}
/// Smooth cap-aware effective rake matching `poketext-storage::effective_rake`:
/// `r_eff = rake_pct * (1 - exp(-rake_cap_bb / (rake_pct * 20.0)))` when `rake_cap_bb > 0`,
/// else `rake_pct` (and `0.0` whenever `rake_pct <= 0` or non-finite).
pub fn effective_preflop_rake(rake_pct: f64, rake_cap_bb: f64) -> f64 {
    if !rake_pct.is_finite() || rake_pct <= 0.0 {
        return 0.0;
    }
    let r = rake_pct.min(1.0);
    if rake_cap_bb.is_finite() && rake_cap_bb > 0.0 {
        r * (-(-(rake_cap_bb / (r * 20.0))).exp_m1())
    } else {
        r
    }
}

/// Calling frequency when the hero faces an all-in (raising is not legal). Re-raising hands want
/// the money in, so their full-weight (value) raise mass becomes a call, and premiums always
/// call; mixed-weight raises are the bluff part of the table and fold, since there is no fold
/// equity left. Before this, AA folded 97-100% to any preflop shove.
fn facing_all_in_call(h: usize, table_raise: f64, raise_mass: f64, call: f64, cancall: bool) -> f64 {
    if !cancall {
        return 0.0;
    }
    if premium(h) {
        return 1.0;
    }
    let value = if table_raise >= 1.0 { raise_mass } else { 0.0 };
    (call + value).clamp(0.0, 1.0)
}
/// `(row, column)` of a canonical hand index: suited above, offsuit below the pair diagonal, i.e.
/// the row is the higher rank exactly for suited hands.
fn grid(h: usize) -> (usize, usize) {
    (h / 13, h % 13)
}
fn suited(h: usize) -> bool {
    let (r, c) = grid(h);
    r > c
}
/// 22-55, 54s-T9s and A2s-A5s.
fn speculative(h: usize) -> bool {
    let (r, c) = grid(h);
    (r == c && r <= 3) || (r == c + 1 && (2..=7).contains(&c)) || (r == 12 && c <= 3)
}
/// Hands that never fold preflop to a single raise, a 3-bet, a 4-bet or an all-in at the stack
/// depths this engine models (<= 200bb). Deliberately small and uncontroversial.
pub const PREMIUM_HANDS: [&str; 6] = ["AA", "KK", "QQ", "JJ", "AKs", "AKo"];
/// [`PREMIUM_HANDS`] by canonical hand index.
fn premium(h: usize) -> bool {
    let (r, c) = grid(h);
    (r == c && r >= 9) || (r.max(c) == 12 && r.min(c) == 11)
}
impl Default for PreflopEngine {
    fn default() -> Self {
        Self::new(Some(default_range_tables()))
    }
}
impl PreflopEngine {
    pub fn new(tables: Option<RangeTables>) -> Self {
        Self {
            tables: tables.unwrap_or_else(default_range_tables),
            compiled: Default::default(),
        }
    }
    pub fn from_json(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let d: RangeTables = serde_json::from_slice(&std::fs::read(path)?)?;
        Ok(Self::new(Some(d)))
    }
    fn compile(&self, group: &str, key: &str) -> Compiled {
        let own = self.tables.get(group);
        let table = own.or_else(|| self.tables.get("nlhe_hu"));
        let expr = table.and_then(|t| t.get(key)).map_or("", String::as_str);
        Compiled {
            present: own.is_some_and(|t| t.contains_key(key)),
            weight: HandRange::from_notation(expr, []).map_or([0.0; 169], |r| r.canonical_means().0),
        }
    }
    fn table(&mut self, group: Group, key: Key) -> &Compiled {
        let at = (group as usize, key as usize);
        if self.compiled[at.0][at.1].is_none() {
            let compiled = self.compile(group.name(), key.name());
            self.compiled[at.0][at.1] = Some(Box::new(compiled));
        }
        self.compiled[at.0][at.1].as_ref().expect("compiled above")
    }
    fn weight(&mut self, group: Group, key: Key, h: usize) -> f64 {
        self.table(group, key).weight[h]
    }
    /// True when `h` belongs to the value core of an opening range: full weight in the 3-bet
    /// table, or opened at full weight from the next-tighter position. The bunching, rake and
    /// RNR tightening terms only trim the marginal bottom of a range, never these hands
    /// (otherwise e.g. AA would fold 7.5% on a 6-max button after three folds).
    fn open_core(&mut self, gt: Group, key: Option<Key>, h: usize) -> bool {
        if premium(h) || self.weight(gt, Key::Bb3Bet, h) >= 1.0 {
            return true;
        }
        key.and_then(Key::tighter_open).is_some_and(|prev| {
            let table = self.table(gt, prev);
            table.present && table.weight[h] >= 1.0
        })
    }
    pub fn evaluate(
        &mut self,
        s: &GameState,
        rnr_p: f64,
        villain_bias: Option<&BTreeMap<String, f64>>,
    ) -> anyhow::Result<PreflopDecision> {
        self.lookup(s, rnr_p, villain_bias).map(Into::into)
    }
    /// [`Self::evaluate`] without heap allocations.
    pub fn lookup(
        &mut self,
        s: &GameState,
        rnr_p: f64,
        villain_bias: Option<&BTreeMap<String, f64>>,
    ) -> anyhow::Result<PreflopLookup> {
        let c1 = card_from_str(&s.hole_cards[0])?;
        let c2 = card_from_str(&s.hole_cards[1])?;
        let h = canonical_hand_index(c1, c2);
        let gt = if s.seats.len() == 2 {
            Group::HeadsUp
        } else {
            Group::SixMax
        };
        let hu = gt == Group::HeadsUp;
        let pos = s.position_label(s.hero_seat);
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
        let bunch = if !hu {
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
            if speculative(h) {
                -0.15
            } else {
                0.03
            }
        } else if eff > 150.0 && speculative(h) {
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
        let has = |a| s.legal_actions.iter().any(|x| x.action == a);
        let cancheck = has(ActionType::Check);
        let cancall = has(ActionType::Call);
        let canraise = s.legal_actions.iter().any(|x| {
            matches!(
                x.action,
                ActionType::Bet | ActionType::Raise | ActionType::AllIn
            )
        });
        let (mut strategy, mut action_evs, spot, bet_target_bb) = if raises == 0 {
            if call == 0.0 && cancheck {
                let mut p = self.weight(gt, Key::Bb3Bet, h);
                if p > 0.0 {
                    p = (p + spec + ro).clamp(0.0, 1.0)
                }
                if !canraise {
                    p = 0.0
                }
                let target = if eff >= 80.0 { 3.5 } else { 3.0 };
                (
                    ActionValues::new([("raise", p), ("check", 1.0 - p)]),
                    ActionValues::new([("raise", (p - 0.35) * 1.2 * bb), ("check", 0.1 * bb)]),
                    "vs_limp",
                    target,
                )
            } else {
                let (key, base) = self.open_weight(gt, &pos, h);
                let mut p = base;
                if base > 0.0 || (ro > 0.05 && suited(h)) {
                    p = (base + spec - bunch - 0.4 * rake + ro).clamp(0.0, 1.0)
                }
                if self.open_core(gt, key, h) {
                    p = p.max(base)
                }
                // Only a call (a short all-in, or a limp) is possible: an opening hand plays it.
                let open_as_call = !canraise && cancall && p > 0.0;
                let open_mass = p;
                if !canraise {
                    p = 0.0
                }
                let target = if hu {
                    2.5
                } else if pos == "SB" {
                    3.0
                } else {
                    2.5
                };
                let (r, e) = if hu
                    && pos == "BTN"
                    && base == 0.0
                    && p == 0.0
                    && cancall
                    && r_eff < 0.03
                {
                    let lim = if suited(h) { 0.15 } else { 0.0 };
                    (
                        ActionValues::new([
                            ("raise", p),
                            ("call", lim),
                            ("fold", (1.0 - p - lim).max(0.0)),
                        ]),
                        ActionValues::new([("raise", (p - 0.4) * 1.5 * bb), ("fold", 0.0)]),
                    )
                } else if open_as_call {
                    (
                        ActionValues::new([("call", open_mass), ("fold", 1.0 - open_mass)]),
                        ActionValues::new([("call", (open_mass - 0.4) * 1.5 * bb), ("fold", 0.0)]),
                    )
                } else {
                    (
                        ActionValues::new([("raise", p), ("fold", 1.0 - p)]),
                        ActionValues::new([("raise", (p - 0.4) * 1.5 * bb), ("fold", 0.0)]),
                    )
                };
                (r, e, "rfi", target)
            }
        } else if raises == 1 {
            let b3 = self.weight(gt, Key::Bb3Bet, h);
            let bc = if cancall {
                self.weight(gt, Key::BbCallOpen, h)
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
                (0.0, facing_all_in_call(h, b3, p3_free, pcall, cancall))
            };
            let pc = if p3 + pcall > 1.0 {
                (1.0 - p3).max(0.0)
            } else {
                pcall
            };
            let pf = (1.0 - p3 - pc).max(0.0);
            (
                ActionValues::new([("raise", p3), ("call", pc), ("fold", pf)]),
                ActionValues::new([
                    ("raise", (p3 - 0.3) * 2.5 * bb),
                    ("call", (pc - 0.35) * 1.2 * bb),
                    ("fold", 0.0),
                ]),
                "vs_open",
                (3.2 * s.current_bet() / bb).max(if eff >= 80.0 { 8.5 } else { 7.0 }),
            )
        } else if raises == 2 {
            let (k4, kc) = if hu {
                (Key::Btn4Bet, Key::BtnCall3Bet)
            } else {
                (Key::Default4Bet, Key::DefaultCall3Bet)
            };
            let w4 = self.weight(gt, k4, h);
            let pc = if cancall {
                self.weight(gt, kc, h) * (1.0 - 0.6 * rake)
            } else {
                0.0
            };
            let (p4, pc) = if canraise {
                (w4, pc)
            } else {
                (0.0, facing_all_in_call(h, w4, w4, pc, cancall))
            };
            let pc = if p4 + pc > 1.0 {
                (1.0 - p4).max(0.0)
            } else {
                pc
            };
            let pf = (1.0 - p4 - pc).max(0.0);
            (
                ActionValues::new([("raise", p4), ("call", pc), ("fold", pf)]),
                ActionValues::new([
                    ("raise", (p4 - 0.25) * 4.0 * bb),
                    ("call", (pc - 0.3) * 2.0 * bb),
                    ("fold", 0.0),
                ]),
                "vs_3bet",
                (2.4 * s.current_bet() / bb).max(22.0),
            )
        } else {
            let own = !hu
                && self.table(gt, Key::Default5Bet).present
                && self.table(gt, Key::DefaultCall4Bet).present;
            let (table_gt, r5_key, c4_key) = if own {
                (gt, Key::Default5Bet, Key::DefaultCall4Bet)
            } else {
                (Group::HeadsUp, Key::Bb5Bet, Key::BbCall4Bet)
            };
            let w5 = self.weight(table_gt, r5_key, h);
            let pc = if cancall {
                self.weight(table_gt, c4_key, h)
            } else {
                0.0
            };
            let (p5, pc) = if canraise {
                (w5, pc)
            } else {
                (0.0, facing_all_in_call(h, w5, w5, pc, cancall))
            };
            let pc = if p5 + pc > 1.0 {
                (1.0 - p5).max(0.0)
            } else {
                pc
            };
            let pf = (1.0 - p5 - pc).max(0.0);
            (
                ActionValues::new([("raise", p5), ("call", pc), ("fold", pf)]),
                ActionValues::new([
                    ("raise", (p5 - 0.2) * 8.0 * bb),
                    ("call", (pc - 0.25) * 4.0 * bb),
                    ("fold", 0.0),
                ]),
                "vs_4bet_plus",
                eff + s.hero().committed_street / bb,
            )
        };
        if raises >= 1 && cancall && premium(h) {
            // Premiums never fold to a raise: the rake call penalty and the table mixes trim
            // calls of marginal hands, but e.g. JJ folding 15% to a 3-bet with 10% rake is a leak.
            let is = |k: &'static str| move |x: &&mut (&'static str, f64)| x.0 == k;
            let fold = strategy
                .values_mut()
                .find(is("fold"))
                .map_or(0.0, |x| std::mem::take(&mut x.1).max(0.0));
            if let Some(call) = strategy.values_mut().find(is("call")) {
                call.1 += fold;
            }
        }
        strategy.retain(|v| v > 1e-9);
        let sum: f64 = strategy.as_slice().iter().map(|x| x.1).sum();
        if sum <= 0.0 {
            strategy = ActionValues::new([(if cancheck { "check" } else { "fold" }, 1.0)]);
        } else {
            for (_, v) in strategy.values_mut() {
                *v /= sum;
            }
        }
        for (_, v) in action_evs.values_mut() {
            *v = (*v * 10000.0).round() / 10000.0;
        }
        Ok(PreflopLookup {
            strategy,
            action_evs,
            position: pos,
            spot,
            bet_target_bb,
            stack_bucket: bucket,
            rake_call_penalty: rake,
            bunching_tighten: bunch,
            rnr_p,
        })
    }
    /// Weight of `h` in the opening table of `position` (the button's if it has none of its own)
    /// and the key of that table if it is a named one.
    fn open_weight(&mut self, gt: Group, position: &str, h: usize) -> (Option<Key>, f64) {
        match Key::open(position) {
            Some(key) if self.table(gt, key).present => (Some(key), self.weight(gt, key, h)),
            None => {
                let table = self.compile(gt.name(), &format!("{position}_open"));
                if table.present {
                    return (None, table.weight[h]);
                }
                (Some(Key::BtnOpen), self.weight(gt, Key::BtnOpen, h))
            }
            _ => (Some(Key::BtnOpen), self.weight(gt, Key::BtnOpen, h)),
        }
    }
    pub fn estimate_postflop_hu_ranges(
        &self,
        state: &GameState,
        dead: &std::collections::HashSet<u8>,
    ) -> anyhow::Result<(HandRange, HandRange, String)> {
        let (o, i, tag, _) = self.estimate_postflop_hu_ranges_conditioned(state, dead, None)?;
        Ok((o, i, tag))
    }

    /// Estimate OOP and IP postflop ranges, optionally conditioning **only the villain's**
    /// starting preflop range on their observed HUD profile (`vpip`/`pfr`/`three_bet`) with
    /// conservative Bayesian shrinkage toward GTO before postflop action narrowing.
    ///
    /// Returns `(oop_range, ip_range, range_tag, was_conditioned)`.
    pub fn estimate_postflop_hu_ranges_conditioned(
        &self,
        state: &GameState,
        dead: &std::collections::HashSet<u8>,
        villain_profile: Option<&OpponentRangeProfile>,
    ) -> anyhow::Result<(HandRange, HandRange, String, bool)> {
        let gt = if state.seats.len() == 2 {
            "nlhe_hu"
        } else {
            "nlhe_6max"
        };
        let n = state
            .actions
            .iter()
            .filter(|a| a.street == Street::Preflop && a.action.is_aggressive())
            .count();
        let (oe, ie, tag): (std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>, String) = if n >= 3 {
            let (c4_gt, c4_key, r5_key) = if gt != "nlhe_hu"
                && self
                    .tables
                    .get(gt)
                    .is_some_and(|t| t.contains_key("default_5bet") && t.contains_key("default_call_4bet"))
            {
                (gt, "default_call_4bet", "default_5bet")
            } else {
                ("nlhe_hu", "BB_call_4bet", "BB_5bet")
            };
            let bb_c4 = self
                .tables
                .get(c4_gt)
                .and_then(|t| t.get(c4_key))
                .map(String::as_str)
                .unwrap_or("TT-QQ,AQs,AKs:0.5,AKo:0.5,KQs:0.5");
            let bb_5b = self
                .tables
                .get(c4_gt)
                .and_then(|t| t.get(r5_key))
                .map(String::as_str)
                .unwrap_or("KK+,AKs:0.5,AKo:0.5");
            let btn_4b = self
                .tables
                .get(gt)
                .and_then(|t| {
                    t.get(if gt == "nlhe_hu" {
                        "BTN_4bet"
                    } else {
                        "default_4bet"
                    })
                })
                .or_else(|| self.tables.get("nlhe_hu").and_then(|t| t.get("BTN_4bet")))
                .map(String::as_str)
                .unwrap_or("QQ+,AKs,AKo,A5s:0.5,A4s:0.5,K9s:0.3");
            (
                std::borrow::Cow::Owned(format!("{bb_c4},{bb_5b}")),
                std::borrow::Cow::Borrowed(btn_4b),
                format!("{gt}_4bp"),
            )
        } else if n == 2 {
            let c3_key = if gt == "nlhe_hu" {
                "BTN_call_3bet"
            } else {
                "default_call_3bet"
            };
            let ie = self
                .tables
                .get(gt)
                .and_then(|t| t.get(c3_key))
                .or_else(|| self.tables.get("nlhe_hu").and_then(|t| t.get("BTN_call_3bet")))
                .map(String::as_str)
                .unwrap_or("");
            (
                std::borrow::Cow::Borrowed(self.tables[gt]["BB_3bet"].as_str()),
                std::borrow::Cow::Borrowed(ie),
                format!("{gt}_3bp"),
            )
        } else if n == 1 {
            (
                std::borrow::Cow::Borrowed(self.tables[gt]["BB_call_open"].as_str()),
                std::borrow::Cow::Borrowed(self.tables[gt]["BTN_open"].as_str()),
                format!("{gt}_srp"),
            )
        } else {
            (
                std::borrow::Cow::Borrowed(LIMP_RANGE_EXPR),
                std::borrow::Cow::Borrowed(LIMP_RANGE_EXPR),
                format!("{gt}_limp"),
            )
        };
        let mut o = range_from_notation_cached(&oe, dead)?;
        let mut i = range_from_notation_cached(&ie, dead)?;
        let mut conditioned = false;
        if let Some(profile) = villain_profile {
            let hero_ip = state.hero_is_in_position();
            let villain_is_ip = !hero_ip;
            let villain_seat = state
                .active_seats()
                .into_iter()
                .find(|s| s.seat != state.hero_seat)
                .map(|s| s.seat);
            let last_pf_raiser = state
                .actions
                .iter()
                .rev()
                .find(|a| a.street == Street::Preflop && a.action.is_aggressive())
                .map(|a| a.seat);
            let villain_raised_last = match (last_pf_raiser, villain_seat) {
                (Some(r), Some(v)) => r == v,
                (None, _) => {
                    (n == 1 && villain_is_ip)
                        || (n == 2 && !villain_is_ip)
                        || (n >= 3 && villain_is_ip)
                }
                _ => false,
            };
            if villain_is_ip {
                let (next, changed) =
                    condition_villain_preflop_range(i, dead, state, n, villain_raised_last, profile);
                i = next;
                conditioned = changed;
            } else {
                let (next, changed) =
                    condition_villain_preflop_range(o, dead, state, n, villain_raised_last, profile);
                o = next;
                conditioned = changed;
            }
        }
        if state.board.len() >= 3 {
            let order = state.postflop_order();
            if order.len() == 2 {
                o = Self::narrow_range(o, state, order[0])?;
                i = Self::narrow_range(i, state, order[1])?;
            }
        }
        let c = canonical_combo(
            card_from_str(&state.hole_cards[0])?,
            card_from_str(&state.hole_cards[1])?,
        );
        if state.hero_is_in_position() {
            i.weights
                .entry(c)
                .and_modify(|w| *w = w.max(0.25))
                .or_insert(0.25);
        } else {
            o.weights
                .entry(c)
                .and_modify(|w| *w = w.max(0.25))
                .or_insert(0.25);
        }
        Ok((o, i, tag, conditioned))
    }

    fn narrow_range(mut range: HandRange, state: &GameState, seat: i64) -> anyhow::Result<HandRange> {
        let (mut calls, mut aggressive) = (0usize, 0usize);
        for action in &state.actions {
            if action.street == Street::Preflop || action.seat != seat {
                continue;
            }
            match action.action {
                ActionType::Call => calls += 1,
                ActionType::Bet | ActionType::Raise | ActionType::AllIn => aggressive += 1,
                _ => {}
            }
        }
        if calls == 0 && aggressive == 0 || range.weights.len() < 6 {
            return Ok(range);
        }
        let board: Vec<_> = state
            .board
            .iter()
            .map(|c| card_from_str(c))
            .collect::<std::result::Result<_, _>>()?;
        let board = BoardScorer::new(&board[..board.len().min(5)]);
        // `strength << 32 | position`: positions follow combo order, so ties rank by combo.
        let mut scored: Vec<u64> = range
            .weights
            .keys()
            .enumerate()
            .map(|(pos, &combo)| u64::from(board.score(combo)) << 32 | pos as u64)
            .collect();
        scored.sort_unstable();
        let denom = scored.len().saturating_sub(1).max(1) as f64;
        let mut likelihoods = vec![1.0; scored.len()];
        for (idx, key) in scored.into_iter().enumerate() {
            let pct = idx as f64 / denom;
            let likelihood: &mut f64 = &mut likelihoods[key as u32 as usize];
            if calls > 0 {
                *likelihood *= (0.14 + 0.86 * pct.powf(1.35)).powi(calls as i32);
            }
            if aggressive > 0 {
                *likelihood *= (0.16 + 0.84 * pct.powf(2.1)).powi(aggressive as i32);
            }
        }
        let weights = range.weights.values().zip(&likelihoods);
        if !weights.into_iter().any(|(weight, likelihood)| weight * likelihood > 1e-9) {
            return Ok(range);
        }
        for (weight, likelihood) in range.weights.values_mut().zip(likelihoods) {
            *weight *= likelihood;
        }
        range.weights.retain(|_, weight| *weight > 1e-9);
        Ok(range)
    }
}

/// Deterministic preflop playability/strength score for a hole-card combo.
/// Higher values represent stronger preflop starting hands (`AA` highest, offsuit trash lowest).
pub(crate) fn preflop_hand_score(combo: Combo) -> f64 {
    let r1 = (combo.0 >> 2) as usize;
    let r2 = (combo.1 >> 2) as usize;
    let s1 = combo.0 & 3;
    let s2 = combo.1 & 3;
    let (hi, lo) = if r1 >= r2 { (r1, r2) } else { (r2, r1) };
    const HIGH_VAL: [f64; 13] = [
        1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5, 5.0, 6.0, 7.0, 8.0, 10.0,
    ];
    let base = HIGH_VAL[hi];
    if hi == lo {
        let pair_base = (2.0 * base).max(4.0 + 0.5 * hi as f64);
        return pair_base + 0.15 * lo as f64;
    }
    let mut score = base;
    let suited = s1 == s2;
    if suited {
        score += 2.0;
        if hi == 12 && lo <= 3 {
            score += 0.6;
        }
    }
    let gap = hi - lo - 1;
    score -= match gap {
        0 => 0.0,
        1 => 0.8,
        2 => 1.6,
        3 => 2.8,
        _ => 3.5,
    };
    if gap <= 1 && hi < 10 && lo >= 2 && (suited || lo >= 5) {
        score += 1.0;
    }
    score + 0.15 * lo as f64
}

fn condition_villain_preflop_range(
    range: HandRange,
    dead: &std::collections::HashSet<u8>,
    state: &GameState,
    n_raises: usize,
    villain_raised_last: bool,
    profile: &OpponentRangeProfile,
) -> (HandRange, bool) {
    if range.weights.is_empty()
        || profile.hands_played < 30
        || !profile.rnr_p.is_finite()
        || profile.rnr_p <= 1e-6
        || !profile.vpip.is_finite()
    {
        return (range, false);
    }
    let p_max = 0.65;
    let hands = profile.hands_played as f64;
    let alpha = ((profile.rnr_p / p_max).clamp(0.0, 1.0) * (hands / (hands + 60.0))).clamp(0.0, 0.85);
    if alpha <= 1e-6 {
        return (range, false);
    }
    let (gto_vpip, gto_pfr, gto_3bet): (f64, f64, f64) = if state.seats.len() == 2 {
        (0.77, 0.52, 0.15)
    } else if state.seats.len() >= 7 {
        (0.28, 0.17, 0.09)
    } else {
        (0.35, 0.22, 0.12)
    };
    let vpip = profile.vpip.clamp(0.02, 0.99);
    let pfr = profile
        .pfr
        .filter(|x| x.is_finite())
        .map(|x| x.clamp(0.01, vpip))
        .unwrap_or(gto_pfr.min(vpip));
    let three_bet = profile
        .three_bet
        .filter(|x| x.is_finite())
        .map(|x| x.clamp(0.01, 0.99))
        .unwrap_or(gto_3bet);

    // Zero range distortion for opponents within the normal GTO frequency band.
    if (vpip - gto_vpip).abs() <= 0.08
        && (pfr - gto_pfr).abs() <= 0.08
        && (three_bet - gto_3bet).abs() <= 0.06
    {
        return (range, false);
    }

    let vpip_ratio = (vpip / gto_vpip).clamp(0.20, 2.20);
    let pfr_ratio = (pfr / gto_pfr).clamp(0.20, 2.20);
    let tb_ratio = (three_bet / gto_3bet).clamp(0.25, 2.50);
    let calling_or_limp = n_raises == 0 || !villain_raised_last;
    let target_ratio = if calling_or_limp {
        vpip_ratio
    } else if n_raises == 1 {
        0.45 * vpip_ratio + 0.55 * pfr_ratio
    } else if n_raises == 2 {
        0.35 * vpip_ratio + 0.65 * tb_ratio
    } else {
        0.40 * vpip_ratio + 0.60 * tb_ratio
    };
    let eff_ratio = 1.0 + alpha * (target_ratio.clamp(0.20, 2.20) - 1.0);
    if (eff_ratio - 1.0).abs() <= 0.03 {
        return (range, false);
    }

    if eff_ratio < 1.0 {
        // Tighter-than-GTO villain: keep top-percentile combos at full weight and smoothly
        // scale down marginal/weak combos with a conservative positive floor (never zeroing out).
        let mut ranked: Vec<(Combo, f64, f64)> = range
            .weights
            .iter()
            .filter(|(_, w)| w.is_finite() && **w > 0.0)
            .map(|(&c, &w)| (c, w, preflop_hand_score(c)))
            .collect();
        if ranked.is_empty() {
            return (range, false);
        }
        ranked.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
        let total_w: f64 = ranked.iter().map(|x| x.1).sum();
        if total_w <= 0.0 {
            return (range, false);
        }
        let cutoff = eff_ratio.clamp(0.15, 0.97);
        let top_full = (cutoff * 0.65).clamp(0.05, 0.85);
        let width = (cutoff * 0.35).max(0.08);
        let floor = 0.05_f64;

        let mut updated = BTreeMap::new();
        let mut cum = 0.0;
        for (c, w, _) in ranked {
            let u = (cum + 0.5 * w) / total_w;
            cum += w;
            let scale = if u <= top_full {
                1.0
            } else {
                let x = (u - top_full) / width;
                floor + (1.0 - floor) / (1.0 + x * x)
            };
            let nw = (w * scale).clamp(1e-6, 1.0);
            updated.insert(c, nw);
        }
        if updated.is_empty() {
            (range, false)
        } else {
            (HandRange { weights: updated }, true)
        }
    } else {
        // Wider-than-GTO / limping-calling villain: keep existing combos and proportionally
        // add/upweight weaker playable/offsuit combos from the folded tail (never uncapping a
        // calling range by adding AA/KK/QQ above the range's existing top-strength ceiling).
        let gto_mass: f64 = range
            .weights
            .values()
            .copied()
            .filter(|w| w.is_finite() && *w > 0.0)
            .sum();
        let upper_cap = if calling_or_limp && n_raises >= 1 {
            range
                .weights
                .iter()
                .filter(|(_, w)| w.is_finite() && **w > 0.0)
                .map(|(&c, _)| preflop_hand_score(c))
                .fold(f64::NEG_INFINITY, f64::max)
        } else {
            f64::INFINITY
        };
        let mut max_possible = 0usize;
        let mut candidates: Vec<(Combo, f64, f64, f64)> = Vec::new();
        for &c in ALL_COMBOS.iter() {
            if dead.contains(&c.0) || dead.contains(&c.1) {
                continue;
            }
            max_possible += 1;
            let cur = range.weights.get(&c).copied().unwrap_or(0.0);
            let cur = if cur.is_finite() && cur > 0.0 { cur } else { 0.0 };
            let room = (1.0 - cur).max(0.0);
            if room > 1e-6 {
                let sc = preflop_hand_score(c);
                if sc <= upper_cap + 1e-9 {
                    candidates.push((c, cur, room, sc));
                }
            }
        }
        if candidates.is_empty() || max_possible == 0 {
            return (range, false);
        }
        let available_room: f64 = candidates.iter().map(|x| x.2).sum();
        let mult_mass = gto_mass * eff_ratio;
        let target_mass = if calling_or_limp && vpip > gto_vpip {
            let fill_frac =
                alpha * ((vpip - gto_vpip) / (1.0 - gto_vpip).max(0.05)).clamp(0.0, 0.90);
            let fill_mass = gto_mass + fill_frac * available_room;
            mult_mass.max(fill_mass)
        } else {
            mult_mass
        };
        let cap_mass = (gto_mass * 2.25)
            .min(gto_mass + available_room * 0.95)
            .min(max_possible as f64 * 0.96);
        let extra_needed = (target_mass.min(cap_mass) - gto_mass).max(0.0);
        if extra_needed <= 1e-6 {
            return (range, false);
        }
        candidates.sort_by(|a, b| b.3.total_cmp(&a.3).then(a.0.cmp(&b.0)));
        let denom = candidates.len().saturating_sub(1).max(1) as f64;
        let profile_weights: Vec<f64> = candidates
            .iter()
            .enumerate()
            .map(|(idx, &(_, _, room, _))| {
                let frac = idx as f64 / denom;
                room * (0.20 + 0.80 * (1.0 - frac).powf(1.5))
            })
            .collect();
        let prof_sum: f64 = profile_weights.iter().sum();
        if prof_sum <= 1e-12 {
            return (range, false);
        }
        let scale = extra_needed / prof_sum;
        let mut updated = range.weights;
        for ((c, cur, _, _), pw) in candidates.into_iter().zip(profile_weights) {
            let nw = (cur + pw * scale).clamp(1e-6, 1.0);
            if nw.is_finite() {
                updated.insert(c, nw);
            }
        }
        (HandRange { weights: updated }, true)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use poketext_core::schema::{ActionEvent, LegalAction, SeatState};
    #[test]
    fn index_predicates_match_the_hand_lists() {
        const SPECULATIVE: [&str; 14] = [
            "22", "33", "44", "55", "54s", "65s", "76s", "87s", "98s", "T9s", "A2s", "A3s", "A4s",
            "A5s",
        ];
        for (h, label) in poketext_core::cards::HAND_LABELS.iter().enumerate() {
            assert_eq!(speculative(h), SPECULATIVE.contains(label), "{label}");
            assert_eq!(premium(h), PREMIUM_HANDS.contains(label), "{label}");
            assert_eq!(suited(h), label.ends_with('s'), "{label}");
        }
    }

    #[test]
    fn compiled_tables_match_the_range_notation() {
        let mut pf = PreflopEngine::default();
        for (group, name) in [(Group::HeadsUp, "nlhe_hu"), (Group::SixMax, "nlhe_6max")] {
            for (key, expr) in pf.tables[name].clone() {
                let compiled = pf.compile(name, &key);
                let summary = HandRange::from_notation(&expr, []).unwrap().summary_canonical();
                assert!(compiled.present);
                for (label, w) in poketext_core::cards::HAND_LABELS.iter().zip(compiled.weight) {
                    assert_eq!(w, summary.get(*label).copied().unwrap_or(0.0), "{key} {label}");
                }
            }
            assert!(!pf.table(group, Key::BbOpen).present);
        }
    }

    #[test]
    fn rake_penalizes_call() {
        let seats = vec![
            SeatState {
                seat: 0,
                player_id: "p0".into(),
                stack: 99.0,
                committed_street: 1.0,
                committed_total: 1.0,
                in_hand: true,
                all_in: false,
            },
            SeatState {
                seat: 1,
                player_id: "p1".into(),
                stack: 97.5,
                committed_street: 2.5,
                committed_total: 2.5,
                in_hand: true,
                all_in: false,
            },
        ];
        let mut s = GameState::new(
            "pf1",
            Street::Preflop,
            0,
            1,
            ["9s".into(), "8s".into()],
            vec![],
            seats,
        );
        s.legal_actions = vec![
            LegalAction::new(ActionType::Fold, 0.0, 0.0),
            LegalAction::new(ActionType::Call, 2.5, 2.5),
            LegalAction::new(ActionType::Raise, 8.0, 100.0),
        ];
        s.actions = vec![ActionEvent {
            street: Street::Preflop,
            seat: 1,
            action: ActionType::Raise,
            amount: 2.5,
        }];
        let mut pf = PreflopEngine::default();
        let a = pf.evaluate(&s, 0.0, None).unwrap();
        s.rake_pct = 0.06;
        let b = pf.evaluate(&s, 0.0, None).unwrap();
        assert!(
            a.strategy.get("call").copied().unwrap_or(0.0)
                > b.strategy.get("call").copied().unwrap_or(0.0)
        );
    }

    #[test]
    fn cap_aware_preflop_rake_monotonicity_and_zero_invariance() {
        // 1. 0% rake is bit-identical regardless of cap.
        assert_eq!(effective_preflop_rake(0.0, 0.0), 0.0);
        assert_eq!(effective_preflop_rake(0.0, 1.0), 0.0);
        assert_eq!(effective_preflop_rake(0.0, 3.0), 0.0);
        assert_eq!(effective_preflop_rake(-0.05, 2.0), 0.0);
        assert_eq!(effective_preflop_rake(f64::NAN, 2.0), 0.0);

        // 2. Strictly monotone in rake_cap_bb (at fixed rake_pct = 5%) and in rake_pct (at fixed cap).
        let r5_1 = effective_preflop_rake(0.05, 1.0);
        let r5_2 = effective_preflop_rake(0.05, 2.0);
        let r5_3 = effective_preflop_rake(0.05, 3.0);
        let r5_u = effective_preflop_rake(0.05, 0.0);
        assert!(0.0 < r5_1 && r5_1 < r5_2 && r5_2 < r5_3 && r5_3 < r5_u);
        assert!((r5_u - 0.05).abs() < 1e-12);
        assert!((r5_2 - 0.05 * (1.0 - (-2.0_f64).exp())).abs() < 1e-12);
        let r2_2 = effective_preflop_rake(0.02, 2.0);
        let r8_2 = effective_preflop_rake(0.08, 2.0);
        assert!(r2_2 < r5_2 && r5_2 < r8_2);

        // 3. End-to-end PreflopEngine::evaluate on BB vs open (98s) and BTN RFI (63s):
        //    0% rake (any cap) is bit-identical, and 5%/1bb < 5%/2bb < 5%/3bb < 5%/uncapped tightening.
        let make_vs_open = |rake_pct: f64, rake_cap_bb: f64| {
            let seats = vec![
                SeatState {
                    seat: 0,
                    player_id: "p0".into(),
                    stack: 99.0,
                    committed_street: 1.0,
                    committed_total: 1.0,
                    in_hand: true,
                    all_in: false,
                },
                SeatState {
                    seat: 1,
                    player_id: "p1".into(),
                    stack: 97.5,
                    committed_street: 2.5,
                    committed_total: 2.5,
                    in_hand: true,
                    all_in: false,
                },
            ];
            let mut s = GameState::new(
                "cap-rake",
                Street::Preflop,
                0,
                1,
                ["9s".into(), "8s".into()],
                vec![],
                seats,
            );
            s.legal_actions = vec![
                LegalAction::new(ActionType::Fold, 0.0, 0.0),
                LegalAction::new(ActionType::Call, 2.5, 2.5),
                LegalAction::new(ActionType::Raise, 8.0, 100.0),
            ];
            s.actions = vec![ActionEvent {
                street: Street::Preflop,
                seat: 1,
                action: ActionType::Raise,
                amount: 2.5,
            }];
            s.rake_pct = rake_pct;
            s.rake_cap = rake_cap_bb * s.big_blind;
            s
        };

        let mut pf = PreflopEngine::default();
        let z0 = pf.evaluate(&make_vs_open(0.0, 0.0), 0.0, None).unwrap();
        let z2 = pf.evaluate(&make_vs_open(0.0, 2.0), 0.0, None).unwrap();
        assert_eq!(z0.strategy, z2.strategy, "0% rake must be bit-identical across caps");

        let c0 = z0.strategy.get("call").copied().unwrap_or(0.0);
        let c1 = pf
            .evaluate(&make_vs_open(0.05, 1.0), 0.0, None)
            .unwrap()
            .strategy
            .get("call")
            .copied()
            .unwrap_or(0.0);
        let c2 = pf
            .evaluate(&make_vs_open(0.05, 2.0), 0.0, None)
            .unwrap()
            .strategy
            .get("call")
            .copied()
            .unwrap_or(0.0);
        let c3 = pf
            .evaluate(&make_vs_open(0.05, 3.0), 0.0, None)
            .unwrap()
            .strategy
            .get("call")
            .copied()
            .unwrap_or(0.0);
        let cu = pf
            .evaluate(&make_vs_open(0.05, 0.0), 0.0, None)
            .unwrap()
            .strategy
            .get("call")
            .copied()
            .unwrap_or(0.0);
        assert!(
            c0 > c1 && c1 > c2 && c2 > c3 && c3 > cu,
            "BB call must strictly tighten with cap: 0%={c0:.5}, 5%/1bb={c1:.5}, 5%/2bb={c2:.5}, 5%/3bb={c3:.5}, 5%/uncap={cu:.5}"
        );
    }

    fn hu_flop_srp_hero_ip(hero_hole: [&str; 2]) -> GameState {
        let mut seats = vec![
            SeatState::new(0, "hero", 97.5),
            SeatState::new(1, "villain", 97.5),
        ];
        seats[0].committed_total = 2.5;
        seats[1].committed_total = 2.5;
        let mut s = GameState::new(
            "range-cond-srp",
            Street::Flop,
            0,
            0,
            [hero_hole[0].into(), hero_hole[1].into()],
            vec!["As".into(), "Kd".into(), "7c".into()],
            seats,
        );
        s.actions = vec![
            ActionEvent {
                street: Street::Preflop,
                seat: 0,
                action: ActionType::Raise,
                amount: 2.5,
            },
            ActionEvent {
                street: Street::Preflop,
                seat: 1,
                action: ActionType::Call,
                amount: 2.5,
            },
        ];
        s
    }

    fn weighted_mean_preflop_score(r: &HandRange) -> f64 {
        let mut wsum = 0.0;
        let mut ssum = 0.0;
        for (&c, &w) in &r.weights {
            wsum += w;
            ssum += w * preflop_hand_score(c);
        }
        ssum / wsum
    }

    #[test]
    fn opponent_range_conditioning_tightens_nit_widens_station_and_preserves_gto() {
        let pf = PreflopEngine::default();
        let state = hu_flop_srp_hero_ip(["7h", "2d"]);
        let dead: std::collections::HashSet<u8> = state
            .board
            .iter()
            .map(|c| card_from_str(c).unwrap())
            .collect();
        let (gto_oop, gto_ip, _) = pf.estimate_postflop_hu_ranges(&state, &dead).unwrap();

        // 20% VPIP Nit (Villain is OOP): strictly tighter and stronger than GTO, Hero (IP) untouched.
        let nit = OpponentRangeProfile {
            hands_played: 150,
            vpip: 0.20,
            pfr: Some(0.09),
            three_bet: Some(0.09),
            rnr_p: 0.65,
        };
        let (nit_oop, nit_ip, _, nit_cond) = pf
            .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&nit))
            .unwrap();
        assert!(nit_cond);
        assert_eq!(nit_ip, gto_ip, "Hero's IP range must not be altered");
        assert!(
            nit_oop.total_combos() < gto_oop.total_combos() * 0.75,
            "Nit range must be strictly tighter: {} vs {}",
            nit_oop.total_combos(),
            gto_oop.total_combos()
        );
        assert!(
            weighted_mean_preflop_score(&nit_oop) > weighted_mean_preflop_score(&gto_oop) + 0.5,
            "Nit range must be strictly stronger on average"
        );
        // Never zero out valid combos, and keep top-percentile combos at full weight.
        assert_eq!(nit_oop.weights.len(), gto_oop.weights.len());
        assert!(nit_oop
            .weights
            .values()
            .all(|w| w.is_finite() && *w > 0.0 && *w <= 1.0));
        let top_combo = canonical_combo(card_from_str("7h").unwrap(), card_from_str("7s").unwrap());
        assert!(
            (nit_oop.weights[&top_combo] - gto_oop.weights[&top_combo]).abs() < 1e-12,
            "Top-percentile combo in BB_call_open should stay at full weight"
        );

        // 97% VPIP Calling Station (Villain is OOP): strictly wider and weaker than GTO.
        let station = OpponentRangeProfile {
            hands_played: 150,
            vpip: 0.97,
            pfr: Some(0.09),
            three_bet: Some(0.08),
            rnr_p: 0.65,
        };
        let (st_oop, st_ip, _, st_cond) = pf
            .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&station))
            .unwrap();
        assert!(st_cond);
        assert_eq!(st_ip, gto_ip, "Hero's IP range must not be altered");
        assert!(
            st_oop.total_combos() > gto_oop.total_combos() * 1.25,
            "Station range must be strictly wider: {} vs {}",
            st_oop.total_combos(),
            gto_oop.total_combos()
        );
        assert!(st_oop.weights.len() > gto_oop.weights.len());
        assert!(
            weighted_mean_preflop_score(&st_oop) < weighted_mean_preflop_score(&gto_oop) - 0.3,
            "Station range must be strictly weaker on average"
        );
        assert!(st_oop
            .weights
            .values()
            .all(|w| w.is_finite() && *w > 0.0 && *w <= 1.0));

        // Hero's off-range combo (7h2d) is always preserved in Hero's IP range.
        let hero_c = canonical_combo(card_from_str("7h").unwrap(), card_from_str("2d").unwrap());
        assert!(nit_ip.weights.get(&hero_c).copied().unwrap_or(0.0) >= 0.25);
        assert!(st_ip.weights.get(&hero_c).copied().unwrap_or(0.0) >= 0.25);

        // Balanced HU GTO profile (77% VPIP / 52% PFR / 15% 3-bet) -> ZERO distortion.
        let gto_prof = OpponentRangeProfile {
            hands_played: 300,
            vpip: 0.77,
            pfr: Some(0.52),
            three_bet: Some(0.15),
            rnr_p: 0.65,
        };
        let (g_oop, g_ip, _, g_cond) = pf
            .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&gto_prof))
            .unwrap();
        assert!(!g_cond);
        assert_eq!(g_oop, gto_oop);
        assert_eq!(g_ip, gto_ip);

        // rnr_p == 0 or hands < 30 -> ZERO distortion even for extreme Nit.
        let zero_p = OpponentRangeProfile { rnr_p: 0.0, ..nit };
        let (z_oop, z_ip, _, z_cond) = pf
            .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&zero_p))
            .unwrap();
        assert!(!z_cond);
        assert_eq!(z_oop, gto_oop);
        assert_eq!(z_ip, gto_ip);

        let small_n = OpponentRangeProfile {
            hands_played: 25,
            ..nit
        };
        let (s_oop, s_ip, _, s_cond) = pf
            .estimate_postflop_hu_ranges_conditioned(&state, &dead, Some(&small_n))
            .unwrap();
        assert!(!s_cond);
        assert_eq!(s_oop, gto_oop);
        assert_eq!(s_ip, gto_ip);
    }
}
