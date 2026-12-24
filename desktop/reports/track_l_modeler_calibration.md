# Track L — 2-Street Engine Calibration & Deviation-Monotone RNR KL-Budget Fix (`crates/poketext-storage`)

## 1. Executive Summary

After Track I (`bd94067`) upgraded the turn solver from a 1-street expected-equity approximation to a coupled **2-street Turn→River DCFR+ subgame solver**, two opponent-modeler issues surfaced in `crates/poketext-storage`:

1. **2-Street Equilibrium Drift (12.8× RNR False-Positive Regression):**
   In 24,000-hand HU `self_play / rnr` at 0% rake on `bd94067`, RNR false positives jumped from `186 / 56,334 (0.33%)` to **`2,387 / 56,038 (4.260%)`**, and at 5%/2bb rake reached **`1,688 / 49,733 (3.394%)`**. Diagnostic probing localized **89.4%** of 0%-rake activations (`2,134 / 2,387`) and **96.0%** of 5%/2bb activations (`1,620 / 1,688`) to `turn_barrel`, plus `149` to `turn_vs_bet`: true 2-street equilibrium bets the turn more often (`0.190 → 0.243`) for pot-building and river playability, and folds more facing turn bets (`0.520 → 0.590`) due to river reverse implied odds. River equilibrium also sits at `0.792 / 0.208` unopened and `0.612 / 0.307 / 0.082` facing a bet (closing the `river_vs_bet` calibration gap flagged in Track H §7.2).

2. **Anti-Monotone RNR KL-Budget Bug (Track H §7.1):**
   In `OpponentModeler::build_rnr_guidance` (`src/opponent.rs`), the Python-spec rule `if node_post.kl_divergence > budget { rnr_p *= budget / node_post.kl_divergence; }` caused `rnr_p` to **decrease** as an opponent became *more* deviant (`KL > 0.25`). On `bd94067` at 5%/2bb rake, `calling_station` hit `kl_budget_scaled` on **99.86%** of activations (`39,305 / 39,359`, collapsing `mean_p` to `0.311`) and `tilt` on **94.4%** (`mean_p = 0.291`) — receiving *less* exploitation than milder leaks (`tag` `0.328`, `nit` `0.376`, `lag` `0.439`).

Track L recalibrates `ARCHETYPES_HU["GTO_Reg"]` to the 2-street engine's equilibrium and replaces the inverted `budget / kl_divergence` divisor with a **deviation-monotone** RNR budget schedule, with **zero** SQLite schema changes, **zero** JSON key changes, **zero** edits outside `crates/poketext-storage`, and **zero** latency regression:

| Metric (Real 2-Street Engine `bd94067`) | Before | After | Change |
|---|---:|---:|---:|
| HU `self_play` 0% rake RNR FP (16 seeds × 1,500h = 24k hands) | `2,387 / 56,038` (**4.260%**) | **`48 / 55,987` (`0.086%`)** | **49.7× reduction** (`turn_barrel` 2,134 → 0) |
| HU `self_play` 5%/2bb rake RNR FP (16 seeds × 1,500h = 24k hands) | `1,688 / 49,733` (**3.394%**) | **`57 / 49,700` (`0.115%`)** | **29.6× reduction** (`turn_barrel` 1,620 → 0) |
| Pooled `self_play` across 7 configs (88k hands, incl. OOS & 10% uncapped) | — | **`281 / 191,440` (`0.147%`)** | **72 / 72 `GTO_Reg`**, all configs `< 0.50%` |
| `calling_station` paired EV at 5%/2bb (16 seeds × 800h) | `+168.12` (`mean_p 0.311`) | **`+375.03`** (`mean_p 0.619`) | **`+206.91 [+182.35, +231.46]` bb/100** |
| `calling_station` paired EV at 0% rake (16 seeds × 800h) | `+214.31` (`mean_p 0.357`) | **`+430.02`** (`mean_p 0.612`) | **`+215.71 [+191.05, +240.36]` bb/100** |
| Average paired EV gain across 5 exploitable bots (5%/2bb / 0%) | `+176.46` / `+211.87` | **`+251.97` / `+293.82`** | **`+75.51` / `+81.95` bb/100** |
| `rnr_guidance` / `profile` release latency (p50, 5,000 iters) | `28.60 / 32.40 µs` | **`24.80 / 27.90 µs`** | Parity / zero regression |
| `cargo test -p poketext-storage --release` | 20 passed | **21 passed, 0 failed** | All existing tests + new monotonicity suite |
| `cargo clippy -p poketext-storage --all-targets -- -D warnings` | 0 warnings | **0 warnings** | Clean |

