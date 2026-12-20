//! 3-level hierarchical Bayesian opponent modeler and Confidence-Scheduled
//! Restricted-Nash-Response (CS-RNR) gate (calibrated port of `src/poketext/modeling/opponent.py`).
//!
//! * Level 1: exact Dirichlet-Multinomial log-likelihood over 6 NLHE archetypes, parameterized
//!   by [`TableFormat`] (`HeadsUp`, `SixMax`, `FullRing`).
//! * Level 2: per-node Dirichlet posteriors blending the archetype-mixture prior with an
//!   adaptively weighted combination of cumulative and EWMA counts, paired with an anytime-valid
//!   Wilson radius computed at the **exact Kish effective sample size** of that blended estimator,
//!   KL / TV divergence vs. the format-appropriate GTO baseline, and a variance-stabilized
//!   Hellinger chi-squared EWMA-vs-cumulative drift test.
//! * Level 3: a bounded RNR weight `rnr_p in [0, p_max]`, damped under gear-shifts and capped by a
//!   KL budget.

use std::ops::Index;
use std::sync::Arc;

use poketext_core::schema::json_f64;
use poketext_core::{OpponentModel, PoketextError, Result};
use serde_json::{json, Map, Value};

use crate::db::{
    py_round, NodeCount, PlayerModelData, PoketextDb, SessionRow, SizingEvent, CANONICAL_NODES,
    SIZING_BUCKETS,
};

// ---------------------------------------------------------------------------
// Table format
// ---------------------------------------------------------------------------

/// Cash-game table format used to select format-appropriate archetype priors and GTO baselines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TableFormat {
    /// 2-handed / Heads-Up NLHE (`nlhe_hu`, `hu`, `2-max`).
    HeadsUp,
    /// 6-handed NLHE (`nlhe_6max`, `6-max`, default when table metadata is absent).
    #[default]
    SixMax,
    /// Full Ring / 8–10 handed NLHE (`nlhe_9max`, `full_ring`, `9-max`).
    FullRing,
}

impl TableFormat {
    /// Infer [`TableFormat`] from a `tables.game_type` string (safe default: [`TableFormat::SixMax`]).
    pub fn from_game_type(game_type: &str) -> Self {
        let t = game_type.trim().to_ascii_lowercase();
        if t.is_empty() {
            return TableFormat::SixMax;
        }
        if t == "hu"
            || t == "nlhe_hu"
            || t.ends_with("_hu")
            || t.contains("heads_up")
            || t.contains("heads-up")
            || t.contains("headsup")
            || t.contains("2max")
            || t.contains("2-max")
            || t.contains("2_max")
        {
            return TableFormat::HeadsUp;
        }
        if t == "fr"
            || t == "nlhe_fr"
            || t.ends_with("_fr")
            || t.contains("9max")
            || t.contains("9-max")
            || t.contains("9_max")
            || t.contains("8max")
            || t.contains("8-max")
            || t.contains("10max")
            || t.contains("10-max")
            || t.contains("full_ring")
            || t.contains("full-ring")
            || t.contains("fullring")
        {
            return TableFormat::FullRing;
        }
        TableFormat::SixMax
    }

    /// Canonical string identifier for JSON serialization.
    pub fn as_str(&self) -> &'static str {
        match self {
            TableFormat::HeadsUp => "heads_up",
            TableFormat::SixMax => "6max",
            TableFormat::FullRing => "full_ring",
        }
    }
}

// ---------------------------------------------------------------------------
// Constant tables
// ---------------------------------------------------------------------------

/// Canonical legal action groups per behavioral node (`NODE_ACTIONS`).
pub const NODE_ACTIONS: [(&str, &[&str]); 9] = [
    ("preflop_rfi", &["fold", "call", "raise"]),
    ("preflop_vs_open", &["fold", "call", "raise"]),
    ("preflop_vs_3bet", &["fold", "call", "raise"]),
    ("flop_cbet", &["check", "bet"]),
    ("flop_vs_cbet", &["fold", "call", "raise"]),
    ("turn_barrel", &["check", "bet"]),
    ("turn_vs_bet", &["fold", "call", "raise"]),
    ("river_bet", &["check", "bet"]),
    ("river_vs_bet", &["fold", "call", "raise"]),
];

const POSTFLOP_NODES: [&str; 6] = [
    "flop_cbet",
    "flop_vs_cbet",
    "turn_barrel",
    "turn_vs_bet",
    "river_bet",
    "river_vs_bet",
];

const FACING_BET_NODES: [&str; 6] = [
    "preflop_rfi",
    "preflop_vs_open",
    "preflop_vs_3bet",
    "flop_vs_cbet",
    "turn_vs_bet",
    "river_vs_bet",
];

pub const ARCHETYPE_NAMES: [&str; 6] =
    ["GTO_Reg", "TAG", "LAG", "Nit", "Loose_Passive", "Maniac"];

/// Lightly informative cash-game pool prior centered safely on GTO_Reg.
pub const ARCHETYPE_PRIORS: [(&str, f64); 6] = [
    ("GTO_Reg", 0.22),
    ("TAG", 0.20),
    ("LAG", 0.16),
    ("Nit", 0.14),
    ("Loose_Passive", 0.18),
    ("Maniac", 0.10),
];

type Probs = &'static [(&'static str, f64)];
pub type ArchetypeTable = [(&'static str, [(&'static str, Probs); 9]); 6];

macro_rules! three {
    ($f:expr, $c:expr, $r:expr) => {
        &[("fold", $f), ("call", $c), ("raise", $r)]
    };
}
macro_rules! two {
    ($c:expr, $b:expr) => {
        &[("check", $c), ("bet", $b)]
    };
}

/// Calibrated 6-max NLHE cash-game action distributions for all 9 canonical nodes, per archetype
/// (average across UTG/HJ/CO/BTN/SB/BB; also kept as `ARCHETYPES` for Python-spec compatibility).
pub const ARCHETYPES: ArchetypeTable = [
    (
        "GTO_Reg",
        [
            ("preflop_rfi", three!(0.68, 0.04, 0.28)),
            ("preflop_vs_open", three!(0.56, 0.32, 0.12)),
            ("preflop_vs_3bet", three!(0.52, 0.34, 0.14)),
            ("flop_cbet", two!(0.45, 0.55)),
            ("flop_vs_cbet", three!(0.38, 0.48, 0.14)),
            ("turn_barrel", two!(0.48, 0.52)),
            ("turn_vs_bet", three!(0.40, 0.48, 0.12)),
            ("river_bet", two!(0.56, 0.44)),
            ("river_vs_bet", three!(0.44, 0.46, 0.10)),
        ],
    ),
    (
        "TAG",
        [
            ("preflop_rfi", three!(0.76, 0.02, 0.22)),
            ("preflop_vs_open", three!(0.68, 0.24, 0.08)),
            ("preflop_vs_3bet", three!(0.62, 0.27, 0.11)),
            ("flop_cbet", two!(0.34, 0.66)),
            ("flop_vs_cbet", three!(0.48, 0.44, 0.08)),
            ("turn_barrel", two!(0.44, 0.56)),
            ("turn_vs_bet", three!(0.50, 0.42, 0.08)),
            ("river_bet", two!(0.58, 0.42)),
            ("river_vs_bet", three!(0.54, 0.40, 0.06)),
        ],
    ),
    (
        "LAG",
        [
            ("preflop_rfi", three!(0.56, 0.06, 0.38)),
            ("preflop_vs_open", three!(0.42, 0.39, 0.19)),
            ("preflop_vs_3bet", three!(0.40, 0.39, 0.21)),
            ("flop_cbet", two!(0.26, 0.74)),
            ("flop_vs_cbet", three!(0.29, 0.49, 0.22)),
            ("turn_barrel", two!(0.32, 0.68)),
            ("turn_vs_bet", three!(0.32, 0.49, 0.19)),
            ("river_bet", two!(0.40, 0.60)),
            ("river_vs_bet", three!(0.36, 0.48, 0.16)),
        ],
    ),
    (
        "Nit",
        [
            ("preflop_rfi", three!(0.84, 0.02, 0.14)),
            ("preflop_vs_open", three!(0.79, 0.16, 0.05)),
            ("preflop_vs_3bet", three!(0.75, 0.18, 0.07)),
            ("flop_cbet", two!(0.55, 0.45)),
            ("flop_vs_cbet", three!(0.64, 0.30, 0.06)),
            ("turn_barrel", two!(0.64, 0.36)),
            ("turn_vs_bet", three!(0.66, 0.29, 0.05)),
            ("river_bet", two!(0.72, 0.28)),
            ("river_vs_bet", three!(0.70, 0.26, 0.04)),
        ],
    ),
    (
        "Loose_Passive",
        [
            ("preflop_rfi", three!(0.42, 0.44, 0.14)),
            ("preflop_vs_open", three!(0.32, 0.64, 0.04)),
            ("preflop_vs_3bet", three!(0.35, 0.61, 0.04)),
            ("flop_cbet", two!(0.68, 0.32)),
            ("flop_vs_cbet", three!(0.24, 0.71, 0.05)),
            ("turn_barrel", two!(0.72, 0.28)),
            ("turn_vs_bet", three!(0.26, 0.70, 0.04)),
            ("river_bet", two!(0.76, 0.24)),
            ("river_vs_bet", three!(0.28, 0.69, 0.03)),
        ],
    ),
    (
        "Maniac",
        [
            ("preflop_rfi", three!(0.28, 0.10, 0.62)),
            ("preflop_vs_open", three!(0.24, 0.44, 0.32)),
            ("preflop_vs_3bet", three!(0.22, 0.42, 0.36)),
            ("flop_cbet", two!(0.15, 0.85)),
            ("flop_vs_cbet", three!(0.17, 0.46, 0.37)),
            ("turn_barrel", two!(0.20, 0.80)),
            ("turn_vs_bet", three!(0.18, 0.48, 0.34)),
            ("river_bet", two!(0.26, 0.74)),
            ("river_vs_bet", three!(0.22, 0.48, 0.30)),
        ],
    ),
];

