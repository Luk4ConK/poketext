//! poketext-storage — SQLite persistence + Bayesian opponent modeling.
//!
//! Port of `src/poketext/storage/db.py` (module [`db`]) and
//! `src/poketext/modeling/opponent.py` (module [`opponent`]). The SQLite schema is identical to
//! Python's, so the existing `data/poketext.db` opens directly.
//!
//! # Python -> Rust name mapping (for the API agent)
//!
//! Wiring: build **one** `Arc<PoketextDb>` and pass it everywhere.
//! `Arc<PoketextDb>` coerces to `Arc<dyn poketext_core::HandStore>`;
//! `Arc<OpponentModeler>` coerces to `Arc<dyn poketext_core::OpponentModel>`.
//! All fallible calls return `poketext_core::Result` (`InvalidInput`→400 / `Other`→500).
//! Query methods return `serde_json::Value` with the exact keys/order of the Python dicts.
//!
//! | Python (`PokerDatabase` / `PoketextDB`) | Rust (`db::PoketextDb`) |
//! |---|---|
//! | `PokerDatabase(path, ewma_decay=0.96)` | `PoketextDb::open(path)` / `open_with(path, decay)`; `":memory:"` → `open_memory()` |
//! | `db.close()` / context manager | `db.close()` (also on `Drop`) |
//! | `upsert_table(table_id, game_type=..., ...)` | `upsert_table(&TableRecord)`; defaults via `db::default_table_record(id)` |
//! | `record_hand(hand_id=..., ..., actions, showdowns, saw_flop_players, won_showdown_players)` | `record_hand(&HandRecord)` (`actions: Vec<Value>` = the Python action dicts incl. `caused_fold`) |
//! | `hand_exists(hand_id)` | `hand_exists(&str) -> Result<bool>` |
//! | `get_player_snapshot(pid)` | `get_player_snapshot(&str) -> Result<Value>` (typed: `player_snapshot`) |
//! | `list_players()` | `list_players() -> Result<Value>` (array) |
//! | `get_pool_priors()` | `get_pool_priors() -> Result<Value>` |
//! | `record_benchmark_run(name, summary)` | `record_benchmark_run(&str, &Value) -> Result<i64>` |
//! | `list_benchmark_runs(limit=20)` | `list_benchmark_runs(limit: i64) -> Result<Value>` |
//! | `get_recent_hands(limit=50)` | `get_recent_hands(limit: i64) -> Result<Value>` |
//! | `record_study_review(dict)` | `record_study_review(&Value) -> Result<i64>` |
//! | `list_study_reviews(limit=100, source=None)` | `list_study_reviews(limit: i64, source: Option<&str>) -> Result<Value>` |
//! | `study_review_exists(source, ref)` | `study_review_exists(&str, &str) -> Result<bool>` |
//! | `delete_study_review(id)` | `delete_study_review(i64) -> Result<bool>` |
//! | `study_summary()` | `study_summary() -> Result<Value>` |
//! | `sizing_bucket_for_frac`, `normalize_action_group`, `normalize_strength_bucket` | `db::` free functions of the same name (`normalize_action_group` returns `Result`) |
//! | `EWMA_DECAY`, `CANONICAL_NODES`, `SIZING_BUCKETS`, `STRENGTH_SCORES`, `ACTION_GROUPS` | `db::` consts (`strength_score(bucket)` for the dict lookup) |
//!
//! | Python (`OpponentModeler`) | Rust (`opponent::OpponentModeler`) |
//! |---|---|
//! | `OpponentModeler(db, prior_strength=18, p_max=0.65, kl_budget=0.25, archetype_concentration=60)` | `OpponentModeler::new(arc_db)` / `with_params(arc_db, ps, p_max, kl, kappa) -> Result` |
//! | `get_profile(pid).to_dict()` | trait `OpponentModel::get_profile(pid) -> Value` (typed: `profile(pid) -> Result<OpponentProfile>` + `.to_value()`) |
//! | `get_rnr_guidance(pid, node, kl_budget_remaining=None).to_dict()` | trait `OpponentModel::get_rnr_guidance(pid, node) -> Value`; with budget: `get_rnr_guidance_with_budget(pid, node, Option<f64>) -> Result<Value>` (typed: `rnr_guidance`) |
//! | `ARCHETYPES`, `ARCHETYPE_NAMES`, `ARCHETYPE_PRIORS`, `NODE_ACTIONS`, `GTO_BASELINE` | `opponent::{ARCHETYPES, ARCHETYPE_NAMES, ARCHETYPE_PRIORS, NODE_ACTIONS}`, `gto_baseline(node)`, `node_actions(node)`, `archetype_node(arch, node)` |
//!
//! The `HandStore` impl for `PoketextDb` just delegates to `upsert_table` / `record_hand`.
//! The `OpponentModel` trait methods cannot return errors; on a database failure they return
//! `{"player_id": ..., "error": "..."}` instead of raising.
//!
//! # Intentional Calibrations & Improvements Over the Python Spec (Track D)
//!
//! All SQLite tables, public Rust method signatures, and existing JSON keys remain backward
//! compatible with `data/poketext.db` and all downstream crates, while fixing three statistical
//! defects uncovered by the 336k-hand Track C benchmark:
//!
//! 1. **Format-aware archetype priors & GTO baselines ([`TableFormat`])**:
//!    The Python spec hardcoded 6-max priors (`ARCHETYPES`) for all formats, causing 31.1% RNR
//!    false positives in HU GTO self-play and misclassifying HU `Nit` as `GTO_Reg`.
//!    `OpponentModeler` now infers [`TableFormat`] (`HeadsUp`, `SixMax`, `FullRing`) from the
//!    player's recorded `tables.game_type` (defaulting safely to `SixMax` when absent) and selects
//!    calibrated solver-fundamental priors (`ARCHETYPES_HU`, `ARCHETYPES_6MAX`,
//!    `ARCHETYPES_FULL_RING`). `OpponentProfile::to_value()` appends `"table_format"`.
//! 2. **Exact Kish effective sample size (`n_eff`) for `posterior` and `ci95_radius`**:
//!    The Python spec built `posterior` purely from EWMA counts (asymptotic Kish `n_eff <= 49`
//!    at `decay = 0.96`), while sizing `ci95_radius` with an `n_eff` that grew linearly with
//!    `n_total`, guaranteeing RNR false positives as `n_total -> infinity`.
//!    `compute_node_posterior` now forms a stationarity-adaptive blend of cumulative and EWMA
//!    counts (`w_k = (1 - gamma) * lambda^k + gamma`) and computes `ci95_radius` at that
//!    estimator's exact Kish effective sample size `W_1^2 / W_2`.
//! 3. **Statistically calibrated drift detection with decaying tilt context**:
//!    The Python spec triggered `drift_alert` on fixed L1 thresholds (`0.28`, lowered to `0.20`
//!    permanently once cumulative `big_pots_lost >= 1`), causing 37–50% false alarms on stationary
//!    opponents. `detect_drift` now uses a variance-stabilized Hellinger chi-squared test with
//!    family-wise Bonferroni + multi-node Wilson-Hilferty control and an exponentially decaying
//!    recent big-pot-loss score (`RECENT_BIG_POT_DECAY = 0.92`, plus baseline-adjusted excess
//!    recent loss) so past coolers fade cleanly over ~15–25 hands.
//! 4. **Hot-path caching & fast rounding**:
//!    `PoketextDb` caches `table_id -> game_type`, `player_id -> last_table`, and decaying
//!    `recent_big_pots_lost` in memory (lazily backfilled for reopened DBs), uses
//!    `prepare_cached`, skips unused `player_showdowns`/`player_sizing_events` queries on the
//!    `rnr_guidance` hot path, and uses `f64::round_ties_even` in `py_round`.
//!
//! # Rake-Aware Priors (Track H)
//!
//! 5. **Rake-adjusted archetype priors & GTO baseline ([`TableRake`], [`effective_rake`])**:
//!    A balanced GTO player tightens under rake (HU 5%/2bb engine equilibrium: BTN RFI
//!    `82.8% -> 78.6%`, BB vs open `31/54/15 -> 37/46/16` fold/call/3-bet, fold to flop c-bet
//!    `+0.9pp`), so comparing it against the 0%-rake `GTO_Reg` table fired RNR on 13.2% of
//!    decisions in the 336k-hand 5%-rake Track C run. `PoketextDb` now caches the full
//!    [`TableMeta`] (`game_type`, `rake_pct`, `rake_cap_bb`) of each table (same single cached
//!    `tables` query as before, zero schema changes; NULL rake columns load as no rake), and
//!    `OpponentModeler` adjusts every rational archetype (`GTO_Reg`, `TAG`, `LAG`, `Nit`; the
//!    recreational `Loose_Passive` / `Maniac` keep their play) to the table's effective rake
//!    `r_eff = rake_pct * (1 - exp(-rake_cap_bb / (rake_pct * 20bb)))`: preflop and unopened-bet
//!    elasticities are fitted on the GTO engine's 0% vs 2.5%/1bb, 5%/2bb and 5%/3bb self-play,
//!    and facing-bet continues are scaled by the raked MDF ratio `p(1 - r) / (p(1 - r) + b)`
//!    relative to `p / (p + b)`, raised to a single fitted exponent `kappa = 1.6`.
//!    At `rake_pct <= 0` the priors are bit-for-bit the calibrated 0%-rake tables (end-to-end
//!    0%-rake probe output byte-identical). Additive API: [`TableMeta`],
//!    `PoketextDb::player_table_meta`, [`TableRake`], [`effective_rake`],
//!    `opponent::{rake_adjusted_archetypes, archetype_node_for_table, gto_baseline_for_table}`,
//!    `OpponentModeler::{with_default_rake, profile_for_table, rnr_guidance_for_table}` and the
//!    typed `OpponentProfile::table_rake` field. JSON outputs keep identical keys; the existing
//!    `*_for_format` methods override only the format (rake is still read from the `tables` row).
//!
//! # 2-Street HU Calibration & Deviation-Monotone RNR Schedule (Track L)
//!
//! 6. **2-street Turn→River HU equilibrium calibration (`ARCHETYPES_HU["GTO_Reg"]`)**:
//!    Track I replaced the 1-street expected-equity turn solver with a coupled 2-street
//!    Turn→River DCFR+ subgame solver. True multi-street equilibrium increases aggregate HU
//!    `turn_barrel` betting (`0.19 -> 0.243`), tightens `turn_vs_bet` folding (`0.52 -> 0.590`)
//!    due to river reverse implied odds, and shifts river equilibrium to `0.79/0.21` unopened and
//!    `0.61/0.31/0.08` facing a bet (also closing the `river_vs_bet` calibration gap flagged in
//!    Track H §7.2). Realigning `ARCHETYPES_HU["GTO_Reg"]` to the 2-street equilibrium eliminates
//!    the `4.26%` (0% rake) and `3.39%` (5%/2bb rake) HU self-play RNR false positives while
//!    improving separation from all 5 non-GTO HU archetypes and preserving 6-max / Full Ring
//!    priors and `matches_python_modeler_output` byte-for-byte.
//! 7. **Deviation-monotone RNR KL-budget schedule (`build_rnr_guidance`)**:
//!    The Python-spec rule `if kl_divergence > budget { rnr_p *= budget / kl_divergence; }` was
//!    anti-monotone in villain deviation: extreme leaks (`calling_station`, `tilt`) with large
//!    villain KL received *lower* `rnr_p` than mild leaks, costing `-23.3 bb/100` against
//!    `calling_station` under raked baselines (Track H §7.1). Because RNR(`p`) already bounds
//!    hero's exploitability monotonically via `p <= p_max`, `build_rnr_guidance` now keeps `rnr_p`
//!    monotonically non-decreasing in opponent deviation (0 inside the 95% anytime Wilson radius,
//!    ramping smoothly up to `p_max`) and scales `rnr_p` smoothly by `budget / max(self.kl_budget, 0.25)`
//!    whenever a tighter KL budget is passed (`budget <= 0` still zeroes `rnr_p` with
//!    `"kl_budget_exhausted"`).

pub mod db;
mod ingest;
pub mod opponent;

pub use db::{default_table_record, PoketextDb, TableMeta};
pub use opponent::{effective_rake, OpponentModeler, TableFormat, TableRake};

#[cfg(test)]
mod tests;