---

## 2. Real 2-Street Engine Equilibrium Measurements (`bd94067`)

A stand-alone scratch probe binary (mirroring `reports/track_d/probe` with `--rake-pct` / `--rake-cap-bb` flags, built outside the git tree against the committed `bd94067` crates with identical `poketext-bench` router defaults) measured pooled villain frequencies across 16 seeds (`2026 + k*1000`) × 750 duplicate deals (24,000 hands per config).

### 2.1 Measured Frequencies vs Old and New `ARCHETYPES_HU["GTO_Reg"]`

| Node (`f/c/r` or `chk/bet`) | Engine 0% (seed SE) | Engine 5%/2bb (seed SE) | Old HU 0% Prior | **New HU 0% Prior** | **New HU 5%/2bb (via Track H rake model)** | TV(old→new) @ 0% | TV(old→new) @ 5%/2bb |
|---|---|---|---|---|---|---:|---:|
| `preflop_rfi` | `.1713/.0007/.8279` (.0039) | `.2101/.0000/.7899` (.0039) | `.170/.010/.820` | **`.170/.005/.825`** | **`.212/.004/.783`** | `.0093 → .0043` | `.0114 → .0066` |
| `preflop_vs_open` | `.3088/.5374/.1538` (.0046) | `.3754/.4666/.1580` (.0056) | `.300/.550/.150` | **`.310/.540/.150`** | **`.375/.465/.160`** | `.0126 → .0038` | `.0092 → .0020` |
| `preflop_vs_3bet` | `.4716/.4414/.0869` (.0084) | `.4991/.4093/.0916` (.0110) | `.470/.440/.090` | **`.470/.440/.090`** | **`.498/.412/.090`** | `.0031 → .0031` | `.0031 → .0031` |
| `flop_cbet` | `.7067/.2933` (.0043) | `.7195/.2805` (.0046) | `.710/.290` | **`.710/.290`** | **`.716/.284`** | `.0033 → .0033` | `.0033 → .0033` |
| `flop_vs_cbet` | `.3434/.4861/.1705` (.0082) | `.3544/.4898/.1558` (.0079) | `.360/.470/.170` | **`.345/.485/.170`** | **`.361/.473/.166`** | `.0166 → .0016` | `.0316 → .0168` |
| `turn_barrel` | `.7572/.2428` (.0057) | `.7608/.2392` (.0057) | `.810/.190` | **`.760/.240`** | **`.765/.235`** | **`.0528 → .0028`** | **`.0533 → .0043`** |
| `turn_vs_bet` | `.5895/.3127/.0978` (.0080) | `.5853/.3062/.1085` (.0127) | `.520/.360/.120` | **`.585/.315/.100`** | **`.598/.305/.097`** | **`.0695 → .0045`** | **`.0508 → .0122`** |
| `river_bet` | `.7917/.2083` (.0043) | `.7975/.2025` (.0058) | `.810/.190` | **`.790/.210`** | **`.794/.206`** | **`.0183 → .0017`** | **`.0166 → .0030`** |
| `river_vs_bet` | `.6116/.3065/.0819` (.0178) | `.6138/.3069/.0793` (.0125) | `.580/.340/.080` | **`.610/.310/.080`** | **`.624/.299/.077`** | **`.0335 → .0035`** | **`.0212 → .0099`** |

Key observations:
- Every single node's TV mismatch drops below `0.005` at 0% rake (down from `0.053` on `turn_barrel`, `0.070` on `turn_vs_bet`, `0.034` on `river_vs_bet`).
- Track H's existing rake elasticities (`rake_multipliers` + raked-MDF `kappa = 1.6`) required **no changes** — applied to the recalibrated 0%-rake base, they track 2.5%/1bb, 5%/2bb, 5%/3bb, and held-out 10% uncapped accurately.
- **HU archetype separation improved against all 5 non-GTO archetypes** (9-node average TV distance from `GTO_Reg` at 0% rake):
  - `TAG`: `0.1822 → 0.1828`
  - `LAG`: `0.2156 → 0.2167`
  - `Nit`: `0.1978 → 0.1994`
  - `Loose_Passive`: `0.2822 → 0.2983`
  - `Maniac`: `0.3556 → 0.3572`
- `ARCHETYPES_6MAX` (`ARCHETYPES`) and `ARCHETYPES_FULL_RING` are completely unchanged; `matches_python_modeler_output` passes untouched.

---

## 3. Deviation-Monotone RNR KL-Budget Fix (`src/opponent.rs`)