/// Alias for 6-max archetype priors.
pub const ARCHETYPES_6MAX: ArchetypeTable = ARCHETYPES;

/// Calibrated Heads-Up (2-max, 100bb) NLHE archetype distributions grounded in solver fundamentals.
///
/// Rationale (HU 100bb):
/// - `GTO_Reg`: BTN opens ~83% (82% raise / 1% limp / 17% fold); BB defends ~70% vs 2.5x open
///   (55% call / 15% 3-bet / 30% fold) -> ~77% overall VPIP, ~52% overall PFR.
///   BTN defends ~53% vs BB 3-bet (44% call / 9% 4-bet / 47% fold).
///   Unopened postflop nodes (`flop_cbet`, `turn_barrel`, `river_bet`) in `classify_node_key`
///   aggregate BOTH OOP checks to the IP aggressor (~90% check) and IP/aggressor bets (~50% flop,
///   ~30% turn, ~26% river). Since ~1.90 unopened decisions occur per street (`1.0 OOP + 0.90 IP`),
///   the exact aggregate equilibrium bet rates are ~29% flop, ~19% turn, and ~19% river.
///   Facing bets, wide HU ranges defend near solver MDF (~36% flop / 52% turn / 58% river fold
///   given larger turn/river bet sizings).
/// - `TAG`: Tighter than HU GTO (~58% BTN VPIP / 54% RFI, ~54% BB defend / 14% 3-bet) with
///   higher postflop c-betting (~54%) and tighter facing-bet defense.
/// - `LAG`: Wider/more aggressive than HU GTO (~90% BTN VPIP / 85% RFI, 30% 3-bet, 58% c-bet,
///   24% flop raise).
/// - `Nit`: Extremely tight preflop for HU (~28% BTN VPIP / 22% RFI, ~26% BB defend); because
///   only a narrow top-range enters postflop, fold-to-3bet (~48%) and postflop fold (~46-52%)
///   are moderate rather than extreme, with very low postflop raising (~5-7%).
/// - `Loose_Passive`: Wide limping/calling station (~86% BTN VPIP with 64% limp, 80% BB call /
///   6% 3-bet), passive postflop (~12-22% unopened bet) and sticky facing bets (~16-20% fold,
///   77-79% call).
/// - `Maniac`: Hyper-aggressive (~96% BTN VPIP / 85% RFI, 44% 3-bet, 38% 4-bet, 74% flop bet,
///   40% flop raise vs c-bet).
pub const ARCHETYPES_HU: ArchetypeTable = [
    (
        "GTO_Reg",
        [
            ("preflop_rfi", three!(0.17, 0.01, 0.82)),
            ("preflop_vs_open", three!(0.30, 0.55, 0.15)),
            ("preflop_vs_3bet", three!(0.47, 0.44, 0.09)),
            ("flop_cbet", two!(0.71, 0.29)),
            ("flop_vs_cbet", three!(0.36, 0.47, 0.17)),
            ("turn_barrel", two!(0.81, 0.19)),
            ("turn_vs_bet", three!(0.52, 0.36, 0.12)),
            ("river_bet", two!(0.81, 0.19)),
            ("river_vs_bet", three!(0.58, 0.34, 0.08)),
        ],
    ),
    (
        "TAG",
        [
            ("preflop_rfi", three!(0.42, 0.04, 0.54)),
            ("preflop_vs_open", three!(0.46, 0.40, 0.14)),
            ("preflop_vs_3bet", three!(0.54, 0.34, 0.12)),
            ("flop_cbet", two!(0.46, 0.54)),
            ("flop_vs_cbet", three!(0.42, 0.48, 0.10)),
            ("turn_barrel", two!(0.50, 0.50)),
            ("turn_vs_bet", three!(0.44, 0.47, 0.09)),
            ("river_bet", two!(0.56, 0.44)),
            ("river_vs_bet", three!(0.48, 0.45, 0.07)),
        ],
    ),
    (
        "LAG",
        [
            ("preflop_rfi", three!(0.10, 0.05, 0.85)),
            ("preflop_vs_open", three!(0.16, 0.54, 0.30)),
            ("preflop_vs_3bet", three!(0.34, 0.44, 0.22)),
            ("flop_cbet", two!(0.42, 0.58)),
            ("flop_vs_cbet", three!(0.26, 0.50, 0.24)),
            ("turn_barrel", two!(0.44, 0.56)),
            ("turn_vs_bet", three!(0.28, 0.50, 0.22)),
            ("river_bet", two!(0.48, 0.52)),
            ("river_vs_bet", three!(0.32, 0.48, 0.20)),
        ],
    ),
    (
        "Nit",
        [
            ("preflop_rfi", three!(0.72, 0.06, 0.22)),
            ("preflop_vs_open", three!(0.74, 0.19, 0.07)),
            ("preflop_vs_3bet", three!(0.48, 0.42, 0.10)),
            ("flop_cbet", two!(0.58, 0.42)),
            ("flop_vs_cbet", three!(0.46, 0.47, 0.07)),
            ("turn_barrel", two!(0.64, 0.36)),
            ("turn_vs_bet", three!(0.48, 0.46, 0.06)),
            ("river_bet", two!(0.68, 0.32)),
            ("river_vs_bet", three!(0.52, 0.43, 0.05)),
        ],
    ),
    (
        "Loose_Passive",
        [
            ("preflop_rfi", three!(0.14, 0.64, 0.22)),
            ("preflop_vs_open", three!(0.14, 0.80, 0.06)),
            ("preflop_vs_3bet", three!(0.22, 0.74, 0.04)),
            ("flop_cbet", two!(0.78, 0.22)),
            ("flop_vs_cbet", three!(0.16, 0.79, 0.05)),
            ("turn_barrel", two!(0.86, 0.14)),
            ("turn_vs_bet", three!(0.18, 0.78, 0.04)),
            ("river_bet", two!(0.88, 0.12)),
            ("river_vs_bet", three!(0.20, 0.77, 0.03)),
        ],
    ),
    (
        "Maniac",
        [
            ("preflop_rfi", three!(0.04, 0.11, 0.85)),
            ("preflop_vs_open", three!(0.08, 0.48, 0.44)),
            ("preflop_vs_3bet", three!(0.14, 0.48, 0.38)),
            ("flop_cbet", two!(0.26, 0.74)),
            ("flop_vs_cbet", three!(0.12, 0.48, 0.40)),
            ("turn_barrel", two!(0.30, 0.70)),
            ("turn_vs_bet", three!(0.14, 0.48, 0.38)),
            ("river_bet", two!(0.34, 0.66)),
            ("river_vs_bet", three!(0.18, 0.48, 0.34)),
        ],
    ),
];