### 3.1 Root Cause of the Anti-Monotonicity Bug

In the previous implementation of `OpponentModeler::build_rnr_guidance`:
```rust
if budget <= 0.0 {
    rnr_p = 0.0;
    reasons.push("kl_budget_exhausted");
} else if node_post.kl_divergence > budget {
    rnr_p *= budget / node_post.kl_divergence;
    reasons.push("kl_budget_scaled");
}
```
Here `node_post.kl_divergence` is $D_{\text{KL}}(\text{villain\_posterior} \parallel \text{GTO})$, **not** hero's strategy KL divergence from GTO. Once a villain's certified leak exceeded `kl_budget = 0.25` (true for 99.9% of `calling_station` spots and 94.4% of `tilt` spots), stronger leaks were divided by a larger denominator, shrinking `rnr_p` down to `~0.29–0.31` even as the leak became more extreme.

### 3.2 Fix: Monotone Budget Scaling

In Johanson et al.'s Restricted Nash Response $\text{RNR}(p)$ (`subgame_cfr.rs` and `turn_two_street.rs`), the opponent plays $\sigma_v = (1 - p)\sigma_{\text{BR}} + p\,\hat{\sigma}_{\text{model}}$, so hero's own exploitability is already bounded monotonically by $p \le p_{\max} = 0.65$ (a $1 - p \ge 0.35$ best-response adversary always guards hero against over-exploitation). Replacing the inverted divisor:

```rust
const DEFAULT_KL_BUDGET: f64 = 0.25;
...
if budget <= 0.0 {
    rnr_p = 0.0;
    reasons.push("kl_budget_exhausted");
} else {
    let budget_ref = self.kl_budget.max(DEFAULT_KL_BUDGET);
    if budget < budget_ref {
        rnr_p *= budget / budget_ref;
        reasons.push("kl_budget_scaled");
    }
}
```

Guaranteed properties (verified by unit test `rnr_guidance_is_monotone_in_opponent_deviation_and_kl`):
1. **GTO Safety Preserved:** Whenever `n_total <= 0` or `deviation <= ci95_radius`, `rnr_p == 0.0` (`within_ci95_gto_anchor`).
2. **Deviation & KL Monotonicity:** For any fixed `budget > 0`, `rnr_p` is monotonically non-decreasing in opponent `tv_distance` and `kl_divergence`, ramping smoothly from `0` at `deviation == ci95_radius` up to `p_max` (0.65) on large certified leaks (0.5× damped on `gear_shift`).
3. **Budget Control Preserved:** `budget <= 0.0` sets `rnr_p = 0.0` (`kl_budget_exhausted`); tighter `kl_budget_remaining < budget_ref` or tighter configured `self.kl_budget < 0.25` scales `rnr_p` smoothly by `budget / budget_ref` (`kl_budget_scaled`).
4. **Track H §7.1 Resolved:** A stationary `Loose_Passive` opponent at 5%/2bb now receives `rnr_p >=` its 0%-rake `rnr_p` on every facing-bet node (`0.619` vs `0.612` end-to-end, instead of dropping `0.352 → 0.303`).

---

## 4. End-to-End Real 2-Street Engine Verification (`bd94067`)

### 4.1 HU `self_play` Across 7 Rake / Seed Configurations (88,000 Hands Total)

| Config (`self_play`) | Seeds × Hands | Before RNR FP | **After RNR FP** | `GTO_Reg` | Drift (checks / end) | Remaining Activations by Node |
|---|---:|---:|---:|---:|---:|---|
| **0% rake (`2026+`)** | 16 × 1,500 (24k) | `2,387 / 56,038` (4.260%) | **`48 / 55,987` (`0.086%`)** | **16 / 16** | `7 / 21,973` (0/16) | `river_vs_bet`: 35, `preflop_vs_open`: 6, `river_bet`: 6, `flop_cbet`: 1 |
| **0% rake OOS (`100026+`)** | 8 × 1,000 (8k) | — | **`93 / 19,043` (`0.488%`)** | **8 / 8** | `4 / 7,290` (0/8) | `preflop_vs_open`: 93 (`mean_p = 0.0066`) |
| **2.5%/1bb (`2026+`)** | 8 × 1,000 (8k) | — | **`11 / 17,826` (`0.062%`)** | **8 / 8** | `17 / 7,267` (0/8) | `turn_barrel`: 10, `river_bet`: 1 |
| **5%/2bb (`2026+`)** | 16 × 1,500 (24k) | `1,688 / 49,733` (3.394%) | **`57 / 49,700` (`0.115%`)** | **16 / 16** | `13 / 21,380` (0/16) | `flop_cbet`: 33, `preflop_vs_open`: 14, `turn_vs_bet`: 10 |
| **5%/2bb OOS (`100026+`)** | 8 × 1,000 (8k) | — | **`0 / 16,797` (`0.000%`)** | **8 / 8** | `1 / 7,107` (1/8) | none |
| **5%/3bb (`2026+`)** | 8 × 1,000 (8k) | — | **`0 / 16,670` (`0.000%`)** | **8 / 8** | `1 / 7,151` (0/8) | none |
| **10% uncapped (`2026+`, held out)** | 8 × 1,000 (8k) | — | **`72 / 15,417` (`0.467%`)** | **8 / 8** | `39 / 7,054` (0/8) | `preflop_vs_open`: 72 (`mean_p = 0.0121`) |
| **Pooled (all 7 configs)** | **72 seeds (88k)** | — | **`281 / 191,440` (`0.147%`)** | **72 / 72** | `82 / 79,222` (0.103%) | — |

### 4.2 Paired Before-vs-After Comparison on Exploitable Opponents (16 Seeds × 400 Deals = 12,800 Hands Each)

Exact paired deals (`seed-base 2026`, stride `1000`), AIVAT + duplicate paired EV (`bb/100`):

#### 5% Rake / 2bb Cap
| Opponent | Before EV | After EV | **Paired ΔEV (95% CI)** | RNR Rate | Mean `rnr_p` (Before → After) | Classification (Before → After) | End Drift Alerts |
|---|---:|---:|---:|---:|---:|---|---:|
| **`calling_station`** | `+168.12` | **`+375.03`** | **`+206.91 [+182.35, +231.46]`** | `91.7% → 92.3%` | `0.311 → 0.619` | `LP` 16 → `LP` 16 | `0 / 16` |
| **`tilt`** | `+347.17` | **`+468.37`** | **`+121.20 [+80.20, +162.20]`** | `88.2% → 87.9%` | `0.291 → 0.452` | `Maniac` 16 → `Maniac` 16 | `6 / 16` (true non-stationary) |
| **`lag`** | `+235.77` | **`+289.03`** | **`+53.26 [+15.77, +90.74]`** | `87.1% → 87.6%` | `0.439 → 0.500` | `LAG` 14/Man 2 → **`LAG` 16** | `0 / 16` |
| **`nit`** | `+20.99` | **`+22.29`** | `+1.31 [-4.14, +6.76]` | `60.5% → 58.2%` | `0.375 → 0.577` | `Nit` 16 → `Nit` 16 | `0 / 16` |
| **`tag`** | `+110.24` | `+105.12` | `-5.13 [-24.98, +14.73]` | `51.1% → 49.4%` | `0.328 → 0.371` | `TAG` 7/LP 8/LAG 1 → **`TAG` 12/LP 4** | `0 / 16` |
| **5-Bot Mean** | `+176.46` | **`+251.97`** | **`+75.51 bb/100`** | — | — | — | `0 / 64` stationary |

#### 0% Rake
| Opponent | Before EV | After EV | **Paired ΔEV (95% CI)** | RNR Rate | Mean `rnr_p` (Before → After) | Classification (Before → After) | End Drift Alerts |
|---|---:|---:|---:|---:|---:|---|---:|
| **`calling_station`** | `+214.31` | **`+430.02`** | **`+215.71 [+191.05, +240.36]`** | `91.2% → 91.8%` | `0.357 → 0.612` | `LP` 16 → `LP` 16 | `0 / 16` |
| **`tilt`** | `+424.18` | **`+533.30`** | **`+109.12 [+56.48, +161.76]`** | `87.9% → 88.2%` | `0.292 → 0.416` | `Maniac` 16 → `Maniac` 16 | `11 / 16` (true non-stationary) |
| **`lag`** | `+277.49` | **`+332.39`** | **`+54.90 [+16.51, +93.30]`** | `84.6% → 84.1%` | `0.415 → 0.461` | `LAG` 16 → `LAG` 16 | `0 / 16` |
| **`tag`** | `+116.86` | **`+150.14`** | **`+33.28 [+3.92, +62.64]`** | `64.8% → 62.4%` | `0.273 → 0.312` | `TAG` 13/LP 3 → `TAG` 11/LP 5 | `0 / 16` |
| **`nit`** | `+26.51` | `+23.26` | `-3.25 [-10.27, +3.77]` | `61.3% → 59.5%` | `0.283 → 0.574` | `Nit` 16 → `Nit` 16 | `0 / 16` |
| **5-Bot Mean** | `+211.87` | **`+293.82`** | **`+81.95 bb/100`** | — | — | — | `0 / 64` stationary |