/// Calibrated Full Ring (9-max, 100bb) NLHE archetype distributions.
///
/// Rationale (9-max 100bb): Adding 3 early positions (UTG/UTG+1/MP1, ~11-15% RFI) tightens
/// seat-averaged RFI by ~6-7pp relative to 6-max (`GTO_Reg` 21% RFI, 9% 3-bet) and tightens
/// defense facing earlier-position opens (`preflop_vs_open` fold 64%) and tighter postflop ranges.
pub const ARCHETYPES_FULL_RING: ArchetypeTable = [
    (
        "GTO_Reg",
        [
            ("preflop_rfi", three!(0.76, 0.03, 0.21)),
            ("preflop_vs_open", three!(0.64, 0.27, 0.09)),
            ("preflop_vs_3bet", three!(0.56, 0.32, 0.12)),
            ("flop_cbet", two!(0.44, 0.56)),
            ("flop_vs_cbet", three!(0.42, 0.46, 0.12)),
            ("turn_barrel", two!(0.48, 0.52)),
            ("turn_vs_bet", three!(0.43, 0.46, 0.11)),
            ("river_bet", two!(0.57, 0.43)),
            ("river_vs_bet", three!(0.46, 0.45, 0.09)),
        ],
    ),
    (
        "TAG",
        [
            ("preflop_rfi", three!(0.82, 0.02, 0.16)),
            ("preflop_vs_open", three!(0.74, 0.20, 0.06)),
            ("preflop_vs_3bet", three!(0.65, 0.26, 0.09)),
            ("flop_cbet", two!(0.35, 0.65)),
            ("flop_vs_cbet", three!(0.50, 0.43, 0.07)),
            ("turn_barrel", two!(0.45, 0.55)),
            ("turn_vs_bet", three!(0.52, 0.41, 0.07)),
            ("river_bet", two!(0.60, 0.40)),
            ("river_vs_bet", three!(0.56, 0.39, 0.05)),
        ],
    ),
    (
        "LAG",
        [
            ("preflop_rfi", three!(0.65, 0.06, 0.29)),
            ("preflop_vs_open", three!(0.50, 0.35, 0.15)),
            ("preflop_vs_3bet", three!(0.44, 0.37, 0.19)),
            ("flop_cbet", two!(0.28, 0.72)),
            ("flop_vs_cbet", three!(0.32, 0.48, 0.20)),
            ("turn_barrel", two!(0.34, 0.66)),
            ("turn_vs_bet", three!(0.35, 0.48, 0.17)),
            ("river_bet", two!(0.42, 0.58)),
            ("river_vs_bet", three!(0.38, 0.47, 0.15)),
        ],
    ),
    (
        "Nit",
        [
            ("preflop_rfi", three!(0.88, 0.02, 0.10)),
            ("preflop_vs_open", three!(0.83, 0.13, 0.04)),
            ("preflop_vs_3bet", three!(0.78, 0.16, 0.06)),
            ("flop_cbet", two!(0.56, 0.44)),
            ("flop_vs_cbet", three!(0.66, 0.29, 0.05)),
            ("turn_barrel", two!(0.66, 0.34)),
            ("turn_vs_bet", three!(0.68, 0.28, 0.04)),
            ("river_bet", two!(0.74, 0.26)),
            ("river_vs_bet", three!(0.72, 0.25, 0.03)),
        ],
    ),
    (
        "Loose_Passive",
        [
            ("preflop_rfi", three!(0.51, 0.38, 0.11)),
            ("preflop_vs_open", three!(0.38, 0.59, 0.03)),
            ("preflop_vs_3bet", three!(0.40, 0.57, 0.03)),
            ("flop_cbet", two!(0.70, 0.30)),
            ("flop_vs_cbet", three!(0.26, 0.70, 0.04)),
            ("turn_barrel", two!(0.74, 0.26)),
            ("turn_vs_bet", three!(0.28, 0.68, 0.04)),
            ("river_bet", two!(0.78, 0.22)),
            ("river_vs_bet", three!(0.30, 0.67, 0.03)),
        ],
    ),
    (
        "Maniac",
        [
            ("preflop_rfi", three!(0.38, 0.10, 0.52)),
            ("preflop_vs_open", three!(0.30, 0.43, 0.27)),
            ("preflop_vs_3bet", three!(0.26, 0.42, 0.32)),
            ("flop_cbet", two!(0.17, 0.83)),
            ("flop_vs_cbet", three!(0.19, 0.47, 0.34)),
            ("turn_barrel", two!(0.22, 0.78)),
            ("turn_vs_bet", three!(0.20, 0.48, 0.32)),
            ("river_bet", two!(0.28, 0.72)),
            ("river_vs_bet", three!(0.24, 0.48, 0.28)),
        ],
    ),
];

/// Legal action groups of a node (`NODE_ACTIONS[node_key]`).
pub fn node_actions(node_key: &str) -> Option<&'static [&'static str]> {
    NODE_ACTIONS.iter().find(|(k, _)| *k == node_key).map(|(_, v)| *v)
}

/// Archetype table for a given [`TableFormat`].
pub fn archetypes_for_format(format: TableFormat) -> &'static ArchetypeTable {
    match format {
        TableFormat::HeadsUp => &ARCHETYPES_HU,
        TableFormat::SixMax => &ARCHETYPES_6MAX,
        TableFormat::FullRing => &ARCHETYPES_FULL_RING,
    }
}

/// `ARCHETYPES[arch][node_key]` for a specific [`TableFormat`].
pub fn archetype_node_for_format(
    format: TableFormat,
    arch: &str,
    node_key: &str,
) -> Option<&'static [(&'static str, f64)]> {
    let table = archetypes_for_format(format);
    let (_, nodes) = table.iter().find(|(a, _)| *a == arch)?;
    nodes.iter().find(|(k, _)| *k == node_key).map(|(_, p)| *p)
}

/// `ARCHETYPES[arch][node_key]` (6-max default) as (action, probability) pairs.
pub fn archetype_node(arch: &str, node_key: &str) -> Option<&'static [(&'static str, f64)]> {
    archetype_node_for_format(TableFormat::SixMax, arch, node_key)
}

/// `ARCHETYPE_PRIORS[arch]`.
pub fn archetype_prior(arch: &str) -> f64 {
    ARCHETYPE_PRIORS
        .iter()
        .find(|(a, _)| *a == arch)
        .map(|(_, p)| *p)
        .unwrap_or(0.0)
}

/// `GTO_BASELINE[node_key]` for a specific [`TableFormat`].
pub fn gto_baseline_for_format(format: TableFormat, node_key: &str) -> Option<Dist> {
    archetype_node_for_format(format, "GTO_Reg", node_key).map(|p| Dist(p.to_vec()))
}

/// `GTO_BASELINE[node_key]` (6-max default, `= ARCHETYPES["GTO_Reg"][node_key]`).
pub fn gto_baseline(node_key: &str) -> Option<Dist> {
    gto_baseline_for_format(TableFormat::SixMax, node_key)
}

// ---------------------------------------------------------------------------
// Ordered action -> probability / count map
// ---------------------------------------------------------------------------

/// Insertion-ordered `{action: value}` map (Python dict of floats).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Dist(pub Vec<(&'static str, f64)>);