---

## 5. Unit Tests, Clippy, Compatibility & Release Latency

Commands executed (`$env:CARGO_TARGET_DIR = "C:\Users\pluka\.t3\projects\poketext\desktop\target-qd"`):
```powershell
cargo test -p poketext-storage --release                       # 21 passed, 0 failed (45.08s)
cargo clippy -p poketext-storage --all-targets -- -D warnings  # 0 warnings
cargo check -p poketext-bench                                  # clean
cargo run -p poketext-storage --example bench_modeler --release
```

### Key Unit & Monte Carlo Test Results
- `rnr_guidance_is_monotone_in_opponent_deviation_and_kl` (new): verifies strict non-decreasing `rnr_p` across an 11-step stationary deviation/KL sweep (`KL` from `0` to `> 0.50`) at both 0% and 5%/2bb across 4 fixed budgets (`None`, `0.25`, `0.10`, `0.05`), asserts `calling_station` 5%/2bb `rnr_p >=` 0%-rake `rnr_p` on all 4 facing-bet nodes, and verifies configured `self.kl_budget` monotonicity.
- `monte_carlo_rake5_gto_rnr_false_positives_classification_and_drift`: updated `hu_rake0_engine_policy` and `hu_rake5_engine_policy` to the 2-street engine frequencies and strengthened to assert **all 9 nodes including `river_vs_bet` < 1% FP**:
  - `engine_rake0` (all 9 nodes): **`33 / 8,640 (0.38%)`**, `river_vs_bet` `2 / 960 (0.21%)` (down from `186 / 960`), `turn_barrel = 0`, `turn_vs_bet = 0`.
  - `engine_rake5` (all 9 nodes): **`32 / 8,640 (0.37%)`** vs `767 / 8,640 (8.88%)` for 0%-rake priors, `river_vs_bet = 0 / 960 (0.00%)` (down from `445 / 960`).
- `matches_python_modeler_output`, `opens_existing_python_database_copy`, `effective_rake_and_zero_rake_bit_identity`, `rake_monotonicity_and_valid_distributions`, `rake5_exploitable_archetypes_activate_rnr_and_classify` (HU 48/48 all archetypes, overall 853/864 at 0% and 848/864 at 5%/2bb): **all passed**.

### Release Hot-Path Latency (`bench_modeler --release`, 1,500-hand DB, 5,000 iters, 3 runs)

| Operation | Before p50 | After p50 (min / med of 3) | After mean (min) |
|---|---:|---:|---:|
| `record_hand` (µs/hand) | `54.59` (mean) | — | **`47.09`** |
| `profile (typed)` | `32.40 µs` | **`27.90 / 28.00 µs`** | `28.35 µs` |
| `rnr_guidance (typed)` | `28.60 µs` | **`24.80 / 24.80 µs`** | `25.14 µs` |
| `get_rnr_guidance (JSON)` | `31.90 µs` | **`27.70 / 27.80 µs`** | `27.94 µs` |
| `get_profile (JSON)` | `145.60 µs` | **`120.10 / 120.70 µs`** | `121.72 µs` |
| `profile (5%/2bb)` | `33.10 µs` | **`27.50 / 27.50 µs`** | `27.77 µs` |
| `rnr_guidance (5%/2bb)` | `30.40 µs` | **`25.10 / 25.30 µs`** | `25.53 µs` |

Zero latency regression (`sink=3294.0813` identical before and after).

---

## 6. Files Changed

- `desktop/crates/poketext-storage/src/opponent.rs`: updated `ARCHETYPES_HU["GTO_Reg"]` (and doc comments) to the 2-street Turn→River equilibrium; added `DEFAULT_KL_BUDGET = 0.25` and replaced the anti-monotone `budget / kl_divergence` divisor in `build_rnr_guidance` with deviation-monotone `budget / self.kl_budget.max(DEFAULT_KL_BUDGET)` scaling.
- `desktop/crates/poketext-storage/src/lib.rs`: added Track L documentation section explaining both intentional improvements over the Python spec.
- `desktop/crates/poketext-storage/src/tests.rs`: updated `hu_rake0_engine_policy` / `hu_rake5_engine_policy` to 2-street engine frequencies, strengthened all-9-node `< 1%` FP assertions, and added `rnr_guidance_is_monotone_in_opponent_deviation_and_kl`.
- `desktop/reports/track_l_modeler_calibration.md`: this report.