impl Dist {
    pub fn zeros(actions: &[&'static str]) -> Self {
        Dist(actions.iter().map(|a| (*a, 0.0)).collect())
    }

    /// `d.get(action, 0.0)`.
    pub fn get(&self, action: &str) -> f64 {
        self.try_get(action).unwrap_or(0.0)
    }

    pub fn try_get(&self, action: &str) -> Option<f64> {
        self.0.iter().find(|(a, _)| *a == action).map(|(_, v)| *v)
    }

    fn slot(&mut self, action: &str) -> Option<&mut f64> {
        self.0.iter_mut().find(|(a, _)| *a == action).map(|(_, v)| v)
    }

    pub fn sum(&self) -> f64 {
        self.0.iter().map(|(_, v)| *v).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'static str, f64)> + '_ {
        self.0.iter().copied()
    }

    /// `{k: round(v, digits)}` as a JSON object.
    pub fn to_value(&self, digits: usize) -> Value {
        let mut m = Map::new();
        for (k, v) in &self.0 {
            m.insert((*k).to_string(), json_f64(py_round(*v, digits)));
        }
        Value::Object(m)
    }
}

impl Index<&str> for Dist {
    type Output = f64;
    fn index(&self, action: &str) -> &f64 {
        self.0
            .iter()
            .find(|(a, _)| *a == action)
            .map(|(_, v)| v)
            .unwrap_or_else(|| panic!("KeyError: '{action}'"))
    }
}

// ---------------------------------------------------------------------------
// Result structs (Python dataclasses)
// ---------------------------------------------------------------------------

/// Level-2 Dirichlet-Multinomial posterior and uncertainty diagnostics for one node.
#[derive(Debug, Clone, PartialEq)]
pub struct NodePosterior {
    pub node_key: &'static str,
    pub prior: Dist,
    pub posterior: Dist,
    pub cumulative: Dist,
    pub ewma: Dist,
    pub gto_reference: Dist,
    pub n_total: f64,
    pub n_ewma: f64,
    pub ci95_radius: f64,
    pub kl_divergence: f64,
    pub tv_distance: f64,
    pub drift_score: f64,
}

impl NodePosterior {
    pub fn to_value(&self) -> Value {
        json!({
            "node_key": self.node_key,
            "prior": self.prior.to_value(6),
            "posterior": self.posterior.to_value(6),
            "cumulative": self.cumulative.to_value(6),
            "ewma": self.ewma.to_value(6),
            "gto_reference": self.gto_reference.to_value(6),
            "n_total": json_f64(py_round(self.n_total, 4)),
            "n_ewma": json_f64(py_round(self.n_ewma, 4)),
            "ci95_radius": json_f64(py_round(self.ci95_radius, 6)),
            "kl_divergence": json_f64(py_round(self.kl_divergence, 6)),
            "tv_distance": json_f64(py_round(self.tv_distance, 6)),
            "drift_score": json_f64(py_round(self.drift_score, 6)),
        })
    }
}

/// Showdown-censoring-aware summary of bet-sizing strength correlation.
#[derive(Debug, Clone, PartialEq)]
pub struct SizingTellSummary {
    pub sizing_bucket: String,
    pub total_bets: i64,
    pub shown_count: i64,
    pub censored_count: i64,
    pub censoring_rate: f64,
    pub avg_shown_strength: Option<f64>,
    pub censoring_adjusted_strength: Option<f64>,
    pub tell_flag: Option<&'static str>,
}

impl SizingTellSummary {
    pub fn to_value(&self) -> Value {
        let opt = |x: Option<f64>| match x {
            None => Value::Null,
            Some(v) => json_f64(py_round(v, 6)),
        };
        json!({
            "sizing_bucket": self.sizing_bucket,
            "total_bets": self.total_bets,
            "shown_count": self.shown_count,
            "censored_count": self.censored_count,
            "censoring_rate": json_f64(py_round(self.censoring_rate, 6)),
            "avg_shown_strength": opt(self.avg_shown_strength),
            "censoring_adjusted_strength": opt(self.censoring_adjusted_strength),
            "tell_flag": self.tell_flag,
        })
    }
}

/// Level-3 Confidence-Scheduled Restricted Nash Response control output.
#[derive(Debug, Clone, PartialEq)]
pub struct RnrGuidance {
    pub player_id: String,
    pub node_key: String,
    pub rnr_p: f64,
    pub villain_posterior: Dist,
    pub gto_reference: Dist,
    pub dominant_archetype: &'static str,
    pub confidence_gap: f64,
    pub drift_alert: Option<&'static str>,
    pub reason: String,
}

impl RnrGuidance {
    pub fn to_value(&self) -> Value {
        json!({
            "player_id": self.player_id,
            "node_key": self.node_key,
            "rnr_p": json_f64(py_round(self.rnr_p, 6)),
            "villain_posterior": self.villain_posterior.to_value(6),
            "gto_reference": self.gto_reference.to_value(6),
            "dominant_archetype": self.dominant_archetype,
            "confidence_gap": json_f64(py_round(self.confidence_gap, 6)),
            "drift_alert": self.drift_alert,
            "reason": self.reason,
        })
    }
}

/// Complete 3-level Bayesian behavioral profile for a tracked opponent.
#[derive(Debug, Clone, PartialEq)]
pub struct OpponentProfile {
    pub player_id: String,
    pub hands_played: i64,
    pub archetype_probs: Dist,
    pub dominant_archetype: &'static str,
    pub archetype_confidence: f64,
    /// In `CANONICAL_NODES` order.
    pub node_posteriors: Vec<NodePosterior>,
    pub hud_stats: Dist,
    /// In `SIZING_BUCKETS` order.
    pub sizing_tells: Vec<SizingTellSummary>,
    pub drift_alert: Option<&'static str>,
    pub max_drift_score: f64,
    pub session_net_bb: f64,
    pub recent_net_bb_ewma: f64,
    pub big_pots_lost: i64,
    pub avg_decision_ms: f64,
    pub table_format: TableFormat,
}

impl OpponentProfile {
    pub fn node(&self, node_key: &str) -> Option<&NodePosterior> {
        self.node_posteriors.iter().find(|n| n.node_key == node_key)
    }

    pub fn sizing_tell(&self, bucket: &str) -> Option<&SizingTellSummary> {
        self.sizing_tells.iter().find(|s| s.sizing_bucket == bucket)
    }

    pub fn to_value(&self) -> Value {
        let mut nodes = Map::new();
        for n in &self.node_posteriors {
            nodes.insert(n.node_key.to_string(), n.to_value());
        }
        let mut tells = Map::new();
        for s in &self.sizing_tells {
            tells.insert(s.sizing_bucket.clone(), s.to_value());
        }
        json!({
            "player_id": self.player_id,
            "hands_played": self.hands_played,
            "archetype_probs": self.archetype_probs.to_value(6),
            "dominant_archetype": self.dominant_archetype,
            "archetype_confidence": json_f64(py_round(self.archetype_confidence, 6)),
            "node_posteriors": Value::Object(nodes),
            "hud_stats": self.hud_stats.to_value(6),
            "sizing_tells": Value::Object(tells),
            "drift_alert": self.drift_alert,
            "max_drift_score": json_f64(py_round(self.max_drift_score, 6)),
            "session_net_bb": json_f64(py_round(self.session_net_bb, 4)),
            "recent_net_bb_ewma": json_f64(py_round(self.recent_net_bb_ewma, 4)),
            "big_pots_lost": self.big_pots_lost,
            "avg_decision_ms": json_f64(py_round(self.avg_decision_ms, 3)),
            "table_format": self.table_format.as_str(),
        })
    }
}

// ---------------------------------------------------------------------------
// Math helpers
// ---------------------------------------------------------------------------

fn kl_divergence(p: &Dist, q: &Dist, actions: &[&'static str]) -> f64 {
    let eps: f64 = 1e-12;
    let mut p_arr = [0.0f64; 4];
    let mut q_arr = [0.0f64; 4];
    let n = actions.len();
    let mut ps = 0.0;
    let mut qs = 0.0;
    for (i, a) in actions.iter().enumerate() {
        p_arr[i] = eps.max(p.get(a));
        q_arr[i] = eps.max(q.get(a));
        ps += p_arr[i];
        qs += q_arr[i];
    }
    let mut kl = 0.0;
    for i in 0..n {
        let pi = p_arr[i] / ps;
        let qi = q_arr[i] / qs;
        kl += pi * (pi / qi).ln();
    }
    kl.max(0.0)
}

fn l1_distance(p: &Dist, q: &Dist, actions: &[&'static str]) -> f64 {
    actions.iter().map(|a| (p.get(a) - q.get(a)).abs()).sum()
}

fn tv_distance(p: &Dist, q: &Dist, actions: &[&'static str]) -> f64 {
    0.5 * l1_distance(p, q, actions)
}

/// Anytime-valid Wilson score confidence radius (iterated-log inflated z, exact center shift),
/// clipped by an anytime-valid Hoeffding bound so the radius stays in [0, 1].
fn anytime_wilson_radius(posterior: &Dist, actions: &[&'static str], n_eff: f64) -> f64 {
    if n_eff <= 0.0 {
        return 1.0;
    }
    // z^2 = z_{0.975}^2 + 1.5 * ln(1 + ln(1 + n_eff))
    let z2 = 3.841458820694124 + 1.5 * (1.0 + (1.0 + n_eff).ln()).ln();
    let z = z2.sqrt();
    let denom = 1.0 + z2 / n_eff;

    let mut worst = 0.0f64;
    for a in actions {
        let p = posterior.get(a).clamp(0.0, 1.0);
        let center = (p + z2 / (2.0 * n_eff)) / denom;
        let half_width =
            (z * ((p * (1.0 - p)) / n_eff + z2 / (4.0 * n_eff * n_eff)).sqrt()) / denom;
        let radius_a = (p - center).abs() + half_width;
        if radius_a > worst {
            worst = radius_a;
        }
    }

    let hoeffding_av =
        (((40.0f64).ln() + (1.0 + (1.0 + n_eff).ln()).ln()) / (2.0 * n_eff)).sqrt();
    1.0f64.min(worst.min(hoeffding_av))
}

/// Exact sum of squared EWMA weights S2 = sum_{k=0}^{n-1} lambda^{2k} from n_ewma = sum lambda^k,
/// plus the variance-stabilized Hellinger chi-squared EWMA-vs-cumulative drift statistic.
///
/// Derivation:
///   n_ewma = (1 - lambda^n) / (1 - lambda)  =>  lambda^n = 1 - (1 - lambda) * n_ewma
///   S2 = (1 - lambda^{2n}) / (1 - lambda^2) = n_ewma * (2 - (1 - lambda) * n_ewma) / (1 + lambda)
///   n_kish_ewma = n_ewma^2 / S2
///   Var(p_ewma_a - p_cum_a) = p_a (1 - p_a) * (1 / n_kish_ewma - 1 / n_total)
///   4 * sum_a (sqrt(p_ewma_a) - sqrt(p_cum_a))^2 / v_diff  ~  chi^2_{K-1} under stationarity.
fn ewma_s2_and_drift_chi2(
    ewma_dist: &Dist,
    cumulative: &Dist,
    actions: &[&'static str],
    n_total: f64,
    n_ewma: f64,
    lambda: f64,
) -> (f64, f64) {
    if n_total <= 0.0 || n_ewma <= 0.0 {
        return (0.0, 0.0);
    }
    let s2_raw = n_ewma * (2.0 - (1.0 - lambda) * n_ewma) / (1.0 + lambda);
    let s2_min = (n_ewma * n_ewma) / n_total.max(1.0);
    let s2 = s2_raw.clamp(s2_min, n_ewma);
    let n_kish_ewma = (n_ewma * n_ewma) / s2;
    let v_diff = (1.0 / n_kish_ewma - 1.0 / n_total).max(0.0);
    if v_diff <= 1e-9 {
        return (s2, 0.0);
    }
    let h2: f64 = actions
        .iter()
        .map(|a| {
            let d = ewma_dist.get(a).max(0.0).sqrt() - cumulative.get(a).max(0.0).sqrt();
            d * d
        })
        .sum();
    (s2, 4.0 * h2 / v_diff)
}

/// Exact upper-tail p-value for chi-squared with df in {1, 2}.
fn chi2_p_value(chi2: f64, df: usize) -> f64 {
    if chi2 <= 0.0 {
        return 1.0;
    }
    match df {
        1 => libm::erfc((chi2 * 0.5).sqrt()),
        2 => (-0.5 * chi2).exp(),
        _ => {
            let d = df as f64;
            let term = 2.0 / (9.0 * d);
            let z = ((chi2 / d).cbrt() - (1.0 - term)) / term.sqrt();
            0.5 * libm::erfc(z / std::f64::consts::SQRT_2)
        }
    }
}

fn lgamma(x: f64) -> f64 {
    libm::lgamma(x)
}

type NodeCounts = (Dist, Dist);

fn node_index(node_key: &str) -> Option<usize> {
    CANONICAL_NODES.iter().position(|k| *k == node_key)
}

// ---------------------------------------------------------------------------
// Modeler
// ---------------------------------------------------------------------------

/// 3-Level Hierarchical Bayesian Opponent Modeler with Confidence-Scheduled RNR.
pub struct OpponentModeler {
    db: Arc<PoketextDb>,
    pub prior_strength: f64,
    pub p_max: f64,
    pub kl_budget: f64,
    pub archetype_concentration: f64,
    pub default_format: TableFormat,
}

impl OpponentModeler {
    /// Defaults: prior_strength 18.0, p_max 0.65, kl_budget 0.25, archetype_concentration 60.0,
    /// default_format `TableFormat::SixMax` (overridden automatically when DB table metadata
    /// specifies a player's table format, e.g. `nlhe_hu` or `nlhe_9max`).
    pub fn new(db: Arc<PoketextDb>) -> Self {
        OpponentModeler {
            db,
            prior_strength: 18.0,
            p_max: 0.65,
            kl_budget: 0.25,
            archetype_concentration: 60.0,
            default_format: TableFormat::SixMax,
        }
    }

    pub fn with_params(
        db: Arc<PoketextDb>,
        prior_strength: f64,
        p_max: f64,
        kl_budget: f64,
        archetype_concentration: f64,
    ) -> Result<Self> {
        if prior_strength <= 0.0 {
            return Err(PoketextError::invalid("prior_strength must be positive"));
        }
        if !(0.0..=1.0).contains(&p_max) {
            return Err(PoketextError::invalid("p_max must be in [0, 1]"));
        }
        if kl_budget < 0.0 {
            return Err(PoketextError::invalid("kl_budget must be non-negative"));
        }
        if archetype_concentration <= 0.0 {
            return Err(PoketextError::invalid("archetype_concentration must be positive"));
        }
        Ok(OpponentModeler {
            db,
            prior_strength,
            p_max,
            kl_budget,
            archetype_concentration,
            default_format: TableFormat::SixMax,
        })
    }

    /// Override the fallback [`TableFormat`] used when a player has no table metadata in the DB.
    pub fn with_default_format(mut self, format: TableFormat) -> Self {
        self.default_format = format;
        self
    }

    pub fn db(&self) -> &Arc<PoketextDb> {
        &self.db
    }

    fn resolve_format(&self, game_type: Option<&str>) -> TableFormat {
        match game_type {
            Some(gt) if !gt.trim().is_empty() => TableFormat::from_game_type(gt),
            _ => self.default_format,
        }
    }

    fn extract_node_counts_from(
        node_stats: &[(String, Vec<(String, NodeCount)>)],
        node_key: &str,
    ) -> NodeCounts {
        let actions = node_actions(node_key).unwrap_or(&[]);
        let mut totals = Dist::zeros(actions);
        let mut ewmas = Dist::zeros(actions);
        let has = |d: &Dist, a: &str| d.try_get(a).is_some();

        let entries = node_stats
            .iter()
            .find(|(k, _)| k == node_key)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[]);

        for (ag, vals) in entries {
            let mut target: &str = ag.as_str();
            if !has(&totals, target) {
                // Gracefully map bet <-> raise if caller logged aggressive synonym.
                if target == "bet" && has(&totals, "raise") {
                    target = "raise";
                } else if target == "raise" && has(&totals, "bet") {
                    target = "bet";
                } else if target == "check" && has(&totals, "call") {
                    target = "call";
                } else {
                    continue;
                }
            }
            if let Some(s) = totals.slot(target) {
                *s += vals.count_total.max(0.0);
            }
            if let Some(s) = ewmas.slot(target) {
                *s += vals.count_ewma.max(0.0);
            }
        }
        (totals, ewmas)
    }

    /// Level 1: exact Dirichlet-Multinomial log-likelihood over all observed canonical nodes.
    fn compute_archetype_posteriors(
        &self,
        node_counts: &[NodeCounts],
        format: TableFormat,
    ) -> (Dist, &'static str) {
        let kappa = self.archetype_concentration;
        let table = archetypes_for_format(format);
        let mut log_posts = [0.0f64; 6];

        for (arch_idx, &(arch, ref nodes)) in table.iter().enumerate() {
            let mut ll = (1e-12f64.max(archetype_prior(arch))).ln();
            for (i, node_key) in CANONICAL_NODES.iter().enumerate() {
                let totals = &node_counts[i].0;
                let n_node = totals.sum();
                if n_node <= 0.0 {
                    continue;
                }
                let theta = nodes[i].1;
                let actions = node_actions(node_key).unwrap_or(&[]);
                // Exact Dirichlet-Multinomial marginal log-likelihood (Polya distribution),
                // omitting the data-only multinomial coefficient that cancels across archetypes.
                ll += lgamma(kappa) - lgamma(kappa + n_node);
                for (a_idx, a) in actions.iter().enumerate() {
                    let c_a = totals.get(a);
                    if c_a > 0.0 {
                        let th = theta[a_idx].1;
                        let alpha_a = 1e-6f64.max(kappa * th);
                        ll += lgamma(alpha_a + c_a) - lgamma(alpha_a);
                    }
                }
            }
            log_posts[arch_idx] = ll;
        }

        let max_ll = log_posts.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let mut unnorm = [0.0f64; 6];
        let mut z = 0.0;
        for i in 0..6 {
            unnorm[i] = (log_posts[i] - max_ll).exp();
            z += unnorm[i];
        }
        let probs = Dist(
            ARCHETYPE_NAMES
                .iter()
                .zip(&unnorm)
                .map(|(a, v)| (*a, v / z))
                .collect(),
        );
        // max(ARCHETYPE_NAMES, key=lambda a: (probs[a], a == "GTO_Reg")): first maximal element wins.
        let mut dominant = ARCHETYPE_NAMES[0];
        let mut best = (probs[dominant], dominant == "GTO_Reg");
        for a in ARCHETYPE_NAMES.iter().skip(1) {
            let key = (probs[a], *a == "GTO_Reg");
            if key.0 > best.0 || (key.0 == best.0 && key.1 && !best.1) {
                best = key;
                dominant = a;
            }
        }
        (probs, dominant)
    }

    /// Level 2: archetype-mixture prior + stationarity-adaptive Dirichlet-Multinomial posterior
    /// paired with an anytime-valid Wilson radius at the exact Kish effective sample size.
    ///
    /// Returns `(NodePosterior, drift_chi2)` where `drift_chi2` is the variance-stabilized
    /// Hellinger chi-squared statistic comparing EWMA vs cumulative frequencies.
    fn compute_node_posterior(
        &self,
        node_idx: usize,
        node_key: &'static str,
        format: TableFormat,
        archetype_probs: &Dist,
        totals: &Dist,
        ewmas: &Dist,
    ) -> (NodePosterior, f64) {
        let actions = node_actions(node_key).unwrap_or(&[]);
        let table = archetypes_for_format(format);
        let gto = Dist(table[0].1[node_idx].1.to_vec());

        // Weighted archetype mixture prior: sum_k P(arch=k | data) * theta_k[node]
        let mut prior = Dist(
            actions
                .iter()
                .enumerate()
                .map(|(a_idx, a)| {
                    let v: f64 = table
                        .iter()
                        .enumerate()
                        .map(|(k_idx, (_, nodes))| archetype_probs.0[k_idx].1 * nodes[node_idx].1[a_idx].1)
                        .sum();
                    (*a, v)
                })
                .collect(),
        );
        let p_sum = prior.sum();
        if p_sum > 0.0 {
            prior = Dist(prior.0.iter().map(|(a, v)| (*a, v / p_sum)).collect());
        }

        let n_total = totals.sum();
        let n_ewma = ewmas.sum();

        let cumulative = if n_total > 0.0 {
            Dist(actions.iter().map(|a| (*a, totals.get(a) / n_total)).collect())
        } else {
            prior.clone()
        };
        let ewma_dist = if n_ewma > 0.0 {
            Dist(actions.iter().map(|a| (*a, ewmas.get(a) / n_ewma)).collect())
        } else {
            prior.clone()
        };

        let drift_score = if n_total > 0.0 && n_ewma > 0.0 {
            l1_distance(&ewma_dist, &cumulative, actions)
        } else {
            0.0
        };

        let lambda = self.db.ewma_decay();
        let (s2, drift_chi2) =
            ewma_s2_and_drift_chi2(&ewma_dist, &cumulative, actions, n_total, n_ewma, lambda);

        // Stationarity-adaptive estimator and its exact Kish effective sample size:
        //   w_k = (1 - gamma) * lambda^k + gamma,   k = 0 .. n_total - 1
        // Under stationarity (drift_chi2 <= chi2_soft), gamma = 1 so the posterior uses full
        // cumulative counts with n_eff = n_total (achieving O(1/sqrt(n)) precision without
        // EWMA noise false positives). Under genuine regime drift (drift_chi2 >> chi2_soft),
        // gamma -> 0 so the posterior tracks recent EWMA counts and n_eff shrinks to the exact
        // Kish effective sample size of the EWMA (<= (1+lambda)/(1-lambda) = 49 for lambda=0.96).
        let (posterior, ci95_radius) = if n_total <= 0.0 {
            (prior.clone(), 1.0)
        } else {
            let df = actions.len().saturating_sub(1);
            let chi2_soft = if df <= 1 { 6.0 } else { 8.5 };
            let gamma = if n_ewma <= 0.0 || drift_chi2 <= chi2_soft {
                1.0
            } else {
                (-0.25 * (drift_chi2 - chi2_soft)).exp()
            };
            let w1 = (1.0 - gamma) * n_ewma + gamma * n_total;
            let w2 = (1.0 - gamma).powi(2) * s2
                + 2.0 * gamma * (1.0 - gamma) * n_ewma
                + gamma.powi(2) * n_total;
            let n_eff = if w2 > 0.0 { (w1 * w1) / w2 } else { n_total };

            let alpha_0 = self.prior_strength;
            let denom = alpha_0 + n_eff;
            let mut post = Dist(
                actions
                    .iter()
                    .map(|a| {
                        let emp_a = ((1.0 - gamma) * ewmas.get(a) + gamma * totals.get(a)) / w1;
                        (*a, (alpha_0 * prior.get(a) + n_eff * emp_a) / denom)
                    })
                    .collect(),
            );
            let post_sum = post.sum();
            if post_sum > 0.0 {
                post = Dist(post.0.iter().map(|(a, v)| (*a, v / post_sum)).collect());
            }
            let radius = anytime_wilson_radius(&post, actions, n_eff);
            (post, radius)
        };

        let kl_div = kl_divergence(&posterior, &gto, actions);
        let tv_dist = tv_distance(&posterior, &gto, actions);

        (
            NodePosterior {
                node_key,
                prior,
                posterior,
                cumulative,
                ewma: ewma_dist,
                gto_reference: gto,
                n_total,
                n_ewma,
                ci95_radius,
                kl_divergence: kl_div,
                tv_distance: tv_dist,
                drift_score,
            },
            drift_chi2,
        )
    }

    fn compute_hud_stats(
        session: &SessionRow,
        node_counts: &[NodeCounts],
        node_posteriors: &[NodePosterior],
    ) -> Dist {
        let counts = |nk: &str| &node_counts[node_index(nk).unwrap()].0;
        let post = |nk: &str| &node_posteriors[node_index(nk).unwrap()].posterior;

        let rfi_tot = counts("preflop_rfi");
        let vso_tot = counts("preflop_vs_open");
        let vs3_tot = counts("preflop_vs_3bet");
        let fc_tot = counts("flop_cbet");
        let fvsc_tot = counts("flop_vs_cbet");

        let n_rfi = rfi_tot.sum();
        let n_vso = vso_tot.sum();
        let n_entry = n_rfi + n_vso;

        let (vpip, pfr) = if n_entry > 0.0 {
            (
                (rfi_tot["call"] + rfi_tot["raise"] + vso_tot["call"] + vso_tot["raise"]) / n_entry,
                (rfi_tot["raise"] + vso_tot["raise"]) / n_entry,
            )
        } else {
            let p_rfi = post("preflop_rfi");
            let p_vso = post("preflop_vs_open");
            (
                0.5 * ((p_rfi["call"] + p_rfi["raise"]) + (p_vso["call"] + p_vso["raise"])),
                0.5 * (p_rfi["raise"] + p_vso["raise"]),
            )
        };
        let vpip_pfr_gap = (vpip - pfr).max(0.0);

        let three_bet = if n_vso > 0.0 {
            vso_tot["raise"] / n_vso
        } else {
            post("preflop_vs_open")["raise"]
        };

        let n_vs3 = vs3_tot.sum();
        let fold_to_3bet = if n_vs3 > 0.0 {
            vs3_tot["fold"] / n_vs3
        } else {
            post("preflop_vs_3bet")["fold"]
        };

        let n_fc = fc_tot.sum();
        let flop_cbet = if n_fc > 0.0 { fc_tot["bet"] / n_fc } else { post("flop_cbet")["bet"] };

        let n_fvsc = fvsc_tot.sum();
        let fold_to_flop_cbet = if n_fvsc > 0.0 {
            fvsc_tot["fold"] / n_fvsc
        } else {
            post("flop_vs_cbet")["fold"]
        };

        let saw_flop = session.saw_flop;
        let showdowns = session.showdowns;
        let wtsd = if saw_flop > 0 { (showdowns as f64 / saw_flop as f64).min(1.0) } else { 0.0 };

        let mut postflop_agg = 0.0;
        let mut postflop_all = 0.0;
        for nk in POSTFLOP_NODES {
            let tots = counts(nk);
            postflop_agg += tots.get("bet") + tots.get("raise");
            postflop_all += tots.sum();
        }
        let agg_freq = if postflop_all > 0.0 {
            postflop_agg / postflop_all
        } else {
            let vals: Vec<f64> = POSTFLOP_NODES
                .iter()
                .map(|nk| post(nk).get("bet") + post(nk).get("raise"))
                .collect();
            vals.iter().sum::<f64>() / vals.len() as f64
        };

        Dist(vec![
            ("vpip", vpip),
            ("pfr", pfr),
            ("vpip_pfr_gap", vpip_pfr_gap),
            ("three_bet", three_bet),
            ("fold_to_3bet", fold_to_3bet),
            ("flop_cbet", flop_cbet),
            ("fold_to_flop_cbet", fold_to_flop_cbet),
            ("wtsd", wtsd),
            ("agg_freq", agg_freq),
        ])
    }

    fn compute_sizing_tells(sizing_events: &[(String, SizingEvent)]) -> Vec<SizingTellSummary> {
        SIZING_BUCKETS
            .iter()
            .map(|bucket| {
                let default = SizingEvent::default();
                let ev = sizing_events
                    .iter()
                    .find(|(k, _)| k == bucket)
                    .map(|(_, v)| v)
                    .unwrap_or(&default);
                let total_bets = ev.total_bets;
                let shown_count = ev.shown_count;
                let censored_count = ev.censored_count;
                let strength_sum = ev.strength_sum;

                let censoring_rate =
                    if total_bets > 0 { censored_count as f64 / total_bets as f64 } else { 0.0 };
                let (avg_strength, adj_strength) = if shown_count > 0 {
                    let avg = strength_sum / shown_count as f64;
                    // Shrink observed showdown strength toward neutral 0.50 proportional to
                    // censoring uncertainty and small sample size (prior weight = 5).
                    let reliability = (shown_count as f64 / (shown_count as f64 + 5.0))
                        * (1.0 - 0.5 * censoring_rate);
                    (Some(avg), Some(0.5 + reliability * (avg - 0.5)))
                } else {
                    (None, None)
                };

                // Strictly suppress tell_flag until shown_count >= 5.
                let mut tell_flag = None;
                if shown_count >= 5 {
                    if let Some(avg) = avg_strength {
                        if avg >= 0.72 {
                            tell_flag = Some("value_heavy");
                        } else if avg <= 0.35 {
                            tell_flag = Some("bluff_heavy");
                        }
                    }
                }

                SizingTellSummary {
                    sizing_bucket: (*bucket).to_string(),
                    total_bets,
                    shown_count,
                    censored_count,
                    censoring_rate,
                    avg_shown_strength: avg_strength,
                    censoring_adjusted_strength: adj_strength,
                    tell_flag,
                }
            })
            .collect()
    }

    /// Detect non-stationary opponent regime changes from statistically calibrated
    /// Hellinger chi-squared EWMA-vs-cumulative tests and exponentially decaying tilt context.
    fn detect_drift(
        node_posteriors: &[NodePosterior],
        drift_chi2s: &[f64],
        session: &SessionRow,
        recent_big_pots_lost: f64,
    ) -> (Option<&'static str>, f64) {
        let mut eligible: Vec<(&NodePosterior, f64, usize)> = Vec::with_capacity(CANONICAL_NODES.len());
        for (n, &chi2) in node_posteriors.iter().zip(drift_chi2s) {
            if n.n_total >= 20.0 && n.n_ewma >= 10.0 {
                let df = n.posterior.0.len().saturating_sub(1).max(1);
                eligible.push((n, chi2, df));
            }
        }
        if eligible.is_empty() {
            let max_any = node_posteriors.iter().map(|n| n.drift_score).fold(0.0f64, f64::max);
            return (None, max_any);
        }

        let m = eligible.len() as f64;
        let mut max_drift = f64::NEG_INFINITY;
        let mut w_sum = 0.0;
        let mut weighted_agg_delta = 0.0;
        let mut max_agg_delta = f64::NEG_INFINITY;
        let mut fw_sum = 0.0;
        let mut weighted_fold_delta = 0.0;
        let mut max_fold_delta = f64::NEG_INFINITY;
        let mut min_p_adj = 1.0f64;
        let mut sum_chi2 = 0.0;
        let mut sum_df = 0usize;

        for &(n, chi2, df) in &eligible {
            if n.drift_score > max_drift {
                max_drift = n.drift_score;
            }
            w_sum += n.n_ewma;

            let agg_d = (n.ewma.get("bet") + n.ewma.get("raise"))
                - (n.cumulative.get("bet") + n.cumulative.get("raise"));
            weighted_agg_delta += n.n_ewma * agg_d;
            if agg_d > max_agg_delta {
                max_agg_delta = agg_d;
            }

            if FACING_BET_NODES.contains(&n.node_key) {
                let fd = n.ewma.get("fold") - n.cumulative.get("fold");
                fw_sum += n.n_ewma;
                weighted_fold_delta += n.n_ewma * fd;
                if fd > max_fold_delta {
                    max_fold_delta = fd;
                }
            }

            let p_adj = (chi2_p_value(chi2, df) * m).min(1.0);
            if p_adj < min_p_adj {
                min_p_adj = p_adj;
            }
            sum_chi2 += chi2;
            sum_df += df;
        }

        let agg_delta = weighted_agg_delta / w_sum;
        let (fold_delta, max_fold_delta) = if fw_sum > 0.0 {
            (weighted_fold_delta / fw_sum, max_fold_delta)
        } else {
            (0.0, 0.0)
        };

        // Exact preflop-entry pair chi-squared (preflop_rfi + preflop_vs_open, df <= 4):
        // Tight <-> loose shifts concentrate in preflop entry nodes because postflop nodes
        // mostly contain observations from the looser phase alone.
        let mut pre_chi2 = 0.0;
        let mut pre_df = 0usize;
        let mut pre_max_drift = 0.0f64;
        for &(n, chi2, df) in &eligible {
            if n.node_key == "preflop_rfi" || n.node_key == "preflop_vs_open" {
                pre_chi2 += chi2;
                pre_df += df;
                if n.drift_score > pre_max_drift {
                    pre_max_drift = n.drift_score;
                }
            }
        }
        let pre_p = if pre_df == 4 {
            // Exact upper tail of chi^2_4: P(X > x) = (1 + x/2) * exp(-x/2).
            (1.0 + 0.5 * pre_chi2) * (-0.5 * pre_chi2).exp()
        } else if pre_df > 0 {
            chi2_p_value(pre_chi2, pre_df)
        } else {
            1.0
        };

        // Combined multi-node chi-squared Z-score via Wilson-Hilferty approximation.
        let z_comb = if sum_df > 0 {
            let d = sum_df as f64;
            let term = 2.0 / (9.0 * d);
            ((sum_chi2 / d).max(0.0).cbrt() - (1.0 - term)) / term.sqrt()
        } else {
            0.0
        };

        // Decaying tilt context: uses exponentially decayed recent big-pot losses (decay 0.92/hand)
        // and baseline-adjusted excess recent loss, NEVER the non-resetting cumulative big_pots_lost.
        let baseline_per_hand = if session.hands_played >= 20 {
            session.session_net_bb / session.hands_played as f64
        } else {
            0.0
        };
        let ewma_horizon = if session.hands_played > 0 {
            (1.0 - 0.90_f64.powi(session.hands_played.min(200) as i32)) / 0.10
        } else {
            0.0
        };
        let expected_recent_pnl = baseline_per_hand.min(0.0) * ewma_horizon;
        let excess_recent_loss = session.recent_net_bb_ewma - expected_recent_pnl;
        let tilt_context = recent_big_pots_lost >= 0.35 || excess_recent_loss <= -25.0;

        // Statistically calibrated trigger: controls per-check false-alarm rate < 0.15% across
        // stationary opponents of all archetypes while reliably detecting genuine regime shifts
        // (including tight->loose shifts where postflop nodes mostly contain post-shift data).
        let base_triggered = (min_p_adj < 0.0005 && max_drift >= 0.22)
            || (pre_p < 0.0005 && pre_max_drift >= 0.22)
            || (z_comb >= 3.6 && max_drift >= 0.22);
        let tilt_triggered = tilt_context
            && (agg_delta >= 0.05 || max_agg_delta >= 0.10)
            && ((min_p_adj < 0.003 && max_drift >= 0.20)
                || (pre_p < 0.003 && pre_max_drift >= 0.20)
                || (z_comb >= 3.0 && max_drift >= 0.20));

        if !(base_triggered || tilt_triggered) {
            return (None, max_drift);
        }

        // Classify regime shift type.
        if (tilt_context && (agg_delta >= 0.05 || max_agg_delta >= 0.10))
            || (max_agg_delta >= 0.14 && agg_delta >= 0.05)
            || agg_delta >= 0.12
        {
            return (Some("tilt_aggression_spike"), max_drift);
        }
        if fold_delta >= 0.08
            || (max_fold_delta >= 0.14 && fold_delta >= 0.05)
            || (agg_delta <= -0.12 && fold_delta >= 0.03)
        {
            return (Some("tightening_down"), max_drift);
        }
        (Some("gear_shift"), max_drift)
    }

    fn compute_core_posteriors(
        &self,
        data: &PlayerModelData,
        format: TableFormat,
    ) -> (Vec<NodeCounts>, Dist, &'static str, Vec<NodePosterior>, Vec<f64>) {
        let node_counts: Vec<NodeCounts> = CANONICAL_NODES
            .iter()
            .map(|nk| Self::extract_node_counts_from(&data.node_stats, nk))
            .collect();

        let (archetype_probs, dominant_archetype) =
            self.compute_archetype_posteriors(&node_counts, format);

        let mut node_posteriors = Vec::with_capacity(CANONICAL_NODES.len());
        let mut drift_chi2s = Vec::with_capacity(CANONICAL_NODES.len());
        for (i, nk) in CANONICAL_NODES.iter().enumerate() {
            let (np, chi2) = self.compute_node_posterior(
                i,
                nk,
                format,
                &archetype_probs,
                &node_counts[i].0,
                &node_counts[i].1,
            );
            node_posteriors.push(np);
            drift_chi2s.push(chi2);
        }

        (node_counts, archetype_probs, dominant_archetype, node_posteriors, drift_chi2s)
    }

    /// Python `get_profile`, typed. Automatically infers [`TableFormat`] from DB table metadata.
    pub fn profile(&self, player_id: &str) -> Result<OpponentProfile> {
        let data = self.db.player_model_data(player_id, true)?;
        let format = self.resolve_format(data.game_type.as_deref());
        Ok(self.build_profile(player_id, &data, format))
    }

    /// Build an [`OpponentProfile`] using an explicit [`TableFormat`].
    pub fn profile_for_format(
        &self,
        player_id: &str,
        format: TableFormat,
    ) -> Result<OpponentProfile> {
        let data = self.db.player_model_data(player_id, true)?;
        Ok(self.build_profile(player_id, &data, format))
    }

    fn build_profile(
        &self,
        player_id: &str,
        data: &PlayerModelData,
        format: TableFormat,
    ) -> OpponentProfile {
        let (node_counts, archetype_probs, dominant_archetype, node_posteriors, drift_chi2s) =
            self.compute_core_posteriors(data, format);
        let archetype_confidence =
            archetype_probs.iter().map(|(_, v)| v).fold(f64::NEG_INFINITY, f64::max);

        let hud_stats = Self::compute_hud_stats(&data.session, &node_counts, &node_posteriors);
        let sizing_tells = Self::compute_sizing_tells(&data.sizing_events);
        let (drift_alert, max_drift_score) = Self::detect_drift(
            &node_posteriors,
            &drift_chi2s,
            &data.session,
            data.recent_big_pots_lost,
        );

        OpponentProfile {
            player_id: player_id.to_string(),
            hands_played: data.session.hands_played,
            archetype_probs,
            dominant_archetype,
            archetype_confidence,
            node_posteriors,
            hud_stats,
            sizing_tells,
            drift_alert,
            max_drift_score,
            session_net_bb: data.session.session_net_bb,
            recent_net_bb_ewma: data.session.recent_net_bb_ewma,
            big_pots_lost: data.session.big_pots_lost,
            avg_decision_ms: data.session.avg_decision_ms,
            table_format: format,
        }
    }

    /// Python `get_rnr_guidance(player_id, node_key, kl_budget_remaining)`, typed.
    /// Automatically infers [`TableFormat`] from DB table metadata.
    pub fn rnr_guidance(
        &self,
        player_id: &str,
        node_key: &str,
        kl_budget_remaining: Option<f64>,
    ) -> Result<RnrGuidance> {
        let data = self.db.player_model_data(player_id, false)?;
        let format = self.resolve_format(data.game_type.as_deref());
        Ok(self.build_rnr_guidance(player_id, node_key, kl_budget_remaining, &data, format))
    }

    /// Compute [`RnrGuidance`] using an explicit [`TableFormat`].
    pub fn rnr_guidance_for_format(
        &self,
        player_id: &str,
        node_key: &str,
        format: TableFormat,
        kl_budget_remaining: Option<f64>,
    ) -> Result<RnrGuidance> {
        let data = self.db.player_model_data(player_id, false)?;
        Ok(self.build_rnr_guidance(player_id, node_key, kl_budget_remaining, &data, format))
    }

    fn build_rnr_guidance(
        &self,
        player_id: &str,
        node_key: &str,
        kl_budget_remaining: Option<f64>,
        data: &PlayerModelData,
        format: TableFormat,
    ) -> RnrGuidance {
        let (_, _, dominant_archetype, node_posteriors, drift_chi2s) =
            self.compute_core_posteriors(data, format);
        let (drift_alert, _) = Self::detect_drift(
            &node_posteriors,
            &drift_chi2s,
            &data.session,
            data.recent_big_pots_lost,
        );

        let node_post = match node_index(node_key).and_then(|idx| node_posteriors.get(idx)) {
            Some(n) => n,
            None => {
                return RnrGuidance {
                    player_id: player_id.to_string(),
                    node_key: node_key.to_string(),
                    rnr_p: 0.0,
                    villain_posterior: Dist::default(),
                    gto_reference: Dist::default(),
                    dominant_archetype,
                    confidence_gap: -1.0,
                    drift_alert,
                    reason: format!("unknown_node_key:{node_key}"),
                }
            }
        };

        let deviation = node_post.tv_distance; // 0.5 * L1(posterior, gto)
        let confidence_gap = deviation - node_post.ci95_radius;
        let budget = match kl_budget_remaining {
            None => self.kl_budget,
            Some(b) => b.max(0.0),
        };

        if node_post.n_total <= 0.0 || deviation <= node_post.ci95_radius {
            let reason = if node_post.n_total <= 0.0 {
                "no_observations_gto_anchor"
            } else {
                "within_ci95_gto_anchor"
            };
            return RnrGuidance {
                player_id: player_id.to_string(),
                node_key: node_key.to_string(),
                rnr_p: 0.0,
                villain_posterior: node_post.posterior.clone(),
                gto_reference: node_post.gto_reference.clone(),
                dominant_archetype,
                confidence_gap,
                drift_alert,
                reason: reason.to_string(),
            };
        }

        let raw_p = self
            .p_max
            .min(((deviation - node_post.ci95_radius) / 0.25).max(0.0) * self.p_max);
        let mut rnr_p = raw_p;
        let mut reasons: Vec<&str> = vec!["certified_deviation"];

        if drift_alert == Some("gear_shift") {
            rnr_p *= 0.5;
            reasons.push("gear_shift_damped");
        }

        if budget <= 0.0 {
            rnr_p = 0.0;
            reasons.push("kl_budget_exhausted");
        } else if node_post.kl_divergence > budget {
            rnr_p *= budget / node_post.kl_divergence;
            reasons.push("kl_budget_scaled");
        }

        rnr_p = rnr_p.min(self.p_max).max(0.0);

        RnrGuidance {
            player_id: player_id.to_string(),
            node_key: node_key.to_string(),
            rnr_p,
            villain_posterior: node_post.posterior.clone(),
            gto_reference: node_post.gto_reference.clone(),
            dominant_archetype,
            confidence_gap,
            drift_alert,
            reason: reasons.join("+"),
        }
    }

    /// Python `get_rnr_guidance(...).to_dict()` with an explicit remaining KL budget.
    pub fn get_rnr_guidance_with_budget(
        &self,
        player_id: &str,
        node_key: &str,
        kl_budget_remaining: Option<f64>,
    ) -> Result<Value> {
        Ok(self.rnr_guidance(player_id, node_key, kl_budget_remaining)?.to_value())
    }
}

fn error_value(player_id: &str, e: &PoketextError) -> Value {
    json!({ "player_id": player_id, "error": e.to_string() })
}

impl OpponentModel for OpponentModeler {
    /// `get_rnr_guidance(player_id, node_key).to_dict()`; on a database error returns
    /// `{"player_id", "error"}` (Python would raise).
    fn get_rnr_guidance(&self, player_id: &str, node_key: &str) -> Value {
        match self.rnr_guidance(player_id, node_key, None) {
            Ok(g) => g.to_value(),
            Err(e) => error_value(player_id, &e),
        }
    }

    /// `get_profile(player_id).to_dict()`; on a database error returns `{"player_id", "error"}`.
    fn get_profile(&self, player_id: &str) -> Value {
        match self.profile(player_id) {
            Ok(p) => p.to_value(),
            Err(e) => error_value(player_id, &e),
        }
    }
}
